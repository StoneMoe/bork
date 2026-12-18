use bork_update::Target;
use same_file::Handle;
use std::{
    fs::File,
    io::{self, Seek},
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

#[cfg(any(test, not(target_os = "macos")))]
use std::fs;

const STAGING_PREFIX: &str = ".bork-";
const STAGING_SUFFIX_LEN: usize = 6;
#[cfg(not(target_os = "macos"))]
const PREVIOUS: &str = "previous";
#[cfg(windows)]
const UPDATE_DIR: &str = "BORK_UPDATE_DIR";

pub(super) struct Installation {
    executable: PathBuf,
    original: Handle,
}

pub(super) struct Prepared {
    staging: TempDir,
    current: PathBuf,
    ready: PathBuf,
}

impl Installation {
    pub fn current() -> Option<(Self, Target)> {
        let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
        let target = target(&executable)?;
        let original = Handle::from_path(&executable).ok()?;
        #[cfg(windows)]
        if let Ok(name) = std::env::var(UPDATE_DIR) {
            cleanup_previous(&executable, &name);
        }
        Some((
            Self {
                executable,
                original,
            },
            target,
        ))
    }

    pub fn stage(&self, mut download: File) -> io::Result<Prepared> {
        let current = destination(&self.executable).ok_or(io::ErrorKind::InvalidInput)?;
        let parent = current.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut builder = tempfile::Builder::new();
        builder
            .prefix(STAGING_PREFIX)
            .rand_bytes(STAGING_SUFFIX_LEN);
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        // 下载目录可能在另一分区。替换和回滚都要在程序所在的文件系统内完成。
        let staging = builder.tempdir_in(parent)?;
        // 始终从校验过的文件句柄读取，避免通过临时文件名重新打开。
        let package = staging.path().join("package");
        download.rewind()?;
        let mut output = File::create_new(&package)?;
        io::copy(&mut download, &mut output)?;
        output.sync_all()?;
        drop(output);
        Ok(Prepared {
            ready: prepare(&package, current)?,
            current: current.to_owned(),
            staging,
        })
    }

    pub fn restart(&self, prepared: Prepared) -> io::Result<()> {
        let mut command = Command::new(&self.executable);
        #[cfg(windows)]
        command.env(UPDATE_DIR, prepared.staging.path().file_name().unwrap());
        self.commit(prepared, || command.spawn().map(|_| ()))
    }

    fn commit(
        &self,
        prepared: Prepared,
        restart: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        // 只在最后替换时锁定旧文件。等待下载时，另一个实例可能已更新同名路径。
        let lock = Handle::from_path(&self.executable)?;
        lock.as_file().try_lock()?;
        if lock != self.original || Handle::from_path(&self.executable)? != self.original {
            return Err(io::Error::other("正在运行的 Bork 已被替换"));
        }
        replace(
            prepared.staging,
            &prepared.current,
            &prepared.ready,
            restart,
        )
    }
}

#[cfg(windows)]
fn cleanup_previous(executable: &Path, name: &str) {
    // 环境变量只能指定程序旁的单个临时目录。其他目录可能保存着回滚失败的副本。
    let Some(suffix) = name.strip_prefix(STAGING_PREFIX) else {
        return;
    };
    if suffix.len() != STAGING_SUFFIX_LEN || !suffix.bytes().all(|ch| ch.is_ascii_alphanumeric()) {
        return;
    }
    let staging = executable.with_file_name(name);
    let _ = std::thread::Builder::new()
        .name("bork-cleanup".into())
        .spawn(move || {
            if let Err(err) = remove_previous(&staging) {
                tracing::warn!(kind = ?err.kind(), os_code = err.raw_os_error(), "未能清理上次更新的旧程序");
            }
        });
}

#[cfg(windows)]
fn remove_previous(staging: &Path) -> io::Result<()> {
    use std::{
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        time::Duration,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
    };

    // 不跟随目录联接，也不允许在清理期间将目录替换成指向别处的链接。
    let dir = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(staging)?;
    if dir.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // 旧进程退出前，Windows 可能拒绝删除运行中的映像。其他程序也可能短暂占用文件。
    let previous = staging.join(PREVIOUS);
    let mut delay = Duration::from_millis(100);
    while let Err(err) = fs::remove_file(&previous) {
        let busy = matches!(
            err.raw_os_error().map(|code| code as u32),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
        );
        if !busy || delay > Duration::from_secs(15) {
            return Err(err);
        }
        std::thread::sleep(delay);
        delay *= 2;
    }
    drop(dir);
    fs::remove_dir(staging)
}

#[cfg(windows)]
fn target(executable: &Path) -> Option<Target> {
    use windows_sys::Win32::{
        Foundation::APPMODEL_ERROR_NO_PACKAGE, Storage::Packaging::Appx::GetCurrentPackageFullName,
    };
    // 第三方可能重新封装 EXE。只允许无包身份的进程替换自身。
    let status = unsafe { GetCurrentPackageFullName(&mut 0, std::ptr::null_mut()) };
    let extension = executable.extension()?;
    (cfg!(target_arch = "x86_64")
        && status == APPMODEL_ERROR_NO_PACKAGE
        && extension.eq_ignore_ascii_case(std::ffi::OsStr::new("exe")))
    .then_some(Target::Windows)
}

#[cfg(target_os = "linux")]
fn target(executable: &Path) -> Option<Target> {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::geteuid() };
    let file = executable.metadata().ok()?;
    let folder = executable.parent()?.metadata().ok()?;
    // 只更新用户自己的便携文件。系统目录和包管理器安装的版本交给原渠道。
    if uid == 0 || uid != unsafe { libc::getuid() } || file.uid() != uid || folder.uid() != uid {
        return None;
    }
    let managed = ["/usr", "/opt", "/app", "/snap", "/nix"]
        .iter()
        .any(|dir| executable.starts_with(dir));
    (cfg!(target_arch = "x86_64") && !managed && folder.mode() & 0o022 == 0)
        .then_some(Target::Linux)
}

