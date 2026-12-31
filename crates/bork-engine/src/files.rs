//! 房间任务只移交句柄。摘要和读写在阻塞线程执行，公开文件的多个接收者共用同一份源。
use crate::{FileError, TransferId};
use bork_core::room::{BLOCK, FileIo, FileResult, Input, MAX_FILE_BYTES};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;
use tokio::{sync::Semaphore, task::JoinSet};

mod pieces;
mod source;
use pieces::{PartialFile, manifest};
use source::{IndexStore, SharedSource};

#[derive(Default)]
pub enum SaveMode {
    #[default]
    Create,
    Replace(ExistingFile), // 只替换用户在保存框里确认的文件。
}

impl SaveMode {
    pub fn from_dialog(path: &Path) -> Result<Self, FileError> {
        Ok(ExistingFile::at(path)?.map_or(Self::Create, Self::Replace))
    }
}

#[derive(PartialEq)]
pub struct ExistingFile {
    file: same_file::Handle,
    modified: SystemTime,
    len: u64,
}

impl ExistingFile {
    /// 保存框确认覆盖后立即记录原文件。传输期间，同一路径可能被替换或原地修改。
    pub fn at(path: &Path) -> Result<Option<Self>, FileError> {
        let file = match same_file::Handle::from_path(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(problem(e)),
        };
        let info = file.as_file().metadata().map_err(problem)?;
        Ok(Some(Self {
            file,
            modified: info.modified().map_err(problem)?,
            len: info.len(),
        }))
    }
}

#[derive(Default)]
struct FileHashes {
    whole: Sha256,
    blocks: Vec<[u8; 32]>,
}

struct CheckedFile {
    file: Mutex<File>,
    blocks: Vec<[u8; 32]>,
}

impl CheckedFile {
    fn new(file: File, blocks: Vec<[u8; 32]>) -> Self {
        Self {
            file: Mutex::new(file),
            blocks,
        }
    }

    fn read(&self, offset: u64, len: usize) -> Result<FileResult, FileError> {
        let index = (offset / BLOCK as u64) as usize;
        let expected = self.blocks.get(index).ok_or(FileError::Io)?;
        checked_read(&self.file, offset, len, *expected)
    }
}

fn checked_read(
    file: &Mutex<File>,
    offset: u64,
    len: usize,
    expected: [u8; 32],
) -> Result<FileResult, FileError> {
    let mut buf = vec![0; len];
    {
        // try_clone 也会共用游标。只在定位和读取时持锁，后续校验可以并行。
        let mut file = file.lock().map_err(|_| FileError::Io)?;
        file.seek(SeekFrom::Start(offset)).map_err(problem)?;
        file.read_exact(&mut buf).map_err(problem)?;
    }
    // 共享时文件可能被移走、替换或原地修改。只发送与最初分块摘要一致的字节。
    if Sha256::digest(&buf)[..] != expected {
        return Err(FileError::Integrity);
    }
    Ok(FileResult::Read(buf.into()))
}

enum Incoming {
    Direct(Sha256),
    Room(Arc<PartialFile>),
}

enum Handle {
    Path(PathBuf, SaveMode),
    Direct(CheckedFile),
    Shared(Arc<SharedSource>),
    Upload(Arc<CheckedFile>),
    Partial(Arc<PartialFile>),
    Destination {
        path: PathBuf,
        mode: SaveMode,
        temp: NamedTempFile,
        incoming: Incoming,
    },
    Closed,
}

impl Handle {
    fn destination(path: PathBuf, mode: SaveMode, share: bool) -> Result<Self, FileError> {
        if matches!(mode, SaveMode::Create) && path.try_exists().map_err(problem)? {
            return Err(FileError::Exists);
        }
        let parent = path.parent().ok_or(FileError::Io)?;
        let temp = NamedTempFile::new_in(parent).map_err(problem)?;
        let incoming = if share {
            Incoming::Room(Arc::new(PartialFile::new(&temp)?))
        } else {
            Incoming::Direct(Sha256::new())
        };
        Ok(Self::Destination {
            path,
            mode,
            temp,
            incoming,
        })
    }
}

