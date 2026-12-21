//! 用专属窗口做采集和浮窗验证，避免采集桌面或其他应用。
use bork_engine::{ScreenSource, screen_sources};
use std::{
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::Duration,
};
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

fn draw(handle: windows_sys::Win32::Foundation::HWND, n: i32) {
    unsafe {
        let dc = GetDC(handle);
        let background = CreateSolidBrush(0x0074311d);
        let marker = CreateSolidBrush(0x0010c8fe);
        // 小屏或远程桌面会裁掉超出屏幕的 GDI 绘制。让色块在可见宽度内移动。
        let travel = (GetSystemMetrics(SM_CXSCREEN).min(1920) - 120 - 240).max(1);
        let x = 120 + n * 9 % travel;
        FillRect(
            dc,
            &RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            background,
        );
        FillRect(
            dc,
            &RECT {
                left: x,
                top: 120,
                right: x + 240,
                bottom: 920,
            },
            marker,
        );
        DeleteObject(background);
        DeleteObject(marker);
        ReleaseDC(handle, dc);
    }
}

pub(crate) fn test_source() -> (ScreenSource, mpsc::Sender<()>) {
    test_window(true)
}

pub(super) fn test_window(animated: bool) -> (ScreenSource, mpsc::Sender<()>) {
    let name = format!("Bork-Test-{}", std::process::id());
    let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let (tx, rx) = mpsc::channel();
    let (started, ready) = mpsc::channel();
    thread::spawn(move || unsafe {
        use windows_sys::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let handle = CreateWindowExW(
            WS_EX_NOACTIVATE,
            windows_sys::core::w!("STATIC"),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1920,
            1080,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!handle.is_null());
        SetWindowPos(
            handle,
            HWND_BOTTOM,
            0,
            0,
            1920,
            1080,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        draw(handle, 0);
        started.send(()).unwrap();
        let mut n = 0;
        while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(8)) {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
            if animated {
                draw(handle, n);
                n += 1;
            }
        }
        DestroyWindow(handle);
    });
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    let source = screen_sources()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap();
    (source, tx)
}
