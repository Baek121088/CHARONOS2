//! One drawn object. Positions are 0..1 of the video, sizes are in video pixels, exactly as in the
//! project files of the C++ version. The file's own JSON object is kept, so fields that this
//! version doesn't know survive.

use crate::visual::VIEWER;
use eframe::egui::{Color32, Pos2, Rect, Vec2, pos2, vec2};
use serde_json::{Map, Value, json};

/// Measures one line of text at a font size, in the same unit.
pub type Measure<'a> = dyn Fn(&str, f32, TextStyle) -> f32 + 'a;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Stroke(Vec<Pos2>),
    Line(Pos2, Pos2),
    Arrow(Pos2, Pos2),
    Rect(Pos2, Vec2),
    Circle(Pos2, Vec2),
    Text { at: Pos2, text: String, size: f32 },
    Image(Pos2, Vec2),
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Annotation {
    json: Map<String, Value>,
    pub shape: Shape,
    pub color: Color32,
    /// Fill of a shape or the plate behind a text.
    pub fill: Option<Color32>,
    pub width: f32,
    pub opacity: f32,
    pub locked: bool,
    moved: Vec2,
    scale: f32,
    angle: f32,
    stretch: Vec2,
    cuts: Vec<[f32; 4]>,
    pressure: Vec<f32>,
}

impl PartialEq for Annotation {
    fn eq(&self, other: &Self) -> bool {
        self.json == other.json
    }
}

/// What there is to paint, in video pixels.
pub enum Part {
    Path(Vec<Pos2>, bool),
    Solid(Vec<Pos2>),
    Text {
        at: Pos2,
        line: String,
        size: f32,
        angle: f32,
        stretch: Vec2,
        style: TextStyle,
    },
}

pub struct Selection {
    pub center: Pos2,
    pub half: Vec2,
    pub angle: f32,
}

pub fn rotate(vector: Vec2, angle: f32) -> Vec2 {
    let (sin, cos) = angle.sin_cos();
    vec2(
        vector.x * cos - vector.y * sin,
        vector.x * sin + vector.y * cos,
    )
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PenStyle {
    #[default]
    Pencil,
    Solid,
    Highlighter,
}

impl PenStyle {
    pub const OPTIONS: [(Self, &'static str); 3] = [
        (Self::Pencil, "연필"),
        (Self::Solid, "펜"),
        (Self::Highlighter, "형광펜"),
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Pencil => "pencil",
            Self::Solid => "pen",
            Self::Highlighter => "highlighter",
        }
    }
}

pub fn hex(color: Color32) -> String {
    let [r, g, b, _] = color.to_array();
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn number(json: &Map<String, Value>, key: &str, fallback: f32) -> f32 {
    let value = json.get(key).and_then(Value::as_f64);
    value
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
        .unwrap_or(fallback)
}

fn point(json: &Map<String, Value>, x: &str, y: &str) -> Pos2 {
    pos2(number(json, x, 0.0), number(json, y, 0.0))
}

fn text<'a>(json: &'a Map<String, Value>, key: &str) -> &'a str {
    json.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `#rrggbb` or `#aarrggbb`, as Qt writes them.
pub fn color(name: &str) -> Option<Color32> {
    let digits = name.strip_prefix('#')?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    let [a, r, g, b] = value.to_be_bytes();
    match digits.len() {
        6 => Some(Color32::from_rgb(r, g, b)),
        8 => Some(Color32::from_rgba_unmultiplied(r, g, b, a)),
        _ => None,
    }
}

/// The colour behind a text or inside a shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Back {
    pub on: bool,
    pub color: Color32,
    pub opacity: f32,
}

/// What the small editor of a drawing changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub color: Color32,
    /// Of the line, in video pixels.
    pub width: f32,
    pub opacity: f32,
    pub back: Back,
}

