//! The one look of every right-click menu, which the menus at the top share.
//!
//! All rows have the same height. The space at their left is only for a tick, so every name begins
//! at the same place, and values, keys and arrows end at the same place on the right.
use crate::{
    controls,
    lang::{roomy, tr},
    visual::*,
};
use eframe::egui::{
    self, Align2, Color32, FontId, Id, Pos2, Rect, Response, Sense, Stroke, Ui, pos2, vec2,
};

pub const WIDTH: f32 = 232.0;
/// Width of the list beside a row that has one.
const LIST_WIDTH: f32 = 184.0;
pub const ROW: f32 = 28.0;
/// Where names begin, from the left edge of a row.
pub const INSET: f32 = 28.0;
const END: f32 = 12.0;
const TEXT_SIZE: f32 = 13.0;
const MARGIN: i8 = 6;

pub struct Row<'a> {
    name: &'a str,
    detail: &'a str,
    enabled: bool,
    ticked: Option<bool>,
    arrow: bool,
    lit: bool,
}

impl<'a> Row<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            detail: "",
            enabled: true,
            ticked: None,
            arrow: false,
            lit: false,
        }
    }

    /// Keys or a value at the right.
    pub fn detail(self, detail: &'a str) -> Self {
        Self { detail, ..self }
    }

    pub fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    pub fn ticked(self, on: bool) -> Self {
        Self {
            ticked: Some(on),
            ..self
        }
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let size = vec2(ui.available_width(), ROW);
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        response.widget_info(|| match self.ticked {
            Some(on) => {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, self.enabled, on, self.name)
            }
            None => egui::WidgetInfo::labeled(egui::WidgetType::Button, self.enabled, self.name),
        });
        let painter = ui.painter();
        let lit = self.enabled && (response.hovered() || response.has_focus() || self.lit);
        if lit {
            fill(painter, rect, 5, SELECTED);
        }
        let (ink, faint) = match (self.enabled, lit) {
            (true, true) => (STRONG, TEXT),
            (true, false) => (TEXT, MUTED),
            (false, _) => (MUTED.gamma_multiply(0.6), MUTED.gamma_multiply(0.45)),
        };
        if self.ticked == Some(true) {
            let center = rect.left_center() + vec2(INSET / 2.0, 0.0);
            let points = [vec2(-4.2, 0.2), vec2(-1.2, 3.2), vec2(4.4, -3.4)];
            painter.add(egui::Shape::line(
                points.map(|point| center + point).to_vec(),
                Stroke::new(1.8_f32, if self.enabled { accent() } else { ink }),
            ));
        }
        let mut right = rect.right() - END;
        if self.arrow {
            let tip = pos2(right, rect.center().y);
            let points = [vec2(-4.0, -4.0), vec2(0.0, 0.0), vec2(-4.0, 4.0)];
            painter.add(egui::Shape::line(
                points.map(|point| tip + point).to_vec(),
                Stroke::new(1.5_f32, faint),
            ));
            right -= 13.0;
        }
        if !self.detail.is_empty() {
            let at = pos2(right, rect.center().y);
            let font = FontId::proportional(12.0);
            let detail = painter.text(at, Align2::RIGHT_CENTER, self.detail, font, faint);
            right = detail.left() - 10.0;
        }
        write(ui, rect, right, self.name, ink);
        response
    }
}

/// A name on one line, shortened where it would run into what follows.
fn write(ui: &Ui, row: Rect, right: f32, name: &str, ink: Color32) {
    let font = FontId::proportional(TEXT_SIZE);
    let mut job = egui::text::LayoutJob::simple_singleline(name.into(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(right - row.left() - INSET);
    let text = ui.painter().layout_job(job);
    let at = row.left_center() + vec2(INSET, -text.size().y / 2.0);
    ui.painter().galley(at, text, ink);
}

pub fn item(ui: &mut Ui, name: &str) -> bool {
    Row::new(name).show(ui).clicked()
}

/// What the menu is about.
pub fn header(ui: &mut Ui, name: &str, detail: &str) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let right = ui
        .painter()
        .text(
            rect.right_center() - vec2(END, 0.0),
            Align2::RIGHT_CENTER,
            detail,
            FontId::monospace(12.5),
            accent(),
        )
        .left();
    write(ui, rect, right, name, MUTED);
    response.on_hover_text(name);
    divider(ui);
}

pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    let y = rect.center().y;
    line(
        ui.painter(),
        pos2(rect.left() + 8.0, y),
        pos2(rect.right() - 8.0, y),
        BORDER,
    );
}

