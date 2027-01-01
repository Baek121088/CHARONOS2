//! Drawing on the shown video frame.

use crate::lang::{say, tr};
use crate::{
    annotation::{Annotation, Back, Look, Part, PenStyle, Selection, Shape, TextStyle, rotate},
    controls,
    mask::{self, Cutout},
    menu::{self, Row},
    project::{Project, new_id},
    shortcuts::{Command, hint},
    visual::*,
};
use eframe::egui::{
    self, Color32, Event, FontId, Key, Painter, PointerButton, Pos2, Rect, Sense, Stroke, Ui, Vec2,
    vec2,
};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Pencil,
    Eraser,
    Text,
    Arrow,
    Line,
    Rect,
    Circle,
}

/// In the order of the tool bar.
pub const TOOLS: [Tool; 8] = [
    Tool::Select,
    Tool::Pencil,
    Tool::Eraser,
    Tool::Text,
    Tool::Arrow,
    Tool::Line,
    Tool::Rect,
    Tool::Circle,
];

/// Sizes are chosen for a picture this wide or high, about as in the window, and grow with larger
/// videos, so that a line looks the same on every video.
const REFERENCE_SIDE: f32 = 1080.0;
const TEXT_SIZE: f32 = 28.0;
const EDITOR_TEXT_MIN: f32 = 20.0;
const TEXT_INSPECTOR_WIDTH: f32 = 239.0;
const TEXT_INSPECTOR_HEIGHT: f32 = 39.0;
const TEXT_PADDING: Vec2 = vec2(9.0, 5.0);
/// How close to a drawing the pointer has to be, in points on the screen.
const REACH: f32 = 6.0;
const TOLERANCE: f32 = 6.0;
/// A selection smaller than this is a click.
const CLICK: f32 = 4.0;
/// Seconds between the presses of a double click.
const DOUBLE_CLICK: f64 = 0.4;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum EraserStyle {
    #[default]
    Pixels,
    Object,
}

