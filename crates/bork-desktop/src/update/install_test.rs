use super::*;
use std::fs;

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

#[cfg(not(target_os = "macos"))]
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
