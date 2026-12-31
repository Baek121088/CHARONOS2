//! Enlarges a picture with sharp edges: AMD FidelityFX Super Resolution 1 (`ffx_fsr1.h`,
//! MIT license, see THIRD-PARTY-NOTICES.txt), written again for the processor.
//!
//! The first step (EASU) reads twelve pixels around each new one and weighs them along the edge
//! that runs through them. The second (RCAS) sharpens as far as the neighbours allow.
use eframe::egui::Color32;
use rayon::prelude::*;

/// How far the sharpening stays below its limit, in halvings. The same as in AMD's sample.
const SOFTNESS: f32 = 0.2;

pub fn enlarge(pixels: &[Color32], from: [usize; 2], to: [usize; 2]) -> Vec<Color32> {
    let source: Vec<Texel> = pixels.par_iter().map(|pixel| texel(*pixel)).collect();
    let mut large = vec![[0.0; 4]; to[0] * to[1]];
    large
        .par_chunks_mut(to[0])
        .enumerate()
        .for_each(|(y, row)| fast(|| enlarge_row(&source, from, to, y, row)));
    drop(source);
    let mut out = vec![Color32::BLACK; to[0] * to[1]];
    out.par_chunks_mut(to[0])
        .enumerate()
        .for_each(|(y, row)| fast(|| sharpen_row(&large, to, y, row)));
    out
}

/// Run the work with the wider instructions of the processor, where it has them.
fn fast(work: impl FnOnce()) {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2,fma")]
        fn wide(work: impl FnOnce()) {
            work();
        }
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            // SAFETY: the processor has just been asked for both.
            return unsafe { wide(work) };
        }
    }
    work();
}

