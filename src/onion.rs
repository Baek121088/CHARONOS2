//! Shows the drawings before and after the current one through the picture.
use crate::lang::tr;
use crate::{annotation::Shape, canvas::Sheet, controls, project::Project};
use eframe::egui::{Color32, Painter, Pos2, Stroke, Ui, vec2};

const BEFORE: Color32 = Color32::from_rgb(240, 122, 92);
const AFTER: Color32 = Color32::from_rgb(92, 164, 240);

pub struct Onion {
    pub on: bool,
    before: u8,
    after: u8,
    /// Of the nearest drawing, in percent. The others fade with their distance.
    opacity: u8,
    tinted: bool,
}

impl Default for Onion {
    fn default() -> Self {
        Self {
            on: false,
            before: 2,
            after: 1,
            opacity: 45,
            tinted: true,
        }
    }
}

impl Onion {
    fn strength(&self, index: usize, count: usize) -> f32 {
        let far = index as f32 / (count.max(2) - 1) as f32;
        f32::from(self.opacity) / 100.0 * (1.0 - 0.75 * far)
    }

    pub fn paint(&self, painter: &Painter, sheet: &Sheet, project: &Project) {
        if !self.on {
            return;
        }
        let shown = project.shown(sheet.video, sheet.frame);
        let [before, after] = project.neighbours(sheet.video, sheet.frame);
        let sides = [(before, self.before, BEFORE), (after, self.after, AFTER)];
        for (keys, count, tint) in sides {
            let count = usize::from(count);
            let near: Vec<_> = keys.into_iter().take(count).enumerate().collect();
            // The nearest one goes on top.
            for (index, drawings) in near.into_iter().rev() {
                let strength = self.strength(index, count);
                for drawing in drawings.iter().filter(|drawing| !shown.contains(drawing)) {
                    let mut ghost = drawing.clone();
                    if self.tinted {
                        ghost.color = tint;
                        let text = matches!(ghost.shape, Shape::Text { .. });
                        let fill = ghost.fill.filter(|_| !text);
                        ghost.fill = fill.map(|_| tint.gamma_multiply(0.35));
                    }
                    let opacity = strength * project.layer_opacity(drawing);
                    sheet.paint(painter, &ghost, opacity);
                }
            }
        }
    }

    pub fn menu(&mut self, ui: &mut Ui) {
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
    }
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
