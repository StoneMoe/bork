use crate::style::Text;
use std::{path::Path, process};

pub(super) fn show_file(path: &Path, lang: Text) {
    let path = path.to_owned();
    // 网络目录可能暂时不可用，避免在界面线程等待文件系统或文件管理器。
    std::thread::spawn(move || {
        if reveal(&path) {
            return;
        }
        let _ = rfd::MessageDialog::new()
            .set_title("Bork")
            .set_level(rfd::MessageLevel::Error)
            .set_description(lang.t(
                "无法打开所在文件夹。",
                "Could not open the containing folder.",
            ))
            .show();
    });
}

fn reveal(path: &Path) -> bool {
    let Some(dir) = path.parent().filter(|dir| dir.is_absolute()) else {
        return false;
    };
    // 文件移走或文件管理器不支持选中时，仍可打开原目录。
    (path.is_file() && select_file(path)) || (dir.is_dir() && launch_folder(dir))
}

#[cfg(windows)]
fn select_file(path: &Path) -> bool {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{
        System::Com::{CoInitialize, CoTaskMemFree, CoUninitialize},
        UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName},
    };

    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        if CoInitialize(ptr::null()) < 0 {
            return false;
        }
        let mut item = ptr::null_mut();
        let selected = if SHParseDisplayName(
            name.as_ptr(),
            ptr::null_mut(),
            &mut item,
            0,
            ptr::null_mut(),
        ) >= 0
        {
            // 子项数为零时，资源管理器打开该项的父目录并选中该项。
            let ok = SHOpenFolderAndSelectItems(item, 0, ptr::null(), 0) == 0;
            CoTaskMemFree(item.cast());
            ok
        } else {
            false
        };
        CoUninitialize();
        selected
    }
}

#[cfg(target_os = "macos")]
fn select_file(path: &Path) -> bool {
    process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn select_file(path: &Path) -> bool {
    const MANAGER: &str = "org.freedesktop.FileManager1";
    let Ok(uri) = url::Url::from_file_path(path) else {
        return false;
    };
    let Ok(bus) = zbus::blocking::Connection::session() else {
        return false;
    };
    bus.call_method(
        Some(MANAGER),
        "/org/freedesktop/FileManager1",
        Some(MANAGER),
        "ShowItems",
        &(vec![uri.as_str()], ""),
    )
    .is_ok()
}

#[cfg(windows)]
fn launch_folder(dir: &Path) -> bool {
    let Some(root) = std::env::var_os("SystemRoot") else {
        return false;
    };
    // 资源管理器可能把请求交给已有窗口，退出码不能表示是否成功打开。
    process::Command::new(Path::new(&root).join("explorer.exe"))
        .arg(dir)
        .spawn()
        .is_ok()
}

#[cfg(not(windows))]
fn launch_folder(dir: &Path) -> bool {
    let launcher = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    process::Command::new(launcher)
        .arg(dir)
        .status()
        .is_ok_and(|status| status.success())
}
