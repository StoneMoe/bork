use bork_core::Invite;
use qrcodegen::{QrCode, QrCodeEcc};

/// 扫码确认只读房间名，不生成入房身份，也不触发发现或更新历史。
pub fn invite_name(link: &str) -> Option<String> {
    Some(link.parse::<Invite>().ok()?.name().to_owned())
}

/// 仅在用户打开邀请面板时生成。返回方形灰度网格，每格一字节，包含四格白边。
pub fn invite_qr(link: &str) -> Vec<u8> {
    let Ok(code) = QrCode::encode_text(link, QrCodeEcc::Medium) else {
        return Vec::new();
    };
    let size = code.size();
    let mut pixels = Vec::with_capacity((size + 8).pow(2) as usize);
    for y in -4..size + 4 {
        for x in -4..size + 4 {
            pixels.push(if code.get_module(x, y) { 0 } else { 255 });
        }
    }
    pixels
}
