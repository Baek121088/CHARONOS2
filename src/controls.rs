//! Small controls that look the same everywhere.
use crate::{lang::tr, visual::*};
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

/// A bar that is filled up to a part between 0 and 1.
pub fn track(painter: &Painter, rect: Rect, part: f32) {
    fill(painter, rect, 2, SELECTED);
    let mut done = rect;
    done.max.x = egui::lerp(rect.x_range(), part);
    fill(painter, done, 2, accent());
}

/// Where the pointer drags a slider to, as a part between 0 and 1.
pub fn dragged(response: &Response, room: Rect) -> Option<f32> {
    if !response.clicked() && !response.dragged() {
        return None;
    }
    let pointer = response.interact_pointer_pos()?;
    Some(((pointer.x - room.left()) / room.width()).clamp(0.0, 1.0))
}

pub fn knob(painter: &Painter, at: Pos2, response: &Response, color: Option<Color32>) {
    let lit = response.hovered() || response.dragged() || response.has_focus();
    let ink = color.unwrap_or(if lit { STRONG } else { TEXT });
    let radius = if lit { 7.5 } else { 6.5 };
    if color.is_some() {
        painter.circle_filled(at, radius + 1.8, STRONG);
        painter.circle_filled(at, radius, ink);
    } else {
        painter.circle(at, radius, ink, Stroke::new(2.0_f32, RAISED));
    }
}

/// A slider over the given width. Returns the new part while it is moved.
pub fn slider(ui: &mut Ui, width: f32, part: f32, name: &str) -> Option<f32> {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(part), name));
    let room = rect.shrink2(vec2(8.0, 0.0));
    let moved = dragged(&response, room);
    let part = moved.unwrap_or(part).clamp(0.0, 1.0);
    let at = pos2(egui::lerp(room.x_range(), part), rect.center().y);
    let painter = ui.painter();
    let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0));
    fill(painter, bar, 2, SELECTED);
    fill(
        painter,
        Rect::from_min_max(bar.min, pos2(at.x, bar.bottom())),
        2,
        accent(),
    );
    knob(painter, at, &response, None);
    moved
}

/// A name with its value on the right, and a slider over the whole width below.
pub fn amount(
    ui: &mut Ui,
    value: &mut u8,
    limits: std::ops::RangeInclusive<u8>,
    name: &str,
    unit: &str,
) {
    let (min, max) = (*limits.start(), *limits.end());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(name).size(12.5).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.visuals_mut().widgets.inactive.weak_bg_fill = SELECTED;
            ui.spacing_mut().button_padding = vec2(8.0, 3.0);
            ui.add(
                egui::DragValue::new(value)
                    .range(limits)
                    .suffix(unit)
                    .speed(0.25),
            );
        });
    });
    ui.add_space(5.0);
    let part = f32::from(value.saturating_sub(min)) / f32::from(max - min);
    if let Some(part) = slider(ui, ui.available_width(), part, name) {
        *value = min + (part * f32::from(max - min)).round() as u8;
    }
}

pub fn check_box(painter: &Painter, center: Pos2, on: bool) {
    let plate = Rect::from_center_size(center, vec2(16.0, 16.0));
    fill(painter, plate, 4, if on { accent() } else { SELECTED });
    outline(painter, plate, 4, if on { accent() } else { MUTED });
    if on {
        let points = [vec2(-3.7, 0.0), vec2(-0.8, 3.0), vec2(4.0, -3.1)];
        painter.add(egui::Shape::line(
            points.into_iter().map(|point| center + point).collect(),
            Stroke::new(1.8_f32, VIEWER),
        ));
    }
}

pub fn checkbox(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let text = ui
        .painter()
        .layout_no_wrap(name.into(), egui::FontId::proportional(13.5), TEXT);
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(text.size().x + 26.0, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, name)
    });
    let center = rect.left_center() + vec2(8.0, 0.0);
    check_box(ui.painter(), center, *on);
    if response.has_focus() {
        outline(
            ui.painter(),
            Rect::from_center_size(center, vec2(20.0, 20.0)),
            5,
            accent(),
        );
    }
    ui.painter().galley(
        rect.left_center() + vec2(26.0, -text.size().y / 2.0),
        text,
        TEXT,
    );
    response
}

