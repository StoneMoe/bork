use super::*;
use bork_engine::Error;

impl App {
    pub(super) fn batch_header(&mut self, ui: &mut Ui, room: &RoomSnapshot) -> bool {
        let offers: Vec<_> = room
            .transfers
            .iter()
            .rev()
            .filter(|t| incoming(t))
            .collect();
        if offers.len() < 2 {
            return false;
        }
        let selected: Vec<_> = offers
            .iter()
            .copied()
            .filter(|t| !self.room.unchecked.contains(&t.id))
            .collect();
        let count = selected.len();
        let all = count == offers.len();
        let lang = self.lang();
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.), Sense::hover());
        let row = row.shrink2(vec2(18., 0.));
        let toggle = if all {
            lang.t("取消全选", "Deselect all")
        } else {
            lang.t("全选", "Select all")
        };
        let (summary, _) = row.split_left_right_at_x(row.right() - 166.);
        if checkbox(ui, summary, toggle, all, !all && count > 0) {
            self.room.unchecked.clear();
            if all {
                self.room
                    .unchecked
                    .extend(offers.iter().map(|item| item.id));
            }
        }
        let total = selected.iter().map(|t| t.size).sum();
        if receive_button(ui, row, count, total, all, lang) {
            // 选择器打开期间到达的文件没有得到授权。
            let title = lang.t("选择保存目录", "Choose a destination folder");
            if let Some(dir) = FileDialog::new().set_title(title).pick_folder() {
                self.accept_files(&dir, &selected);
            }
        }
        true
    }

    pub(super) fn file_checkbox(&mut self, ui: &mut Ui, row: Rect, item: &Transfer) {
        let selected = !self.room.unchecked.contains(&item.id);
        if checkbox(ui, row, &item.name, selected, false) {
            if selected {
                self.room.unchecked.insert(item.id);
            } else {
                self.room.unchecked.remove(&item.id);
            }
        }
    }

    fn accept_files(&mut self, dir: &Path, items: &[&Transfer]) {
        let mut errors = Vec::new();
        for item in items {
            if let Err(error) = self.accept_into(dir, item) {
                errors.push(format!("{} · {}", self.error(&error), item.name));
            }
        }
        let count = errors.len();
        self.room.file_error = errors.into_iter().next().map(|detail| FileNotice {
            title: format!(
                "{count} {}",
                self.lang().t("个文件未能接收", "not accepted")
            ),
            detail,
        });
    }

    fn accept_into(&mut self, dir: &Path, item: &Transfer) -> Result<(), Error> {
        let path = destination(dir, &item.name).ok_or(Error::File(FileError::InvalidName))?;
        let saved = Arc::new(OnceLock::new());
        self.engine.execute(Command::AcceptFile {
            id: item.id,
            path,
            mode: SaveMode::KeepBoth(saved.clone()),
        })?;
        self.room.file_paths.insert(item.id, saved);
        Ok(())
    }
}

// 单项另存为由系统选择路径。批量接收时名称来自对方，只允许选定目录下的单个文件名。
fn destination(dir: &Path, name: &str) -> Option<PathBuf> {
    if Path::new(name).file_name()? != name {
        return None;
    }
    #[cfg(windows)]
    if name.contains([':', '*', '?', '"', '<', '>', '|'])
        || name.ends_with(['.', ' '])
        || device_name(name)
    {
        return None;
    }
    Some(dir.join(name))
}

#[cfg(windows)]
fn device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            }),
    }
}

fn checkbox(ui: &mut Ui, row: Rect, label: &str, selected: bool, partial: bool) -> bool {
    let p = colors(ui);
    let center = row.left_center() + vec2(8., 0.);
    let area = row.expand2(vec2(7., -4.));
    let r = ui.interact(area, ui.scope_id().with("check"), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, selected, label));
    let square = Rect::from_center_size(center, vec2(16., 16.));
    let accent = if r.hovered() || r.has_focus() {
        p.emphasized
    } else {
        p.accent
    };
    if selected || partial {
        ui.painter().rect_filled(square, 4, accent);
        if partial {
            ui.painter()
                .rect_filled(Rect::from_center_size(center, vec2(8., 2.)), 1, p.bg);
        } else {
            Icon::Check.paint(ui.painter(), center, 16., p.bg);
        }
    } else {
        ui.painter()
            .rect_stroke(square, 4, p.hairline(accent), egui::StrokeKind::Inside);
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn receive_button(ui: &mut Ui, row: Rect, count: usize, total: u64, all: bool, lang: Text) -> bool {
    let p = colors(ui);
    let title = format!(
        "{} {count}{}  ·  {}",
        lang.t("已选", "Selected"),
        lang.t(" 个文件", ""),
        size(total)
    );
    let left = row.left_center() + vec2(28., 0.);
    ui.painter().text(
        left - vec2(0., 10.),
        Align2::LEFT_CENTER,
        title,
        bold(14.),
        p.strong,
    );
    ui.painter().text(
        left + vec2(0., 10.),
        Align2::LEFT_CENTER,
        lang.t(
            "保存到同一目录，重名文件自动编号",
            "Choose one folder. Keep both copies.",
        ),
        FontId::proportional(11.),
        p.muted,
    );
    ui.painter().hline(row.x_range(), row.bottom(), p.border);
    let mut actions = ui.new_child(
        UiBuilder::new()
            .max_rect(row)
            .layout(Layout::right_to_left(Align::Center)),
    );
    actions.spacing_mut().button_padding = vec2(15., 9.);
    let label = if all {
        lang.t("全部接收", "Accept all")
    } else {
        lang.t("接收所选", "Accept selected")
    };
    actions
        .add_enabled_ui(count > 0, |ui| action(ui, label, true))
        .inner
        .clicked()
}
