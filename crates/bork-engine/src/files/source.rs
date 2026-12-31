//! 空闲来源只保留文件位置和校验依据。并发下载共用句柄，最后一个上传结束后释放。
use super::{CheckedFile, FileError, Handle, problem};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

#[cfg(any(target_os = "android", target_os = "ios"))]
type SourcePath = tempfile::TempPath;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
type SourcePath = PathBuf;

pub(super) struct SharedSource {
    path: SourcePath,
    index: BlockIndex,
    active: Mutex<Weak<CheckedFile>>,
}

impl Handle {
    pub(super) fn shared(
        path: PathBuf,
        file: File,
        blocks: Vec<[u8; 32]>,
        indexes: &Arc<Mutex<IndexStore>>,
    ) -> Self {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let Ok((path, cache)) = cache_link(&path) else {
            // 不支持硬链接时继续用打开的文件，不影响已完成的保存。
            return Self::Upload(Arc::new(CheckedFile::new(file, blocks)));
        };
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let cache = std::env::temp_dir();
        drop(file);
        Self::Shared(Arc::new(SharedSource {
            path,
            index: BlockIndex::store(blocks, indexes, cache),
            active: Mutex::default(),
        }))
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn cache_link(path: &Path) -> std::io::Result<(SourcePath, &Path)> {
    // 系统导出完成后宿主会删除整份暂存目录。硬链接在同一应用缓存内，不复制正文。
    let cache = path
        .parent()
        .and_then(Path::parent)
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    let link = tempfile::Builder::new().make_in(cache, |link| std::fs::hard_link(path, link))?;
    Ok((link.into_temp_path(), cache))
}

impl SharedSource {
    pub(super) fn open(&self) -> Result<Arc<CheckedFile>, FileError> {
        let mut active = self.active.lock().map_err(|_| FileError::Io)?;
        if let Some(file) = active.upgrade() {
            return Ok(file);
        }
        let file = File::open(&self.path).map_err(problem)?;
        if !file.metadata().map_err(problem)?.is_file() {
            return Err(FileError::Io);
        }
        let file = Arc::new(CheckedFile::new(file, self.index.load()?));
        *active = Arc::downgrade(&file);
        Ok(file)
    }
}

// 每次入房最多用一个匿名临时文件。进程退出后由系统删除，无需扫描其他进程的缓存。
#[derive(Default)]
pub(super) struct IndexStore {
    file: Option<File>,
    ranges: BTreeMap<u64, u64>, // 已占用范围，起点映射到终点，不含终点。
}

impl IndexStore {
    fn insert(&mut self, dir: &Path, bytes: &[u8]) -> io::Result<u64> {
        let len = bytes.len() as u64;
        let mut offset = 0;
        // 复用已回收的空间。空隙不足时才追加，避免长时间通话期间不断增长。
        for (&start, &end) in &self.ranges {
            if offset + len <= start {
                break;
            }
            offset = end;
        }
        if let Some(file) = &mut self.file {
            file.seek(SeekFrom::Start(offset))?;
            file.write_all(bytes)?;
        } else {
            let mut file = tempfile::tempfile_in(dir)?;
            file.write_all(bytes)?;
            self.file = Some(file);
        }
        self.ranges.insert(offset, offset + len);
        Ok(offset)
    }

    fn read(&mut self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        let file = self.file.as_mut().ok_or(io::ErrorKind::NotFound)?;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(bytes)
    }

    fn remove(&mut self, offset: u64) {
        self.ranges.remove(&offset);
        let Some((_, &end)) = self.ranges.last_key_value() else {
            self.file = None;
            return;
        };
        if offset >= end
            && let Some(file) = &self.file
        {
            let _ = file.set_len(end);
        }
    }
}

enum BlockIndex {
    Memory(Vec<[u8; 32]>),
    Disk {
        store: Arc<Mutex<IndexStore>>,
        offset: u64,
        count: usize,
        digest: [u8; 32],
    },
}

impl BlockIndex {
    fn store(blocks: Vec<[u8; 32]>, store: &Arc<Mutex<IndexStore>>, dir: impl AsRef<Path>) -> Self {
        // 小索引不超过一页，直接留在内存。缓存写入失败也能继续共享。
        let bytes = blocks.as_flattened();
        if bytes.len() > 4096
            && let Some(offset) = store
                .lock()
                .ok()
                .and_then(|mut s| s.insert(dir.as_ref(), bytes).ok())
        {
            return Self::Disk {
                store: store.clone(),
                offset,
                count: blocks.len(),
                digest: Sha256::digest(bytes).into(),
            };
        }
        Self::Memory(blocks)
    }

    fn load(&self) -> Result<Vec<[u8; 32]>, FileError> {
        match self {
            Self::Memory(blocks) => Ok(blocks.clone()),
            Self::Disk {
                store,
                offset,
                count,
                digest,
            } => {
                // 索引是检查正文的依据，读回后先用独立保留的摘要验证。
                let mut blocks = vec![[0; 32]; *count];
                let bytes = blocks.as_flattened_mut();
                store
                    .lock()
                    .map_err(|_| FileError::Io)?
                    .read(*offset, bytes)
                    .map_err(problem)?;
                if Sha256::digest(bytes)[..] != *digest {
                    return Err(FileError::Integrity);
                }
                Ok(blocks)
            }
        }
    }
}

impl Drop for BlockIndex {
    fn drop(&mut self) {
        if let Self::Disk { store, offset, .. } = self
            && let Ok(mut cache) = store.lock()
        {
            cache.remove(*offset);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycled_ranges_do_not_change_the_other_files_verification() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::default();
        let add = |value| BlockIndex::store(vec![[value; 32]; 256], &store, dir.path());
        let first = add(1);
        let index = add(2);
        drop(first);
        let new = add(3);
        assert!(matches!(new, BlockIndex::Disk { offset: 0, .. }));
        assert_eq!(index.load().unwrap(), vec![[2; 32]; 256]);
        drop(new);
        {
            let mut cache = store.lock().unwrap();
            let file = cache.file.as_mut().unwrap();
            file.seek(SeekFrom::End(-1)).unwrap();
            file.write_all(&[0]).unwrap();
        }
        assert_eq!(index.load(), Err(FileError::Integrity));
        drop(index);
        assert!(store.lock().unwrap().file.is_none());
    }
}