impl EraserStyle {
    pub const OPTIONS: [(Self, &'static str); 2] = [
        (Self::Pixels, "픽셀 지우기"),
        (Self::Object, "오브젝트 지우기"),
    ];
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum SelectStyle {
    #[default]
    Box,
    Lasso,
}

impl SelectStyle {
    pub const OPTIONS: [(Self, &'static str); 2] =
        [(Self::Box, "드래그 선택"), (Self::Lasso, "올가미 선택")];
}

/// The picture on the screen that is drawn on.
pub struct Sheet<'a> {
    pub video: &'a Path,
    pub frame: u32,
    /// Size of the video in its own pixels.
    pub media: Vec2,
    pub image: Rect,
    pub bounds: Rect,
}

#[derive(Clone, Copy)]
pub struct Pen {
    pub tool: Tool,
    pub color: Color32,
    pub width: f32,
    pub style: PenStyle,
    pub eraser_width: f32,
    pub eraser_style: EraserStyle,
    pub select_style: SelectStyle,
}

#[derive(Clone, Copy)]
enum Handle {
    Resize(Vec2),
    Rotate,
}

struct Gizmo {
    selection: Selection,
    half: Vec2,
}

impl Gizmo {
    const DIRECTIONS: [(f32, f32); 8] = [
        (-1.0, -1.0),
        (0.0, -1.0),
        (1.0, -1.0),
        (1.0, 0.0),
        (1.0, 1.0),
        (0.0, 1.0),
        (-1.0, 1.0),
        (-1.0, 0.0),
    ];

    fn new(annotation: &Annotation, sheet: &Sheet, painter: &Painter) -> Option<Self> {
        let selection = annotation.selection(sheet.media, &sheet.measure(painter))?;
        let half = selection.half.max(Vec2::splat(9.0 / sheet.scale().x));
        Some(Self { selection, half })
    }

    fn point(&self, direction: Vec2, sheet: &Sheet) -> Pos2 {
        sheet.to_screen(self.selection.center + rotate(self.half * direction, self.selection.angle))
    }

    fn knob(&self, sheet: &Sheet) -> Pos2 {
        self.point(vec2(0.0, -1.0), sheet) + rotate(vec2(0.0, -22.0), self.selection.angle)
    }

    fn handles(&self, sheet: &Sheet) -> impl Iterator<Item = (Vec2, Pos2)> + '_ {
        Self::DIRECTIONS
            .into_iter()
            .map(|(x, y)| {
                let direction = vec2(x, y);
                (direction, self.point(direction, sheet))
            })
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn hit(&self, at: Pos2, sheet: &Sheet) -> Option<Handle> {
        if at.distance(self.knob(sheet)) <= TOLERANCE {
            return Some(Handle::Rotate);
        }
        self.handles(sheet)
            .find(|(_, point)| point.distance(at) <= TOLERANCE)
            .map(|(direction, _)| Handle::Resize(direction))
    }

    fn paint_frame(&self, painter: &Painter, sheet: &Sheet, ink: Color32) {
        let corners = [
            vec2(-1.0, -1.0),
            vec2(1.0, -1.0),
            vec2(1.0, 1.0),
            vec2(-1.0, 1.0),
        ]
        .map(|direction| self.point(direction, sheet));
        painter.add(egui::Shape::closed_line(
            corners.to_vec(),
            Stroke::new(1.0_f32, ink),
        ));
    }

    fn paint(&self, painter: &Painter, sheet: &Sheet, locked: bool) {
        let ink = if locked { MUTED } else { accent() };
        self.paint_frame(painter, sheet, ink);
        if locked {
            return;
        }
        let knob = self.knob(sheet);
        line(painter, self.point(vec2(0.0, -1.0), sheet), knob, ink);
        painter.circle_filled(knob, 4.0, VIEWER);
        painter.circle_stroke(knob, 4.0, Stroke::new(1.2_f32, ink));
        for (_, point) in self.handles(sheet) {
            let handle = Rect::from_center_size(point, vec2(7.0, 7.0));
            fill(painter, handle, 1, VIEWER);
            outline(painter, handle, 1, ink);
        }
    }
}

enum Gesture {
    Draw {
        from: Pos2,
        points: Vec<Pos2>,
        pressures: Vec<f32>,
    },
    Erase {
        last: Pos2,
    },
    Move {
        last: Pos2,
        /// Pressed in a group: the only one left selected if nothing moves.
        pressed: Option<String>,
    },
    /// Draw around what to select, on the screen.
    Around {
        path: Vec<Pos2>,
        /// Kept while more is added with Shift.
        kept: Vec<String>,
    },
    Transform {
        original: Box<Annotation>,
        gizmo: Gizmo,
        handle: Handle,
        start: Pos2,
    },
}

struct Active {
    gesture: Gesture,
    pen: Pen,
    video: PathBuf,
    frame: u32,
    before: Option<Vec<Annotation>>,
}

struct Writing {
    video: PathBuf,
    frame: u32,
    at: Pos2,
    text: String,
    /// The text being changed; none for a new one.
    id: Option<String>,
    color: Color32,
    size: f32,
    focused: bool,
    style: TextStyle,
    back: Back,
    editor_rect: Rect,
    composing: bool,
}

impl Writing {
    fn existing(sheet: &Sheet, annotation: &Annotation) -> Option<Self> {
        let Shape::Text { text, .. } = &annotation.shape else {
            return None;
        };
        let (at, size) = annotation.text_origin(sheet.media)?;
        Some(Self {
            video: sheet.video.into(),
            frame: sheet.frame,
            at: (at.to_vec2() / sheet.media).to_pos2(),
            text: text.clone(),
            id: Some(annotation.id().into()),
            color: annotation.color,
            size,
            focused: false,
            style: annotation.text_style(),
            back: annotation.look().back,
            editor_rect: Rect::NOTHING,
            composing: false,
        })
    }
}

pub enum AnnotationMenu {
    KeepOpen,
    Close,
    EditText,
}

enum AnnotationAction {
    EditText,
    CopyText(String),
    Width(f32),
    Fill(bool),
    Opacity(f32),
    Duplicate,
    Front,
    Back,
    Delete,
}

#[derive(Default)]
pub struct Canvas {
    active: Option<Active>,
    writing: Option<Writing>,
    selected: Vec<String>,
    contact_pressure: Option<f32>,
    /// When and where the pointer last went down.
    pressed: Option<(f64, Pos2)>,
    /// Changed in the small editor, and one step to undo once the pointer is let go.
    styling: Option<Styling>,
}

struct Styling {
    video: PathBuf,
    frame: u32,
    before: Option<Vec<Annotation>>,
}

#[derive(Default)]
pub struct Outcome {
    /// The pointer went down on the picture, which has to stay.
    pub touched: bool,
    pub select_tool: bool,
    /// A text was opened with a double click.
    pub write_text: bool,
    pub message: Option<&'static str>,
}

impl Sheet<'_> {
    fn scale(&self) -> Vec2 {
        self.image.size() / self.media
    }

    /// From video pixels to the screen.
    fn to_screen(&self, point: Pos2) -> Pos2 {
        self.image.min + point.to_vec2() * self.scale()
    }

    fn to_media(&self, point: Pos2) -> Pos2 {
        ((point - self.image.min) / self.scale()).to_pos2()
    }

    /// Relative to the picture; negative or greater than one is valid on the canvas.
    fn to_unit(&self, point: Pos2) -> Pos2 {
        ((point - self.image.min) / self.image.size()).to_pos2()
    }

    fn grow(&self) -> f32 {
        self.media.max_elem() / REFERENCE_SIDE
    }

    fn font(&self, size: f32) -> FontId {
        FontId::proportional((size * self.scale().x).clamp(1.0, 400.0))
    }

    fn measure<'a>(&'a self, painter: &'a Painter) -> impl Fn(&str, f32, TextStyle) -> f32 + 'a {
        move |line, size, style| {
            let format = annotation_format(painter.ctx(), self.font(size), TEXT, style);
            let galley =
                painter.layout_job(egui::text::LayoutJob::single_section(line.into(), format));
            galley.size().x / self.scale().x
        }
    }

    pub fn paint(&self, painter: &Painter, annotation: &Annotation, opacity: f32) {
        let painter = painter.with_clip_rect(self.bounds.intersect(painter.clip_rect()));
        let opacity = opacity * annotation.opacity;
        if opacity <= 0.0 {
            return;
        }
        let color = annotation.color.gamma_multiply(opacity);
        let fill = annotation.fill.map(|fill| fill.gamma_multiply(opacity));
        let width = (annotation.width * self.scale().x).max(0.6);
        let screen = |points: Vec<Pos2>| -> Vec<Pos2> {
            points.into_iter().map(|p| self.to_screen(p)).collect()
        };
        let mut shapes = Vec::new();
        for part in annotation.parts(self.media, &self.measure(&painter)) {
            match part {
                Part::Path(points, _) if points.len() == 1 => {
                    let force = annotation.pressure().first().copied().unwrap_or(1.0);
                    shapes.push(egui::Shape::circle_filled(
                        self.to_screen(points[0]),
                        width * force / 2.0,
                        color,
                    ));
                }
                Part::Path(points, closed) => {
                    let points = screen(points);
                    let pressures = annotation.pressure();
                    if !closed && pressures.len() == points.len() {
                        pressure_path(
                            &mut shapes,
                            &points,
                            pressures,
                            width,
                            color,
                            painter.pixels_per_point(),
                        );
                    } else {
                        let stroke = Stroke::new(width, color);
                        shapes.push(if closed {
                            egui::Shape::closed_line(points, stroke)
                        } else {
                            egui::Shape::line(points, stroke)
                        });
                    }
                }
                Part::Solid(points) => {
                    let color = fill.unwrap_or(color);
                    let polygon = egui::Shape::convex_polygon(screen(points), color, Stroke::NONE);
                    shapes.push(polygon);
                }
                Part::Text {
                    at,
                    line,
                    size,
                    angle,
                    stretch,
                    style,
                } => {
                    let format = annotation_format(painter.ctx(), self.font(size), color, style);
                    let mut galley =
                        painter.layout_job(egui::text::LayoutJob::single_section(line, format));
                    if stretch != Vec2::splat(1.0) {
                        let galley = std::sync::Arc::make_mut(&mut galley);
                        let stretch_rect = |rect: Rect| {
                            Rect::from_min_max(
                                (rect.min.to_vec2() * stretch).to_pos2(),
                                (rect.max.to_vec2() * stretch).to_pos2(),
                            )
                        };
                        galley.rect = stretch_rect(galley.rect);
                        galley.mesh_bounds = stretch_rect(galley.mesh_bounds);
                        for row in &mut galley.rows {
                            for vertex in &mut row.visuals.mesh.vertices {
                                vertex.pos = (vertex.pos.to_vec2() * stretch).to_pos2();
                            }
                            row.visuals.mesh_bounds = stretch_rect(row.visuals.mesh_bounds);
                        }
                    }
                    let shape = egui::epaint::TextShape::new(self.to_screen(at), galley, color);
                    shapes.push(shape.with_angle(angle).into());
                }
            }
        }
        if annotation.has_cutouts() {
            let cuts: Vec<_> = annotation
                .cutouts(self.media, &self.measure(&painter))
                .map(|points| Cutout::new(points.map(|point| self.to_screen(point)).to_vec()))
                .collect();
            let shapes = shapes
                .into_iter()
                .map(|shape| egui::epaint::ClippedShape {
                    clip_rect: painter.clip_rect(),
                    shape,
                })
                .collect();
            let meshes = painter.ctx().tessellate(shapes, painter.pixels_per_point());
            for mesh in meshes {
                if let egui::epaint::Primitive::Mesh(mesh) = mesh.primitive {
                    painter.add(egui::Shape::mesh(mask::subtract(mesh, &cuts)));
                }
            }
        } else {
            painter.extend(shapes);
        }
    }
}

// A continuous pressure ribbon avoids a separate translucent fringe at each sample.
fn pressure_path(
    out: &mut Vec<egui::Shape>,
    points: &[Pos2],
    forces: &[f32],
    width: f32,
    color: Color32,
    density: f32,
) {
    let mut samples: Vec<_> = points
        .iter()
        .copied()
        .zip(forces.iter().map(|v| v * width * 0.5))
        .collect();
    samples.dedup_by(|a, b| a.0.distance_sq(b.0) < 1e-6);
    if samples.is_empty() {
        return;
    }
    // Smooth pressure and position together, retaining the original endpoints.
    if samples.len() > 2 {
        let mut rounded = Vec::with_capacity(samples.len() * 2);
        rounded.push(samples[0]);
        for pair in samples.windows(2) {
            let [(a, ra), (b, rb)] = [pair[0], pair[1]];
            for t in [0.25, 0.75] {
                rounded.push((a.lerp(b, t), ra + (rb - ra) * t));
            }
        }
        rounded.push(*samples.last().unwrap());
        samples = rounded;
    }
    let mut mesh = egui::Mesh::default();
    let mut prior = 0;
    let aa = crate::visual::STROKE_FEATHER_PX / density;
    for (i, &(p, r)) in samples.iter().enumerate() {
        let prev = samples[i.saturating_sub(1)].0;
        let next = samples[(i + 1).min(samples.len() - 1)].0;
        let dir = (next - prev).normalized();
        let n = dir.rot90();
        let inside = (r - aa * 0.5).max(0.);
        let outside = inside + aa;
        let ink = color.gamma_multiply((r * 2. / aa).min(1.));
        let base = mesh.vertices.len() as u32;
        for (d, c) in [
            (-outside, Color32::TRANSPARENT),
            (-inside, ink),
            (inside, ink),
            (outside, Color32::TRANSPARENT),
        ] {
            mesh.colored_vertex(p + n * d, c);
        }
        if i > 0 {
            for j in 0..3 {
                mesh.add_triangle(prior + j, prior + j + 1, base + j);
                mesh.add_triangle(base + j, prior + j + 1, base + j + 1);
            }
        }
        prior = base;
        if i == 0 || i + 1 == samples.len() {
            if samples.len() == 1 {
                out.push(egui::Shape::circle_filled(p, r, color));
                return;
            }
            let tangent = if i == 0 { -dir } else { dir };
            let center = mesh.vertices.len() as u32;
            mesh.colored_vertex(p, ink);
            let count = (outside * density * 2.).ceil().clamp(8., 96.) as u32;
            for j in 0..=count {
                let (sn, cs) = (std::f32::consts::PI * j as f32 / count as f32).sin_cos();
                let v = n * cs + tangent * sn;
                let k = mesh.vertices.len() as u32;
                mesh.colored_vertex(p + v * inside, ink);
                mesh.colored_vertex(p + v * outside, Color32::TRANSPARENT);
                if j > 0 {
                    mesh.add_triangle(center, k - 2, k);
                    mesh.add_triangle(k - 2, k - 1, k);
                    mesh.add_triangle(k, k - 1, k + 1);
                }
            }
        }
    }
    out.push(egui::Shape::mesh(mesh));
}

impl Canvas {
    pub fn annotation_at<'a>(
        painter: &Painter,
        sheet: &Sheet,
        project: &'a Project,
        pos: Pos2,
    ) -> Option<&'a str> {
        let measure = sheet.measure(painter);
        let at = sheet.to_media(pos);
        let reach = REACH / sheet.scale().x;
        project
            .shown(sheet.video, sheet.frame)
            .iter()
            .rev()
            .find(|annotation| {
                project.layer_opacity(annotation) > 0.0
                    && annotation.selectable_at(at, reach, sheet.media, &measure)
            })
            .map(Annotation::id)
    }

