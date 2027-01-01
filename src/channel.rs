//! Looking at one channel of a picture, as a gray picture of its values.
use eframe::{
    egui::{Color32, PaintCallback, Painter, Rect, Shape, TextureId, pos2},
    egui_glow::CallbackFn,
    glow::{self, HasContext as _},
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    All,
    Red,
    Green,
    Blue,
    /// How bright the pixels are, by the weights of Rec. 709.
    Luma,
}

impl Channel {
    pub const OPTIONS: [(Self, &'static str); 5] = [
        (Self::All, "RGB"),
        (Self::Red, "R"),
        (Self::Green, "G"),
        (Self::Blue, "B"),
        (Self::Luma, "휘도 Y"),
    ];

    pub fn name(self) -> &'static str {
        let option = Self::OPTIONS.iter().find(|(channel, _)| *channel == self);
        option.map_or("RGB", |(_, name)| name)
    }

    /// Paint a whole texture. The graphics card picks the channel, so a video plays as fast as in
    /// color and nothing has to be decoded again.
    pub fn paint(self, painter: &Painter, texture: TextureId, tile: Rect, tint: Color32) {
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let parts: &[(u32, f32)] = match self {
            Self::All => {
                painter.image(texture, tile, whole, tint);
                return;
            }
            Self::Red => &[(glow::RED, 1.0)],
            Self::Green => &[(glow::GREEN, 1.0)],
            Self::Blue => &[(glow::BLUE, 1.0)],
            Self::Luma => &[
                (glow::RED, 0.2126),
                (glow::GREEN, 0.7152),
                (glow::BLUE, 0.0722),
            ],
        };
        let seen = tile.intersect(painter.clip_rect());
        if !seen.is_positive() {
            return;
        }
        for (index, &(source, weight)) in parts.iter().enumerate() {
            painter.add(read_from(texture, seen, [source; 3]));
            // The first one covers what is behind; without alpha the others are added to it.
            let part = |value: u8| (f32::from(value) * weight).round() as u8;
            let tint = Color32::from_rgba_premultiplied(
                part(tint.r()),
                part(tint.g()),
                part(tint.b()),
                if index == 0 { tint.a() } else { 0 },
            );
            painter.image(texture, tile, whole, tint);
        }
        let usual = [glow::RED, glow::GREEN, glow::BLUE];
        painter.add(read_from(texture, seen, usual));
    }
}

/// From here on, take the three colors of a texture from these channels.
fn read_from(texture: TextureId, rect: Rect, channels: [u32; 3]) -> Shape {
    let callback = CallbackFn::new(move |_, painter| {
        let Some(texture) = painter.texture(texture) else {
            return;
        };
        let gl = painter.gl();
        // SAFETY: the texture belongs to this painter, whose context is current while it paints.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for (target, channel) in [
                glow::TEXTURE_SWIZZLE_R,
                glow::TEXTURE_SWIZZLE_G,
                glow::TEXTURE_SWIZZLE_B,
            ]
            .into_iter()
            .zip(channels)
            {
                gl.tex_parameter_i32(glow::TEXTURE_2D, target, channel as i32);
            }
        }
    });
    Shape::Callback(PaintCallback {
        rect,
        callback: Arc::new(callback),
    })
}
