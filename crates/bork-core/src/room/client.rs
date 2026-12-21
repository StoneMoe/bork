//! 客户端版本用于排障。能否启用扩展，只由会话双方声明的能力决定。
use bytes::{BufMut, Bytes};
use std::sync::Arc;

// 成员快照首字节仅允许静音标志。旧版仍会确认可靠分片，然后忽略这条声明。
const CLIENT_INFO: u8 = 0xff;
const FORMAT: u8 = 1;
const MAX_VERSION: usize = 64;

#[derive(Clone, Copy, Debug)]
#[repr(u64)]
pub enum Capability {
    ScreenCodecs = 1,
}

const LOCAL: u64 = Capability::ScreenCodecs as u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientInfo {
    pub version: Arc<str>,
    common: u64,
}

impl ClientInfo {
    pub fn supports(&self, capability: Capability) -> bool {
        self.common & capability as u64 != 0
    }

    pub(super) fn announcement() -> Bytes {
        let version = option_env!("BORK_VERSION")
            .filter(|s| valid_version(s))
            .unwrap_or("dev");
        let mut body = Vec::with_capacity(10 + version.len());
        body.extend_from_slice(&[CLIENT_INFO, FORMAT]);
        body.put_u64(LOCAL);
        body.extend_from_slice(version.as_bytes());
        body.into()
    }

    pub(super) fn decode(body: &[u8]) -> Option<Self> {
        let body = body.strip_prefix(&[CLIENT_INFO, FORMAT])?;
        let (bits, version) = body.split_first_chunk::<8>()?;
        let version = str::from_utf8(version).ok().filter(|s| valid_version(s))?;
        Some(Self {
            version: version.into(),
            common: u64::from_be_bytes(*bits) & LOCAL,
        })
    }
}

fn valid_version(s: &str) -> bool {
    (1..=MAX_VERSION).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b))
}

#[test]
fn announcements_are_optional_and_cannot_replace_member_state() {
    let mut msg = ClientInfo::announcement().to_vec();
    assert!(super::MemberState::decode(&msg).is_none());
    msg[2] |= 0x80;
    let info = ClientInfo::decode(&msg).unwrap();
    assert!(info.supports(Capability::ScreenCodecs));
    assert_eq!(info.common, LOCAL);
    msg[1] += 1;
    assert!(ClientInfo::decode(&msg).is_none());
    msg[1] = FORMAT;
    msg.push(b'\n');
    assert!(ClientInfo::decode(&msg).is_none());
}