    /// The text drawing at a place, if it can be changed.
    fn text_at(
        painter: &Painter,
        sheet: &Sheet,
        project: &Project,
        pos: Pos2,
    ) -> Option<Annotation> {
        let id = Self::annotation_at(painter, sheet, project, pos)?;
        let mut shown = project.shown(sheet.video, sheet.frame).iter();
        shown
            .find(|a| a.id() == id)
            .filter(|a| matches!(a.shape, Shape::Text { .. }) && !project.is_locked(a))
            .cloned()
    }

    /// One of several selected drawings at a place, or anywhere inside the frame around it.
    pub fn group_at(
        &self,
        painter: &Painter,
        sheet: &Sheet,
        project: &Project,
        pos: Pos2,
    ) -> Option<String> {
        let hit = Self::annotation_at(painter, sheet, project, pos);
        let shown = project.shown(sheet.video, sheet.frame).iter();
        let group: Vec<_> = shown.filter(|a| is_in(&self.selected, a)).collect();
        if group.len() < 2 {
            return None;
        }
        let measure = sheet.measure(painter);
        let at = sheet.to_media(pos);
        let inside = group.iter().rev().find(|a| match hit {
            Some(hit) => a.id() == hit,
            None => a.frame(sheet.media, &measure).contains(at),
        });
        inside.map(|a| a.id().into())
    }

    /// A right click on one of several selected drawings is meant for all of them.
    pub fn select_for_menu(&mut self, id: String, project: &mut Project) {
        self.finish_text(project);
        if !self.selected.contains(&id) {
            self.selected = vec![id];
        }
    }

    pub fn annotation_menu(
        &mut self,
        ui: &mut Ui,
        sheet: &Sheet,
        project: &mut Project,
        id: &str,
    ) -> AnnotationMenu {
        let shown = project.shown(sheet.video, sheet.frame);
        let Some(index) = shown.iter().position(|drawing| drawing.id() == id) else {
            return AnnotationMenu::Close;
        };
        let drawing = &shown[index];
        let together = is_in(&self.selected, drawing);
        let meant = |a: &Annotation| {
            if together {
                is_in(&self.selected, a)
            } else {
                a.id() == id
            }
        };
        let count = shown.iter().filter(|a| meant(a)).count();
        let several = count > 1;
        // Locked ones stay as they are.
        let chosen: Vec<_> = (0..shown.len())
            .filter(|&at| meant(&shown[at]) && !project.is_locked(&shown[at]))
            .collect();
        let any = |kind: fn(&Shape) -> bool| chosen.iter().any(|&at| kind(&shown[at].shape));
        let writable = !chosen.is_empty();
        let mut action = None;
        let title = match drawing.shape {
            Shape::Text { .. } => tr("텍스트 주석"),
            Shape::Stroke(..) => tr("펜 주석"),
            Shape::Rect(..) => tr("사각형 주석"),
            Shape::Circle(..) => tr("원형 주석"),
            Shape::Arrow(..) => tr("화살표 주석"),
            Shape::Line(..) => tr("직선 주석"),
            _ => tr("주석"),
        };
        if several {
            menu::header(ui, &say("주석 {}개 선택됨", &[&count]), "");
        } else {
            menu::header(ui, title, "");
        }
        let look = drawing.look();
        if let Shape::Text { text, .. } = &drawing.shape
            && !several
        {
            if Row::new(tr("텍스트 편집"))
                .enabled(writable)
                .show(ui)
                .clicked()
            {
                action = Some(AnnotationAction::EditText);
            }
            if menu::item(ui, tr("텍스트 복사")) {
                action = Some(AnnotationAction::CopyText(text.clone()));
            }
        }
        let lined = any(has_line) || (!several && has_line(&drawing.shape));
        if lined {
            let unit = sheet.grow().max(0.001);
            let width = format!("{:.0} px", look.width / unit);
            menu::list(ui, tr("선 두께"), &width, writable, |ui| {
                [1.0, 2.0, 4.0, 8.0, 16.0].into_iter().any(|px| {
                    let width = px * unit;
                    let on = (look.width - width).abs() < 0.01;
                    let row = Row::new(&format!("{px:.0} px")).ticked(on).show(ui);
                    if row.clicked() {
                        action = Some(AnnotationAction::Width(width));
                    }
                    row.clicked()
                })
            });
            if (any(has_area) || (!several && has_area(&drawing.shape)))
                && Row::new(tr("도형 채우기"))
                    .ticked(look.back.on)
                    .enabled(writable)
                    .show(ui)
                    .clicked()
            {
                action = Some(AnnotationAction::Fill(!look.back.on));
            }
        }
        let opacity = format!("{:.0}%", look.opacity * 100.0);
        menu::list(ui, tr("불투명도"), &opacity, writable, |ui| {
            [100_u8, 75, 50, 25].into_iter().any(|percent| {
                let value = f32::from(percent) / 100.0;
                let on = look.opacity == value;
                let row = Row::new(&format!("{percent}%")).ticked(on).show(ui);
                if row.clicked() {
                    action = Some(AnnotationAction::Opacity(value));
                }
                row.clicked()
            })
        });
        menu::divider(ui);
        let delete = hint(ui.ctx(), Command::Delete);
        for (enabled, name, item) in [
            (
                writable && chosen[0] + chosen.len() < shown.len(),
                tr("맨 앞으로 보내기"),
                AnnotationAction::Front,
            ),
            (
                writable && chosen[chosen.len() - 1] >= chosen.len(),
                tr("맨 뒤로 보내기"),
                AnnotationAction::Back,
            ),
            (writable, tr("복제"), AnnotationAction::Duplicate),
            (writable, tr("주석 삭제"), AnnotationAction::Delete),
        ] {
            let row = Row::new(name).enabled(enabled);
            let row = if matches!(item, AnnotationAction::Delete) {
                row.detail(&delete)
            } else {
                row
            };
            if row.show(ui).clicked() {
                action = Some(item);
            }
        }
        let Some(action) = action else {
            return AnnotationMenu::KeepOpen;
        };
        match action {
            AnnotationAction::EditText => {
                self.writing = Writing::existing(sheet, drawing);
                return AnnotationMenu::EditText;
            }
            AnnotationAction::CopyText(text) => {
                ui.ctx().copy_text(text);
                return AnnotationMenu::Close;
            }
            _ => {}
        }
        if !writable {
            return AnnotationMenu::Close;
        }
        let before = project.key(sheet.video, sheet.frame);
        let mut drawings = shown.to_vec();
        let mut restyle = |kind: fn(&Shape) -> bool, change: &dyn Fn(&mut Look)| {
            for &at in &chosen {
                if kind(&drawings[at].shape) {
                    let mut look = drawings[at].look();
                    change(&mut look);
                    drawings[at].set_look(look);
                }
            }
        };
        match action {
            AnnotationAction::Width(width) => restyle(has_line, &|look| look.width = width),
            AnnotationAction::Fill(on) => restyle(has_area, &|look| look.back.on = on),
            AnnotationAction::Opacity(part) => restyle(|_| true, &|look| look.opacity = part),
            AnnotationAction::Duplicate => {
                let copies = chosen.iter().map(|&at| {
                    let mut copy = drawings[at].duplicate(new_id("n"));
                    copy.translate(vec2(12.0, 12.0) / sheet.image.size());
                    copy
                });
                let copies: Vec<_> = copies.collect();
                self.selected = copies.iter().map(|copy| copy.id().into()).collect();
                let after = chosen[chosen.len() - 1] + 1;
                drawings.splice(after..after, copies);
            }
            AnnotationAction::Front | AnnotationAction::Back | AnnotationAction::Delete => {
                let (taken, rest): (Vec<_>, Vec<_>) = drawings
                    .into_iter()
                    .enumerate()
                    .partition(|(at, _)| chosen.contains(at));
                let order = match action {
                    AnnotationAction::Front => [rest, taken],
                    AnnotationAction::Back => [taken, rest],
                    _ => {
                        self.selected.clear();
                        [rest, Vec::new()]
                    }
                };
                drawings = order.into_iter().flatten().map(|(_, a)| a).collect();
            }
            AnnotationAction::EditText | AnnotationAction::CopyText(_) => unreachable!(),
        }
        if drawings != shown {
            project.set(sheet.video, sheet.frame, Some(drawings));
            project.commit(sheet.video, sheet.frame, before);
        }
        AnnotationMenu::Close
    }

    pub fn is_drawing(&self) -> bool {
        self.active.is_some()
    }

    /// Nothing is being drawn, written or changed.
    pub fn is_idle(&self) -> bool {
        self.active.is_none() && self.writing.is_none() && self.styling.is_none()
    }

    /// Make one step to undo of what the small editor changed.
    pub fn finish_styling(&mut self, project: &mut Project) {
        if let Some(Styling {
            video,
            frame,
            before,
        }) = self.styling.take()
        {
            project.commit(&video, frame, before);
        }
    }

