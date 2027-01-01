//! Paint the same annotation meshes as the viewer onto an offscreen video frame.

use crate::lang::tr;
use crate::{
    analysis::Mode,
    annotation::Annotation,
    canvas::Sheet,
    media::{self, Clip},
    visual::*,
};
use eframe::egui::{
    self, Align2, ColorImage, Context, FontId, LayerId, Pos2, Rect, Vec2, pos2, vec2,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};

/// Where the video is on a picture that may be larger than it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// The size of the whole result.
    pub whole: [u32; 2],
    /// The size of the video on it, and its top left corner.
    pub video: [u32; 2],
    at: [u32; 2],
}

impl Placed {
    /// Only the video.
    pub fn alone(video: [u32; 2]) -> Self {
        Self {
            whole: video,
            video,
            at: [0; 2],
        }
    }

    /// Grow the picture until it holds `reach`, which counts in its pixels.
    fn around(video: [u32; 2], reach: Rect) -> Self {
        // Pixels at the edge of a drawing are half covered. Encoders want even numbers.
        let beyond = |by: f32| {
            if by > 0.0 {
                (by.ceil() as u32 + 1).next_multiple_of(2)
            } else {
                0
            }
        };
        let axis = |axis: usize| {
            let before = beyond(-reach.min[axis]);
            let after = beyond(reach.max[axis] - video[axis] as f32);
            (before, before + video[axis] + after)
        };
        let ((left, width), (top, height)) = (axis(0), axis(1));
        Self {
            whole: [width, height],
            video,
            at: [left, top],
        }
    }

    pub fn is_larger(&self) -> bool {
        self.whole != self.video
    }
}

/// Finds out how far drawings reach beyond their video.
#[derive(Default)]
pub struct Reach {
    ctx: Option<Context>,
    /// What the drawings cover from each frame on, for the sizes that were asked for.
    known: HashMap<[u32; 2], BTreeMap<u32, Rect>>,
}

impl Reach {
    /// The place for the video and all its drawings within a range of frames. Both get smaller
    /// when the whole would be larger than `side` or have more pixels than `area`.
    pub fn place(
        &mut self,
        notes: &Notes,
        media: [u32; 2],
        video: [u32; 2],
        (first, last): (u32, u32),
        (side, area): (u32, u64),
    ) -> Placed {
        let pixels = |[w, h]: [u32; 2]| u64::from(w) * u64::from(h);
        let area = area.max(pixels(video));
        let mut size = video;
        loop {
            let covered = self
                .known
                .entry(size)
                .or_insert_with(|| cover(&mut self.ctx, notes, media, size));
            let start = covered.range(..=first).next_back();
            let start = start.map_or(first, |(&frame, _)| frame);
            let reach = covered
                .range(start..=last.max(start))
                .fold(Rect::NOTHING, |all, (_, rect)| all.union(*rect));
            let placed = Placed::around(size, reach);
            let [w, h] = placed.whole;
            if w.max(h) <= side && pixels(placed.whole) <= area || size == [2, 2] {
                return placed;
            }
            let by = (f64::from(side) / f64::from(w.max(h)))
                .min((area as f64 / pixels(placed.whole) as f64).sqrt());
            size = [0, 1].map(|axis| {
                let next = (f64::from(video[axis]) * f64::from(size[0]) / f64::from(video[0]) * by)
                    as u32
                    & !1;
                next.min(size[axis].saturating_sub(2)).max(2)
            });
        }
    }
}

