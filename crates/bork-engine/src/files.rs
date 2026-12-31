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
mod tests {
    use super::*;
    use bork_core::room::PIECE;
    use bytes::Bytes;

    async fn request(
        files: &mut Files,
        id: TransferId,
        io: FileIo,
    ) -> Result<FileResult, FileError> {
        files.run(id, io, &mut FileCleanup::default());
        let Input::File(reply, result) = files.next().await else {
            unreachable!()
        };
        assert_eq!(reply, id);
        result
    }

    #[tokio::test]
    async fn verified_pieces_can_be_read_during_other_writes_and_after_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("分片");
        let mut files = Files::new();
        let mut cleanup = FileCleanup::default();
        let source = TransferId([1; 16]);
        let reader = TransferId([2; 16]);
        let other = TransferId([3; 16]);
        files.attach(source, path.clone(), SaveMode::Create);
        request(&mut files, source, FileIo::Create { share: true })
            .await
            .unwrap();

        let tail = Bytes::from_static(b"tail");
        let tail_hash = Sha256::digest(Sha256::digest(&tail)).into();
        let write_tail = |data| FileIo::WritePiece {
            offset: PIECE as u64,
            data,
            expected: tail_hash,
        };
        let bad = write_tail(Bytes::from_static(b"fail"));
        assert!(matches!(
            request(&mut files, source, bad).await,
            Err(FileError::Integrity)
        ));
        let read_tail = || FileIo::ReadShared {
            source,
            offset: PIECE as u64,
            len: tail.len(),
        };
        assert!(matches!(
            request(&mut files, reader, read_tail()).await,
            Err(FileError::Missing)
        ));
        files.run(reader, FileIo::Close, &mut cleanup);

        request(&mut files, source, write_tail(tail.clone()))
            .await
            .unwrap();
        let head = Bytes::from(vec![7; PIECE]);
        let head_hash = Sha256::digest(Sha256::digest(&head[..BLOCK]).repeat(PIECE / BLOCK)).into();
        files.run(
            source,
            FileIo::WritePiece {
                offset: 0,
                data: head.clone(),
                expected: head_hash,
            },
            &mut cleanup,
        );
        // 写入任务取走了目标句柄，另一位成员此时才开始读取已校验的尾片。
        files.run(other, read_tail(), &mut cleanup);
        for _ in 0..2 {
            match files.next().await {
                Input::File(id, Ok(FileResult::Written)) => assert_eq!(id, source),
                Input::File(id, Ok(FileResult::Read(data))) => {
                    assert_eq!((id, data), (other, tail.clone()))
                }
                _ => panic!("读写失败"),
            }
        }
        assert!(!path.exists());
        let content = [&head[..], &tail[..]].concat();
        let finalize = FileIo::Finalize(Sha256::digest(&content).into());
        request(&mut files, source, finalize).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), content);
        let read_head = FileIo::ReadShared {
            source,
            offset: 0,
            len: BLOCK,
        };
        let result = request(&mut files, other, read_head).await;
        assert!(matches!(result, Ok(FileResult::Read(data)) if data == head[..BLOCK]));
        let result = request(&mut files, reader, FileIo::ReadManifest { source }).await;
        assert!(
            matches!(result, Ok(FileResult::Manifest(data)) if data == [head_hash, tail_hash].concat())
        );
        files.stop();
    }

    #[test]
    fn sharing_uses_the_verified_file_and_rejects_later_edits() {
        let dir = tempfile::tempdir().unwrap();
        let actual = dir.path().join("已保存");
        let mut task = Task {
            handle: Handle::Path(actual.clone(), SaveMode::Create),
            canceled: Arc::default(),
            indexes: Arc::default(),
        };
        task.run(FileIo::Create { share: true }).unwrap();
        task.run(FileIo::WritePiece {
            offset: 0,
            data: Bytes::from_static(b"sent"),
            expected: Sha256::digest(Sha256::digest(b"sent")).into(),
        })
        .unwrap();
        task.run(FileIo::Finalize(Sha256::digest(b"sent").into()))
            .unwrap();

        let Handle::Shared(source) = &task.handle else {
            panic!("没有创建共享来源")
        };
        let source = source.clone();
        // 定向发送和接力都只能发送已校验的内容，不能泄露后续修改。
        let read = || FileIo::ReadShared {
            source: TransferId([1; 16]),
            offset: 0,
            len: 4,
        };
        let moved = dir.path().join("已移动");
        assert!(matches!(task.run(read()), Ok(FileResult::Read(data)) if data == b"sent"[..]));
        let active = Arc::downgrade(&source.open().unwrap());
        std::fs::rename(&actual, &moved).unwrap();
        std::fs::write(actual, b"mine").unwrap();
        assert!(matches!(task.run(read()), Ok(FileResult::Read(data)) if data == b"sent"[..]));
        let mut direct = Task {
            handle: Handle::Path(moved.clone(), SaveMode::Create),
            canceled: Arc::default(),
            indexes: Arc::default(),
        };
        direct.run(FileIo::Hash { share: false }).unwrap();
        assert!(matches!(direct.run(read()), Err(FileError::Io)));
        std::fs::write(&moved, b"edit").unwrap();
        assert!(matches!(task.run(read()), Err(FileError::Integrity)));
        assert!(active.upgrade().is_some());
        drop(task);
        assert!(active.upgrade().is_none());
        assert!(matches!(
            source.open().unwrap().read(0, 4),
            Err(FileError::Integrity)
        ));
        std::fs::write(moved, b"").unwrap();
        assert!(matches!(
            direct.run(FileIo::Read { offset: 0, len: 4 }),
            Err(FileError::Integrity)
        ));
    }

    #[test]
    fn bad_digest_never_publishes_and_late_finish_cannot_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("空文件");
        let mut task = Task {
            handle: Handle::Path(path.clone(), SaveMode::Create),
            canceled: Arc::default(),
            indexes: Arc::default(),
        };
        task.run(FileIo::Create { share: false }).unwrap();
        assert!(matches!(
            task.run(FileIo::Finalize([0; 32])),
            Err(FileError::Integrity)
        ));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        task.handle = Handle::Path(path.clone(), SaveMode::Create);
        task.run(FileIo::Create { share: false }).unwrap();
        std::fs::write(&path, b"existing").unwrap();
        let digest = Sha256::digest([]).into();
        assert!(matches!(
            task.run(FileIo::Finalize(digest)),
            Err(FileError::Exists)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");

        task.handle = Handle::Path(path.clone(), SaveMode::from_dialog(&path).unwrap());
        task.run(FileIo::Create { share: false }).unwrap();
        std::fs::rename(&path, dir.path().join("原文件")).unwrap();
        std::fs::write(&path, b"replaced").unwrap();
        assert!(matches!(
            task.run(FileIo::Finalize(digest)),
            Err(FileError::Exists)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"replaced");

        task.handle = Handle::Path(path.clone(), SaveMode::from_dialog(&path).unwrap());
        task.run(FileIo::Create { share: true }).unwrap();
        task.run(FileIo::Finalize(digest)).unwrap();
        assert!(std::fs::read(path).unwrap().is_empty());
    }
}
