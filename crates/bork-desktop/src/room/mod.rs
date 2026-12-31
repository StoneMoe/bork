mod card;
mod chat;
pub(crate) use chat::failure as chat_failure;
mod controls;
mod files;
mod folder;
mod layout;
pub(crate) use files::failure as file_failure;
pub(crate) use layout::{MIN_TABS_WIDTH, SIDEBAR_WIDTH};
mod members;
#[cfg(windows)]
mod picker;
mod screen;

use crate::{style::Text, video::Player};
use bork_engine::{Engine, PeerId, RoomSnapshot, Snapshot, TransferId};
use eframe::egui::{self, Color32, FontId, text::LayoutJob};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum RoomView {
    #[default]
    Members,
    VideoWithChat,
    VideoOnly,
}

#[derive(Default)]
pub struct RoomUi {
    pub fullscreen: bool,
    fullscreen_chat: bool,     // 仅用于全屏内临时查看聊天。
    pub(crate) view: RoomView, // 进出全屏时保留窗口内的布局。
    members_open: bool,        // 并排观看时的成员面板。
    pub(crate) tunnel_dismissed: bool,
    #[cfg(windows)]
    picker: Option<picker::SourcePicker>,
    selected: Option<(PeerId, [u8; 16])>,
    player: Option<Player>,
    gain: Option<controls::Gain>,
    chat: chat::Chat,
    pub(crate) file_paths: BTreeMap<TransferId, PathBuf>,
    #[cfg(feature = "screenshots")]
    pub preview_files: bool,
}

impl RoomUi {
    fn toggle_video_chat(&mut self, ctx: &egui::Context) {
        let show = self.view == RoomView::VideoOnly;
        self.view = if show {
            RoomView::VideoWithChat
        } else {
            RoomView::VideoOnly
        };
        self.chat.visibility_changed(ctx, show);
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, full: bool) {
        if self.fullscreen == full {
            return;
        }
        // 离开观看布局时释放隐藏的图片和输入焦点，保留原会话及草稿。
        if full || self.view == RoomView::VideoOnly {
            self.chat.visibility_changed(ctx, false);
        }
        self.fullscreen = full;
        self.fullscreen_chat = false;
        self.members_open = false;
        ctx.request_repaint();
    }

    fn toggle_fullscreen_chat(&mut self, ctx: &egui::Context) {
        self.fullscreen_chat = !self.fullscreen_chat;
        self.chat.visibility_changed(ctx, self.fullscreen_chat);
        ctx.request_discard("为全屏画面重新分配聊天区域");
    }

    pub fn sync(&mut self, engine: &Engine, state: &Snapshot, ctx: &egui::Context) {
        let Some(room) = &state.room else { return };
        self.file_paths
            .retain(|id, _| room.transfers.iter().any(|t| t.id == *id));
        let active = owners(room);
        let selected = self
            .selected
            .and_then(|(owner, _)| active.iter().find(|(id, _)| *id == owner).copied())
            .or_else(|| active.first().copied());
        if self.selected == selected {
            return;
        }
        // 同一分享者换编码或分辨率时，原阅读端会跟随新流。保留它和已经通告的解码能力。
        if let (Some((old, _)), Some((owner, _))) = (self.selected, selected)
            && old == owner
            && room.watching == selected
            && self.player.is_some()
        {
            self.selected = selected;
            return;
        }
        self.select(engine, room.id, selected, ctx);
    }

    fn select(
        &mut self,
        engine: &Engine,
        local: PeerId,
        selected: Option<(PeerId, [u8; 16])>,
        ctx: &egui::Context,
    ) {
        // 手动切换和远端停播后的自动切换，都只在继续观看远端时保留全屏。
        if selected.is_none_or(|(owner, _)| owner == local) {
            self.set_fullscreen(ctx, false);
        }
        self.selected = selected;
        if selected.is_none() {
            self.view = RoomView::Members;
            self.members_open = false;
        }
        self.player = None;
        if let Some((owner, _)) = selected
            && let Ok(reader) = engine.watch_video(owner)
        {
            self.player = Some(Player::new(reader, ctx.clone()));
        }
    }
}

fn owners(room: &RoomSnapshot) -> Vec<(PeerId, [u8; 16])> {
    room.members
        .iter()
        .filter_map(|m| Some((m.id, m.screen?.stream)))
        .chain(room.share.screen.map(|s| (room.id, s.stream)))
        .collect()
}

struct MemberName {
    nickname: String,
    suffix: String,
}

impl MemberName {
    fn plain(nickname: impl Into<String>) -> Self {
        Self {
            nickname: nickname.into(),
            suffix: String::new(),
        }
    }

    fn job(&self, font: FontId, color: Color32, muted: Color32) -> LayoutJob {
        let mut job = LayoutJob::default();
        self.append_to(&mut job, egui::TextFormat::simple(font, color), muted);
        job
    }

    fn append_to(&self, job: &mut LayoutJob, mut format: egui::TextFormat, muted: Color32) {
        job.append(&self.nickname, 0., format.clone());
        if !self.suffix.is_empty() {
            format.color = muted;
            job.append(&self.suffix, 0., format);
        }
    }
}

impl std::fmt::Display for MemberName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.nickname, self.suffix)
    }
}

fn member_name(room: &RoomSnapshot, local: &str, id: PeerId, nickname: &str) -> MemberName {
    if nickname.is_empty() {
        return MemberName::plain(short_id(id));
    }
    // members 只包含远端。自己的名字保持原样，给同名的对方标上本次入房的短编号。
    if id == room.id {
        return MemberName::plain(nickname);
    }
    if nickname == local
        || room
            .members
            .iter()
            .any(|m| m.id != id && m.state.nickname() == nickname)
    {
        let code = id.to_string();
        return MemberName {
            nickname: format!("{nickname:.6}"),
            suffix: format!("#{}", &code[code.len() - 6..]),
        };
    }
    MemberName::plain(nickname)
}

fn short_id(id: PeerId) -> String {
    id.to_string().chars().take(14).collect()
}

fn private_issue(room: &RoomSnapshot, id: PeerId, lang: Text) -> Option<&'static str> {
    match room.members.iter().find(|m| m.id == id) {
        Some(member) if member.rtt.is_some() => None,
        Some(_) => Some(lang.t("暂未连接", "Not connected")),
        None => Some(lang.t("对方已离开房间", "They left the room")),
    }
}

impl crate::app::App {
    fn display_name(&self, room: &RoomSnapshot, id: PeerId) -> MemberName {
        if id == room.id {
            return MemberName::plain(self.lang().t("你", "You"));
        }
        room.members
            .iter()
            .find(|m| m.id == id)
            .map(|m| member_name(room, self.state.local.nickname(), id, m.state.nickname()))
            .unwrap_or_else(|| MemberName::plain(short_id(id)))
    }
}