/// What the drawings cover from each frame on, in pixels of a video of this size.
fn cover(
    ctx: &mut Option<Context>,
    notes: &Notes,
    media: [u32; 2],
    size: [u32; 2],
) -> BTreeMap<u32, Rect> {
    let ctx = offscreen(ctx);
    let [media, size] = [media, size].map(|[w, h]| vec2(w as f32, h as f32));
    let image = Rect::from_min_size(Pos2::ZERO, size);
    let everywhere = image.expand(1.0e6);
    let sheet = Sheet {
        video: std::path::Path::new(""),
        frame: 0,
        media,
        image,
        bounds: everywhere,
    };
    let cover = |drawings: &[(Annotation, f32)]| {
        let input = egui::RawInput {
            screen_rect: Some(everywhere),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            let painter = ctx
                .layer_painter(LayerId::background())
                .with_clip_rect(everywhere);
            for (drawing, opacity) in drawings {
                sheet.paint(&painter, drawing, *opacity);
            }
        });
        let mut all = Rect::NOTHING;
        for item in ctx.tessellate(output.shapes, output.pixels_per_point) {
            if let egui::epaint::Primitive::Mesh(mesh) = item.primitive {
                // A transparent vertex bounds the outer edge of the antialiasing
                // ramp. Its neighbouring pixels still contain some ink.
                if mesh.vertices.iter().any(|v| v.color.a() > 0) {
                    for vertex in &mesh.vertices {
                        if vertex.pos.is_finite() {
                            all.extend_with(vertex.pos);
                        }
                    }
                }
            }
        }
        all
    };
    notes
        .iter()
        .map(|(&frame, drawings)| (frame, cover(drawings)))
        .collect()
}

fn offscreen(ctx: &mut Option<Context>) -> &Context {
    ctx.get_or_insert_with(|| {
        let ctx = Context::default();
        configure(&ctx);
        ctx
    })
}

/// The drawings and their opacity, from the frame on where they appear.
pub type Notes = BTreeMap<u32, Vec<(Annotation, f32)>>;

pub struct Render {
    /// The size of the result.
    pub size: [u32; 2],
    placed: Placed,
    pub notes: Notes,
    pub frame_number: bool,
    pub analysis: Mode,
    pub opacity: u8,
    /// Make the picture from a smaller one with FSR 1.
    upscale: bool,
    ctx: Option<Context>,
    previous: Option<(u32, ColorImage)>,
}

/// How many pixels of the video become one before any other work.
pub fn reduction(source: [u32; 2], size: [u32; 2], upscale: bool) -> usize {
    let step = |enlarged: u32| {
        let step = |axis: usize| source[axis] * enlarged / size[axis];
        step(0).min(step(1)).max(1)
    };
    let whole = step(1);
    let fits = [0, 1].map(|axis| source[axis].div_ceil(whole)) == size;
    // FSR 1 enlarges up to twice, so the picture may be half the size of the result. That only
    // pays where the video can't be reduced to the result directly, and one that is no larger than
    // the result stays as it is.
    let half = upscale && !fits && source[0] > size[0] && source[1] > size[1];
    (if half { step(2) } else { whole }) as usize
}

/// Whether FSR 1 has something to do between these sizes.
pub fn enlarges(source: [u32; 2], size: [u32; 2]) -> bool {
    let step = reduction(source, size, true) as u32;
    [0, 1]
        .iter()
        .any(|&axis| source[axis].div_ceil(step) < size[axis])
}

impl Render {
    pub fn new(
        size: [u32; 2],
        notes: Notes,
        frame_number: bool,
        analysis: Mode,
        opacity: u8,
    ) -> Self {
        Self {
            size,
            placed: Placed::alone(size),
            notes,
            frame_number,
            analysis,
            opacity,
            upscale: false,
            ctx: None,
            previous: None,
        }
    }

    pub fn upscaled(self, upscale: bool) -> Self {
        Self { upscale, ..self }
    }

    /// Leave room around the video for drawings that reach beyond it.
    pub fn placed(self, placed: Placed) -> Self {
        Self {
            size: placed.whole,
            placed,
            ..self
        }
    }