struct Task {
    canceled: Arc<AtomicBool>,
    handle: Handle,
    indexes: Arc<Mutex<IndexStore>>,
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
        if matches!(job, FileIo::ReadShared { .. } | FileIo::ReadManifest { .. })
            && let Handle::Shared(source) = &self.handle
        {
            self.handle = Handle::Upload(source.open()?);
        }
        match (job, &mut self.handle) {
            (FileIo::Hash { share }, Handle::Path(path, _)) => {
                let path = std::mem::take(path);
                self.offer(path, share)
            }
            (FileIo::Create { share }, Handle::Path(path, mode)) => {
                self.handle =
                    Handle::destination(std::mem::take(path), std::mem::take(mode), share)?;
                Ok(FileResult::Created)
            }
            (FileIo::Read { offset, len }, Handle::Direct(file)) => file.read(offset, len),
            (FileIo::ReadShared { offset, len, .. }, Handle::Upload(file)) => {
                file.read(offset, len)
            }
            (FileIo::ReadShared { offset, len, .. }, Handle::Partial(file)) => {
                file.read(offset, len)
            }
            (FileIo::ReadManifest { .. }, Handle::Upload(file)) => {
                Ok(FileResult::Manifest(manifest(&file.blocks)))
            }
            (
                FileIo::Write(data),
                Handle::Destination {
                    temp,
                    incoming: Incoming::Direct(hash),
                    ..
                },
            ) => {
                temp.write_all(&data).map_err(problem)?;
                hash.update(&data);
                Ok(FileResult::Written)
            }
            (
                FileIo::WritePiece {
                    offset,
                    data,
                    expected,
                },
                Handle::Destination {
                    temp,
                    incoming: Incoming::Room(file),
                    ..
                },
            ) => file.write(temp, offset, &data, expected),
            (FileIo::Finalize(expected), _) => self.save(expected),
            _ => Err(FileError::Io),
        }
    }

    fn offer(&mut self, path: PathBuf, share: bool) -> Result<FileResult, FileError> {
        let mut file = File::open(&path).map_err(problem)?;
        let info = file.metadata().map_err(problem)?;
        if !info.is_file() {
            return Err(FileError::Io);
        }
        if info.len() > MAX_FILE_BYTES {
            return Err(FileError::TooLarge);
        }
        let hash = self.hash(&mut file, info.len(), true)?;
        let root = if share {
            Sha256::digest(manifest(&hash.blocks)).into()
        } else {
            [0; 32]
        };
        self.handle = if share {
            Handle::shared(path, file, hash.blocks, &self.indexes)
        } else {
            Handle::Direct(CheckedFile::new(file, hash.blocks))
        };
        Ok(FileResult::Hashed {
            size: info.len(),
            digest: hash.whole.finalize().into(),
            root,
        })
    }

    fn hash(
        &self,
        file: &mut File,
        mut remaining: u64,
        keep_blocks: bool,
    ) -> Result<FileHashes, FileError> {
        let mut hash = FileHashes::default();
        let mut buffer = [0; BLOCK];
        while remaining > 0 {
            self.check()?;
            let n = remaining.min(BLOCK as u64) as usize;
            file.read_exact(&mut buffer[..n]).map_err(problem)?;
            hash.whole.update(&buffer[..n]);
            if keep_blocks {
                hash.blocks.push(Sha256::digest(&buffer[..n]).into());
            }
            remaining -= n as u64;
        }
        Ok(hash)
    }

    fn save(&mut self, expected: [u8; 32]) -> Result<FileResult, FileError> {
        let Handle::Destination {
            path,
            mode,
            mut temp,
            incoming,
        } = std::mem::replace(&mut self.handle, Handle::Closed)
        else {
            return Err(FileError::Io);
        };
        let (hash, blocks) = match incoming {
            Incoming::Direct(hash) => (hash, None),
            Incoming::Room(parts) => {
                // 片按到达顺序落盘，提交前必须按原顺序校验完整文件。
                let len = temp.as_file().metadata().map_err(problem)?.len();
                temp.rewind().map_err(problem)?;
                let hash = self.hash(temp.as_file_mut(), len, false)?;
                (hash.whole, Some(parts.verified_blocks()?))
            }
        };
        if hash.finalize()[..] != expected {
            return Err(FileError::Integrity);
        }
        let file = self.commit(temp, &path, mode)?;
        if let Some(blocks) = blocks {
            self.handle = Handle::shared(path, file, blocks, &self.indexes);
        }
        Ok(FileResult::Saved)
    }

    fn commit(&self, temp: NamedTempFile, path: &Path, mode: SaveMode) -> Result<File, FileError> {
        temp.as_file().sync_all().map_err(problem)?;
        match mode {
            SaveMode::Create => {
                self.check()?;
                temp.persist_noclobber(path)
            }
            SaveMode::Replace(original) => {
                // 比较后立即释放原文件句柄。Windows 会阻止替换仍由此句柄打开的文件。
                if ExistingFile::at(path)? != Some(original) {
                    return Err(FileError::Exists);
                }
                self.check()?;
                temp.persist(path)
            }
        }
        .map_err(|e| problem(e.error))
    }
}