/// A row with a name on the left and a switch on the right.
pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) {
    let size = vec2(ui.available_width(), 26.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    switch_in(ui, rect, on, name);
    label(ui.painter(), rect.left_center(), name, 12.5, TEXT);
}

/// Only the switch at the right end. The whole row turns it.
pub fn switch_in(ui: &Ui, rect: Rect, on: &mut bool, name: &str) {
    let response = ui.interact(rect, ui.id().with(("switch", name)), Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *on, name));
    let part = reveal(ui.ctx(), response.id, *on);
    let painter = ui.painter();
    let plate = Rect::from_min_size(
        pos2(rect.right() - 34.0, rect.center().y - 9.5),
        vec2(34.0, 19.0),
    );
    fill(painter, plate, 10, if *on { accent() } else { SELECTED });
    if response.hovered() || response.has_focus() {
        outline(painter, plate, 10, STRONG.gamma_multiply(0.6));
    }
    let x = egui::lerp(plate.left() + 9.5..=plate.right() - 9.5, part);
    let ink = if *on { VIEWER } else { MUTED };
    painter.circle_filled(pos2(x, plate.center().y), 6.5, ink);
}

/// A few choices side by side, with a plate that slides to the chosen one.
pub fn segments<T: Copy + PartialEq>(ui: &mut Ui, chosen: &mut T, choices: &[(T, &str)]) {
    // Names of other languages may need more room than the Korean ones.
    let widest = choices
        .iter()
        .map(|(_, name)| text_width(ui, tr(name), 12.5) + 18.0)
        .fold(70.0, f32::max);
    let width = widest * choices.len() as f32 + 4.0;
    segments_over(ui, "segments", width, chosen, choices);
}

/// The same over a given width. Each group within one `Ui` needs its own name.
pub fn segments_over<T: Copy + PartialEq>(
    ui: &mut Ui,
    group: &str,
    width: f32,
    chosen: &mut T,
    choices: &[(T, &str)],
) {
    let each = (width - 4.0) / choices.len() as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let id = ui.id().with(group);
    let room = rect.shrink(2.0);
    fill(ui.painter(), rect, 6, SELECTED);
    let at = choices.iter().position(|choice| choice.0 == *chosen);
    let at = at.unwrap_or(0) as f32;
    // One end moves ahead of the other, which stretches the plate on its way.
    let time = ui.style().animation_time;
    let ahead = ui.ctx().animate_value_with_time(id.with(0), at, time);
    let behind = ui.ctx().animate_value_with_time(id.with(1), at, time * 1.8);
    let x = |at: f32| room.left() + at * each;
    let plate = Rect::from_min_max(
        pos2(x(ahead.min(behind)), room.top()),
        pos2(x(ahead.max(behind)) + each, room.bottom()),
    );
    fill(ui.painter(), plate, 5, chosen_fill());
    for (index, (choice, name)) in choices.iter().enumerate() {
        let name = tr(name);
        let part = Rect::from_min_size(pos2(x(index as f32), room.top()), vec2(each, 24.0));
        let response = ui.interact(part, id.with(("choice", index)), Sense::click());
        let on = choice == chosen;
        response.widget_info(|| {
            let kind = egui::WidgetType::RadioButton;
            egui::WidgetInfo::selected(kind, ui.is_enabled(), on, name)
        });
        if response.has_focus() {
            outline(ui.painter(), part, 5, accent());
        }
        let lit = on || response.hovered();
        ui.painter().text(
            part.center(),
            egui::Align2::CENTER_CENTER,
            name,
            egui::FontId::proportional(fitting(ui, name, 12.5, each - 8.0)),
            if lit { STRONG } else { MUTED },
        );
        if response.clicked() {
            *chosen = *choice;
        }
    }
}

pub fn text_width(ui: &Ui, text: &str, size: f32) -> f32 {
    let font = egui::FontId::proportional(size);
    let text = ui.painter().layout_no_wrap(text.into(), font, TEXT);
    text.size().x
}

/// The size for a text that has to stay within this width.
pub fn fitting(ui: &Ui, text: &str, size: f32, width: f32) -> f32 {
    let needed = text_width(ui, text, size);
    if needed <= width {
        size
    } else {
        (size * width / needed).max(8.5)
    }
}

pub fn heading(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(heavy(14.5)).color(STRONG));
    ui.add_space(9.0);
}

/// A line between two groups.
pub fn divider(ui: &mut Ui) {
    ui.add_space(11.0);
    let (rule, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    line(ui.painter(), rule.left_top(), rule.right_top(), SELECTED);
    ui.add_space(7.0);
}
