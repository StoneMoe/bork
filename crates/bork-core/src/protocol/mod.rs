//! v1 邀请派生的房间凭证和 v3 点对点握手。路径与重试由房间管理。

mod datagram;
mod hello;
mod session;
mod wire;

use crate::Invite;
use hkdf::Hkdf;
use sha2::Sha256;

pub(crate) use datagram::Datagram;
pub use hello::{Handshake, SessionHello};
pub(crate) use session::ReplayWindow;
pub use session::{Control, Reception, Session, VoiceLoss};
pub(crate) use wire::*;
pub use wire::{MAX_DATAGRAM, MEDIA_PAYLOAD};

const MAGIC: &[u8; 4] = b"BRK3";

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PeerId([u8; 16]);

impl PeerId {
    pub fn from_bytes(bytes: [u8; 16]) -> Option<Self> {
        (bytes != [0; 16]).then_some(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl std::fmt::Display for PeerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = data_encoding::BASE32_NOPAD.encode(&self.0);
        write!(f, "b2{}", code.to_ascii_lowercase())
    }
}

impl std::str::FromStr for PeerId {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let code = s.strip_prefix("b2").ok_or(())?;
        if code.len() != 26 || code.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(());
        }
        let raw = data_encoding::BASE32_NOPAD
            .decode(code.to_ascii_uppercase().as_bytes())
            .map_err(|_| ())?;
        Self::from_bytes(raw.try_into().map_err(|_| ())?).ok_or(())
    }
}

pub struct RoomKeys {
    pub room_tag: [u8; 16],
    pub tracker_hash: [u8; 20],
    admission: [u8; 32],
    pub datagram_key: [u8; 32], // 所有持有邀请的成员共享此密钥。
}

impl RoomKeys {
    pub fn derive(invite: &Invite) -> Self {
        let hkdf = Hkdf::<Sha256>::new(Some(b"bork/invite/hkdf-sha256/v1"), invite.seed());
        Self {
            room_tag: expand(&hkdf, b"bork/room-tag/v1"),
            tracker_hash: expand(&hkdf, b"bork/tracker/v1"),
            admission: expand(&hkdf, b"bork/admission/v1"),
            datagram_key: expand(&hkdf, b"bork/room-datagram/v1"),
        }
    }
}

fn expand<const N: usize>(hkdf: &Hkdf<Sha256>, label: &[u8]) -> [u8; N] {
    let mut bytes = [0; N];
    hkdf.expand(label, &mut bytes)
        .expect("固定的派生长度在 HKDF 限制内");
    bytes
}
