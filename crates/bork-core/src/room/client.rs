//! 首次成员快照包含通信协议版本。发行版本仅用于排障。
use super::{Member, MemberState};
use bytes::{BufMut, Bytes};
use std::cmp::Ordering;
use std::sync::Arc;

/// 仅在业务协议不再互通时递增。保留认证和首次声明格式，便于双方判断升级方向。
pub const PROTOCOL_VERSION: u16 = 1;
const INTRODUCTION: u8 = 0xfe;
const MAX_VERSION: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateRequired {
    Local,
    Peer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientInfo {
    pub version: Arc<str>,
    pub protocol: u16,
}

impl Member {
    pub fn update_required(&self) -> Option<UpdateRequired> {
        self.client.update_required()
    }
}

impl ClientInfo {
    pub(super) fn update_required(&self) -> Option<UpdateRequired> {
        match self.protocol.cmp(&PROTOCOL_VERSION) {
            Ordering::Less => Some(UpdateRequired::Peer),
            Ordering::Equal => None,
            Ordering::Greater => Some(UpdateRequired::Local),
        }
    }

    pub(super) fn announcement(state: &MemberState) -> Bytes {
        let version = option_env!("BORK_VERSION")
            .filter(|s| valid_version(s))
            .unwrap_or("dev");
        let mut body = Vec::with_capacity(5 + version.len() + state.nickname().len());
        body.push(INTRODUCTION);
        body.put_u16(PROTOCOL_VERSION);
        body.push(version.len() as u8);
        body.extend_from_slice(version.as_bytes());
        state.append_to(&mut body);
        body.into()
    }

    pub(super) fn decode(body: &[u8]) -> Option<(Self, MemberState)> {
        let [INTRODUCTION, high, low, len, payload @ ..] = body else {
            // 早期客户端直接发布独立的成员快照。仅凭有效快照识别旧端，超时不能判旧。
            let member = MemberState::decode(body)?;
            return Some((
                Self {
                    version: "unknown".into(),
                    protocol: 0,
                },
                member,
            ));
        };
        let (version, state) = payload.split_at_checked(usize::from(*len))?;
        let version = str::from_utf8(version).ok().filter(|s| valid_version(s))?;
        let protocol = u16::from_be_bytes([*high, *low]);
        Some((
            Self {
                version: version.into(),
                protocol,
            },
            MemberState::decode(state)?,
        ))
    }
}

fn valid_version(s: &str) -> bool {
    (1..=MAX_VERSION).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b))
}
