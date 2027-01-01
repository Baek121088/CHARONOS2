use crate::visual::*;
use eframe::egui::{
    self, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, TextureHandle, Ui,
    emath::GuiRounding, pos2, vec2,
};

const NAME_SIZE: f32 = 11.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    List,
    #[default]
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Clip,
    ChildClip,
    List,
    Grid,
    FileAdd,
    FolderAdd,
    Back,
    Single,
    Compare,
    Quad,
    Board,
}

pub struct MediaDrag(pub usize);

pub fn icon_button(ui: &mut Ui, rect: Rect, icon: Icon, name: &str, active: bool) -> Response {
    let response = ui
        .interact(rect, ui.id().with(("library button", icon)), Sense::click())
        .on_hover_text(name);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let painter = ui.painter();
    if active {
        fill(painter, rect, 4, accent_fill());
    }
    let color = if active || response.hovered() || response.has_focus() {
        accent()
    } else {
        TEXT
    };
    let svg = match icon {
        Icon::FileAdd => Some(include_str!("../assets/deck/file-plus-corner.svg")),
        Icon::FolderAdd => Some(include_str!("../assets/folder-plus.svg")),
        _ => None,
    };
    if let Some(svg) = svg {
        paint_svg(ui.ctx(), painter, rect.center(), svg, 15.0, color);
    } else {
        draw_icon(painter, rect.center(), icon, color);
    }
    response
}

pub fn row(ui: &mut Ui, name: &str, active: bool, icon: Icon) -> Response {
    entry(ui, name, active, icon == Icon::ChildClip, None)
}

pub fn folder_row(ui: &mut Ui, name: &str, expanded: bool) -> Response {
    entry(ui, name, false, false, Some(expanded))
}

fn entry(ui: &mut Ui, name: &str, active: bool, child: bool, expanded: Option<bool>) -> Response {
    let sense = if expanded.is_some() {
        Sense::click()
    } else {
        Sense::click_and_drag()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), sense);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter().with_clip_rect(rect);
    item_background(&painter, rect, active, &response);
    let y = rect.center().y.round_to_pixels(painter.pixels_per_point());
    let center = |x| pos2(rect.left() + x, y);
    let ink = if active { accent() } else { MUTED };
    let indent = if child {
        20.0
    } else if expanded.is_some() {
        11.0
    } else {
        0.0
    };
    if let Some(expanded) = expanded {
        let point = |x: f32, y: f32| center(7.0) + if expanded { vec2(-y, x) } else { vec2(x, y) };
        painter.add(egui::Shape::line(
            vec![point(-1.5, -3.0), point(1.5, 0.0), point(-1.5, 3.0)],
            Stroke::new(1.15_f32, MUTED),
        ));
        paint_svg(
            ui.ctx(),
            &painter,
            center(14.0 + indent),
            include_str!("../assets/folder.svg"),
            16.0,
            ink,
        );
    } else {
        if child {
            let x = rect.left() + 19.0;
            line(
                &painter,
                pos2(x, rect.top()),
                pos2(x, rect.bottom()),
                BORDER,
            );
        }
        draw_icon(&painter, center(14.0 + indent), Icon::Clip, ink);
    }
    paint_name(
        &painter,
        name,
        rect.left() + 27.0 + indent,
        y,
        rect.width() - 34.0 - indent,
    );
    item_response(response, name)
}