impl Annotation {
    pub fn parse(value: &Value) -> Option<Self> {
        let json = value.as_object()?.clone();
        let shape = match text(&json, "type") {
            "stroke" => {
                let points = json.get("points").and_then(Value::as_array);
                let points = points.into_iter().flatten().filter_map(Value::as_object);
                Shape::Stroke(points.map(|p| point(p, "x", "y")).collect())
            }
            "line" => Shape::Line(point(&json, "x1", "y1"), point(&json, "x2", "y2")),
            "arrow" => Shape::Arrow(point(&json, "x1", "y1"), point(&json, "x2", "y2")),
            "rect" => Shape::Rect(point(&json, "x", "y"), point(&json, "w", "h").to_vec2()),
            "circle" => Shape::Circle(point(&json, "cx", "cy"), point(&json, "rx", "ry").to_vec2()),
            "text" => Shape::Text {
                at: point(&json, "x", "y"),
                text: text(&json, "text").into(),
                size: number(&json, "fontSize", 28.0),
            },
            "image" => {
                let size = point(&json, "w", "h").to_vec2();
                let or = |v: f32| if v == 0.0 { 0.25 } else { v };
                Shape::Image(point(&json, "x", "y"), vec2(or(size.x), or(size.y)))
            }
            _ => Shape::Unknown,
        };
        let pen = match text(&json, "penStyle") {
            _ if !matches!(shape, Shape::Stroke(_)) => (1.0, 1.0),
            "highlighter" => (2.0, 0.35),
            "pen" => (1.0, 1.0),
            _ => (1.0, 0.8),
        };
        let fill = json
            .get("useBg")
            .and_then(Value::as_bool)
            .filter(|on| *on)
            .and_then(|_| color(text(&json, "bgColor")))
            .map(|fill| fill.gamma_multiply(number(&json, "bgOpacity", 1.0).clamp(0.0, 1.0)));
        let empty = Map::new();
        let transform = json.get("transform").and_then(Value::as_object);
        let transform = transform.unwrap_or(&empty);
        let stretch = |key| number(transform, key, 1.0).clamp(0.001, 1000.0);
        Some(Self {
            color: color(text(&json, "color")).unwrap_or(Color32::from_rgb(17, 17, 17)),
            fill,
            width: number(&json, "size", 2.0).max(0.1) * pen.0,
            opacity: number(&json, "opacity", 1.0).clamp(0.0, 1.0) * pen.1,
            locked: json.get("locked").and_then(Value::as_bool) == Some(true),
            moved: point(transform, "tx", "ty").to_vec2(),
            scale: number(transform, "scale", 1.0),
            angle: number(transform, "angle", 0.0),
            stretch: vec2(stretch("stretchX"), stretch("stretchY")),
            cuts: json
                .get("charonosCuts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(4096)
                .filter_map(|value| {
                    let p = |i| -> Option<f32> {
                        let part = value.get(i)?.as_f64()? as f32;
                        part.is_finite().then_some(part)
                    };
                    let parts = [p(0_usize)?, p(1)?, p(2)?, p(3)?];
                    (parts[2] > 0.0 && parts[3] > 0.0).then_some(parts)
                })
                .collect(),
            pressure: json
                .get("charonosPressure")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|part| part.as_f64().unwrap_or(1.0).clamp(0.05, 1.0) as f32)
                .collect(),
            shape,
            json,
        })
    }

    /// `head` enlarges the head of an arrow, which would be tiny on a large video.
    pub fn new(
        id: String,
        layer: &str,
        shape: &Shape,
        color: Color32,
        width: f32,
        head: f32,
    ) -> Self {
        let scale = if matches!(shape, Shape::Arrow(..)) {
            head
        } else {
            1.0
        };
        let mut json = json!({
            "id": id,
            "layer": layer,
            "color": hex(color),
            "size": f64::from(width),
            "opacity": 1.0,
            "penStyle": "pencil",
            "transform": {"tx": 0.0, "ty": 0.0, "scale": scale, "stretchX": 1.0, "stretchY": 1.0},
        });
        let fields = match shape {
            Shape::Stroke(points) => {
                let points = points.iter().map(|p| json!({"x": p.x, "y": p.y}));
                json!({"type": "stroke", "points": points.collect::<Vec<_>>()})
            }
            Shape::Line(a, b) => {
                json!({"type": "line", "x1": a.x, "y1": a.y, "x2": b.x, "y2": b.y})
            }
            // The head has a fixed size in video pixels that only the scale changes.
            Shape::Arrow(a, b) => {
                let [a, b] = [a, b].map(|p| (p.to_vec2() / head).to_pos2());
                json!({"type": "arrow", "x1": a.x, "y1": a.y, "x2": b.x, "y2": b.y})
            }
            Shape::Rect(at, size) => {
                json!({"type": "rect", "x": at.x, "y": at.y, "w": size.x, "h": size.y})
            }
            Shape::Circle(at, radius) => {
                json!({"type": "circle", "cx": at.x, "cy": at.y, "rx": radius.x, "ry": radius.y})
            }
            Shape::Text { at, text, size } => json!({
                "type": "text", "x": at.x, "y": at.y, "text": text, "fontSize": size,
                "fontFamily": "Malgun Gothic", "bold": false, "italic": false,
                "useBg": false, "bgColor": null, "bgOpacity": 1.0,
            }),
            Shape::Image(..) | Shape::Unknown => json!({}),
        };
        if let (Some(json), Value::Object(fields)) = (json.as_object_mut(), fields) {
            json.extend(fields);
        }
        Self::parse(&json).expect("an object")
    }

