#[cfg(all(windows, test))]
mod capture_test;
#[cfg(all(windows, any(test, feature = "screenshots")))]
#[path = "fixture_test.rs"]
pub(crate) mod fixture;
mod gpu;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod player;
pub use player::Player;
#[cfg(not(windows))]
mod portable;
#[cfg(not(windows))]
use portable::Decoder;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Decoder;

#[derive(Default)]
struct Frame {
    surface: Option<std::sync::Arc<gpu::Surface>>, // 有共享纹理时无需上传像素。
    pixels: Vec<u8>,
}

struct Crop {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

impl Crop {
    fn new(format: bork_engine::VideoFormat, meta: bork_engine::VideoMeta) -> Self {
        // 发送端将有效画面居中，左上角对齐到偶数像素。解码器的行尾和底部填充不参与定位。
        let offset = |border: u16| usize::from(border / 2) & !1;
        Self {
            left: offset(format.width - meta.width),
            top: offset(format.height - meta.height),
            width: meta.width.into(),
            height: meta.height.into(),
        }
    }
}

#[cfg(test)]
#[path = "video_test.rs"]
mod tests;