    /// Forget what was selected or begun, for example when another project opens.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn deselect(&mut self, project: &mut Project) {
        self.finish_styling(project);
        self.selected.clear();
    }

    /// Whether this tool would take hold of something on the sheet here.
    pub fn reaches(
        &self,
        painter: &Painter,
        sheet: &Sheet,
        project: &Project,
        tool: Tool,
        pos: Pos2,
        eraser: f32,
    ) -> bool {
        let measure = sheet.measure(painter);
        let at = sheet.to_media(pos);
        let reach = REACH / sheet.scale().x;
        let mut shown = project
            .shown(sheet.video, sheet.frame)
            .iter()
            .filter(|a| project.layer_opacity(a) > 0.0);
        match tool {
            Tool::Select => shown.any(|a| {
                let held = self.selected.len() == 1 && is_in(&self.selected, a);
                held && Gizmo::new(a, sheet, painter)
                    .is_some_and(|gizmo| gizmo.hit(pos, sheet).is_some())
                    || a.selectable_at(at, reach, sheet.media, &measure)
            }),
            Tool::Eraser => {
                let reach = eraser / sheet.scale().x;
                shown.any(|a| a.touches(at, reach, sheet.media, &measure))
            }
            Tool::Text => shown.any(|a| {
                matches!(a.shape, Shape::Text { .. }) && a.touches(at, reach, sheet.media, &measure)
            }),
            _ => false,
        }
    }

    /// Keep the text that is being written.
    pub fn finish_text(&mut self, project: &mut Project) {
        self.finish_styling(project);
        let Some(writing) = self.writing.take() else {
            return;
        };
        let (video, frame) = (writing.video.as_path(), writing.frame);
        let text = writing.text.trim_end();
        let before = project.key(video, frame);
        if let Some(id) = writing.id {
            let mut drawings = project.shown(video, frame).to_vec();
            if text.is_empty() {
                drawings.retain(|annotation| annotation.id() != id);
            } else if let Some(old) = drawings.iter_mut().find(|a| a.id() == id) {
                old.set_text(text, writing.size, writing.color, writing.style);
                old.set_look(Look {
                    back: writing.back,
                    ..old.look()
                });
                self.selected = vec![id];
            }
            if drawings != project.shown(video, frame) {
                project.set(video, frame, Some(drawings));
            }
        } else if !text.trim().is_empty()
            && let Ok(layer) = project.drawing_layer()
        {
            let shape = Shape::Text {
                at: writing.at,
                text: text.into(),
                size: writing.size,
            };
            let mut new = Annotation::new(new_id("n"), layer, &shape, writing.color, 3.0, 1.0);
            new.set_text(text, writing.size, writing.color, writing.style);
            new.set_look(Look {
                back: writing.back,
                ..new.look()
            });
            self.selected = vec![new.id().into()];
            add(project, video, frame, new);
        }
        project.commit(video, frame, before);
    }

    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    pub fn delete_selected(&mut self, project: &mut Project, video: &Path, frame: u32) {
        self.finish_styling(project);
        let selected = std::mem::take(&mut self.selected);
        if selected.is_empty() {
            return;
        }
        let before = project.key(video, frame);
        let mut drawings = project.shown(video, frame).to_vec();
        let count = drawings.len();
        drawings.retain(|a| !is_in(&selected, a) || project.is_locked(a));
        if drawings.len() != count {
            project.set(video, frame, Some(drawings));
            project.commit(video, frame, before);
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        sheet: &Sheet,
        project: &mut Project,
        pen: Pen,
        enabled: bool,
        visible: bool,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        let response = ui.interact(sheet.bounds, ui.id().with("canvas"), Sense::hover());
        let painter = ui.painter().with_clip_rect(sheet.bounds);
        if self.writing.as_ref().is_some_and(|w| {
            w.frame != sheet.frame || w.video != sheet.video || pen.tool != Tool::Text
        }) {
            self.finish_text(project);
        }
        if pen.tool != Tool::Select {
            self.selected.clear();
        }
        if self.styling.as_ref().is_some_and(|styling| {
            styling.frame != sheet.frame
                || styling.video != sheet.video
                || !ui.input(|input| input.pointer.any_down())
        }) {
            self.finish_styling(project);
        }
        // Every pointer event counts: a quick stroke has many of them in one frame.
        let (events, constrain) = ui.input(|input| (input.events.clone(), input.modifiers.shift));
        for event in events {
            match event {
                Event::Touch { phase, force, .. } => {
                    if matches!(phase, egui::TouchPhase::Start | egui::TouchPhase::Move) {
                        self.contact_pressure = force
                            .filter(|pressure| pressure.is_finite())
                            .map(|pressure| pressure.clamp(0.05, 1.0));
                    } else if phase == egui::TouchPhase::Cancel {
                        self.contact_pressure = None;
                    }
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } if enabled
                    && self.active.is_none()
                    && !outcome.select_tool
                    && sheet.bounds.contains(pos)
                    && !self
                        .writing
                        .as_ref()
                        .is_some_and(|writing| writing.editor_rect.contains(pos))
                    && ui.ctx().layer_id_at(pos) == Some(ui.layer_id()) =>
                {
                    outcome.touched = true;
                    let now = ui.input(|input| input.time);
                    let again = self.pressed.is_some_and(|(before, at)| {
                        now - before < DOUBLE_CLICK && at.distance(pos) < CLICK * 2.0
                    });
                    self.pressed = (!again).then_some((now, pos));
                    if again
                        && !constrain
                        && pen.tool == Tool::Select
                        && let Some(text) = Self::text_at(&painter, sheet, project, pos)
                    {
                        self.finish_text(project);
                        self.writing = Writing::existing(sheet, &text);
                        outcome.write_text = true;
                        continue;
                    }
                    outcome.message = self.press(&painter, sheet, project, pen, pos, constrain);
                }
                Event::PointerMoved(pos) => self.drag(&painter, sheet, project, pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    self.drag(&painter, sheet, project, pos);
                    outcome.select_tool |= self.release(&painter, sheet, project, constrain);
                    self.contact_pressure = None;
                }
                _ => {}
            }
        }
        // The button may have been let go outside of the window.
        if self.active.is_some() && !ui.input(|input| input.pointer.primary_down()) {
            outcome.select_tool |= self.release(&painter, sheet, project, constrain);
            self.contact_pressure = None;
        }

        self.select_around(&painter, sheet, project, false);

        let hidden = self.writing.as_ref().and_then(|writing| writing.id.clone());
        let shown = project.shown(sheet.video, sheet.frame);
        for annotation in shown.iter().filter(|_| visible) {
            if hidden.as_deref() != Some(annotation.id()) {
                sheet.paint(&painter, annotation, project.layer_opacity(annotation));
            }
        }
        let selected: Vec<_> = shown
            .iter()
            .filter(|a| visible && is_in(&self.selected, a) && project.layer_opacity(a) > 0.0)
            .collect();
        let mut gizmo = None;
        for &annotation in &selected {
            let frame = Gizmo::new(annotation, sheet, &painter);
            if selected.len() > 1 {
                if let Some(frame) = frame {
                    frame.paint_frame(&painter, sheet, accent());
                }
            } else {
                gizmo = frame;
            }
        }
        if let Some(gizmo) = &gizmo {
            gizmo.paint(&painter, sheet, project.is_locked(selected[0]));
        }
        if let Some(Active {
            gesture: Gesture::Around { path, .. },
            pen,
            ..
        }) = &self.active
        {
            paint_around(&painter, path, pen.select_style);
        }
        if let Some(active) = &self.active
            && let Some(shape) = active.shape(sheet, constrain)
        {
            let width = active.pen.width * sheet.grow();
            let color = active.pen.color;
            let draft = Annotation::new(String::new(), "", &shape, color, width, sheet.grow())
                .styled(active.pen.style)
                .apply_pressure(active.pressures());
            sheet.paint(&painter, &draft, 1.0);
        }
        if response.hovered() && enabled {
            let icon = match pen.tool {
                Tool::Select => match response
                    .hover_pos()
                    .and_then(|at| gizmo.as_ref()?.hit(at, sheet))
                {
                    Some(Handle::Rotate) => egui::CursorIcon::Grab,
                    Some(Handle::Resize(dir)) if dir.x == 0.0 => egui::CursorIcon::ResizeVertical,
                    Some(Handle::Resize(dir)) if dir.y == 0.0 => egui::CursorIcon::ResizeHorizontal,
                    Some(Handle::Resize(dir)) if dir.x == dir.y => egui::CursorIcon::ResizeNwSe,
                    Some(Handle::Resize(_)) => egui::CursorIcon::ResizeNeSw,
                    None if pen.select_style == SelectStyle::Lasso => egui::CursorIcon::Crosshair,
                    None => egui::CursorIcon::Default,
                },
                Tool::Text => egui::CursorIcon::Text,
                Tool::Eraser | Tool::Pencil => egui::CursorIcon::None,
                _ => egui::CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
            if pen.tool == Tool::Eraser
                && let Some(at) = response.hover_pos()
            {
                painter.circle_stroke(at, pen.eraser_width / 2.0, Stroke::new(1.5_f32, VIEWER));
                painter.circle_stroke(at, pen.eraser_width / 2.0, Stroke::new(1.0_f32, STRONG));
            }
        }
        if response.hovered()
            && enabled
            && pen.tool == Tool::Pencil
            && let Some(at) = response.hover_pos()
        {
            let radius = (pen.width * self.contact_pressure.unwrap_or(1.0) / 2.0).clamp(2.0, 7.0);
            painter.circle_stroke(at, radius, Stroke::new(1.5_f32, VIEWER));
            painter.circle_stroke(at, radius, Stroke::new(0.8_f32, STRONG));
        }
        outcome.select_tool |= self.write(ui, sheet, project);
        if visible && pen.tool == Tool::Select {
            self.style_selected(ui, sheet, project);
        }
        outcome
    }

    /// The small editor next to a single selected drawing.
    fn style_selected(&mut self, ui: &Ui, sheet: &Sheet, project: &mut Project) {
        let id = ui.id().with("shape editor");
        let shown = project.shown(sheet.video, sheet.frame);
        let single = match self.selected.as_slice() {
            [only] if self.active.is_none() => shown.iter().find(|a| a.id() == only),
            _ => None,
        };
        let single = single.filter(|a| {
            !matches!(
                a.shape,
                Shape::Text { .. } | Shape::Image(..) | Shape::Unknown
            ) && !project.is_locked(a)
                && project.layer_opacity(a) > 0.0
        });
        let enter = reveal(ui.ctx(), id.with("reveal"), single.is_some());
        let Some(annotation) = single else {
            return;
        };
        let mut look = annotation.look();
        let frame = annotation.frame(sheet.media, &sheet.measure(ui.painter()));
        let around = Rect::from_two_pos(sheet.to_screen(frame.min), sheet.to_screen(frame.max));
        let area = matches!(annotation.shape, Shape::Rect(..) | Shape::Circle(..));
        let name = annotation.id().to_owned();
        let delete = shape_toolbar(ui, id, around, sheet, &mut look, area, enter);
        if delete {
            self.delete_selected(project, sheet.video, sheet.frame);
            return;
        }
        if look == annotation.look() {
            return;
        }
        if self.styling.is_none() {
            self.styling = Some(Styling {
                video: sheet.video.into(),
                frame: sheet.frame,
                before: project.key(sheet.video, sheet.frame),
            });
        }
        let mut drawings = project.shown(sheet.video, sheet.frame).to_vec();
        if let Some(changed) = drawings.iter_mut().find(|a| a.id() == name) {
            changed.set_look(look);
            project.set(sheet.video, sheet.frame, Some(drawings));
        }
        if !ui.input(|input| input.pointer.any_down()) {
            self.finish_styling(project);
        }
    }

    fn press(
        &mut self,
        painter: &Painter,
        sheet: &Sheet,
        project: &mut Project,
        pen: Pen,
        pos: Pos2,
        more: bool,
    ) -> Option<&'static str> {
        let was_writing = self.writing.is_some();
        self.finish_text(project);
        let point = sheet.to_unit(pos);
        let begin = |gesture, project: &Project| Active {
            gesture,
            pen,
            video: sheet.video.into(),
            frame: sheet.frame,
            before: project.key(sheet.video, sheet.frame),
        };
        let hit = |project: &Project, texts: bool| {
            let measure = sheet.measure(painter);
            let reach = REACH / sheet.scale().x;
            let shown = project.shown(sheet.video, sheet.frame).iter().rev();
            shown
                .filter(|a| !texts || matches!(a.shape, Shape::Text { .. }))
                .filter(|a| project.layer_opacity(a) > 0.0)
                .find(|a| {
                    if texts {
                        a.touches(sheet.to_media(pos), reach, sheet.media, &measure)
                    } else {
                        a.selectable_at(sheet.to_media(pos), reach, sheet.media, &measure)
                    }
                })
                .cloned()
        };
        match pen.tool {
            Tool::Select => {
                if let Some(original) = project.shown(sheet.video, sheet.frame).iter().find(|a| {
                    self.selected.len() == 1
                        && is_in(&self.selected, a)
                        && project.layer_opacity(a) > 0.0
                }) && let Some(gizmo) = Gizmo::new(original, sheet, painter)
                    && let Some(handle) = gizmo.hit(pos, sheet)
                {
                    if project.is_locked(original) {
                        return Some(tr("잠긴 주석입니다"));
                    }
                    self.active = Some(begin(
                        Gesture::Transform {
                            original: Box::new(original.clone()),
                            gizmo,
                            handle,
                            start: sheet.to_media(pos),
                        },
                        project,
                    ));
                    return None;
                }
                let hit = hit(project, false);
                let grouped = hit.as_ref().is_some_and(|a| is_in(&self.selected, a));
                match hit {
                    Some(hit) if more => {
                        if grouped {
                            self.selected.retain(|id| id != hit.id());
                        } else {
                            self.selected.push(hit.id().into());
                        }
                    }
                    // A lasso may begin on a drawing; only a selected one moves then.
                    Some(hit) if grouped || pen.select_style == SelectStyle::Box => {
                        let pressed = (self.selected.len() > 1).then(|| hit.id().to_owned());
                        if !grouped {
                            self.selected = vec![hit.id().into()];
                        }
                        if project.is_locked(&hit) {
                            return Some(tr("잠긴 주석입니다"));
                        }
                        self.active = Some(begin(Gesture::Move { last: pos, pressed }, project));
                    }
                    _ => {
                        let mut kept = std::mem::take(&mut self.selected);
                        if !more {
                            kept.clear();
                        }
                        self.selected = kept.clone();
                        let path = vec![pos];
                        self.active = Some(begin(Gesture::Around { path, kept }, project));
                    }
                }
            }
            Tool::Eraser => {
                self.active = Some(begin(Gesture::Erase { last: pos }, project));
                Self::erase(painter, sheet, project, &[pos], pen);
            }
            // The click that ends one text doesn't begin the next.
            Tool::Text if was_writing => {}
            Tool::Text => {
                let old = hit(project, true).filter(|a| !project.is_locked(a));
                if old.is_none()
                    && let Err(reason) = project.drawing_layer()
                {
                    return Some(reason);
                }
                let mut writing = Writing {
                    video: sheet.video.into(),
                    frame: sheet.frame,
                    at: point,
                    text: String::new(),
                    id: None,
                    color: pen.color,
                    size: (TEXT_SIZE * sheet.grow())
                        .max(EDITOR_TEXT_MIN / sheet.scale().x)
                        .min(144.0 * sheet.grow()),
                    focused: false,
                    style: TextStyle::default(),
                    back: Back {
                        on: false,
                        color: VIEWER,
                        opacity: 0.75,
                    },
                    editor_rect: Rect::NOTHING,
                    composing: false,
                };
                if let Some(old) = old
                    && let Some(existing) = Writing::existing(sheet, &old)
                {
                    writing = existing;
                }
                self.writing = Some(writing);
            }
            _ => {
                if let Err(reason) = project.drawing_layer() {
                    return Some(reason);
                }
                let points = vec![point];
                self.active = Some(begin(
                    Gesture::Draw {
                        from: point,
                        points,
                        pressures: vec![self.contact_pressure.unwrap_or(1.0)],
                    },
                    project,
                ));
            }
        }
        None
    }

    fn drag(&mut self, painter: &Painter, sheet: &Sheet, project: &mut Project, pos: Pos2) {
        let Some(active) = &mut self.active else {
            return;
        };
        match &mut active.gesture {
            Gesture::Draw {
                points, pressures, ..
            } => {
                let point = sheet.to_unit(pos);
                let pressure = self.contact_pressure.unwrap_or(1.0);
                if points.last() != Some(&point) {
                    points.push(point);
                    pressures.push(pressure);
                } else if let Some(last) = pressures.last_mut() {
                    *last = pressure;
                }
            }
            Gesture::Erase { last } => {
                if pos != *last {
                    let segment = pos - *last;
                    let count = (segment.length() / (active.pen.eraser_width / 4.0).max(1.0))
                        .ceil()
                        .clamp(1.0, 512.0) as usize;
                    let points: Vec<_> = (1..=count)
                        .map(|index| *last + segment * (index as f32 / count as f32))
                        .collect();
                    Self::erase(painter, sheet, project, &points, active.pen);
                    *last = pos;
                }
            }
            Gesture::Transform {
                original,
                gizmo,
                handle,
                start,
            } => {
                let at = sheet.to_media(pos);
                let delta = at - *start;
                let mut transformed = original.as_ref().clone();
                if delta.length_sq() > 0.00001 {
                    match handle {
                        Handle::Rotate => {
                            let center = gizmo.selection.center;
                            let angle = (at - center).angle() - (*start - center).angle();
                            transformed.turn(angle);
                        }
                        Handle::Resize(direction) => {
                            let relative = rotate(delta, -gizmo.selection.angle);
                            let ratios =
                                Vec2::splat(1.0) + relative * *direction / (gizmo.half * 2.0);
                            transformed.resize(
                                &gizmo.selection,
                                *direction,
                                ratios.max(Vec2::splat(0.01)),
                                sheet.media,
                            );
                        }
                    }
                }
                let (video, frame) = (active.video.as_path(), active.frame);
                if transformed == *original.as_ref() {
                    if project.key(video, frame) != active.before {
                        project.set(video, frame, active.before.clone());
                    }
                } else {
                    let mut drawings = project.shown(video, frame).to_vec();
                    if let Some(object) = drawings.iter_mut().find(|a| a.id() == original.id()) {
                        *object = transformed;
                        project.set(video, frame, Some(drawings));
                    }
                }
            }
            Gesture::Around { path, .. } => {
                let near = path.last().is_some_and(|last| last.distance(pos) < 2.0);
                if active.pen.select_style == SelectStyle::Box {
                    path.truncate(1);
                    path.push(pos);
                } else if !near {
                    path.push(pos);
                }
            }
            Gesture::Move { last, pressed } => {
                let by = (pos - *last) / sheet.image.size();
                *last = pos;
                if by == Vec2::ZERO {
                    return;
                }
                *pressed = None;
                let (video, frame) = (active.video.as_path(), active.frame);
                let mut drawings = project.shown(video, frame).to_vec();
                for moved in &mut drawings {
                    if is_in(&self.selected, moved) && !project.is_locked(moved) {
                        moved.translate(by);
                    }
                }
                project.set(video, frame, Some(drawings));
            }
        }
    }

    fn erase(painter: &Painter, sheet: &Sheet, project: &mut Project, points: &[Pos2], pen: Pen) {
        let measure = sheet.measure(painter);
        let reach = pen.eraser_width / (2.0 * sheet.scale().x);
        let points: Vec<_> = points.iter().map(|&pos| sheet.to_media(pos)).collect();
        let shown = project.shown(sheet.video, sheet.frame);
        let hits = |a: &Annotation| {
            !project.is_locked(a)
                && points
                    .iter()
                    .any(|&at| a.touches(at, reach, sheet.media, &measure))
        };
        let edited = match pen.eraser_style {
            EraserStyle::Object => shown
                .iter()
                .filter(|a| !hits(a))
                .cloned()
                .collect::<Vec<_>>(),
            EraserStyle::Pixels => {
                let mut edited = shown.to_vec();
                for annotation in &mut edited {
                    if !project.is_locked(annotation) {
                        annotation.erase_pixels(&points, reach, sheet.media, &measure);
                    }
                }
                edited
            }
        };
        if edited != shown {
            project.set(sheet.video, sheet.frame, Some(edited));
        }
    }

    /// Select what the box or lasso caught. The box shows it right away, the lasso at the end.
    fn select_around(&mut self, painter: &Painter, sheet: &Sheet, project: &Project, end: bool) {
        let Some(Active {
            gesture: Gesture::Around { path, kept },
            pen,
            ..
        }) = &self.active
        else {
            return;
        };
        let lasso = pen.select_style == SelectStyle::Lasso;
        if lasso && !end {
            return;
        }
        let area = Rect::from_points(path);
        let measure = sheet.measure(painter);
        let step = 2.0 / sheet.scale().x;
        let shown = project.shown(sheet.video, sheet.frame).iter();
        let mut selected = kept.clone();
        let mut select = |a: &Annotation| {
            if !is_in(kept, a) {
                selected.push(a.id().into());
            }
        };
        if area.size().max_elem() < CLICK {
            // A lasso that didn't move is a click on what is below it.
            let at = sheet.to_media(path[0]);
            let reach = REACH / sheet.scale().x;
            let mut shown = shown.rev().filter(|a| project.layer_opacity(a) > 0.0);
            if lasso
                && let Some(hit) = shown.find(|a| a.selectable_at(at, reach, sheet.media, &measure))
            {
                select(hit);
            }
        } else {
            let corners = [
                area.left_top(),
                area.right_top(),
                area.right_bottom(),
                area.left_bottom(),
            ];
            let outline = if lasso { path.as_slice() } else { &corners };
            let outline: Vec<_> = outline.iter().map(|&at| sheet.to_media(at)).collect();
            shown
                .filter(|a| project.layer_opacity(a) > 0.0 && !project.is_locked(a))
                .filter(|a| a.is_within(&outline, step, sheet.media, &measure))
                .for_each(select);
        }
        self.selected = selected;
    }

    fn release(
        &mut self,
        painter: &Painter,
        sheet: &Sheet,
        project: &mut Project,
        constrain: bool,
    ) -> bool {
        self.select_around(painter, sheet, project, true);
        let Some(active) = self.active.take() else {
            return false;
        };
        if let Gesture::Move {
            pressed: Some(id), ..
        } = &active.gesture
        {
            self.selected = vec![id.clone()];
        }
        let mut completed_shape = false;
        if let Some(shape) = active.shape(sheet, constrain)
            && let Ok(layer) = project.drawing_layer()
        {
            let width = active.pen.width * sheet.grow();
            let color = active.pen.color;
            let new = Annotation::new(new_id("n"), layer, &shape, color, width, sheet.grow())
                .styled(active.pen.style)
                .apply_pressure(active.pressures());
            completed_shape = active.pen.tool != Tool::Pencil;
            if completed_shape {
                self.selected = vec![new.id().into()];
            }
            add(project, &active.video, active.frame, new);
        }
        project.commit(&active.video, active.frame, active.before);
        completed_shape
    }

    fn write(&mut self, ui: &mut Ui, sheet: &Sheet, project: &mut Project) -> bool {
        let Some(writing) = &mut self.writing else {
            reveal(
                ui.ctx(),
                ui.id().with("annotation text").with("text reveal"),
                false,
            );
            return false;
        };
        let at = sheet.image.min + writing.at.to_vec2() * sheet.image.size();
        let id = ui.id().with("annotation text");
        let palette_open = ["text palette", "text back"]
            .iter()
            .any(|name| ui.memory(|memory| memory.is_popup_open(id.with(name))));
        let (cancel, done) = ui.input(|input| {
            let mut ime_used = writing.composing;
            for event in &input.events {
                match event {
                    Event::Ime(egui::ImeEvent::Preedit(text)) => {
                        writing.composing = !text.is_empty();
                        ime_used |= writing.composing;
                    }
                    Event::Ime(egui::ImeEvent::Commit(_)) => {
                        ime_used = true;
                        writing.composing = false;
                    }
                    Event::Ime(egui::ImeEvent::Disabled) => writing.composing = false,
                    _ => {}
                }
            }
            let enter = input.events.iter().any(|event| {
                matches!(event, Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if !modifiers.shift)
            });
            (input.key_pressed(Key::Escape) && !ime_used && !palette_open, enter && !ime_used)
        });
        let editor_focused = ui.memory(|memory| memory.has_focus(id));
        let (refocus, confirm) = text_toolbar(ui, sheet, writing, at, id);
        let mut font = sheet.font(writing.size);
        font.size = font.size.max(EDITOR_TEXT_MIN);
        let line_height = font.size * 1.24;
        let room = (ui.clip_rect().right() - at.x - TEXT_PADDING.x).max(1.0);
        let format = annotation_format(ui.ctx(), font.clone(), writing.color, writing.style);
        let content_width = writing
            .text
            .split('\n')
            .map(|line| {
                ui.painter()
                    .layout_job(egui::text::LayoutJob::single_section(
                        line.into(),
                        format.clone(),
                    ))
                    .size()
                    .x
            })
            .fold(0.0, f32::max);
        let edit_width = (TEXT_INSPECTOR_WIDTH - 2.0 * TEXT_PADDING.x)
            .max(content_width + font.size)
            .min(room);
        let mut layouter = |ui: &Ui, text: &str, _wrap: f32| {
            let mut format = format.clone();
            format.line_height = Some(line_height);
            let job = egui::text::LayoutJob::single_section(text.into(), format);
            ui.fonts(|fonts| fonts.layout_job(job))
        };
        let editor = egui::TextEdit::multiline(&mut writing.text)
            .return_key(Some(egui::KeyboardShortcut::new(
                egui::Modifiers::SHIFT,
                Key::Enter,
            )))
            .id(id)
            .frame(false)
            .margin(egui::Margin::ZERO)
            .desired_rows(1)
            .desired_width(edit_width)
            .hint_text(
                egui::RichText::new(tr("텍스트 입력"))
                    .font(font.clone())
                    .color(MUTED),
            )
            .layouter(&mut layouter);
        let area = Rect::from_min_size(at, vec2(edit_width, line_height));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let plate = ui.painter().add(egui::Shape::Noop);
        let output = editor.show(&mut child);
        if !writing.focused || refocus {
            output.response.request_focus();
            writing.focused = true;
        }
        let around = Rect::from_min_size(
            at,
            vec2(
                output.galley.size().x.max(edit_width).min(room),
                output.galley.size().y.max(line_height),
            ),
        );
        writing.editor_rect = around.expand2(TEXT_PADDING);
        let back = writing.back;
        ui.painter().set(
            plate,
            egui::Shape::Rect(egui::epaint::RectShape::new(
                writing.editor_rect,
                5,
                if back.on {
                    back.color.gamma_multiply(back.opacity)
                } else {
                    SELECTED
                },
                Stroke::new(1.1_f32, accent().gamma_multiply(0.57)),
                egui::StrokeKind::Inside,
            )),
        );
        if cancel {
            ui.memory_mut(|memory| memory.surrender_focus(id));
            self.writing = None;
            return false;
        } else if confirm || (done && editor_focused && !palette_open) {
            ui.memory_mut(|memory| memory.surrender_focus(id));
            self.finish_text(project);
            return true;
        }
        false
    }
}

