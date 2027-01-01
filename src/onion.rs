//! Shows the drawings before and after the current one through the picture.
use crate::lang::tr;
use crate::{annotation::Shape, canvas::Sheet, controls, palette, project::Project, visual::*};
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Sense, Stroke, Ui, vec2};

pub const DEFAULT_TINTS: [Color32; 2] = [
    Color32::from_rgb(240, 122, 92),
    Color32::from_rgb(92, 164, 240),
];
const COLOR_NAMES: [&str; 2] = ["이전 그림 색상", "다음 그림 색상"];

pub struct Onion {
    pub on: bool,
    before: u8,
    after: u8,
    /// Of the nearest drawing, in percent. The others fade with their distance.
    opacity: u8,
    tinted: bool,
    editing_tint: Option<usize>,
}

impl Default for Onion {
    fn default() -> Self {
        Self {
            on: false,
            before: 2,
            after: 1,
            opacity: 45,
            tinted: true,
            editing_tint: None,
        }
    }
}

impl Onion {
    fn strength(&self, index: usize, count: usize) -> f32 {
        let far = index as f32 / (count.max(2) - 1) as f32;
        f32::from(self.opacity) / 100.0 * (1.0 - 0.75 * far)
    }

    pub fn paint(&self, painter: &Painter, sheet: &Sheet, project: &Project, tints: [Color32; 2]) {
        if !self.on || (self.before == 0 && self.after == 0) {
            return;
        }
        let counts = [usize::from(self.before), usize::from(self.after)];
        let shown = project.shown(sheet.video, sheet.frame);
        let sides = project.neighbours(sheet.video, sheet.frame, counts);
        for ((keys, count), tint) in sides.into_iter().zip(counts).zip(tints) {
            // The nearest one goes on top.
            for (index, drawings) in keys.into_iter().enumerate().rev() {
                let strength = self.strength(index, count);
                for drawing in drawings.iter().filter(|drawing| !shown.contains(drawing)) {
                    let opacity = strength * project.layer_opacity(drawing);
                    if self.tinted {
                        let mut ghost = drawing.clone();
                        ghost.color = tint;
                        let text = matches!(ghost.shape, Shape::Text { .. });
                        let fill = ghost.fill.filter(|_| !text);
                        ghost.fill = fill.map(|_| tint.gamma_multiply(0.35));
                        sheet.paint(painter, &ghost, opacity);
                    } else {
                        sheet.paint(painter, drawing, opacity);
                    }
                }
            }
        }
    }

    pub fn reset_menu(&mut self) {
        self.editing_tint = None;
    }

    pub fn menu(&mut self, ui: &mut Ui, tints: &mut [Color32; 2]) {
        if let Some(side) = self.editing_tint {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui.button("‹").on_hover_text(tr("이전")).clicked() {
                    self.editing_tint = None;
                }
                controls::heading(ui, tr(COLOR_NAMES[side]));
            });
            ui.add_space(8.0);
            ui.push_id(("onion tint", side), |ui| {
                palette::show(ui, &mut tints[side])
            });
            return;
        }
        controls::heading(ui, tr("어니언 스케치"));
        controls::switch(ui, &mut self.on, tr("켜기"));
        ui.add_space(8.0);
        controls::amount(ui, &mut self.before, 0..=8, tr("이전 그림"), tr("개"));
        ui.add_space(7.0);
        controls::amount(ui, &mut self.after, 0..=8, tr("다음 그림"), tr("개"));
        ui.add_space(7.0);
        controls::amount(ui, &mut self.opacity, 5..=90, tr("진하기"), "%");
        controls::divider(ui);
        controls::switch(ui, &mut self.tinted, tr("이전·다음을 색으로 구분"));
        ui.add_enabled_ui(self.tinted, |ui| {
            for (side, (&color, name)) in tints.iter().zip(COLOR_NAMES).enumerate() {
                if color_row(ui, color, tr(name)).clicked() {
                    self.editing_tint = Some(side);
                }
            }
        });
    }
}

fn color_row(ui: &mut Ui, color: Color32, name: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name));
    let painter = ui.painter();
    if response.hovered() || response.has_focus() {
        fill(painter, rect, 4, SELECTED);
    }
    label(
        painter,
        rect.left_center() + vec2(6.0, 0.0),
        name,
        12.5,
        TEXT,
    );
    let chip = Rect::from_center_size(rect.right_center() - vec2(28.0, 0.0), vec2(23.0, 15.0));
    fill(painter, chip, 3, color);
    let arrow = rect.right_center() - vec2(6.0, 0.0);
    painter.add(egui::Shape::line(
        [vec2(-3.0, -4.0), vec2(0.5, 0.0), vec2(-3.0, 4.0)]
            .map(|point| arrow + point)
            .to_vec(),
        Stroke::new(1.3_f32, MUTED),
    ));
    response
}

/// Two sheets with the same drawing, one shining through.
pub fn paint_icon(painter: &Painter, center: Pos2, scale: f32, ink: Color32) {
    let ring = |x: f32, color: Color32| {
        let at = center + vec2(x, 0.0) * scale;
        painter.circle_stroke(at, 4.7 * scale, Stroke::new(1.4 * scale, color));
    };
    ring(-3.0, ink.gamma_multiply(0.38));
    ring(0.0, ink.gamma_multiply(0.62));
    ring(3.0, ink);
}