pub fn tile(
    ui: &mut Ui,
    name: &str,
    texture: Option<&TextureHandle>,
    size: egui::Vec2,
    active: bool,
    folder: bool,
) -> Response {
    let sense = if folder {
        Sense::click()
    } else {
        Sense::click_and_drag()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter().with_clip_rect(rect);
    item_background(&painter, rect, active, &response);
    let preview = inset(rect, (4.0, 4.0), (rect.width() - 8.0, rect.height() - 23.0));
    fill(&painter, preview, 3, if folder { RAISED } else { SELECTED });
    if folder {
        paint_svg(
            ui.ctx(),
            &painter,
            preview.center(),
            include_str!("../assets/folder.svg"),
            (preview.height() - 11.0).min(33.0),
            accent(),
        );
    } else if let Some(texture) = texture {
        let size = texture.size_vec2();
        let fit = (preview.width() / size.x).min(preview.height() / size.y);
        painter.image(
            texture.id(),
            Rect::from_center_size(preview.center(), size * fit),
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        draw_icon(&painter, preview.center(), Icon::Clip, MUTED);
    }
    paint_name(
        &painter,
        name,
        rect.left() + 6.0,
        rect.bottom() - 10.0,
        rect.width() - 12.0,
    );
    item_response(response, name)
}

pub fn accept_clip(ui: &Ui, response: &Response) -> Option<usize> {
    if response.dnd_hover_payload::<MediaDrag>().is_some() {
        outline(ui.painter(), response.rect, 4, accent());
    }
    response
        .dnd_release_payload::<MediaDrag>()
        .map(|payload| payload.0)
}

fn item_background(painter: &Painter, rect: Rect, active: bool, response: &Response) {
    if active || response.hovered() || response.has_focus() {
        fill(
            painter,
            rect,
            5,
            if active { accent_fill() } else { RAISED },
        );
    }
}

fn paint_name(painter: &Painter, name: &str, left: f32, center_y: f32, width: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        name.to_owned(),
        FontId::proportional(NAME_SIZE),
        TEXT,
    );
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    let top = center_y - ink_center(painter, &galley);
    painter.galley(pos2(left, top), galley, TEXT);
}

/// Center the visible ink on the icon, accounting for space reserved above and below the letters.
fn ink_center(painter: &Painter, galley: &egui::Galley) -> f32 {
    let middle = galley.size().y / 2.0;
    let Some(baseline) = galley.rows.first().and_then(|row| row.glyphs.first()) else {
        return middle;
    };
    let sample = painter.layout_no_wrap("H".to_owned(), FontId::proportional(NAME_SIZE), TEXT);
    let ink = sample.rows.first().and_then(|row| row.glyphs.first());
    ink.map_or(middle, |glyph| {
        baseline.pos.y + glyph.uv_rect.offset.y + glyph.uv_rect.size.y / 2.0
    })
}

fn item_response(response: Response, name: &str) -> Response {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    response.on_hover_text(name)
}

pub fn paint_svg(
    ctx: &egui::Context,
    painter: &Painter,
    center: Pos2,
    source: &'static str,
    size: f32,
    ink: Color32,
) {
    let density = painter.pixels_per_point();
    let side = (size * density).round().clamp(1., 192.) as u32;
    let id = egui::Id::new(("media svg", source, side));
    let texture = ctx
        .data(|data| data.get_temp::<TextureHandle>(id))
        .or_else(|| {
            let texture = svg_texture(ctx, "media SVG", source, side)?;
            ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
            Some(texture)
        });
    if let Some(texture) = texture {
        let extent = egui::Vec2::splat(side as f32 / density);
        let origin = ((center - extent * 0.5) * density).round() / density;
        let rect = Rect::from_min_size(origin, extent);
        painter.image(
            texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            ink,
        );
    }
}

pub fn svg_texture(ctx: &egui::Context, name: &str, svg: &str, side: u32) -> Option<TextureHandle> {
    let svg = svg.replace("currentColor", "white");
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
    // Average premultiplied subpixels before upload. Bilinear sampling alone
    // only reads four texels, dropping narrow strokes in small icons.
    let samples = side * 4;
    let mut pixels = resvg::tiny_skia::Pixmap::new(samples, samples)?;
    let transform = resvg::tiny_skia::Transform::from_scale(
        samples as f32 / tree.size().width(),
        samples as f32 / tree.size().height(),
    );
    resvg::render(&tree, transform, &mut pixels.as_mut());
    let image = image::RgbaImage::from_raw(samples, samples, pixels.take())?;
    let small = image::imageops::resize(&image, side, side, image::imageops::FilterType::Lanczos3);
    Some(ctx.load_texture(
        name,
        egui::ColorImage::from_rgba_premultiplied([side as usize; 2], small.as_raw()),
        egui::TextureOptions::LINEAR,
    ))
}

fn draw_icon(painter: &Painter, center: Pos2, icon: Icon, color: Color32) {
    let at = |(x, y)| center + vec2(x, y);
    let stroke = Stroke::new(1.2_f32, color);
    let path = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().copied().map(at).collect(),
            stroke,
        ));
    };
    match icon {
        Icon::Clip | Icon::ChildClip => {
            outline(
                painter,
                Rect::from_center_size(center, vec2(14.0, 10.0)),
                2,
                color,
            );
            painter.add(egui::Shape::convex_polygon(
                [(-1.5, -2.7), (2.7, 0.0), (-1.5, 2.7)].map(at).to_vec(),
                color,
                Stroke::NONE,
            ));
        }
        Icon::List => {
            for y in [-4.0, 0.0, 4.0] {
                painter.circle_filled(at((-5.5, y)), 0.8, color);
                path(&[(-2.5, y), (5.5, y)]);
            }
        }
        Icon::Grid => {
            for y in [-3.2, 3.2] {
                for x in [-3.2, 3.2] {
                    outline(
                        painter,
                        Rect::from_center_size(at((x, y)), vec2(4.6, 4.6)),
                        1,
                        color,
                    );
                }
            }
        }
        Icon::Back => path(&[(2.5, -4.5), (-2.5, 0.0), (2.5, 4.5)]),
        Icon::Single | Icon::Compare | Icon::Quad => {
            outline(
                painter,
                Rect::from_center_size(center, vec2(15.0, 15.0)),
                2,
                color,
            );
            if icon != Icon::Single {
                path(&[(0.0, -7.0), (0.0, 7.0)]);
            }
            if icon == Icon::Compare {
                fill(
                    painter,
                    Rect::from_center_size(at((-3.5, 0.0)), vec2(3.0, 9.0)),
                    1,
                    color.gamma_multiply(0.8),
                );
            }
            if icon == Icon::Quad {
                path(&[(-7.0, 0.0), (7.0, 0.0)]);
            }
        }
        Icon::Board => {
            path(&[(-3.0, -7.0), (-7.0, -7.0), (-7.0, -3.0)]);
            path(&[(3.0, -7.0), (7.0, -7.0), (7.0, -3.0)]);
            path(&[(-7.0, 3.0), (-7.0, 7.0), (-3.0, 7.0)]);
            path(&[(7.0, 3.0), (7.0, 7.0), (3.0, 7.0)]);
            outline(
                painter,
                Rect::from_center_size(center, vec2(6.0, 6.0)),
                1,
                color,
            );
        }
        Icon::FileAdd | Icon::FolderAdd => {}
    }
}
