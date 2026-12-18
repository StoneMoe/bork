use super::{ScreenSource, SourceKind, monitor_info, visible};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    Storage::Xps::PrintWindow,
    UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, GetWindowRect, IsHungAppWindow, IsIconic, PW_RENDERFULLCONTENT,
        WDA_NONE,
    },
};

impl ScreenSource {
    /// 仅供本机选源，返回尺寸和从上到下紧密排列的 RGB 像素。
    /// PrintWindow 可能等待目标窗口处理消息，调用方应在后台线程执行。
    pub fn thumbnail(&self) -> Option<([usize; 2], Vec<u8>)> {
        match self.kind {
            SourceKind::Monitor => monitor(self.handle as HMONITOR),
            SourceKind::Window => window(self.handle as HWND),
        }
    }
}

fn monitor(handle: HMONITOR) -> Option<([usize; 2], Vec<u8>)> {
    let rect = monitor_info(handle)?.monitorInfo.rcMonitor;
    let dc = unsafe { GetDC(null_mut()) };
    if dc.is_null() {
        return None;
    }
    let image = scale(dc, rect);
    unsafe { ReleaseDC(null_mut(), dc) };
    image
}

fn window_size(handle: HWND) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    let mut affinity = WDA_NONE;
    unsafe {
        if !visible(handle) || IsIconic(handle) != 0 || IsHungAppWindow(handle) != 0 {
            return None;
        }
        GetWindowDisplayAffinity(handle, &mut affinity);
        if affinity != WDA_NONE || GetWindowRect(handle, &mut rect) == 0 {
            return None;
        }
    }
    Some((rect.right - rect.left, rect.bottom - rect.top))
}

fn window(handle: HWND) -> Option<([usize; 2], Vec<u8>)> {
    let (w, h) = window_size(handle)?;
    // PrintWindow 需要原尺寸位图，将单个窗口的临时内存限制在一张 8K 图以内。
    if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 7680 * 4320 {
        return None;
    }
    let bitmap = Bitmap::new(w, h)?;
    // 即使窗口被遮挡，也只取该窗口的内容，失败时不能用桌面裁剪代替。
    if unsafe { PrintWindow(handle, bitmap.dc, PW_RENDERFULLCONTENT) } == 0 {
        return None;
    }
    scale(
        bitmap.dc,
        RECT {
            right: w,
            bottom: h,
            ..Default::default()
        },
    )
}

fn scale(dc: HDC, source: RECT) -> Option<([usize; 2], Vec<u8>)> {
    let (w, h) = (source.right - source.left, source.bottom - source.top);
    let ratio = (400.0 / w as f64).min(224.0 / h as f64).min(1.0);
    let width = (w as f64 * ratio).round().max(1.0) as i32;
    let height = (h as f64 * ratio).round().max(1.0) as i32;
    let target = Bitmap::new(width, height)?;
    let count = width as usize * height as usize;
    let pixels = unsafe {
        SetStretchBltMode(target.dc, HALFTONE);
        SetBrushOrgEx(target.dc, 0, 0, null_mut());
        if StretchBlt(
            target.dc,
            0,
            0,
            width,
            height,
            dc,
            source.left,
            source.top,
            w,
            h,
            SRCCOPY,
        ) == 0
            || GdiFlush() == 0
        {
            return None;
        }
        // 32 位 DIB 每行恰好占 width * 4 字节。等待 GDI 写完后，在位图释放前复制。
        std::slice::from_raw_parts(target.bits, count)
    };
    // 有些窗口拒绝提供内容时仍报告成功，实际只画出一张纯色图。
    if pixels.iter().all(|p| p[..3] == pixels[0][..3]) {
        return None;
    }
    let rgb = pixels.iter().flat_map(|&[b, g, r, _]| [r, g, b]).collect();
    Some(([width as usize, height as usize], rgb))
}

struct Bitmap {
    dc: HDC,
    handle: HBITMAP,
    bits: *mut [u8; 4], // 32 位 BI_RGB 以 B、G、R、保留字节的顺序存储。
}

impl Bitmap {
    fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        unsafe {
            let handle =
                CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if handle.is_null() {
                return None;
            }
            let dc = CreateCompatibleDC(null_mut());
            let bitmap = Self {
                dc,
                handle,
                bits: bits.cast(),
            };
            (!dc.is_null() && !SelectObject(dc, handle).is_null()).then_some(bitmap)
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // 位图仍被选入内存 DC 时，DeleteObject 会失败。
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.handle);
        }
    }
}