/// What the button of a picker shows.
enum Face {
    Color(Color32),
    Back(Back),
}

/// A button that opens a panel next to it. True when the text should get the keyboard back.
fn picker(
    ui: &mut Ui,
    owner: egui::Id,
    popup: egui::Id,
    face: Face,
    name: &str,
    contents: impl FnOnce(&mut Ui),
) -> bool {
    let open = ui.memory(|memory| memory.is_popup_open(popup));
    let button = ui
        .add_sized(
            vec2(26.0, 28.0),
            egui::Button::new(" ").selected(open).frame(open),
        )
        .on_hover_text(name);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let center = button.rect.center();
    let painter = ui.painter();
    let height = match face {
        Face::Color(color) => {
            painter.circle_filled(center, 7.5, MUTED);
            painter.circle_filled(center, 5.5, color);
            270.0
        }
        Face::Back(back) => {
            let plate = Rect::from_center_size(center, vec2(15.0, 15.0));
            fill(painter, plate, 4, SELECTED);
            if back.on {
                fill(painter, plate.shrink(2.0), 2, back.color);
            } else {
                outline(painter, plate.shrink(2.0), 2, MUTED);
                let slash = [
                    plate.shrink(3.5).left_bottom(),
                    plate.shrink(3.5).right_top(),
                ];
                painter.line_segment(slash, Stroke::new(1.3_f32, MUTED));
            }
            380.0
        }
    };
    if button.clicked() {
        ui.memory_mut(|memory| {
            memory.toggle_popup(popup);
            if !open {
                memory.surrender_focus(owner);
            }
        });
    }
    let below = button.rect.bottom() + height <= ui.ctx().screen_rect().bottom();
    ui.scope(|ui| {
        crate::dialog::popup(ui);
        egui::popup_above_or_below_widget(
            ui,
            popup,
            &button,
            if below {
                egui::AboveOrBelow::Below
            } else {
                egui::AboveOrBelow::Above
            },
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                let fade = reveal(ui.ctx(), popup.with("reveal"), true);
                ui.set_opacity(0.66 + 0.34 * fade);
                contents(ui);
            },
        );
    });
    if !open && !button.clicked() {
        reveal(ui.ctx(), popup.with("reveal"), false);
    }
    open && button.clicked()
}

