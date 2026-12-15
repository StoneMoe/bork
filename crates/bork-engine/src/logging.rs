//! 只接收 Bork 自己的事件。第三方 HTTP 和设备日志可能含 Tracker 查询参数或本机路径。
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tracing_subscriber::{filter::Targets, prelude::*};

const ROTATE: usize = 4 * 1024 * 1024;

fn open(path: &Path, lock: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .create(true)
        .read(lock)
        .write(true)
        .append(!lock)
        .open(path)
}

fn append(dir: &Path, data: &[u8]) -> io::Result<()> {
    let lock = open(&dir.join("bork.log.lock"), true)?;
    lock.lock()?;
    let path = dir.join("bork.log");
    // 在持锁期间打开并关闭日志，避免 Windows 上的旧句柄阻止其他实例重命名文件。
    for chunk in data.chunks(ROTATE) {
        if path.try_exists()? {
            let meta = path.symlink_metadata()?;
            if !meta.is_file() {
                return Err(io::Error::other("日志路径必须是普通文件"));
            }
            if meta.len() + chunk.len() as u64 > ROTATE as u64 {
                std::fs::rename(&path, dir.join("bork.log.1"))?;
            }
        }
        open(&path, false)?.write_all(chunk)?;
    }
    Ok(())
}

fn directory(base: &Path, enabled: bool) -> io::Result<Option<PathBuf>> {
    if !enabled {
        return Ok(None);
    }
    let dir = base.join("logs");
    crate::config::ensure_dir(&dir)?;
    append(&dir, b"\n")?;
    Ok(Some(dir))
}

#[derive(Clone)]
struct Output(Option<PathBuf>);

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(bytes);
        if let Some(dir) = &self.0 {
            append(dir, bytes)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 即使写文件失败，标准错误输出和诊断报告仍可使用。
pub fn init_logging(base: &Path, enabled: bool) -> io::Result<Option<PathBuf>> {
    let opened = directory(base, enabled);
    let output = Output(opened.as_ref().ok().cloned().flatten());
    let filter = Targets::new().with_target("bork", tracing::Level::INFO);
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(move || output.clone())
        .with_filter(filter);
    tracing_subscriber::registry()
        .with(layer)
        .try_init()
        .map_err(io::Error::other)?;
    opened
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_never_touches_disk_and_concurrent_writers_rotate_once() {
        let base = tempfile::tempdir().unwrap();
        assert!(directory(base.path(), false).unwrap().is_none());
        assert_eq!(base.path().read_dir().unwrap().count(), 0);
        let dir = directory(base.path(), true).unwrap().unwrap();
        std::thread::scope(|s| {
            for id in 0..3 {
                let dir = dir.clone();
                s.spawn(move || {
                    let bytes = vec![b'a' + id; 128 * 1024];
                    for _ in 0..24 {
                        append(&dir, &bytes).unwrap();
                    }
                });
            }
        });
        assert_eq!(dir.read_dir().unwrap().count(), 3);
        let old = std::fs::read(dir.join("bork.log.1")).unwrap();
        let current = std::fs::read(dir.join("bork.log")).unwrap();
        assert_eq!(old.len(), ROTATE);
        assert!(!current.is_empty() && current.len() < ROTATE);
        for chunk in old.chunks(128 * 1024).chain(current.chunks(128 * 1024)) {
            assert!(chunk.iter().all(|v| *v == chunk[0]));
        }
        assert!(directory(base.path(), false).unwrap().is_none());
        assert_eq!(std::fs::read(dir.join("bork.log")).unwrap(), current);
    }
}