    pub fn frame(&mut self, clip: &Clip, frame: u32) -> Result<Vec<u8>, String> {
        let Placed { whole, video, at } = self.placed;
        let [width, height] = video;
        let source = &*clip.source;
        let (w, h) = clip.size().ok_or(tr("영상이 없습니다"))?;
        let step = reduction([w, h], video, self.upscale);
        let current = media::decode_reduced(source, clip.time(frame), step)?;
        let image = if self.analysis.uses_previous() {
            if frame > 0
                && self
                    .previous
                    .as_ref()
                    .is_none_or(|(index, _)| index + 1 != frame)
            {
                self.previous = Some((
                    frame - 1,
                    media::decode_reduced(source, clip.time(frame - 1), step)?,
                ));
            }
            let before = self.previous.as_ref().map(|value| &value.1);
            let result = self.analysis.render(current.clone(), before);
            self.previous = Some((frame, current));
            result
        } else {
            self.analysis.render(current, None)
        };
        let width_usize = width as usize;
        let mut image = image;
        if self.opacity < 100 {
            let alpha = u16::from(self.opacity);
            let bg = VIEWER.to_array();
            image.pixels.par_iter_mut().for_each(|pixel| {
                let ink = pixel.to_array();
                let [r, g, b] = [0, 1, 2].map(|channel| {
                    let (front, back) = (u16::from(ink[channel]), u16::from(bg[channel]));
                    ((front * alpha + back * (100 - alpha) + 50) / 100) as u8
                });
                *pixel = egui::Color32::from_rgb(r, g, b);
            });
        }
        let size = [width_usize, height as usize];
        let larger = image.size[0] < size[0] || image.size[1] < size[1];
        if larger && self.upscale {
            image = ColorImage {
                pixels: crate::upscale::enlarge(&image.pixels, image.size, size),
                size,
            };
        }
        let mut rgba = image.as_raw().to_vec();
        if image.size != size {
            let [w, h] = image.size.map(|side| side as u32);
            let whole = image::RgbaImage::from_raw(w, h, rgba)
                .ok_or(tr("내보낼 프레임의 크기가 올바르지 않습니다"))?;
            let filter = image::imageops::FilterType::Triangle;
            rgba = image::imageops::resize(&whole, width, height, filter).into_raw();
        }
        if whole != video {
            rgba = surround(&rgba, video, whole, at);
        }
        let drawings = self
            .notes
            .range(..=frame)
            .next_back()
            .map(|(_, drawings)| drawings.as_slice())
            .unwrap_or_default();
        if drawings.is_empty() && !self.frame_number {
            return Ok(rgba);
        }
        let [bounds, image] = [([0; 2], whole), (at, video)].map(|([x, y], [w, h])| {
            Rect::from_min_size(pos2(x as f32, y as f32), vec2(w as f32, h as f32))
        });
        let sheet = Sheet {
            video: &clip.path,
            frame,
            media: vec2(w as f32, h as f32),
            image,
            bounds,
        };
        let ctx = offscreen(&mut self.ctx);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ctx| {
                let painter = ctx
                    .layer_painter(LayerId::background())
                    .with_clip_rect(bounds);
                for (drawing, opacity) in drawings {
                    sheet.paint(&painter, drawing, *opacity);
                }
                if self.frame_number {
                    let margin = (image.height() * 0.025).clamp(5.0, 25.0);
                    let mark = painter.layout_no_wrap(
                        format!("{}  /  {}", frame, clip.last_frame),
                        FontId::monospace((image.height() * 0.03).clamp(10.0, 29.0)),
                        STRONG,
                    );
                    let plate = Rect::from_min_size(
                        image.right_top() + vec2(-mark.size().x - margin * 2.5, margin),
                        mark.size() + vec2(margin * 1.5, margin * 0.7),
                    );
                    fill(&painter, plate, 4, VIEWER.gamma_multiply(0.83));
                    painter.text(
                        plate.center(),
                        Align2::CENTER_CENTER,
                        mark.text(),
                        FontId::monospace((image.height() * 0.03).clamp(10.0, 29.0)),
                        STRONG,
                    );
                }
            },
        );
        let atlas = ctx.fonts(|fonts| fonts.image());
        let pixels: Vec<_> = atlas
            .srgba_pixels(None)
            .map(|pixel| f32::from(pixel.a()) / 255.0)
            .collect();
        for item in ctx.tessellate(output.shapes, output.pixels_per_point) {
            if let egui::epaint::Primitive::Mesh(mesh) = item.primitive {
                paint_mesh(
                    &mut rgba,
                    whole[0] as usize,
                    item.clip_rect.intersect(bounds),
                    &mesh,
                    &pixels,
                    atlas.size,
                );
            }
        }
        Ok(rgba)
    }
}