#[cfg(not(target_os = "macos"))]
fn destination(executable: &Path) -> Option<&Path> {
    Some(executable)
}

#[cfg(not(target_os = "macos"))]
fn prepare(package: &Path, _current: &Path) -> io::Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = _current.metadata()?.permissions().mode() & 0o755;
        fs::set_permissions(package, fs::Permissions::from_mode(mode))?;
    }
    Ok(package.to_owned())
}

#[cfg(not(target_os = "macos"))]
fn replace(
    staging: TempDir,
    current: &Path,
    ready: &Path,
    restart: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let backup = staging.path().join(PREVIOUS);
    // Windows 的运行中映像可改名，直接覆盖可能被拒绝。Linux 则保留硬链接并原子替换。
    #[cfg(windows)]
    fs::rename(current, &backup)?;
    #[cfg(unix)]
    fs::hard_link(current, &backup)?;
    let result = fs::rename(ready, current).and_then(|_| restart());
    #[cfg(windows)]
    if result.is_ok() {
        // 新进程接手清理，避免两个进程同时操作临时目录。
        let _ = staging.keep();
        return Ok(());
    }
    if result.is_err()
        && let Err(err) = fs::rename(backup, current)
    {
        // 若文件系统拒绝回滚，不能让临时目录析构时连旧版本一起删除。
        let _ = staging.keep();
        return Err(err);
    }
    result
}

#[cfg(target_os = "macos")]
use mac::{destination, prepare, replace, target};

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    pub(super) fn destination(executable: &Path) -> Option<&Path> {
        let bundle = executable.ancestors().nth(3)?;
        (bundle.extension()? == "app" && executable.ends_with("Contents/MacOS/bork"))
            .then_some(bundle)
    }

    pub(super) fn target(executable: &Path) -> Option<Target> {
        let app = destination(executable)?;
        let receipt = app.join("Contents/_MASReceipt/receipt");
        (cfg!(target_arch = "aarch64") && !receipt.try_exists().ok()?).then_some(Target::Mac)
    }

    fn verify(app: &Path) -> io::Result<()> {
        let status = Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", "-R", "=identifier \"moe.iii.bork\""])
            .arg(app)
            .status()?;
        if !status.success() {
            return Err(io::Error::other("应用签名或标识不匹配"));
        }
        Ok(())
    }

    pub(super) fn prepare(package: &Path, current: &Path) -> io::Result<PathBuf> {
        verify(current)?;
        let staging = package.parent().unwrap();
        let status = Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(package)
            .arg(staging)
            .status()?;
        if !status.success() {
            return Err(io::Error::other("无法解包 Bork.app"));
        }
        let app = staging.join("Bork.app");
        verify(&app)?;
        Ok(app)
    }

    fn exchange(current: &Path, ready: &Path) -> io::Result<()> {
        let a = CString::new(current.as_os_str().as_bytes())?;
        let b = CString::new(ready.as_os_str().as_bytes())?;
        // 系统一次交换完整的 .app，签名、资源和可执行文件始终来自同一版本。
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn replace(
        staging: TempDir,
        current: &Path,
        ready: &Path,
        restart: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        exchange(current, ready)?;
        let result = restart();
        if result.is_err()
            && let Err(err) = exchange(current, ready)
        {
            let _ = staging.keep();
            return Err(err);
        }
        result
    }
}

#[cfg(test)]
#[test]
fn launch_failure_restores_previous_version() {
    let base = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir_in(base.path()).unwrap();
    let current = base.path().join("current");
    let ready = staging.path().join("new");
    fs::write(&current, b"original").unwrap();
    fs::write(&ready, b"updated").unwrap();
    let result = replace(staging, &current, &ready, || {
        assert_eq!(fs::read(&current)?, b"updated");
        Err(io::ErrorKind::PermissionDenied.into())
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read(current).unwrap(), b"original");
}

#[cfg(all(test, not(target_os = "macos")))]
#[test]
fn single_file_commit_retires_previous_handle_and_rejects_stale_instance() {
    let base = tempfile::tempdir().unwrap();
    let executable = base.path().join("app");
    fs::write(&executable, b"original").unwrap();
    let installation = Installation {
        original: Handle::from_path(&executable).unwrap(),
        executable,
    };
    let stage = |bytes: &[u8]| {
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, bytes).unwrap();
        installation.stage(file).unwrap()
    };
    let first = stage(b"new");
    let directory = first.staging.path().to_owned();
    assert_eq!(directory.parent(), Some(base.path()));
    let stale = stage(b"stale");
    installation.commit(first, || Ok(())).unwrap();
    #[cfg(windows)]
    remove_previous(&directory).unwrap();
    assert!(!directory.exists());
    assert!(
        installation
            .commit(stale, || panic!("不能再次重启"))
            .is_err()
    );
    assert_eq!(fs::read(&installation.executable).unwrap(), b"new");
}
