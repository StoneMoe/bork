mod card;
mod controls;
mod files;
mod folder;
pub(crate) use files::failure as file_failure;
mod members;
#[cfg(windows)]
mod picker;
mod screen;

use crate::{
    app::App,
    style::{Text, colors},
    video::Player,
};
use bork_engine::{Engine, MemberState, PeerId, RoomSnapshot, Snapshot, TransferId};
use eframe::egui::{self, Align, Layout, Rect, Ui, UiBuilder, vec2};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, OnceLock},
};

#[derive(Default)]
pub struct RoomUi {
    pub fullscreen: bool,
    pub(crate) tunnel_dismissed: bool,
    #[cfg(windows)]
    picker: Option<picker::SourcePicker>,
    selected: Option<(PeerId, [u8; 16])>,
    player: Option<Player>,
    gain: Option<controls::Gain>,
    choosing_recipient: bool, // 有传输记录时，用户可以从列表切到收件人选择页。
    file_error: Option<files::FileNotice>,
    unchecked: BTreeSet<TransferId>, // 待接收文件默认选中，只记住用户取消勾选的项。
    pub(crate) file_paths: BTreeMap<TransferId, Arc<OnceLock<PathBuf>>>, // 批量接收时由文件任务填入最终路径。
    #[cfg(feature = "screenshots")]
    pub preview_files: bool,
}

impl RoomUi {
    pub fn sync(&mut self, engine: &Engine, state: &Snapshot, ctx: &egui::Context) {
        let Some(room) = &state.room else { return };
        self.file_paths
            .retain(|id, _| room.transfers.iter().any(|t| t.id == *id));
        self.unchecked.retain(|id| {
            room.transfers
                .iter()
                .any(|t| t.id == *id && files::incoming(t))
        });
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
        self.fullscreen &= selected.is_some_and(|(owner, _)| owner != local);
        self.selected = selected;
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

fn member_name(id: PeerId, state: &MemberState) -> String {
    if state.nickname().is_empty() {
        short_id(id)
    } else {
        state.nickname().into()
    }
}

fn short_id(id: PeerId) -> String {
    id.to_string().chars().take(14).collect()
}

fn display_name(room: &RoomSnapshot, id: PeerId, lang: Text) -> String {
    if id == room.id {
        return lang.t("你", "You").into();
    }
    room.members
        .iter()
        .find(|m| m.id == id)
        .map(|m| member_name(id, &m.state))
        .unwrap_or_else(|| short_id(id))
}

impl App {
    pub fn show_room(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let state = self.state.clone();
        let Some(room) = state.room.as_ref() else {
            return;
        };
        if !self.room.fullscreen {
            let area = ui.max_rect();
            let mut bounds =
                Rect::from_center_size(area.center(), area.size().min(vec2(900., 560.)));
            let margin = (ui.ctx().viewport_rect().width() * 0.03).clamp(22., 34.);
            bounds.min += vec2(margin, 32.);
            bounds.max -= vec2(margin, 24.);
            let (list, controls) = bounds.split_top_bottom_at_y(bounds.bottom() - 59.);
            let mut main = ui.new_child(
                UiBuilder::new()
                    .max_rect(list)
                    .layout(Layout::top_down(Align::Min)),
            );
            self.members(&mut main, room);
            let mut bar = ui.new_child(
                UiBuilder::new()
                    .max_rect(controls)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            bar.painter().hline(
                controls.x_range(),
                controls.bottom() - 0.5,
                colors(&bar).border,
            );
            self.controls(&mut bar, room);
        }
        if self.room.selected.is_some() {
            self.viewer(ui, frame, room);
        }
        #[cfg(windows)]
        self.source_picker(ui.ctx());
    }
}