    pub fn to_json(&self) -> Value {
        Value::Object(self.json.clone())
    }

    pub fn id(&self) -> &str {
        text(&self.json, "id")
    }

    pub fn duplicate(&self, id: String) -> Self {
        let mut copy = self.clone();
        copy.json.insert("id".into(), json!(id));
        copy
    }

    pub fn layer(&self) -> &str {
        text(&self.json, "layer")
    }

    /// Move by a part of the video's size.
    pub fn translate(&mut self, by: Vec2) {
        self.moved += by;
        let transform = self.json.entry("transform").or_insert_with(|| json!({}));
        if !transform.is_object() {
            *transform = json!({});
        }
        transform["tx"] = json!(self.moved.x);
        transform["ty"] = json!(self.moved.y);
    }

    pub fn styled(mut self, style: PenStyle) -> Self {
        if matches!(self.shape, Shape::Stroke(_)) {
            self.json.insert("penStyle".into(), json!(style.key()));
            return Self::parse(&self.to_json()).expect("a stroke");
        }
        self
    }

    pub fn selection(&self, media: Vec2, measure: &Measure) -> Option<Selection> {
        let bounds = self.plain_bounds(media, measure);
        bounds.is_finite().then(|| Selection {
            center: bounds.center(),
            half: bounds.size() * self.stretch / 2.0,
            angle: self.angle,
        })
    }

    pub fn turn(&mut self, delta: f32) {
        self.angle = (self.angle + delta + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        if !self.json.get("transform").is_some_and(Value::is_object) {
            self.json.insert("transform".into(), json!({}));
        }
        self.json.get_mut("transform").expect("transform")["angle"] = json!(self.angle);
    }

    pub fn resize(&mut self, selection: &Selection, direction: Vec2, ratios: Vec2, media: Vec2) {
        let next = (self.stretch * ratios).clamp(Vec2::splat(0.001), Vec2::splat(1000.0));
        let displacement = (next / self.stretch - Vec2::splat(1.0)) * direction * selection.half;
        self.translate(rotate(displacement, selection.angle) / media);
        self.stretch = next;
        let transform = self.json.get_mut("transform").expect("transform");
        transform["stretchX"] = json!(next.x);
        transform["stretchY"] = json!(next.y);
    }

    pub fn apply_pressure(mut self, pressures: &[f32]) -> Self {
        if pressures.iter().any(|&pressure| pressure < 1.0) {
            self.pressure = pressures.to_vec();
            self.json
                .insert("charonosPressure".into(), json!(pressures));
        }
        self
    }

    pub fn pressure(&self) -> &[f32] {
        &self.pressure
    }

    pub fn erase_pixels(&mut self, points: &[Pos2], radius: f32, media: Vec2, measure: &Measure) {
        let Some(selection) = self.selection(media, measure) else {
            return;
        };
        let extent = Vec2::splat(radius) / self.stretch;
        let start = self.cuts.len();
        for &at in points {
            if self.cuts.len() >= 4096 {
                break;
            }
            if !self.touches(at, radius, media, measure) {
                continue;
            }
            let local = rotate(at - selection.center, -self.angle) / self.stretch;
            if self.cuts.last().is_some_and(|last| {
                let delta = (vec2(last[0], last[1]) - local) / extent;
                delta.length_sq() < 0.02 && (last[2] - extent.x).abs() < 0.001
            }) {
                continue;
            }
            self.cuts.push([local.x, local.y, extent.x, extent.y]);
        }
        if start != self.cuts.len() {
            self.json.insert("charonosCuts".into(), json!(self.cuts));
        }
    }

    pub fn cutouts(&self, media: Vec2, measure: &Measure) -> impl Iterator<Item = [Pos2; 24]> + '_ {
        let center = self.plain_bounds(media, measure).center();
        self.cuts.iter().map(move |&[x, y, rx, ry]| {
            std::array::from_fn(|index| {
                let unit = Vec2::angled(index as f32 * std::f32::consts::TAU / 24.0);
                center
                    + rotate(
                        (vec2(x, y) + unit * vec2(rx, ry)) * self.stretch,
                        self.angle,
                    )
            })
        })
    }

