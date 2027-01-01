use crate::lang::tr;
use crate::{controls, visual::*};
use eframe::egui::{self, Color32, FontId, Rect, Sense, Stroke, Ui, ecolor::Hsva, pos2, vec2};

/// Colours the user keeps, next to the button that adds one.
const SAVED: usize = 6;

const PRESETS: [(Color32, &str); 7] = [
    (ROSE, "빨강"),
    (Color32::from_rgb(240, 159, 107), "주황"),
    (SAND, "모래색"),
    (ACCENTS[0], "회녹색"),
    (Color32::from_rgb(123, 173, 225), "파랑"),
    (Color32::from_rgb(171, 146, 224), "보라"),
    (TEXT, "흰색"),
];

pub fn show(ui: &mut Ui, color: &mut Color32) {
    const WIDTH: f32 = 224.0;
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing.y = 8.0;
    let id = ui.id().with("color components");
    let (last, mut hsv) = ui
        .data_mut(|data| data.get_temp::<(Color32, Hsva)>(id))
        .unwrap_or((*color, Hsva::from(*color)));
    if *color != last {
        hsv = Hsva::from(*color);
    }
    let (field, sv) = ui.allocate_exact_size(vec2(WIDTH, 100.0), Sense::click_and_drag());
    let (hue_track, hue) = ui.allocate_exact_size(vec2(WIDTH, 20.0), Sense::click_and_drag());
    let sv = sv.on_hover_text(tr("채도 · 밝기"));
    let hue = hue.on_hover_text(tr("색조"));
    if let Some(at) = sv.interact_pointer_pos() {
        hsv.s = ((at.x - field.left()) / field.width()).clamp(0.0, 1.0);
        hsv.v = (1.0 - (at.y - field.top()) / field.height()).clamp(0.0, 1.0);
        *color = hsv.into();
    }
    if let Some(part) = controls::dragged(&hue, hue_track.shrink2(vec2(8.0, 0.0))) {
        hsv.h = part;
        *color = hsv.into();
    }
    let pure = |h| Color32::from(Hsva::new(h, 1.0, 1.0, 1.0));
    for band in 0..24 {
        let a = band as f32 / 24.0;
        let b = (band + 1) as f32 / 24.0;
        let band_rect = Rect::from_min_max(
            pos2(field.left(), field.top() + a * field.height()),
            pos2(field.right(), field.top() + b * field.height()),
        );
        let shade = |s, v| Color32::from(Hsva::new(hsv.h, s, v, 1.0));
        gradient(
            ui,
            band_rect,
            [
                shade(0.0, 1.0 - a),
                shade(1.0, 1.0 - a),
                shade(1.0, 1.0 - b),
                shade(0.0, 1.0 - b),
            ],
        );
    }
    outline(ui.painter(), field, 0, SELECTED);
    let at = pos2(
        field.left() + field.width() * hsv.s,
        field.bottom() - field.height() * hsv.v,
    )
    .clamp(field.min + vec2(5.0, 5.0), field.max - vec2(5.0, 5.0));
    ui.painter().circle_filled(at, 4.5, *color);
    ui.painter()
        .circle_stroke(at, 5.5, Stroke::new(2.0_f32, VIEWER));
    ui.painter()
        .circle_stroke(at, 4.5, Stroke::new(1.0_f32, STRONG));
    let bar = Rect::from_center_size(hue_track.center(), vec2(WIDTH, 6.0));
    for index in 0..6 {
        let a = index as f32 / 6.0;
        let b = (index + 1) as f32 / 6.0;
        let track = Rect::from_min_max(
            pos2(egui::lerp(bar.x_range(), a), bar.top()),
            pos2(egui::lerp(bar.x_range(), b), bar.bottom()),
        );
        gradient(ui, track, [pure(a), pure(b), pure(b), pure(a)]);
    }
    let at = pos2(
        egui::lerp(hue_track.x_range().shrink(8.0), hsv.h),
        hue_track.center().y,
    );
    controls::knob(ui.painter(), at, &hue, Some(pure(hsv.h)));

    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(36.0, 25.0), Sense::hover());
        fill(ui.painter(), rect, 4, *color);
        outline(ui.painter(), rect, 4, SELECTED);
        let hex_id = id.with("hex");
        let edit_id = hex_id.with("editor");
        let editing = ui.memory(|memory| memory.has_focus(edit_id));
        let mut hex = if editing {
            ui.data_mut(|data| data.get_temp::<String>(hex_id))
                .unwrap_or_default()
        } else {
            format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
        };
        ui.label(egui::RichText::new("HEX").size(10.0).color(MUTED));
        let entry = ui.add(
            egui::TextEdit::singleline(&mut hex)
                .id(edit_id)
                .font(FontId::monospace(12.0))
                .desired_width(76.0)
                .char_limit(7),
        );
        if entry.changed() {
            let digits = hex.trim_start_matches('#');
            if digits.len() == 6
                && let Ok(rgb) = u32::from_str_radix(digits, 16)
            {
                let [_, r, g, b] = rgb.to_be_bytes();
                *color = Color32::from_rgb(r, g, b);
                hsv = Hsva::from(*color);
            }
        }
        ui.data_mut(|data| data.insert_temp(hex_id, hex));
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (preset, name) in PRESETS {
            if swatch(ui, preset, *color == preset, tr(name)).clicked() {
                *color = preset;
                hsv = Hsva::from(*color);
            }
        }
    });
    let mut saved = saved(ui.ctx());
    let before = saved.clone();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, add) = ui.allocate_exact_size(CELL, Sense::click());
        let add = add.on_hover_text(tr("현재 색 저장"));
        add.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("현재 색 저장"))
        });
        let lit = add.hovered() || add.has_focus();
        fill(ui.painter(), rect.shrink(3.0), 3, SELECTED);
        if lit {
            outline(ui.painter(), rect, 4, accent());
        }
        let ink = Stroke::new(1.5_f32, if lit { STRONG } else { TEXT });
        for arm in [vec2(4.0, 0.0), vec2(0.0, 4.0)] {
            ui.painter()
                .line_segment([rect.center() - arm, rect.center() + arm], ink);
        }
        if add.clicked() {
            saved.retain(|kept| kept != color);
            saved.insert(0, *color);
            saved.truncate(SAVED);
        }
        for index in 0..SAVED {
            let Some(&kept) = before.get(index) else {
                let (rect, _) = ui.allocate_exact_size(CELL, Sense::hover());
                outline(ui.painter(), rect.shrink(3.0), 3, SELECTED);
                continue;
            };
            let cell = swatch(ui, kept, *color == kept, tr("저장한 색 · 우클릭으로 삭제"));
            if cell.clicked() {
                *color = kept;
                hsv = Hsva::from(*color);
            } else if cell.secondary_clicked() {
                saved.retain(|other| *other != kept);
            }
        }
    });
    if saved != before {
        remember(ui.ctx(), saved);
    }
    ui.data_mut(|data| data.insert_temp(id, (*color, hsv)));
}