/// A name and its value like in the other rows, with a slider below.
pub fn amount(ui: &mut Ui, value: &mut u8, limit: u8, name: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW + 20.0), Sense::hover());
    let row = Rect::from_min_size(rect.min, vec2(rect.width(), ROW));
    let room = Rect::from_min_max(
        pos2(rect.left() + INSET - 1.0, row.bottom() - 4.0),
        pos2(rect.right() - END + 1.0, rect.bottom()),
    );
    let mut below = ui.new_child(egui::UiBuilder::new().max_rect(room));
    let part = f32::from(*value) / f32::from(limit);
    if let Some(part) = controls::slider(&mut below, room.width(), part, name) {
        *value = (part * f32::from(limit)).round() as u8;
    }
    let right = ui
        .painter()
        .text(
            row.right_center() - vec2(END, 0.0),
            Align2::RIGHT_CENTER,
            format!("{value}%"),
            FontId::proportional(12.0),
            MUTED,
        )
        .left();
    write(ui, row, right - 10.0, name, TEXT);
}

/// The list that is open beside a row of a menu, and where both were drawn.
#[derive(Clone, Copy)]
struct Beside {
    list: Id,
    row: Rect,
    rect: Rect,
    /// When the pointer last was on the row or the list, or on its way to the list.
    near: f64,
    /// Opened with the keyboard, so it doesn't matter where the pointer rests.
    by_key: bool,
}

impl Beside {
    /// Time to go on after a slanted way to the list, or after slipping off the menu.
    const PATIENCE: f64 = 0.16;

    /// Whether the list stays open with the pointer where it is now.
    fn stays(&mut self, ctx: &egui::Context) -> bool {
        let (at, way, now) = ctx.input(|input| {
            let pointer = &input.pointer;
            (pointer.latest_pos(), pointer.delta(), input.time)
        });
        self.by_key &= way == egui::Vec2::ZERO;
        // The gap between the row and the list belongs to the row.
        let row = self.row.expand2(vec2(f32::from(MARGIN) + 6.0, 0.5));
        if self.by_key || at.is_some_and(|at| row.contains(at) || self.rect.contains(at)) {
            self.near = now;
            return true;
        }
        // On another row the next list opens at once, unless the pointer is heading for this one.
        if let Some(at) = at.filter(|at| row.x_range().contains(at.x)) {
            let edge = if self.rect.center().x > row.center().x {
                self.rect.left()
            } else {
                self.rect.right()
            };
            let steps = (edge - at.x) / way.x;
            let target = self.rect.y_range().expand(10.0);
            if steps.is_finite() && steps > 0.0 && target.contains(at.y + way.y * steps) {
                self.near = now;
            } else if way != egui::Vec2::ZERO && way.y.abs() > way.x.abs() {
                return false;
            }
        }
        let waited = now - self.near;
        if waited < Self::PATIENCE {
            let rest = Self::PATIENCE - waited;
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(rest));
        }
        waited < Self::PATIENCE
    }
}

/// A row that opens a list beside the menu. The list returns true to close everything.
pub fn list(
    ui: &mut Ui,
    name: &str,
    detail: &str,
    enabled: bool,
    contents: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    let menu = ui.id();
    let list = menu.with(("list", name));
    let open = ui.data(|data| data.get_temp::<Beside>(menu));
    let shown = open.filter(|open| open.list == list);
    let row = Row {
        arrow: true,
        lit: shown.is_some(),
        ..Row::new(name).detail(detail).enabled(enabled)
    }
    .show(ui);
    let Some(shown) = shown else {
        let by_key = row.gained_focus() && !row.hovered();
        if enabled && (row.clicked() || by_key || (row.hovered() && open.is_none())) {
            let beside = Beside {
                list,
                row: row.rect,
                rect: Rect::NOTHING,
                near: ui.input(|input| input.time),
                by_key,
            };
            ui.data_mut(|data| data.insert_temp(menu, beside));
            ui.ctx().request_repaint();
        }
        return false;
    };
    let screen = ui.ctx().screen_rect();
    let whole = roomy(LIST_WIDTH) + 2.0 * f32::from(MARGIN) + 2.0;
    let edge = f32::from(MARGIN) + 1.0;
    let right = row.rect.right() + edge + 3.0;
    let x = if right + whole <= screen.right() {
        right
    } else {
        row.rect.left() - edge - 3.0 - whole
    };
    let area = panel(
        ui,
        list,
        pos2(x, row.rect.top() - edge),
        roomy(LIST_WIDTH),
        contents,
    );
    let beside = Beside {
        row: row.rect,
        rect: area.response.rect,
        ..shown
    };
    ui.data_mut(|data| data.insert_temp(menu, beside));
    area.inner
}

fn panel(
    ui: &Ui,
    id: Id,
    at: Pos2,
    width: f32,
    contents: impl FnOnce(&mut Ui) -> bool,
) -> egui::InnerResponse<bool> {
    egui::Area::new(id)
        .kind(egui::UiKind::Popup)
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style())
                .fill(RAISED)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(8)
                .inner_margin(MARGIN)
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    // Lists longer than the window scroll.
                    let height = ui.ctx().screen_rect().height() - 40.0;
                    // The area offers only the room it had before, or what is left below it.
                    ui.set_max_height(height);
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| ui.push_id(0, contents).inner)
                        .inner
                })
                .inner
        })
}

