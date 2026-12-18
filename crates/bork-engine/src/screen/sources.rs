mod thumbnail;

use super::{ScreenSource, SourceKind};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
        GetWindowTextW, IsWindowVisible, WS_EX_TOOLWINDOW,
    },
};

pub fn list() -> Vec<ScreenSource> {
    let mut monitors: Vec<((i32, i32), ScreenSource)> = vec![];
    let mut windows: Vec<ScreenSource> = vec![];
    // 两个 Win32 枚举函数在返回前同步完成全部回调，不保留上下文指针。
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(monitor),
            std::ptr::from_mut(&mut monitors) as isize,
        );
        EnumWindows(Some(window), std::ptr::from_mut(&mut windows) as isize);
    }
    monitors.sort_by_key(|(position, _)| *position);
    windows.sort_by_cached_key(|source| source.name.to_lowercase());
    monitors
        .into_iter()
        .map(|(_, src)| src)
        .chain(windows)
        .collect()
}

fn monitor_info(handle: HMONITOR) -> Option<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    (unsafe { GetMonitorInfoW(handle, &mut info.monitorInfo) } != 0).then_some(info)
}

unsafe extern "system" fn monitor(handle: HMONITOR, _: HDC, _: *mut RECT, context: LPARAM) -> i32 {
    let Some(info) = monitor_info(handle) else {
        return 1;
    };
    let r = info.monitorInfo.rcMonitor;
    let name = String::from_utf16_lossy(&info.szDevice);
    let list = unsafe { &mut *(context as *mut Vec<((i32, i32), ScreenSource)>) };
    list.push((
        (r.top, r.left),
        ScreenSource {
            handle: handle as usize,
            kind: SourceKind::Monitor,
            name: name
                .trim_end_matches('\0')
                .trim_start_matches("\\\\.\\")
                .to_owned(),
            primary: info.monitorInfo.dwFlags & 1 != 0,
            width: (r.right - r.left) as u32,
            height: (r.bottom - r.top) as u32,
        },
    ));
    1
}

unsafe extern "system" fn window(handle: HWND, context: LPARAM) -> i32 {
    if let Some(source) = window_source(handle) {
        let list = unsafe { &mut *(context as *mut Vec<ScreenSource>) };
        list.push(source);
    }
    1
}

fn visible(handle: HWND) -> bool {
    let mut cloaked = 0_u32;
    unsafe {
        if IsWindowVisible(handle) == 0
            || GetWindowLongW(handle, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
        {
            return false;
        }
        DwmGetWindowAttribute(
            handle,
            DWMWA_CLOAKED as u32,
            std::ptr::from_mut(&mut cloaked).cast(),
            4,
        );
    }
    cloaked == 0
}

fn window_source(handle: HWND) -> Option<ScreenSource> {
    if !visible(handle) {
        return None;
    }
    let mut rect = RECT::default();
    let name = unsafe {
        if DwmGetWindowAttribute(
            handle,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            std::ptr::from_mut(&mut rect).cast(),
            size_of::<RECT>() as u32,
        ) < 0
            && GetWindowRect(handle, &mut rect) == 0
        {
            return None;
        }
        let size = GetWindowTextLengthW(handle) + 1;
        let mut text = vec![0; size as usize];
        let n = GetWindowTextW(handle, text.as_mut_ptr(), size);
        String::from_utf16_lossy(&text[..n as usize])
            .trim()
            .to_owned()
    };
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if name.is_empty() || w < 2 || h < 2 {
        return None;
    }
    Some(ScreenSource {
        handle: handle as usize,
        kind: SourceKind::Window,
        name,
        primary: false,
        width: w as u32,
        height: h as u32,
    })
}