/// Choosing a colour is enough to switch it on.
fn back_menu(ui: &mut Ui, back: &mut Back, name: &str) {
    ui.set_width(224.0);
    controls::switch(ui, &mut back.on, name);
    ui.add_space(3.0);
    let (color, opacity) = (back.color, back.opacity);
    crate::palette::show(ui, &mut back.color);
    let mut percent = (back.opacity * 100.0).round() as u8;
    let before = percent;
    controls::amount(ui, &mut percent, 5..=100, tr("진하기"), "%");
    if percent != before {
        back.opacity = f32::from(percent) / 100.0;
    }
    back.on |= back.color != color || back.opacity != opacity;
}

fn toolbar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(RAISED)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(5)
        .inner_margin(egui::Margin::symmetric(5, 4))
        .shadow(egui::epaint::Shadow {
            offset: [1, 3],
            blur: 7,
            spread: 0,
            color: Color32::from_black_alpha(120),
        })
}

/// A sign and a short slider with its value.
fn short_slider(ui: &mut Ui, part: f32, value: String, name: &str, sign: Sign) -> Option<f32> {
    let (rect, _) = ui.allocate_exact_size(vec2(20.0, 28.0), Sense::hover());
    let center = rect.center();
    let painter = ui.painter();
    match sign {
        Sign::Width => {
            for (y, width) in [(-5.0, 1.0_f32), (-1.0, 2.0), (4.5, 3.5)] {
                let end = vec2(6.0, 0.0);
                let at = center + vec2(0.0, y);
                painter.line_segment([at - end, at + end], Stroke::new(width, TEXT));
            }
        }
        Sign::Opacity => {
            painter.circle_stroke(center, 5.5, Stroke::new(1.3_f32, TEXT));
            let half = (0..=12).map(|step| {
                let angle = (step as f32 / 12.0 - 0.5) * std::f32::consts::PI;
                center + Vec2::angled(angle) * 5.5
            });
            let half = egui::Shape::convex_polygon(half.collect(), TEXT, Stroke::NONE);
            painter.add(half);
        }
    }
    let moved = controls::slider(ui, 66.0, part, name);
    ui.add_sized(
        vec2(26.0, 28.0),
        egui::Label::new(egui::RichText::new(value).size(12.0).monospace()),
    )
    .on_hover_text(name);
    moved
}

