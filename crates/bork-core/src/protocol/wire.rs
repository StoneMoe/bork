use super::{MAGIC, PeerId};
use bytes::{Buf, Bytes};

pub const MAX_DATAGRAM: usize = 1200;
pub(crate) const PROBE: u8 = 1;
pub(crate) const HELLO: u8 = 2;
pub(crate) const PING: u8 = 3;
pub(crate) const PONG: u8 = 4;
pub(crate) const BRIDGE: u8 = 5;
pub(crate) const BRIDGE_LOW: u8 = 6;
pub(crate) const VOICE: u8 = 7;
pub(crate) const VIDEO: u8 = 8;
pub(crate) const SCREEN_AUDIO: u8 = 9;
pub(crate) const RELIABLE: u8 = 10;
pub(crate) const LEAVE: u8 = 11;

pub(crate) const PROBE_SIZE: usize = 5 + 16 + 32;
pub(crate) const HELLO_SIZE: usize = 5 + 16 + 16 + 32 + 32;
pub(crate) const HEADER_SIZE: usize = 5 + 16 + 8;
pub(crate) const TAG_SIZE: usize = 16;
const SEALED: usize = HEADER_SIZE + TAG_SIZE;
pub(super) const PONG_WITH_FEEDBACK: usize = 8 + 4 + 1;
const MAX_INNER: usize = MAX_DATAGRAM - SEALED - 16;
const MIN_RELIABLE: usize = SEALED + 30;
pub(crate) const MSS: usize = MAX_INNER - MIN_RELIABLE;
pub const MEDIA_PAYLOAD: usize = MAX_DATAGRAM - SEALED - 4;

/// 在分配和解密前按 v3 类型限制报文长度。桥接内层也遵守相同边界。
pub(crate) fn packet_kind(packet: &[u8]) -> Option<u8> {
    let (&kind, _) = packet.strip_prefix(MAGIC)?.split_first()?;
    let n = packet.len();
    let valid = match kind {
        PROBE => n == PROBE_SIZE,
        HELLO => n == HELLO_SIZE,
        PING | LEAVE => n == SEALED,
        PONG => n == SEALED + 8 || n == SEALED + PONG_WITH_FEEDBACK,
        BRIDGE => (SEALED + 16 + SEALED..=MAX_DATAGRAM).contains(&n),
        BRIDGE_LOW => (SEALED + 16 + MIN_RELIABLE..=MAX_DATAGRAM).contains(&n),
        VOICE | VIDEO | SCREEN_AUDIO => (SEALED + 5..=MAX_DATAGRAM).contains(&n),
        RELIABLE => (MIN_RELIABLE..=MAX_INNER).contains(&n),
        _ => false,
    };
    valid.then_some(kind)
}

pub(crate) fn valid_inner(packet: &[u8], low: bool) -> bool {
    match packet_kind(packet) {
        Some(RELIABLE) => true,
        Some(PROBE | HELLO | PING | PONG | LEAVE) => !low,
        _ => false,
    }
}

pub(crate) fn bridge_body(mut body: Bytes, low: bool) -> Option<(PeerId, Bytes)> {
    let target = PeerId::from_bytes(body.get(..16)?.try_into().ok()?)?;
    body.advance(16);
    valid_inner(&body, low).then_some((target, body))
}
