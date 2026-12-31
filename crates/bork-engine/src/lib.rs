//! 管理应用状态和系统服务，供桌面、移动端和无窗口宿主使用。

mod api;
mod audio;
mod av1;
pub use av1::av1_config;
mod config;
mod diagnostics;
mod files;
mod invite;
pub use bork_core::room::Source as DiscoverySource;
pub use diagnostics::{Diagnostics, StunProbe, TrackerError, TrackerStatus};
pub use files::{ExistingFile, SaveMode};
pub use invite::{invite_name, invite_qr};
mod logging;
pub use logging::init_logging;
mod network;
mod profile;
mod ptt;
pub use ptt::PttError;
mod screen;
pub use screen::{
    EncodedVideo, ScreenSource, ShareStatus, SourceKind, VideoReader, screen_sources,
};
#[cfg(test)]
#[path = "lib_test.rs"]
mod tests;
mod worker;
pub use api::*;
pub use audio::{AudioDevice, AudioSettings, AudioStatus, DeviceList, enumerate as audio_devices};
pub use bork_core::room::{
    ChatError, ChatImage, ChatMessage, ClientInfo, FileError, FileStatus, MAX_CHAT_CHARS,
    MAX_CHAT_IMAGE_BYTES, MAX_CHAT_IMAGE_SIDE, PROTOCOL_VERSION, Profile, Screen, Transfer,
    TransferId, UpdateRequired, VideoChunk, VideoFormat, VideoMeta,
};
pub use bork_core::room::{Member, MemberState, Path as ConnectionPath};
pub use config::{ConfigFile, ConfigParseError, NetworkConfig, config_dir};
pub use network::{Stage, public_route_uses_tunnel};
pub use profile::{Language, Locale, Preferences, RecentRoom, Theme, system_language};

use bork_core::Invite;
pub use bork_core::{InviteError, protocol::PeerId};

// 语音组包和发送调度跟随同一时钟。弱网测试暂停 Tokio 时间，按模拟链路推进。
fn now() -> std::time::Instant {
    tokio::time::Instant::now().into_std()
}

#[derive(Debug, thiserror::Error)]
pub enum RoomError {
    #[error(transparent)]
    Invite(#[from] InviteError),
    #[error("系统无法生成房间凭证或临时身份")]
    Random(#[from] getrandom::Error),
}

/// 一次入房的本地状态。只在主动分享时向界面提供完整邀请。
pub struct LocalRoom {
    invite: Invite,
    peer_id: PeerId,
}

impl LocalRoom {
    pub fn create(name: &str) -> Result<Self, RoomError> {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed)?;
        Self::enter(Invite::new(name, seed)?)
    }

    pub fn from_invite(input: &str) -> Result<Self, RoomError> {
        Self::enter(input.parse()?)
    }

    fn enter(invite: Invite) -> Result<Self, RoomError> {
        let mut bytes = [0; 16];
        loop {
            getrandom::fill(&mut bytes)?;
            if let Some(peer_id) = PeerId::from_bytes(bytes) {
                return Ok(Self { invite, peer_id });
            }
        }
    }

    pub fn name(&self) -> &str {
        self.invite.name()
    }

    pub fn peer_id(&self) -> PeerId {
        self.peer_id
    }

    pub fn share_invite(&self) -> String {
        self.invite.to_link()
    }
}