fn problem(error: io::Error) -> FileError {
    match error.kind() {
        io::ErrorKind::AlreadyExists => FileError::Exists,
        io::ErrorKind::UnexpectedEof => FileError::Integrity,
        _ => FileError::Io,
    }
}

struct Slot {
    source: TransferId, // 分发任务指向公开文件，其他任务指向自身。
    canceled: Arc<AtomicBool>,
    handle: Option<Handle>,
    partial: Option<Arc<PartialFile>>, // 写入和提交会取走 handle，期间仍能新建上传任务。
}

impl Slot {
    fn new(source: TransferId, handle: Handle) -> Self {
        Self {
            source,
            canceled: Arc::default(),
            handle: Some(handle),
            partial: None,
        }
    }

    fn reader(&self) -> Handle {
        if let Some(file) = &self.partial {
            return Handle::Partial(file.clone());
        }
        match &self.handle {
            Some(Handle::Shared(source)) => Handle::Shared(source.clone()),
            Some(Handle::Upload(file)) => Handle::Upload(file.clone()),
            _ => Handle::Closed,
        }
    }

    fn restore(&mut self, handle: Handle) {
        if let Handle::Destination {
            incoming: Incoming::Room(file),
            ..
        } = &handle
        {
            self.partial.get_or_insert_with(|| file.clone());
        } else if let Some(file) = self.partial.take() {
            tokio::task::spawn_blocking(move || drop(file));
        }
        self.handle = Some(handle);
    }

    fn close(mut self, cleanup: &mut FileCleanup) {
        cleanup.0.extend(self.handle.take());
        cleanup.0.extend(self.partial.take().map(Handle::Partial));
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

// 一次回收可能涉及几百个索引。同步取消任务，在同一个阻塞线程中释放这批文件。
#[derive(Default)]
pub(crate) struct FileCleanup(Vec<Handle>);

impl Drop for FileCleanup {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            let handles = std::mem::take(&mut self.0);
            tokio::task::spawn_blocking(move || drop(handles));
        }
    }
}

type Completed = (TransferId, Task, Result<FileResult, FileError>);

pub(crate) struct Files {
    slots: BTreeMap<TransferId, Slot>,
    jobs: JoinSet<Completed>,
    permits: Arc<Semaphore>,
    indexes: Arc<Mutex<IndexStore>>,
}

impl Files {
    pub fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
            jobs: JoinSet::new(),
            permits: Arc::new(Semaphore::new(4)),
            indexes: Arc::default(),
        }
    }

    pub fn attach(&mut self, id: TransferId, path: PathBuf, mode: SaveMode) {
        self.slots
            .insert(id, Slot::new(id, Handle::Path(path, mode)));
    }

    fn attach_reader(&mut self, id: TransferId, source: TransferId) {
        let slot = self.slots.get(&source).filter(|slot| slot.source == source);
        // 来源已关闭或属于定向传输时，走正常的任务错误回报，避免协议一直等待读取。
        let handle = slot.map_or(Handle::Closed, Slot::reader);
        self.slots.insert(id, Slot::new(source, handle));
    }

    pub fn run(&mut self, id: TransferId, job: FileIo, cleanup: &mut FileCleanup) {
        if matches!(job, FileIo::Close) {
            // 撤下来源时，房间会先分别关闭该文件正在服务的接收者。
            if let Some(slot) = self.slots.remove(&id) {
                slot.close(cleanup);
            }
            return;
        }
        if let FileIo::ReadShared { source, .. } | FileIo::ReadManifest { source } = job
            && !self.slots.contains_key(&id)
        {
            self.attach_reader(id, source);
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
            indexes: self.indexes.clone(),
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
            // 取消后旧任务的结果不能写入下一次操作，即使远端重用了传输 ID。
            if let Some(slot) = self.slots.get_mut(&id)
                && Arc::ptr_eq(&slot.canceled, &task.canceled)
            {
                slot.restore(task.handle);
                return Input::File(id, reply);
            }
            tokio::task::spawn_blocking(move || drop(task));
        }
        std::future::pending().await
    }

    pub fn stop(&mut self) {
        let mut cleanup = FileCleanup::default();
        for slot in std::mem::take(&mut self.slots).into_values() {
            slot.close(&mut cleanup);
        }
        self.jobs.abort_all();
    }
}

#[cfg(test)]
#[path = "files_test.rs"]
mod tests;