    pub fn has_cutouts(&self) -> bool {
        !self.cuts.is_empty()
    }

    pub fn text_style(&self) -> TextStyle {
        TextStyle {
            bold: self
                .json
                .get("bold")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            italic: self
                .json
                .get("italic")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    pub fn look(&self) -> Look {
        let area = matches!(self.shape, Shape::Rect(..) | Shape::Circle(..));
        let saved = color(text(&self.json, "bgColor"));
        let usual = if area { self.color } else { VIEWER };
        let strength = if area { 0.35 } else { 0.75 };
        let known = number(&self.json, "bgOpacity", strength).clamp(0.0, 1.0);
        Look {
            color: self.color,
            width: number(&self.json, "size", 2.0),
            opacity: number(&self.json, "opacity", 1.0).clamp(0.0, 1.0),
            back: Back {
                on: self.json.get("useBg").and_then(Value::as_bool) == Some(true)
                    && saved.is_some(),
                color: saved.unwrap_or(usual).to_opaque(),
                opacity: if saved.is_some() { known } else { strength },
            },
        }
    }

    /// Only what differs is written, so the rest of the file stays as it was.
    pub fn set_look(&mut self, new: Look) {
        let old = self.look();
        if new == old {
            return;
        }
        let mut write = |key: &str, value: Value| _ = self.json.insert(key.into(), value);
        if new.color != old.color {
            write("color", json!(hex(new.color)));
        }
        if new.width != old.width {
            write("size", json!(new.width));
        }
        if new.opacity != old.opacity {
            write("opacity", json!(new.opacity));
        }
        if new.back != old.back {
            write("useBg", json!(new.back.on));
            write("bgColor", json!(hex(new.back.color)));
            write("bgOpacity", json!(new.back.opacity));
        }
        *self = Self::parse(&self.to_json()).expect("an object");
    }

    pub fn set_text(&mut self, new: &str, size_in_media: f32, color: Color32, style: TextStyle) {
        let previous = self.text_style();
        if let Shape::Text { text, size, .. } = &mut self.shape {
            if text != new {
                *text = new.into();
                self.json.insert("text".into(), json!(new));
            }
            if (*size * self.scale - size_in_media).abs() > 0.001 && self.scale > 0.0 {
                *size = size_in_media / self.scale;
                self.json.insert("fontSize".into(), json!(*size));
            }
            if self.color != color {
                self.color = color;
                self.json.insert("color".into(), json!(hex(color)));
            }
            if previous.bold != style.bold {
                self.json.insert("bold".into(), json!(style.bold));
            }
            if previous.italic != style.italic {
                self.json.insert("italic".into(), json!(style.italic));
            }
        }
    }

    /// Before stretching and turning, which happen around the middle of the object.
    fn place(&self, point: Pos2, media: Vec2) -> Pos2 {
        ((point.to_vec2() * self.scale + self.moved) * media).to_pos2()
    }

    pub fn text_origin(&self, media: Vec2) -> Option<(Pos2, f32)> {
        match &self.shape {
            Shape::Text { at, size, .. } => Some((self.place(*at, media), size * self.scale)),
            _ => None,
        }
    }

    fn plain_bounds(&self, media: Vec2, measure: &Measure) -> Rect {
        let area = |at: Pos2, size: Vec2| {
            let from = self.place(at, media);
            Rect::from_two_pos(from, from + size * self.scale * media)
        };
        match &self.shape {
            Shape::Stroke(points) => {
                let points: Vec<_> = points.iter().map(|p| self.place(*p, media)).collect();
                Rect::from_points(&points)
            }
            Shape::Line(a, b) | Shape::Arrow(a, b) => {
                Rect::from_two_pos(self.place(*a, media), self.place(*b, media))
            }
            Shape::Rect(at, size) | Shape::Image(at, size) => area(*at, *size),
            Shape::Circle(at, radius) => {
                let radius = (*radius * self.scale * media).abs();
                Rect::from_center_size(self.place(*at, media), radius * 2.0)
            }
            Shape::Text { at, text, size } => {
                let size = size * self.scale;
                let lines = text.split('\n');
                let style = self.text_style();
                let width = lines.clone().map(|line| measure(line, size, style));
                let extent = vec2(width.fold(0.0, f32::max), size * 1.2 * lines.count() as f32);
                Rect::from_min_size(self.place(*at, media), extent)
            }
            Shape::Unknown => Rect::NOTHING,
        }
    }

    pub fn parts(&self, media: Vec2, measure: &Measure) -> Vec<Part> {
        let bounds = self.plain_bounds(media, measure);
        if !bounds.is_finite() {
            return Vec::new();
        }
        let center = bounds.center();
        let put = |point: Pos2| center + rotate((point - center) * self.stretch, self.angle);
        let corners = |rect: Rect| {
            let points = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
            ];
            points.map(put).to_vec()
        };
        let outlined = |points: Vec<Pos2>| {
            let mut parts = Vec::new();
            if self.fill.is_some() {
                parts.push(Part::Solid(points.clone()));
            }
            parts.push(Part::Path(points, true));
            parts
        };
        match &self.shape {
            Shape::Stroke(points) => {
                let points = points.iter().map(|p| put(self.place(*p, media))).collect();
                vec![Part::Path(
                    if self.pressure.is_empty() {
                        smooth(points)
                    } else {
                        points
                    },
                    false,
                )]
            }
            Shape::Line(a, b) => {
                let ends = [a, b].map(|p| put(self.place(*p, media)));
                vec![Part::Path(ends.to_vec(), false)]
            }
            Shape::Arrow(a, b) => {
                let [from, to] = [a, b].map(|p| self.place(*p, media));
                let length = 15.0 * self.scale + self.width * 1.2;
                let angle = (to - from).angle();
                let side = |turn: f32| to - Vec2::angled(angle + turn) * length;
                let half = std::f32::consts::FRAC_PI_6;
                // The shaft ends inside the head, whose tip would be blunt otherwise.
                let neck = to - Vec2::angled(angle) * length.min((to - from).length()) * 0.5;
                vec![
                    Part::Path(vec![put(from), put(neck)], false),
                    Part::Solid(vec![put(to), put(side(-half)), put(side(half))]),
                ]
            }
            Shape::Rect(..) => outlined(corners(bounds)),
            Shape::Image(..) => vec![Part::Path(corners(bounds), true)],
            Shape::Circle(..) => {
                let radius = bounds.size() / 2.0;
                // Bound the chord error as a transformed ellipse grows.
                let segments = ((radius * self.stretch.abs()).max_elem().sqrt() * 10.)
                    .ceil()
                    .clamp(96., 1024.) as usize;
                let step = std::f32::consts::TAU / segments as f32;
                let around = (0..segments).map(|i| center + Vec2::angled(i as f32 * step) * radius);
                outlined(around.map(put).collect())
            }
            Shape::Text { text, size, .. } => {
                let size = size * self.scale;
                let mut parts = Vec::new();
                if self.fill.is_some() {
                    let around = vec2((size * 0.28).max(8.0 * self.scale), size * 0.1);
                    parts.push(Part::Solid(corners(bounds.expand2(around))));
                }
                parts.extend(text.split('\n').enumerate().map(|(row, line)| {
                    let at = bounds.min + vec2(0.0, row as f32 * size * 1.2);
                    Part::Text {
                        at: put(at),
                        line: line.into(),
                        size,
                        angle: self.angle,
                        stretch: self.stretch,
                        style: self.text_style(),
                    }
                }));
                parts
            }
            Shape::Unknown => Vec::new(),
        }
    }

    /// Corners of the box around it, for showing a selection.
    pub fn frame(&self, media: Vec2, measure: &Measure) -> Rect {
        let mut around = Rect::NOTHING;
        for part in self.parts(media, measure) {
            match part {
                Part::Path(points, _) | Part::Solid(points) => {
                    points.into_iter().for_each(|p| around.extend_with(p));
                }
                Part::Text {
                    at,
                    line,
                    size,
                    angle,
                    stretch,
                    style,
                } => {
                    let end = vec2(measure(&line, size, style), size * 1.2) * stretch;
                    for corner in [Vec2::ZERO, vec2(end.x, 0.0), vec2(0.0, end.y), end] {
                        let (sin, cos) = angle.sin_cos();
                        around.extend_with(
                            at + vec2(
                                corner.x * cos - corner.y * sin,
                                corner.x * sin + corner.y * cos,
                            ),
                        );
                    }
                }
            }
        }
        around.expand(self.width / 2.0)
    }

    pub fn selectable_at(&self, at: Pos2, reach: f32, media: Vec2, measure: &Measure) -> bool {
        let Some(selection) = self.selection(media, measure) else {
            return false;
        };
        let local = rotate(at - selection.center, -selection.angle);
        match self.shape {
            Shape::Rect(..) | Shape::Image(..) => {
                let distance = local.abs() - selection.half;
                distance.x <= reach && distance.y <= reach
            }
            Shape::Circle(..) => (local / (selection.half + Vec2::splat(reach))).length_sq() <= 1.0,
            _ => self.touches(at, reach, media, measure),
        }
    }

    /// Whether something visible of it is within `reach` of the point. All in video pixels.
    pub fn touches(&self, at: Pos2, reach: f32, media: Vec2, measure: &Measure) -> bool {
        if matches!(self.shape, Shape::Text { .. } | Shape::Image(..)) {
            return self.frame(media, measure).expand(reach).contains(at);
        }
        let reach = reach + self.width / 2.0;
        self.parts(media, measure).iter().any(|part| match part {
            Part::Path(points, closed) => {
                let last = if *closed {
                    points.last().zip(points.first())
                } else {
                    None
                };
                points.len() == 1 && points[0].distance(at) <= reach
                    || points
                        .iter()
                        .zip(points.iter().skip(1))
                        .chain(last)
                        .any(|(a, b)| distance(at, *a, *b) <= reach)
            }
            Part::Solid(points) => inside(at, points),
            Part::Text { .. } => false,
        })
    }
}

impl Annotation {
    /// Whether something visible of it lies in a closed outline. All in video pixels.
    pub fn is_within(&self, outline: &[Pos2], step: f32, media: Vec2, measure: &Measure) -> bool {
        let area = Rect::from_points(outline);
        if outline.len() < 3 || !area.intersects(self.frame(media, measure)) {
            return false;
        }
        let cuts: Vec<_> = self.cutouts(media, measure).collect();
        let caught = |at: Pos2| {
            area.contains(at) && inside(at, outline) && !cuts.iter().any(|cut| inside(at, cut))
        };
        let along = |points: &[Pos2], closed: bool| {
            let last = if closed {
                points.last().zip(points.first())
            } else {
                None
            };
            points.iter().any(|&at| caught(at))
                || points
                    .iter()
                    .zip(points.iter().skip(1))
                    .chain(last)
                    .any(|(&a, &b)| {
                        let count = (a.distance(b) / step.max(0.1)).ceil().clamp(1.0, 4096.0);
                        (1..count as usize).any(|index| caught(a.lerp(b, index as f32 / count)))
                    })
        };
        // The outline may also lie completely in something solid.
        let solid = |points: &[Pos2]| {
            along(points, true)
                || outline
                    .iter()
                    .any(|&at| inside(at, points) && !cuts.iter().any(|cut| inside(at, cut)))
        };
        if matches!(self.shape, Shape::Text { .. } | Shape::Image(..)) {
            return self.selection(media, measure).is_some_and(|selection| {
                let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
                solid(&corners.map(|(x, y)| {
                    selection.center + rotate(vec2(x, y) * selection.half, selection.angle)
                }))
            });
        }
        let parts = self.parts(media, measure);
        parts.iter().any(|part| match part {
            Part::Path(points, closed) => along(points, *closed),
            Part::Solid(points) => solid(points),
            Part::Text { .. } => false,
        })
    }
}

fn distance(at: Pos2, a: Pos2, b: Pos2) -> f32 {
    let along = b - a;
    let length = along.length_sq();
    let part = if length > 0.0 {
        ((at - a).dot(along) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    at.distance(a + along * part)
}

fn inside(at: Pos2, points: &[Pos2]) -> bool {
    let mut inside = false;
    let mut from = points.len() - 1;
    for to in 0..points.len() {
        let (a, b) = (points[from], points[to]);
        if (a.y > at.y) != (b.y > at.y) && at.x < (b.x - a.x) * (at.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        from = to;
    }
    inside
}

/// Chaikin corner cutting, twice, as the C++ version does; it doesn't move the ends.
fn smooth(mut points: Vec<Pos2>) -> Vec<Pos2> {
    for _ in 0..2 {
        if points.len() < 3 {
            break;
        }
        let mut out = Vec::with_capacity(points.len() * 2);
        out.push(points[0]);
        for pair in points.windows(2) {
            out.push(pair[0].lerp(pair[1], 0.25));
            out.push(pair[0].lerp(pair[1], 0.75));
        }
        out.extend(points.last());
        points = out;
    }
    points.dedup_by(|a, b| a.distance(*b) < 1e-3);
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(line: &str, size: f32, _style: TextStyle) -> f32 {
        line.chars().count() as f32 * size / 2.0
    }

    #[test]
    fn unknown_fields_survive_editing() {
        let source = json!({
            "id": "a", "type": "rect", "x": 0.1, "y": 0.2, "w": 0.3, "h": 0.4, "color": "#ff0000",
            "trackId": "t1", "future": {"deep": [1, 2.5]}, "transform": {"scale": 1.0, "angle": 0.5},
        });
        let mut annotation = Annotation::parse(&source).expect("object");
        assert_eq!(annotation.to_json(), source);
        annotation.translate(vec2(0.25, -0.5));
        let mut expected = source;
        expected["transform"]["tx"] = json!(0.25);
        expected["transform"]["ty"] = json!(-0.5);
        assert_eq!(annotation.to_json(), expected);
    }

    #[test]
    fn hits_follow_what_is_drawn() {
        let media = vec2(1000.0, 500.0);
        let make = |shape| Annotation::new("a".into(), "l", &shape, Color32::RED, 4.0, 2.0);
        let outline = make(Shape::Rect(pos2(0.1, 0.2), vec2(0.2, 0.4)));
        assert!(outline.touches(pos2(102.0, 200.0), 3.0, media, &measure));
        assert!(!outline.touches(pos2(200.0, 200.0), 3.0, media, &measure));
        let mut line = make(Shape::Line(pos2(0.0, 0.0), pos2(1.0, 0.0)));
        line.translate(vec2(0.0, 0.5));
        assert!(line.touches(pos2(500.0, 251.0), 1.0, media, &measure));
        assert!(!line.touches(pos2(500.0, 1.0), 1.0, media, &measure));
        let at = pos2(0.5, 0.5);
        let label = make(Shape::Text {
            at,
            text: "abcd\nef".into(),
            size: 20.0,
        });
        assert!(label.touches(pos2(535.0, 260.0), 0.0, media, &measure));
        assert!(label.touches(pos2(505.0, 290.0), 0.0, media, &measure));
        assert!(!label.touches(pos2(560.0, 260.0), 0.0, media, &measure));
        let arrow = make(Shape::Arrow(pos2(0.1, 0.8), pos2(0.5, 0.8)));
        assert!(arrow.touches(pos2(498.0, 400.0), 0.0, media, &measure));
        assert!(arrow.touches(pos2(103.0, 400.0), 0.0, media, &measure));
        let dot = make(Shape::Stroke(vec![pos2(0.5, 0.5)]));
        assert!(dot.touches(pos2(502.0, 250.0), 1.0, media, &measure));
    }
}