/// Where a right click landed within `bounds`, unless something lies on top.
pub fn secondary_at(ui: &Ui, bounds: Rect) -> Option<Pos2> {
    let at = ui.input(|input| {
        input
            .pointer
            .button_clicked(egui::PointerButton::Secondary)
            .then(|| input.pointer.interact_pos())
            .flatten()
    })?;
    (bounds.contains(at) && ui.ctx().layer_id_at(at) == Some(ui.layer_id())).then_some(at)
}

/// Open the menu of something that was clicked with the right button.
pub fn attach(ui: &Ui, response: &Response, contents: impl FnOnce(&mut Ui) -> bool) {
    let trigger = response
        .secondary_clicked()
        .then(|| response.interact_pointer_pos())
        .flatten();
    show(ui, response.id.with("menu"), trigger, contents);
}

/// Show the menu `id`, which `trigger` opens. The contents return true to close it.
pub fn show(ui: &Ui, id: Id, trigger: Option<Pos2>, contents: impl FnOnce(&mut Ui) -> bool) {
    if let Some(at) = trigger {
        ui.data_mut(|data| data.insert_temp(id, at));
        ui.memory_mut(|memory| memory.open_popup(id));
    }
    if !ui.memory(|memory| memory.is_popup_open(id)) {
        return;
    }
    let Some(at) = ui.data(|data| data.get_temp::<Pos2>(id)) else {
        return;
    };
    let mut beside = None;
    let popup = panel(ui, id.with("area"), at, roomy(WIDTH), |ui| {
        let menu = ui.id();
        if trigger.is_some() {
            ui.data_mut(|data| data.remove::<Beside>(menu));
        }
        let close = contents(ui);
        beside = ui.data(|data| data.get_temp::<Beside>(menu));
        if let Some(mut open) = beside {
            if open.stays(ui.ctx()) {
                ui.data_mut(|data| data.insert_temp(menu, open));
            } else {
                ui.data_mut(|data| data.remove::<Beside>(menu));
                ui.ctx().request_repaint();
            }
        }
        close
    });
    let outside = ui.input(|input| {
        input.pointer.any_released()
            && input.pointer.interact_pos().is_some_and(|at| {
                !popup.response.rect.contains(at)
                    && !beside.is_some_and(|open| open.rect.contains(at))
            })
    });
    if popup.inner
        || (trigger.is_none() && outside)
        || ui.input(|input| input.key_pressed(egui::Key::Escape))
    {
        ui.memory_mut(|memory| memory.close_popup());
    }
}

/// A number that is typed in beside its name. Returns what was entered so far, and whether it was
/// finished with Enter.
pub fn number(ui: &mut Ui, name: &str, now: &str, unit: &str) -> (Option<String>, bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW + 4.0), Sense::hover());
    let painter = ui.painter();
    painter.text(
        rect.left_center() + vec2(INSET, 0.0),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(13.0),
        TEXT,
    );
    painter.text(
        rect.right_center() - vec2(9.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        unit,
        egui::FontId::proportional(13.0),
        MUTED,
    );
    let room = Rect::from_min_max(
        pos2(rect.right() - 82.0, rect.top() + 3.0),
        pos2(rect.right() - 24.0, rect.bottom() - 3.0),
    );
    let id = ui.id().with(("number", name));
    let mut text = ui
        .data(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| now.to_owned());
    let edit = egui::TextEdit::singleline(&mut text)
        .id(id.with("text"))
        .font(egui::FontId::proportional(13.0))
        .margin(egui::Margin::symmetric(7, 3))
        .char_limit(6);
    let field = ui.put(room, edit);
    if field.gained_focus() {
        // What is typed replaces the old number.
        let mut state = egui::TextEdit::load_state(ui.ctx(), field.id).unwrap_or_default();
        let all = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(text.chars().count()),
        );
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), field.id);
    }
    let done = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    if field.has_focus() {
        ui.data_mut(|data| data.insert_temp(id, text.clone()));
    } else {
        ui.data_mut(|data| data.remove::<String>(id));
    }
    (
        field
            .changed()
            .then(|| text.clone())
            .or(done.then_some(text)),
        done,
    )
}

/// Choices for a list, with a tick at the present one. Returns whether one was clicked.
pub fn pick<T: Copy + PartialEq>(ui: &mut Ui, chosen: &mut T, choices: &[(T, &str)]) -> bool {
    choices.iter().any(|&(value, name)| {
        let row = Row::new(tr(name)).ticked(value == *chosen).show(ui);
        if row.clicked() {
            *chosen = value;
        }
        row.clicked()
    })
}
