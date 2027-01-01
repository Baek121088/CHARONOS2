//! The look every dialog shares, taken from the warning about unsaved changes.
use crate::{controls, visual::*};
use eframe::egui::{
    self, Color32, Context, Rect, Response, RichText, Stroke, Ui, emath::TSTransform,
    epaint::shape_transform::adjust_colors, layers::ShapeIdx, vec2,
};
use std::sync::Arc;

const RADIUS: u8 = 5;
const DANGER: Color32 = Color32::from_rgb(196, 58, 62);

#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    /// Throws work away.
    Danger,
    Plain,
}

pub fn show<R>(
    ctx: &Context,
    id: &str,
    width: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::ModalResponse<R> {
    let frame = egui::Frame::new()
        .fill(RAISED)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(9)
        .inner_margin(egui::Margin::same(23))
        .shadow(egui::epaint::Shadow {
            offset: [0, 8],
            blur: 20,
            spread: 1,
            color: Color32::from_black_alpha(145),
        });
    let id = egui::Id::new(id);
    let modal = egui::Modal::new(id)
        .backdrop_color(Color32::from_black_alpha(122))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            contents(ui)
        });
    remember(ctx, id, &modal.response);
    modal
}

/// The dialog as it was last painted. Its owner only says that it is gone, so this is what is
/// left to show while it leaves.
#[derive(Clone)]
struct Seen {
    id: egui::Id,
    panel: Rect,
    shapes: Arc<Vec<egui::epaint::ClippedShape>>,
    frame: u64,
    opened: f64,
    left: Option<f64>,
}

impl Seen {
    fn slot() -> egui::Id {
        egui::Id::new("last dialog")
    }

    /// The shape at 0 is the shade over the rest of the window, which keeps its size.
    fn scaled(&self, scale: f32, drop: f32) -> TSTransform {
        let center = self.panel.center().to_vec2();
        TSTransform::new(center * (1.0 - scale) + vec2(0.0, drop), scale)
    }
}

/// How far a movement that takes `longer` than the others has come, up to 1.
fn progress(ctx: &Context, since: f64, longer: f32) -> f32 {
    let (now, time) = (
        ctx.input(|input| input.time),
        ctx.style().animation_time * longer,
    );
    if time <= 0.0 {
        return 1.0;
    }
    (((now - since) / f64::from(time)) as f32).clamp(0.0, 1.0)
}

fn remember(ctx: &Context, id: egui::Id, response: &Response) {
    let before = ctx.data(|data| data.get_temp::<Seen>(Seen::slot()));
    if ctx.style().animation_time <= 0.0 {
        return;
    }
    let now = ctx.input(|input| input.time);
    // One dialog that follows another takes its place without a new entrance.
    let opened = before
        .filter(|seen| seen.left.is_none())
        .map_or(now, |seen| seen.opened);
    let layer = response.layer_id;
    let shapes = ctx.graphics(|graphics| {
        let list = graphics.get(layer);
        list.map(|list| list.all_entries().cloned().collect())
            .unwrap_or_default()
    });
    let seen = Seen {
        id,
        panel: response.rect,
        shapes: Arc::new(shapes),
        frame: ctx.cumulative_pass_nr(),
        opened,
        left: None,
    };
    let part = progress(ctx, opened, 1.9);
    if part < 1.0 {
        // Grows a little too far and settles.
        let rest = (1.0 - part).powi(2);
        let scale = 1.0 - 0.05 * rest * (part * 5.0).cos();
        let change = seen.scaled(scale, 0.0);
        ctx.graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            let end = list.next_idx();
            list.transform_range(ShapeIdx(1), end, change);
        });
        ctx.request_repaint();
    }
    ctx.data_mut(|data| data.insert_temp(Seen::slot(), seen));
}

/// Let a dialog that was closed shrink and fade. Call this after all dialogs.
pub fn farewell(ctx: &Context) {
    let Some(mut seen) = ctx.data(|data| data.get_temp::<Seen>(Seen::slot())) else {
        return;
    };
    if seen.frame == ctx.cumulative_pass_nr() {
        return;
    }
    let now = ctx.input(|input| input.time);
    let part = progress(ctx, *seen.left.get_or_insert(now), 1.5);
    if part >= 1.0 {
        ctx.data_mut(|data| data.remove::<Seen>(Seen::slot()));
        return;
    }
    let gone = part * part;
    let change = seen.scaled(1.0 + 0.03 * part - 0.1 * gone, 9.0 * gone);
    let ink = 1.0 - part;
    let layer = egui::LayerId::new(egui::Order::Foreground, seen.id.with("farewell"));
    ctx.graphics_mut(|graphics| {
        let list = graphics.entry(layer);
        for (index, item) in seen.shapes.iter().enumerate() {
            let (mut clip, mut shape) = (item.clip_rect, item.shape.clone());
            if index > 0 {
                clip = change * clip;
                shape.transform(change);
            }
            adjust_colors(&mut shape, move |color| *color = color.gamma_multiply(ink));
            list.add(clip, shape);
        }
    });
    ctx.data_mut(|data| data.insert_temp(Seen::slot(), seen));
    ctx.request_repaint();
}

pub fn title(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).font(heavy(19.0)).color(STRONG));
    ui.add_space(10.0);
}

pub fn text(ui: &mut Ui, text: impl Into<String>, color: Color32) {
    ui.label(RichText::new(text).size(13.5).color(color));
}

/// Add a text field with room around its letters.
pub fn field(ui: &mut Ui, edit: egui::TextEdit<'_>) -> Response {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for look in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ] {
            look.corner_radius = RADIUS.into();
            look.expansion = 0.0;
        }
        widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        ui.add(
            edit.font(egui::FontId::proportional(13.5))
                .margin(egui::Margin::symmetric(11, 8))
                .desired_width(f32::INFINITY),
        )
    })
    .inner
}

/// A row of buttons that starts at the right edge.
pub fn buttons<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(19.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 9.0;
        contents(ui)
    })
    .inner
}

pub fn button(ui: &mut Ui, text: &str, width: f32, kind: Kind) -> Response {
    let (ink, fill, stroke) = match kind {
        Kind::Primary => (VIEWER, accent(), Stroke::NONE),
        Kind::Danger => (STRONG, DANGER, Stroke::NONE),
        Kind::Plain => (TEXT, SELECTED, Stroke::NONE),
    };
    let width = width.max(controls::text_width(ui, text, 13.0) + 26.0);
    let mut text = RichText::new(text).color(ink);
    if !matches!(kind, Kind::Plain) {
        text = text.strong();
    }
    ui.add_sized(
        vec2(width, 33.0),
        egui::Button::new(text)
            .fill(fill)
            .stroke(stroke)
            .corner_radius(RADIUS),
    )
}

/// Look of the small panels that open next to a tool.
pub fn popup(ui: &mut Ui) {
    ui.spacing_mut().menu_margin = egui::Margin::same(14);
    let visuals = ui.visuals_mut();
    visuals.menu_corner_radius = 9.into();
    visuals.window_fill = RAISED;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
}