/// Put the picture on a larger one with the ground of the viewer.
fn surround(rgba: &[u8], [w, h]: [u32; 2], whole: [u32; 2], at: [u32; 2]) -> Vec<u8> {
    let [w, h, width, height, x, y] =
        [w, h, whole[0], whole[1], at[0], at[1]].map(|side| side as usize);
    let mut all = VIEWER.to_array().repeat(width * height);
    for (row, line) in rgba.chunks_exact(w * 4).take(h).enumerate() {
        all[((y + row) * width + x) * 4..][..w * 4].copy_from_slice(line);
    }
    all
}

fn edge(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    let side = b - a;
    let offset = p - a;
    side.x * offset.y - side.y * offset.x
}

fn covered(value: f32, a: Pos2, b: Pos2) -> bool {
    value > 0.0 || (value == 0.0 && (a.y < b.y || (a.y == b.y && a.x > b.x)))
}

fn paint_mesh(
    rgba: &mut [u8],
    stride: usize,
    clip: Rect,
    mesh: &egui::Mesh,
    atlas: &[f32],
    atlas_size: [usize; 2],
) {
    for indices in mesh.indices.as_chunks::<3>().0 {
        let [mut a, mut b, c] =
            [indices[0], indices[1], indices[2]].map(|i| mesh.vertices[i as usize]);
        let mut area = edge(a.pos, b.pos, c.pos);
        if area < 0.0 {
            std::mem::swap(&mut a, &mut b);
            area = -area;
        }
        if area <= f32::EPSILON {
            continue;
        }
        let bounds = Rect::from_points(&[a.pos, b.pos, c.pos]).intersect(clip);
        let x = bounds.left().floor() as usize..bounds.right().ceil() as usize;
        let y = bounds.top().floor() as usize..bounds.bottom().ceil() as usize;
        let [ca, cb, cc] = [a.color, b.color, c.color].map(|color| color.to_array().map(f32::from));
        let textured = [a.uv, b.uv, c.uv]
            .iter()
            .any(|uv| *uv != egui::epaint::WHITE_UV);
        for y in y {
            for x in x.clone() {
                let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                let wa = edge(b.pos, c.pos, p);
                let wb = edge(c.pos, a.pos, p);
                let wc = edge(a.pos, b.pos, p);
                if !(clip.contains(p)
                    && covered(wa, b.pos, c.pos)
                    && covered(wb, c.pos, a.pos)
                    && covered(wc, a.pos, b.pos))
                {
                    continue;
                }
                let [wa, wb, wc] = [wa, wb, wc].map(|weight| weight / area);
                let coverage = if textured {
                    let uv = a.uv.to_vec2() * wa + b.uv.to_vec2() * wb + c.uv.to_vec2() * wc;
                    sample(atlas, atlas_size, uv)
                } else {
                    1.0
                };
                let value = |channel: usize| {
                    (ca[channel] * wa + cb[channel] * wb + cc[channel] * wc) * coverage
                };
                let leave = 1.0 - value(3) / 255.0;
                for (channel, dst) in rgba[(y * stride + x) * 4..][..3].iter_mut().enumerate() {
                    *dst = (value(channel) + f32::from(*dst) * leave).round() as u8;
                }
            }
        }
    }
}

fn sample(atlas: &[f32], size: [usize; 2], uv: Vec2) -> f32 {
    let x = (uv.x * size[0] as f32 - 0.5).clamp(0.0, (size[0] - 1) as f32);
    let y = (uv.y * size[1] as f32 - 0.5).clamp(0.0, (size[1] - 1) as f32);
    let ix = x as usize;
    let iy = y as usize;
    let right = (ix + 1).min(size[0] - 1);
    let bottom = (iy + 1).min(size[1] - 1);
    let blend = |row| {
        egui::lerp(
            atlas[row * size[0] + ix]..=atlas[row * size[0] + right],
            x.fract(),
        )
    };
    egui::lerp(blend(iy)..=blend(bottom), y.fract())
}