#[derive(Clone, Copy)]
enum Sign {
    Width,
    Opacity,
}

/// True when the drawing should be deleted.
fn shape_toolbar(
    ui: &Ui,
    id: egui::Id,
    around: Rect,
    sheet: &Sheet,
    look: &mut Look,
    area: bool,
    enter: f32,
) -> bool {
    /// Above the handle that turns the drawing.
    const ABOVE: f32 = 36.0;
    const THICKEST: f32 = 48.0;
    let room = sheet.bounds.intersect(ui.ctx().screen_rect()).shrink(5.0);
    let size = vec2(if area { 326.0 } else { 298.0 }, TEXT_INSPECTOR_HEIGHT);
    let above = around.top() - ABOVE - size.y;
    let y = if above >= room.top() {
        above
    } else {
        around.bottom() + 14.0
    };
    let place = |at: f32, from: f32, to: f32| at.min(to).max(from);
    let corner = egui::pos2(
        place(
            around.center().x - size.x / 2.0,
            room.left(),
            room.right() - size.x,
        ),
        place(y, room.top(), room.bottom() - size.y),
    );
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(corner - vec2(0.0, (1.0 - enter) * 3.0))
        .movable(false)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            ui.set_opacity(0.65 + enter * 0.35);
            let contents = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                picker(
                    ui,
                    id,
                    id.with("color"),
                    Face::Color(look.color),
                    tr("선 색상"),
                    |ui| crate::palette::show(ui, &mut look.color),
                );
                if area {
                    picker(
                        ui,
                        id,
                        id.with("back"),
                        Face::Back(look.back),
                        tr("채우기"),
                        |ui| back_menu(ui, &mut look.back, tr("채우기")),
                    );
                }
                ui.separator();
                let width = look.width / sheet.grow();
                let part = (width - 1.0) / (THICKEST - 1.0);
                let text = format!("{width:.0}");
                if let Some(part) = short_slider(ui, part, text, tr("두께"), Sign::Width) {
                    look.width = (1.0 + part * (THICKEST - 1.0)).round() * sheet.grow();
                }
                let text = format!("{:.0}%", look.opacity * 100.0);
                let part = (look.opacity - 0.05) / 0.95;
                if let Some(part) = short_slider(ui, part, text, tr("불투명도"), Sign::Opacity)
                {
                    look.opacity = ((0.05 + part * 0.95) * 100.0).round() / 100.0;
                }
                ui.separator();
                let delete = ui
                    .add_sized(vec2(26.0, 28.0), egui::Button::new(" ").frame(false))
                    .on_hover_text(tr("삭제 · Delete"));
                delete.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("주석 삭제"))
                });
                let lit = delete.hovered() || delete.has_focus();
                let ink = Stroke::new(1.3_f32, if lit { ROSE } else { TEXT });
                let at = |x: f32, y: f32| delete.rect.center() + vec2(x, y);
                for points in [
                    vec![at(-5.5, -4.0), at(5.5, -4.0)],
                    vec![at(-2.0, -4.0), at(-2.0, -6.5), at(2.0, -6.5), at(2.0, -4.0)],
                    vec![at(-4.2, -4.0), at(-3.5, 6.0), at(3.5, 6.0), at(4.2, -4.0)],
                ] {
                    ui.painter().add(egui::Shape::line(points, ink));
                }
                delete.clicked()
            };
            toolbar_frame()
                .show(ui, |ui| ui.horizontal(contents).inner)
                .inner
        })
        .inner
}

