//! 每次操作独占一个文件句柄。房间任务只移交句柄，摘要和读写在阻塞线程执行。
use crate::{FileError, TransferId};
use bork_core::room::{BLOCK, FileIo, FileResult, Input, MAX_FILE_BYTES};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Seek, Write},
    path::PathBuf,
};
use tempfile::NamedTempFile;
use tokio::{sync::Semaphore, task::JoinSet};

enum Handle {
    Path(PathBuf),
    Source(File),
    Destination {
        path: PathBuf,
        temp: NamedTempFile,
        hash: Sha256,
    },
    Closed,
}

struct Task {
    canceled: Arc<AtomicBool>,
    handle: Handle,
}

impl Task {
    fn check(&self) -> Result<(), FileError> {
        if self.canceled.load(Ordering::Acquire) {
            Err(FileError::Missing)
        } else {
            Ok(())
        }
    }

    fn run(&mut self, job: FileIo) -> Result<FileResult, FileError> {
        self.check()?;
        match (job, &mut self.handle) {
            (FileIo::Hash, Handle::Path(path)) => {
                let mut file = File::open(path).map_err(problem)?;
                let info = file.metadata().map_err(problem)?;
                if !info.is_file() {
                    return Err(FileError::Io);
                }
                if info.len() > MAX_FILE_BYTES {
                    return Err(FileError::TooLarge);
                }
                let digest = self.hash(&mut file, info.len())?;
                self.handle = Handle::Source(file);
                Ok(FileResult::Hashed {
                    size: info.len(),
                    digest,
                })
            }
            (FileIo::Create, Handle::Path(path)) => {
                if path.try_exists().map_err(problem)? {
                    return Err(FileError::Exists);
                }
                let parent = path.parent().ok_or(FileError::Io)?;
                let temp = NamedTempFile::new_in(parent).map_err(problem)?;
                self.handle = Handle::Destination {
                    path: path.clone(),
                    temp,
                    hash: Sha256::new(),
                };
                Ok(FileResult::Created)
            }
            (FileIo::Read(len), Handle::Source(file)) => {
                let mut buf = vec![0; len];
                file.read_exact(&mut buf).map_err(problem)?;
                Ok(FileResult::Read(buf.into()))
            }
            (FileIo::Write(data), Handle::Destination { temp, hash, .. }) => {
                temp.write_all(&data).map_err(problem)?;
                hash.update(&data);
                Ok(FileResult::Written)
            }
            (FileIo::Finalize(expected), _) => self.save(expected),
            _ => Err(FileError::Io),
        }
    }

    fn hash(&self, file: &mut File, mut remaining: u64) -> Result<[u8; 32], FileError> {
        let mut digest = Sha256::new();
        let mut buffer = [0; BLOCK];
        while remaining > 0 {
            self.check()?;
            let n = remaining.min(BLOCK as u64) as usize;
            file.read_exact(&mut buffer[..n]).map_err(problem)?;
            digest.update(&buffer[..n]);
            remaining -= n as u64;
        }
        file.rewind().map_err(problem)?;
        Ok(digest.finalize().into())
    }

    fn save(&mut self, expected: [u8; 32]) -> Result<FileResult, FileError> {
        let Handle::Destination { path, temp, hash } =
            std::mem::replace(&mut self.handle, Handle::Closed)
        else {
            return Err(FileError::Io);
        };
        if hash.finalize()[..] != expected {
            return Err(FileError::Integrity);
        }
        temp.as_file().sync_all().map_err(problem)?;
        self.check()?;
        // 选完路径后其他进程仍可能创建同名文件。只在这里提交，永不覆盖已有内容。
        temp.persist_noclobber(path).map_err(|e| problem(e.error))?;
        Ok(FileResult::Saved)
    }
}

fn problem(error: io::Error) -> FileError {
    if error.kind() == io::ErrorKind::AlreadyExists {
        FileError::Exists
    } else {
        FileError::Io
    }
}

struct Slot {
    canceled: Arc<AtomicBool>,
    handle: Option<Handle>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
        if let Some(handle @ (Handle::Destination { .. } | Handle::Source(_))) = self.handle.take()
        {
            tokio::task::spawn_blocking(move || drop(handle));
        }
    }
}

type Completed = (TransferId, Task, Result<FileResult, FileError>);

pub(crate) struct Files {
    slots: BTreeMap<TransferId, Slot>,
    jobs: JoinSet<Completed>,
    permits: Arc<Semaphore>,
}

impl Files {
    pub fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
            jobs: JoinSet::new(),
            permits: Arc::new(Semaphore::new(4)),
        }
    }

    pub fn attach(&mut self, id: TransferId, path: PathBuf) {
        self.slots.insert(
            id,
            Slot {
                canceled: Arc::default(),
                handle: Some(Handle::Path(path)),
            },
        );
    }

    pub fn run(&mut self, id: TransferId, job: FileIo) {
        if matches!(job, FileIo::Close) {
            self.slots.remove(&id);
            return;
        }
        let Some(slot) = self.slots.get_mut(&id) else {
            return;
        };
        let Some(handle) = slot.handle.take() else {
            return;
        };
        let mut task = Task {
            handle,
            canceled: slot.canceled.clone(),
        };
        let permits = self.permits.clone();
        self.jobs.spawn(async move {
            let permit = permits.acquire_owned().await.unwrap();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let result = task.run(job);
                (id, task, result)
            })
            .await
            .unwrap()
        });
    }

    pub async fn next(&mut self) -> Input<'static> {
        while let Some(result) = self.jobs.join_next().await {
            let Ok((id, task, reply)) = result else {
                continue;
            };
            let Some(slot) = self.slots.get_mut(&id) else {
                continue;
            };
            // 取消后旧任务的结果不能写入下一次操作，即使远端重用了传输 ID。
            if Arc::ptr_eq(&slot.canceled, &task.canceled) {
                slot.handle = Some(task.handle);
                return Input::File(id, reply);
            }
        }
        std::future::pending().await
    }

    pub fn stop(&mut self) {
        self.slots.clear();
        self.jobs.abort_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_digest_never_publishes_and_late_finish_cannot_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("空文件");
        let mut task = Task {
            handle: Handle::Path(path.clone()),
            canceled: Arc::default(),
        };
        task.run(FileIo::Create).unwrap();
        assert!(matches!(
            task.run(FileIo::Finalize([0; 32])),
            Err(FileError::Integrity)
        ));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        task.handle = Handle::Path(path.clone());
        task.run(FileIo::Create).unwrap();
        std::fs::write(&path, b"existing").unwrap();
        let digest = Sha256::digest([]).into();
        assert!(matches!(
            task.run(FileIo::Finalize(digest)),
            Err(FileError::Exists)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
    }
}
