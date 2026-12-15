use std::{fmt, str::FromStr};

const PREFIX: &str = "bork://join/";
const VERSION: u8 = 1;
const MAX_INPUT_BYTES: usize = 512;

/// 邀请包含房间凭证。只在用户主动分享时导出链接，不提供 Debug 或 Display。
pub struct Invite {
    name: String,
    seed: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InviteError {
    InvalidName,
    InvalidInvite,
}

impl fmt::Display for InviteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidName => "房间名不能为空，最多 64 个字符",
            Self::InvalidInvite => "房间邀请无效",
        })
    }
}

impl std::error::Error for InviteError {}

impl Invite {
    /// 新建房间时，宿主必须使用密码学随机源生成独立的种子。
    pub fn new(name: &str, seed: [u8; 32]) -> Result<Self, InviteError> {
        let name = name.trim();
        if name.is_empty() || name.len() > 256 || name.chars().count() > 64 {
            return Err(InviteError::InvalidName);
        }
        Ok(Self {
            name: name.to_owned(),
            seed,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn seed(&self) -> &[u8; 32] {
        &self.seed
    }

    pub fn to_link(&self) -> String {
        let mut payload = Vec::with_capacity(1 + self.seed.len() + self.name.len() + 2);
        payload.push(VERSION);
        payload.extend_from_slice(&self.seed);
        payload.extend_from_slice(self.name.as_bytes());
        payload.extend_from_slice(&crc16(&payload).to_be_bytes());
        format!("{PREFIX}{}", bs58::encode(payload).into_string())
    }

    fn decode_payload(payload: &[u8]) -> Option<Self> {
        let (content, checksum) = payload.split_last_chunk::<2>()?;
        let [VERSION, body @ ..] = content else {
            return None;
        };
        if crc16(content).to_be_bytes() != *checksum {
            return None;
        }
        let (seed, name) = body.split_first_chunk::<32>()?;
        let name = str::from_utf8(name).ok()?;
        let invite = Self::new(name, *seed).ok()?;
        // 创建时可以修剪空白。导入的房间名必须已经规范化，保证再次导出得到原码。
        (invite.name == name).then_some(invite)
    }
}

impl FromStr for Invite {
    type Err = InviteError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        if input.len() > MAX_INPUT_BYTES {
            return Err(InviteError::InvalidInvite);
        }
        let input = input.trim();
        let code = input.strip_prefix(PREFIX).unwrap_or(input);
        // bs58 拒绝内部空白，并保留前导零。多余的前导 1 会使版本字节变成 0。
        let payload = bs58::decode(code)
            .into_vec()
            .map_err(|_| InviteError::InvalidInvite)?;
        Self::decode_payload(&payload).ok_or(InviteError::InvalidInvite)
    }
}

// CRC-16/CCITT-FALSE 只用于发现输入错误。
fn crc16(content: &[u8]) -> u16 {
    let mut crc = 0xffff;
    for &byte in content {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 == 0 {
                crc << 1
            } else {
                (crc << 1) ^ 0x1021
            };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_name_counts_code_points_but_input_limit_includes_outer_whitespace() {
        let name = "🐕".repeat(64);
        let invite = Invite::new(&format!(" {name} "), [7; 32]).unwrap();
        assert_eq!(invite.name(), name);
        assert!(Invite::new(&"名".repeat(65), [7; 32]).is_err());

        let padded = format!("{:512}", invite.to_link());
        let parsed = padded.parse::<Invite>().unwrap();
        assert_eq!(parsed.name(), name);
        assert_eq!(parsed.seed(), invite.seed());
        assert!(format!(" {padded}").parse::<Invite>().is_err());
    }

    #[test]
    fn reject_noncanonical_name_even_with_valid_checksum() {
        let invite = Invite {
            name: "房间 ".into(),
            seed: [9; 32],
        };
        assert!(invite.to_link().parse::<Invite>().is_err());
    }
}
