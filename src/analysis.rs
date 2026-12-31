use eframe::egui::{Color32, ColorImage};
use rayon::prelude::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Original,
    Onion,
    Difference,
    Edges,
}

impl Mode {
    pub const OPTIONS: [(Self, &'static str); 4] = [
        (Self::Original, "원본"),
        (Self::Onion, "이전 프레임 겹쳐 보기"),
        (Self::Difference, "연속 프레임 차이"),
        (Self::Edges, "에지 표시"),
    ];

    pub fn uses_previous(self) -> bool {
        matches!(self, Self::Onion | Self::Difference)
    }

    pub fn render(self, mut current: ColorImage, previous: Option<&ColorImage>) -> ColorImage {
        let previous = previous.filter(|image| image.size == current.size);
        match self {
            Self::Original => current,
            Self::Edges => edges(&current),
            Self::Onion | Self::Difference => {
                if let Some(previous) = previous {
                    current
                        .pixels
                        .par_iter_mut()
                        .zip(&previous.pixels)
                        .for_each(|(now, &before)| {
                            *now = match self {
                                Self::Onion => blend(*now, before),
                                _ => difference(*now, before),
                            };
                        });
                } else if self == Self::Difference {
                    current.pixels.fill(Color32::BLACK);
                }
                current
            }
        }
    }
}

fn blend(current: Color32, previous: Color32) -> Color32 {
    let mix = |a: u8, b: u8| ((u16::from(a) * 65 + u16::from(b) * 35 + 50) / 100) as u8;
    Color32::from_rgb(
        mix(current.r(), previous.r()),
        mix(current.g(), previous.g()),
        mix(current.b(), previous.b()),
    )
}

fn difference(current: Color32, previous: Color32) -> Color32 {
    let delta = current
        .r()
        .abs_diff(previous.r())
        .max(current.g().abs_diff(previous.g()))
        .max(current.b().abs_diff(previous.b()));
    Color32::from_gray(delta.saturating_mul(3))
}

fn edges(image: &ColorImage) -> ColorImage {
    let [width, height] = image.size;
    let mut output = ColorImage::new(image.size, Color32::BLACK);
    if width < 3 || height < 3 {
        return output;
    }
    let luminance: Vec<i32> = image
        .pixels
        .par_iter()
        .map(|p| (54 * i32::from(p.r()) + 183 * i32::from(p.g()) + 19 * i32::from(p.b())) >> 8)
        .collect();
    output
        .pixels
        .par_chunks_mut(width)
        .enumerate()
        .skip(1)
        .take(height - 2)
        .for_each(|(y, row)| {
            let top = &luminance[(y - 1) * width..][..width];
            let middle = &luminance[y * width..][..width];
            let bottom = &luminance[(y + 1) * width..][..width];
            for (x, pixel) in row.iter_mut().enumerate().skip(1).take(width - 2) {
                let left = x - 1;
                let right = x + 1;
                let horizontal = top[right] + 2 * middle[right] + bottom[right]
                    - top[left]
                    - 2 * middle[left]
                    - bottom[left];
                let vertical = bottom[left] + 2 * bottom[x] + bottom[right]
                    - top[left]
                    - 2 * top[x]
                    - top[right];
                *pixel =
                    Color32::from_gray(((horizontal.abs() + vertical.abs()) / 3).min(255) as u8);
            }
        });
    output
}

/// Reduce the finished overlay for display after analyzing the original pixels.
pub fn preview(image: ColorImage, max_side: usize) -> ColorImage {
    let [width, height] = image.size;
    let step = width.max(height).div_ceil(max_side).max(1);
    if step == 1 {
        return image;
    }
    let size = [width.div_ceil(step), height.div_ceil(step)];
    let mut output = ColorImage::new(size, Color32::BLACK);
    output
        .pixels
        .par_chunks_mut(size[0])
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.iter_mut().enumerate() {
                let top = y * step;
                let bottom = (top + step).min(height);
                let left = x * step;
                let right = (left + step).min(width);
                let count = ((bottom - top) * (right - left)) as u64;
                let mut sums = [0_u64; 3];
                for line in top..bottom {
                    for color in &image.pixels[line * width + left..line * width + right] {
                        sums[0] += u64::from(color.r());
                        sums[1] += u64::from(color.g());
                        sums[2] += u64::from(color.b());
                    }
                }
                let [red, green, blue] = sums.map(|sum| (sum / count) as u8);
                *pixel = Color32::from_rgb(red, green, blue);
            }
        });
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporal_filters_have_defined_first_frame_and_static_results() {
        let now = ColorImage::new([3, 3], Color32::from_gray(100));
        let before = ColorImage::new([3, 3], Color32::from_gray(200));
        assert_eq!(
            Mode::Onion.render(now.clone(), Some(&before)).pixels[4].r(),
            135
        );
        assert_eq!(Mode::Onion.render(now.clone(), None), now);
        assert_eq!(
            Mode::Difference.render(now.clone(), None).pixels[4],
            Color32::BLACK
        );
        assert_eq!(
            Mode::Difference.render(now.clone(), Some(&now)).pixels[4],
            Color32::BLACK
        );
        assert_eq!(
            Mode::Difference.render(now, Some(&before)).pixels[4],
            Color32::WHITE
        );
    }

    #[test]
    fn edges_distinguish_a_boundary_from_flat_pixels() {
        let mut source = ColorImage::new([7, 5], Color32::BLACK);
        for row in source.pixels.chunks_mut(7) {
            row[4..].fill(Color32::WHITE);
        }
        let output = Mode::Edges.render(source, None);
        assert_eq!(output.pixels[2 * 7 + 2], Color32::BLACK);
        assert_eq!(output.pixels[2 * 7 + 3], Color32::WHITE);
        assert_eq!(output.pixels[2 * 7 + 5], Color32::BLACK);
    }
}