// Unlike those of the standard library, these are one instruction each.
#[inline(always)]
fn min(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

#[inline(always)]
fn max(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// Red, green, blue between 0 and 1, and twice the brightness.
type Texel = [f32; 4];

fn texel(pixel: Color32) -> Texel {
    let [r, g, b] = [pixel.r(), pixel.g(), pixel.b()].map(|value| f32::from(value) / 255.0);
    [r, g, b, luma([r, g, b, 0.0])]
}

fn luma([r, g, b, _]: Texel) -> f32 {
    b * 0.5 + (r * 0.5 + g)
}

/// The places of the pixels that are read, from the one up and left of the new one ("f").
///
/// ```text
///     b c
///   e f g h
///   i j k l
///     n o
/// ```
/// These are the columns and rows of the sixteen pixels around it.
const TAPS: [(usize, usize); 12] = [
    (1, 0),
    (2, 0),
    (0, 1),
    (1, 1),
    (2, 1),
    (3, 1),
    (0, 2),
    (1, 2),
    (2, 2),
    (3, 2),
    (1, 3),
    (2, 3),
];
/// The same places, seen from "f".
const ACROSS: [f32; 12] = [0.0, 1.0, -1.0, 0.0, 1.0, 2.0, -1.0, 0.0, 1.0, 2.0, 0.0, 1.0];
const ALONG: [f32; 12] = [-1.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 2.0, 2.0];

/// Among them, the four nearest to the new pixel: f g j k.
const NEAREST: [usize; 4] = [3, 4, 7, 8];

/// Which five of them surround each of the four nearest pixels: above, left, itself, right, below.
const CROSSES: [[usize; 5]; 4] = [
    [0, 2, 3, 4, 7],
    [1, 3, 4, 5, 8],
    [3, 6, 7, 8, 10],
    [4, 7, 8, 9, 11],
];

#[inline(always)]
fn enlarge_row(source: &[Texel], from: [usize; 2], to: [usize; 2], y: usize, row: &mut [Texel]) {
    let scale = [0, 1].map(|axis| from[axis] as f32 / to[axis] as f32);
    // Pixels are places at their middle, so half a pixel is taken off on both sides.
    let at_y = (y as f32 + 0.5) * scale[1] - 0.5;
    let (top, down) = (at_y.floor(), at_y - at_y.floor());
    let lines = [-1, 0, 1, 2].map(|line| {
        let line = (top as isize + line).clamp(0, from[1] as isize - 1) as usize;
        &source[line * from[0]..][..from[0]]
    });
    let last = from[0] as isize - 1;
    for (x, out) in row.iter_mut().enumerate() {
        // One more than needed, so that cutting off the fraction rounds down.
        let at = (x as f32 + 0.5) * scale[0] + 0.5;
        let (left, right) = (at as isize - 1, at - (at as isize) as f32);
        let columns = [-1, 0, 1, 2].map(|column| (left + column).clamp(0, last) as usize);
        let taps = TAPS.map(|(x, y)| lines[y][columns[x]]);
        *out = enlarge_pixel(&taps, right, down);
    }
}

#[inline(always)]
fn enlarge_pixel(taps: &[Texel; 12], x: f32, y: f32) -> Texel {
    // Direction and length of the edge, from the four crosses around the new pixel.
    let shares = [(1.0 - x) * (1.0 - y), x * (1.0 - y), (1.0 - x) * y, x * y];
    let (mut across, mut along, mut length) = (0.0, 0.0, 0.0);
    for (cross, share) in CROSSES.iter().zip(shares) {
        let [above, left, middle, right, below] = cross.map(|tap| taps[tap][3]);
        for (direction, before, after) in [(&mut across, left, right), (&mut along, above, below)] {
            let change = after - before;
            let most = max((after - middle).abs(), (middle - before).abs());
            *direction += change * share;
            let clear = if most > 0.0 {
                min(change.abs() / most, 1.0)
            } else {
                0.0
            };
            length += clear * clear * share;
        }
    }
    let square = across * across + along * along;
    let (across, along) = if square < 1.0 / 32768.0 {
        (1.0, 0.0)
    } else {
        let size = square.sqrt();
        (across / size, along / size)
    };
    let length = (length * 0.5) * (length * 0.5);
    let stretch = 1.0 / max(across.abs(), along.abs());
    let wide = 1.0 + (stretch - 1.0) * length;
    let thin = 1.0 - 0.5 * length;
    let lobe = 0.5 + ((0.25 - 0.04) - 0.5) * length;
    let reach = 1.0 / lobe;

    let weights: [f32; 12] = std::array::from_fn(|tap| {
        let (dx, dy) = (ACROSS[tap] - x, ALONG[tap] - y);
        let u = (dx * across + dy * along) * wide;
        let v = (dy * across - dx * along) * thin;
        let distance = min(u * u + v * v, reach);
        let base = 0.4 * distance - 1.0;
        let window = lobe * distance - 1.0;
        (25.0 / 16.0 * base * base - 9.0 / 16.0) * (window * window)
    });
    let mut sum = [0.0_f32; 4];
    let mut total = 0.0;
    for (tap, weight) in taps.iter().zip(weights) {
        for (sum, value) in sum.iter_mut().zip(tap) {
            *sum += value * weight;
        }
        total += weight;
    }
    let share = 1.0 / total;
    // Never beyond the four nearest pixels, which would show as a halo.
    let near = NEAREST.map(|tap| taps[tap]);
    std::array::from_fn(|channel| {
        let [a, b, c, d] = near.map(|tap| tap[channel]);
        let lowest = min(min(a, b), min(c, d));
        let highest = max(max(a, b), max(c, d));
        min(max(sum[channel] * share, lowest), highest)
    })
}

#[inline(always)]
fn sharpen_row(large: &[Texel], [width, height]: [usize; 2], y: usize, row: &mut [Color32]) {
    const LIMIT: f32 = 0.25 - 1.0 / 16.0;
    let strength = (-SOFTNESS).exp2();
    let line = |y: usize| &large[y * width..][..width];
    let (above, middle, below) = (
        line(y.saturating_sub(1)),
        line(y),
        line((y + 1).min(height - 1)),
    );
    for (x, out) in row.iter_mut().enumerate() {
        let around = [
            above[x],
            middle[x.saturating_sub(1)],
            middle[(x + 1).min(width - 1)],
            below[x],
        ];
        let own = middle[x];
        // The strongest sharpening that keeps every channel between 0 and 1.
        let mut lobe = f32::MIN;
        for channel in 0..3 {
            let [a, b, c, d] = around.map(|pixel| pixel[channel]);
            let lowest = min(min(a, b), min(c, d));
            let highest = max(max(a, b), max(c, d));
            let dark = min(lowest, own[channel]) / max(4.0 * highest, 1e-5);
            let bright = (1.0 - max(highest, own[channel])) / min(4.0 * lowest - 4.0, -1e-5);
            lobe = max(lobe, max(-dark, bright));
        }
        let lobe = lobe.clamp(-LIMIT, 0.0) * strength;
        let share = 255.0 / (4.0 * lobe + 1.0);
        let [r, g, b] = [0, 1, 2].map(|channel| {
            let [a, b, c, d] = around.map(|pixel| pixel[channel]);
            ((lobe * (a + b + c + d) + own[channel]) * share + 0.5) as u8
        });
        *out = Color32::from_rgb(r, g, b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bilinear(pixels: &[Color32], from: [usize; 2], to: [usize; 2]) -> Vec<f32> {
        let value = |x: isize, y: isize| {
            let x = x.clamp(0, from[0] as isize - 1) as usize;
            let y = y.clamp(0, from[1] as isize - 1) as usize;
            f32::from(pixels[y * from[0] + x].g())
        };
        let mut out = Vec::new();
        for y in 0..to[1] {
            for x in 0..to[0] {
                let [u, v] = [(x, 0), (y, 1)].map(|(at, axis)| {
                    (at as f32 + 0.5) * from[axis] as f32 / to[axis] as f32 - 0.5
                });
                let (i, j) = (u.floor() as isize, v.floor() as isize);
                let (p, q) = (u - u.floor(), v - v.floor());
                let top = value(i, j) * (1.0 - p) + value(i + 1, j) * p;
                let bottom = value(i, j + 1) * (1.0 - p) + value(i + 1, j + 1) * p;
                out.push(top * (1.0 - q) + bottom * q);
            }
        }
        out
    }

    #[test]
    fn plain_areas_stay_exactly_as_they_were() {
        for ink in [
            Color32::BLACK,
            Color32::WHITE,
            Color32::from_rgb(13, 200, 97),
        ] {
            let large = enlarge(&[ink; 12], [4, 3], [10, 7]);
            assert_eq!(large, vec![ink; 70]);
        }
    }

    #[test]
    fn a_gradient_keeps_its_place() {
        // Half a pixel to a side would change every value by 3.
        let (from, to) = ([40, 30], [80, 60]);
        let small: Vec<_> = (0..1200)
            .map(|at| Color32::from_gray((20 + at % 40 * 3 + at / 40 * 3) as u8))
            .collect();
        let large = enlarge(&small, from, to);
        let wanted = bilinear(&small, from, to);
        for y in 6..54 {
            for x in 6..74 {
                let at = y * 80 + x;
                let off = f32::from(large[at].g()) - wanted[at];
                assert!(off.abs() < 1.6, "{x} {y}: {off}");
            }
        }
    }

    #[test]
    fn an_edge_gets_sharper_than_between_two_pixels() {
        let (from, to) = ([32, 32], [64, 64]);
        let small: Vec<_> = (0..1024)
            .map(|at| Color32::from_gray(if at % 32 + at / 32 < 32 { 40 } else { 210 }))
            .collect();
        let large = enlarge(&small, from, to);
        let soft = bilinear(&small, from, to);
        let between = |value: f32| usize::from(value > 55.0 && value < 195.0);
        let ours: usize = large.iter().map(|p| between(f32::from(p.g()))).sum();
        let theirs: usize = soft.into_iter().map(between).sum();
        assert!(ours < theirs, "{ours} {theirs}");
    }
}
