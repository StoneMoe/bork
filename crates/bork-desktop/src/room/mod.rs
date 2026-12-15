mod card;
mod controls;
mod files;
pub(crate) use files::failure as file_failure;
mod members;
mod screen;

use crate::{
    app::App,
    style::{Text, colors},
    video::Player,
};
use bork_engine::{Engine, MemberState, PeerId, RoomSnapshot, ScreenSource, Snapshot};
use eframe::egui::{self, Align, Layout, Rect, Ui, UiBuilder, vec2};

#[derive(Default)]
pub struct RoomUi {
    pub fullscreen: bool,
    pub(crate) sources: Option<Vec<ScreenSource>>,
    selected: Option<(PeerId, [u8; 16])>,
    player: Option<Player>,
    gain: Option<controls::Gain>,
    saved_to: std::collections::BTreeMap<bork_engine::TransferId, std::path::PathBuf>,
    #[cfg(feature = "screenshots")]
    pub preview_files: bool,
}

impl RoomUi {
    pub fn sync(&mut self, engine: &Engine, state: &Snapshot, ctx: &egui::Context) {
        let Some(room) = &state.room else { return };
        self.saved_to
            .retain(|id, _| room.transfers.iter().any(|t| t.id == *id));
        let active = owners(room);
        let selected = self
            .selected
            .filter(|id| active.contains(id))
            .or_else(|| active.first().copied());
        if self.selected == selected {
            return;
        }
        self.select(engine, selected, ctx);
    }

    fn select(
        &mut self,
        engine: &Engine,
        selected: Option<(PeerId, [u8; 16])>,
        ctx: &egui::Context,
    ) {
        self.selected = selected;
        self.player = None;
        let Some((owner, _)) = selected else {
            self.fullscreen = false;
            return;
        };
        if let Ok(reader) = engine.watch_video(owner) {
            self.player = Player::new(reader, ctx.clone()).ok();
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
        self.source_picker(ui.ctx());
    }
}