fn text_toolbar(
    ui: &Ui,
    sheet: &Sheet,
    writing: &mut Writing,
    anchor: Pos2,
    id: egui::Id,
) -> (bool, bool) {
    let screen = ui.ctx().screen_rect();
    let size = vec2(TEXT_INSPECTOR_WIDTH, TEXT_INSPECTOR_HEIGHT);
    let area_id = id.with("format");
    let enter = reveal(ui.ctx(), id.with("text reveal"), true);
    let x = (anchor.x - TEXT_PADDING.x).clamp(
        screen.left() + 4.0,
        (screen.right() - size.x - 4.0).max(screen.left() + 4.0),
    );
    let above = anchor.y - size.y - TEXT_PADDING.y - 7.0;
    let below = anchor.y + writing.editor_rect.height().max(20.0) + 12.0;
    let y = if above < screen.top() + 5.0 {
        below
    } else {
        above
    };
    let y = y.clamp(
        screen.top() + 5.0,
        (screen.bottom() - size.y - 5.0).max(screen.top() + 5.0),
    );
    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(x, y - (1.0 - enter) * 3.0))
        .movable(false)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            ui.set_opacity(0.65 + enter * 0.35);
            toolbar_frame()
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let mut refocus = false;
                    let mut confirm = false;
                    ui.horizontal(|ui| {
                        let smaller = ui
                            .add_sized(
                                vec2(26.0, 28.0),
                                egui::Button::new(egui::RichText::new("A↓").size(14.0))
                                    .frame(false),
                            )
                            .on_hover_text(tr("글자 작게"));
                        let current_size = writing.size / sheet.grow();
                        ui.add_sized(
                            vec2(25.0, 28.0),
                            egui::Label::new(
                                egui::RichText::new(format!("{current_size:.0}"))
                                    .size(13.0)
                                    .monospace()
                                    .strong(),
                            ),
                        )
                        .on_hover_text(tr("글자 크기"));
                        let larger = ui
                            .add_sized(
                                vec2(26.0, 28.0),
                                egui::Button::new(egui::RichText::new("A↑").size(14.0))
                                    .frame(false),
                            )
                            .on_hover_text(tr("글자 크게"));
                        if smaller.clicked() || larger.clicked() {
                            let delta = if larger.clicked() { 2.0 } else { -2.0 };
                            writing.size = (current_size + delta).clamp(8.0, 144.0) * sheet.grow();
                            refocus = true;
                        }
                        ui.separator();
                        for (label, value, help) in [
                            (
                                egui::RichText::new("B").size(15.0).strong(),
                                &mut writing.style.bold,
                                tr("굵게"),
                            ),
                            (
                                egui::RichText::new("I").size(15.0).italics(),
                                &mut writing.style.italic,
                                tr("기울임"),
                            ),
                        ] {
                            if ui
                                .add_sized(
                                    vec2(24.0, 28.0),
                                    egui::Button::new(label).selected(*value).frame(*value),
                                )
                                .on_hover_text(help)
                                .clicked()
                            {
                                *value = !*value;
                                refocus = true;
                            }
                        }
                        refocus |= picker(
                            ui,
                            id,
                            id.with("text palette"),
                            Face::Color(writing.color),
                            tr("글자 색상"),
                            |ui| crate::palette::show(ui, &mut writing.color),
                        );
                        refocus |= picker(
                            ui,
                            id,
                            id.with("text back"),
                            Face::Back(writing.back),
                            tr("텍스트 배경"),
                            |ui| back_menu(ui, &mut writing.back, tr("배경 넣기")),
                        );

                        let done = ui
                            .add_sized(vec2(32.0, 28.0), egui::Button::new(" ").frame(false))
                            .on_hover_text(tr("완료 · Enter"));
                        done.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                tr("텍스트 편집 완료"),
                            )
                        });
                        let center = done.rect.center();
                        let face = if done.hovered() || done.has_focus() {
                            STRONG
                        } else {
                            accent()
                        };
                        fill(ui.painter(), done.rect, 4, face);
                        outline(ui.painter(), done.rect, 4, VIEWER);
                        ui.painter().add(egui::Shape::line(
                            vec![
                                center + vec2(-5.0, 0.0),
                                center + vec2(-1.5, 3.5),
                                center + vec2(5.5, -3.5),
                            ],
                            Stroke::new(1.6_f32, VIEWER),
                        ));
                        confirm = done.clicked();
                    });
                    if confirm {
                        ui.memory_mut(|memory| memory.close_popup());
                    }
                    (refocus, confirm)
                })
                .inner
        })
        .inner
}

impl Active {
    fn pressures(&self) -> &[f32] {
        match &self.gesture {
            Gesture::Draw { pressures, .. } => pressures,
            _ => &[],
        }
    }

    fn shape(&self, sheet: &Sheet, constrain: bool) -> Option<Shape> {
        let Gesture::Draw { from, points, .. } = &self.gesture else {
            return None;
        };
        let (from, to) = (*from, *points.last()?);
        // A click without a movement leaves a dot with the pencil and nothing with the others.
        if self.pen.tool != Tool::Pencil && from.distance(to) < 0.002 {
            return None;
        }
        Some(match self.pen.tool {
            Tool::Pencil => Shape::Stroke(points.clone()),
            Tool::Line => Shape::Line(from, to),
            Tool::Arrow => Shape::Arrow(from, to),
            Tool::Rect | Tool::Circle => {
                let end = if constrain {
                    let delta = (to - from) * sheet.media;
                    let side = delta.abs().max_elem();
                    from + vec2(side.copysign(delta.x), side.copysign(delta.y)) / sheet.media
                } else {
                    to
                };
                let area = Rect::from_two_pos(from, end);
                if self.pen.tool == Tool::Rect {
                    Shape::Rect(area.min, area.size())
                } else {
                    Shape::Circle(area.center(), area.size() / 2.0)
                }
            }
            Tool::Select | Tool::Eraser | Tool::Text => return None,
        })
    }
}

fn has_line(shape: &Shape) -> bool {
    !matches!(
        shape,
        Shape::Text { .. } | Shape::Image(..) | Shape::Unknown
    )
}

fn has_area(shape: &Shape) -> bool {
    matches!(shape, Shape::Rect(..) | Shape::Circle(..))
}

/// A drawing on a frame without its own key starts a new one: what was held ends there.
fn is_in(selected: &[String], annotation: &Annotation) -> bool {
    selected.iter().any(|id| id == annotation.id())
}

fn paint_around(painter: &Painter, path: &[Pos2], style: SelectStyle) {
    let area = Rect::from_points(path);
    if area.size().max_elem() < CLICK {
        return;
    }
    let (under, ink) = (Color32::from_black_alpha(130), accent());
    match style {
        SelectStyle::Box => {
            fill(painter, area, 0, accent().gamma_multiply(0.14));
            outline(painter, area.expand(1.0), 0, under);
            outline(painter, area, 0, ink);
        }
        SelectStyle::Lasso => {
            let closing = [path[path.len() - 1], path[0]];
            painter.line_segment(closing, Stroke::new(3.0_f32, under));
            painter.add(egui::Shape::line(
                path.to_vec(),
                Stroke::new(3.4_f32, under),
            ));
            painter.add(egui::Shape::line(path.to_vec(), Stroke::new(1.5_f32, ink)));
            let dash = Stroke::new(1.2_f32, ink);
            painter.extend(egui::Shape::dashed_line(&closing, dash, 5.0, 4.0));
        }
    }
}

fn add(project: &mut Project, video: &Path, frame: u32, new: Annotation) {
    let mut drawings = project.key(video, frame).unwrap_or_default();
    drawings.push(new);
    project.set(video, frame, Some(drawings));
}

#[cfg(test)]
mod pressure_tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn pressure_ribbon_has_continuous_antialiased_edges() {
        for scale in [1., 1.25, 2.] {
            let mut out = Vec::new();
            let points = [pos2(0., 0.), pos2(6., 3.), pos2(6., 3.), pos2(12., -1.)];
            pressure_path(
                &mut out,
                &points,
                &[0.1, 1., 1., 0.6],
                4.,
                Color32::WHITE,
                scale,
            );
            let [egui::Shape::Mesh(m)] = out.as_slice() else {
                panic!("expected a single ribbon")
            };
            assert!(m.is_valid() && m.vertices.iter().all(|v| v.pos.is_finite()));
            let edge = &m.vertices[..4];
            assert_eq!(edge[0].color.a(), 0);
            assert_eq!(edge[3].color.a(), 0);
            assert!((1..255).contains(&edge[1].color.a()));
            assert!((edge[0].pos.distance(edge[1].pos) * scale - 1.25).abs() < 0.01);
            assert!(m.vertices.iter().any(|v| v.color == Color32::WHITE));
        }
    }
}