const CELL: egui::Vec2 = vec2(26.0, 24.0);

fn swatch(ui: &mut Ui, color: Color32, chosen: bool, name: &str) -> egui::Response {
    let (rect, button) = ui.allocate_exact_size(CELL, Sense::click());
    let button = button.on_hover_text(name);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    fill(ui.painter(), rect.shrink(3.0), 3, color);
    if chosen || button.hovered() || button.has_focus() {
        outline(ui.painter(), rect, 4, accent());
    }
    if chosen {
        let ink = if Hsva::from(color).v > 0.65 {
            VIEWER
        } else {
            STRONG
        };
        let at = |x: f32, y: f32| rect.center() + vec2(x, y);
        ui.painter().add(egui::Shape::line(
            vec![at(-4.0, 0.0), at(-1.2, 2.8), at(4.2, -3.0)],
            Stroke::new(1.6_f32, ink),
        ));
    }
    button
}

fn saved_file() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(motion_preferences()?.with_file_name("saved-colors"))
}

fn saved(ctx: &egui::Context) -> Vec<Color32> {
    let id = egui::Id::new("saved colors");
    if let Some(colors) = ctx.data(|data| data.get_temp(id)) {
        return colors;
    }
    let text = saved_file().and_then(|file| std::fs::read_to_string(file).ok());
    let colors: Vec<Color32> = text
        .iter()
        .flat_map(|text| text.lines())
        .filter_map(|line| crate::annotation::color(line.trim()))
        .take(SAVED)
        .collect();
    ctx.data_mut(|data| data.insert_temp(id, colors.clone()));
    colors
}

fn remember(ctx: &egui::Context, colors: Vec<Color32>) {
    if let Some(file) = saved_file() {
        let text: String = colors
            .iter()
            .map(|&color| crate::annotation::hex(color) + "\n")
            .collect();
        if let Err(error) = write_file(&file, text.as_bytes()) {
            eprintln!("Couldn't save the colours: {error}");
        }
    }
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("saved colors"), colors));
}

fn gradient(ui: &Ui, rect: Rect, colors: [Color32; 4]) {
    let mut mesh = egui::Mesh::default();
    let points = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for (point, color) in points.into_iter().zip(colors) {
        mesh.colored_vertex(point, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}
