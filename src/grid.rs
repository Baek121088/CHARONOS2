//! Composition guides drawn over the picture. Several can be shown at once.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grid {
    Thirds,
    Golden,
    Spiral,
    Triangles,
    Diagonal,
    Symmetry,
    Center,
    Uniform,
    Square,
    SafeArea,
    Perspective,
    Horizon,
}

const PHI: f32 = std::f32::consts::GOLDEN_RATIO;

impl Grid {
    pub const ALL: [(Self, &'static str); 12] = [
        (Self::Thirds, "3분할"),
        (Self::Golden, "황금비율"),
        (Self::Spiral, "황금 나선"),
        (Self::Triangles, "황금 삼각형"),
        (Self::Diagonal, "대각선"),
        (Self::Symmetry, "다이내믹 대칭"),
        (Self::Center, "중앙 십자선"),
        (Self::Uniform, "균등 격자 10 × 10"),
        (Self::Square, "정사각 격자"),
        (Self::SafeArea, "안전 영역"),
        (Self::Perspective, "원근 격자"),
        (Self::Horizon, "지평선"),
    ];

    /// Lines of the guide in the given picture.
    fn lines(self, area: Rect) -> Vec<Vec<Pos2>> {
        let at = |x: f32, y: f32| area.min + vec2(x, y) * area.size();
        let line = |a: (f32, f32), b: (f32, f32)| vec![at(a.0, a.1), at(b.0, b.1)];
        let upright = |x: f32| line((x, 0.0), (x, 1.0));
        let level = |y: f32| line((0.0, y), (1.0, y));
        let both = |parts: &[f32]| {
            let parts = parts.iter();
            parts
                .flat_map(|&part| [upright(part), level(part)])
                .collect()
        };
        let frame = |margin: f32| {
            let (a, b) = (margin, 1.0 - margin);
            vec![at(a, a), at(b, a), at(b, b), at(a, b), at(a, a)]
        };
        let falling = || line((0.0, 0.0), (1.0, 1.0));
        let rising = || line((0.0, 1.0), (1.0, 0.0));
        match self {
            Self::Thirds => both(&[1.0 / 3.0, 2.0 / 3.0]),
            Self::Golden => both(&[1.0 - 1.0 / PHI, 1.0 / PHI]),
            Self::Spiral => vec![spiral(area)],
            Self::Triangles => {
                // The diagonal and its perpendiculars from the two other corners.
                let (from, to) = (area.left_bottom(), area.right_top());
                let along = to - from;
                let foot =
                    |corner: Pos2| from + along * ((corner - from).dot(along) / along.length_sq());
                let [a, b] = [area.left_top(), area.right_bottom()];
                vec![vec![from, to], vec![a, foot(a)], vec![b, foot(b)]]
            }
            Self::Diagonal => {
                let half = area.size().min_elem() / 2.0;
                let center = area.center();
                vec![
                    falling(),
                    rising(),
                    vec![center - vec2(half, half), center + vec2(half, half)],
                    vec![center + vec2(-half, half), center + vec2(half, -half)],
                ]
            }
            Self::Symmetry => vec![
                falling(),
                rising(),
                line((0.0, 1.0), (0.5, 0.0)),
                line((0.5, 0.0), (1.0, 1.0)),
                line((0.0, 0.0), (0.5, 1.0)),
                line((0.5, 1.0), (1.0, 0.0)),
                upright(0.5),
                level(0.5),
            ],
            Self::Center => both(&[0.5]),
            Self::Uniform => both(&std::array::from_fn::<_, 9, _>(|i| (i + 1) as f32 / 10.0)),
            Self::Square => {
                // Whole squares from the center outwards.
                let step = area.size().min_elem() / 8.0;
                let count = |length: f32| (length / 2.0 / step - 0.01).floor().max(0.0) as i32;
                let (width, height) = (area.width(), area.height());
                let columns = count(width);
                let rows = count(height);
                let mut lines: Vec<_> = (-columns..=columns)
                    .map(|i| upright(0.5 + i as f32 * step / width))
                    .collect();
                lines.extend((-rows..=rows).map(|i| level(0.5 + i as f32 * step / height)));
                lines
            }
            // Action and title safe today (93 and 90 %), then the older title safe (80 %).
            Self::SafeArea => vec![frame(0.035), frame(0.05), frame(0.1)],
            Self::Perspective => {
                let mut lines: Vec<_> = [0.0, 0.25, 0.5, 0.75]
                    .into_iter()
                    .flat_map(|part| {
                        [
                            (part, 0.0),
                            (1.0, part),
                            (1.0 - part, 1.0),
                            (0.0, 1.0 - part),
                        ]
                    })
                    .map(|end| line((0.5, 0.5), end))
                    .collect();
                lines.extend([0.38, 0.26, 0.14].map(frame));
                lines.push(level(0.5));
                lines
            }
            Self::Horizon => vec![level(0.5)],
        }
    }
}

/// Quarter arcs through the squares of a golden rectangle that is stretched to the picture.
fn spiral(area: Rect) -> Vec<Pos2> {
    const STEPS: usize = 24;
    let (mut x, mut y, mut width, mut height) = (0.0_f32, 0.0_f32, PHI, 1.0_f32);
    let mut path = Vec::new();
    for turn in 0..10 {
        let side = width.min(height);
        let center = match turn % 4 {
            0 => (x + side, y + side),
            1 => (x, y + side),
            2 => (x + width - side, y),
            _ => (x + width, y + height - side),
        };
        for step in 0..=STEPS {
            let quarter = turn as f32 + 2.0 + step as f32 / STEPS as f32;
            let (sin, cos) = (quarter * std::f32::consts::FRAC_PI_2).sin_cos();
            let (u, v) = ((center.0 + side * cos) / PHI, center.1 + side * sin);
            let part = if area.width() >= area.height() {
                vec2(u, v)
            } else {
                vec2(v, u)
            };
            path.push(area.min + part * area.size());
        }
        match turn % 4 {
            0 => {
                x += side;
                width -= side;
            }
            1 => {
                y += side;
                height -= side;
            }
            2 => width -= side,
            _ => height -= side,
        }
    }
    path
}

pub struct Grids {
    shown: [bool; Grid::ALL.len()],
    pub opacity: f32,
}

impl Default for Grids {
    fn default() -> Self {
        Self {
            shown: [false; Grid::ALL.len()],
            opacity: 0.6,
        }
    }
}

impl Grids {
    pub fn is_on(&self, grid: Grid) -> bool {
        self.shown[grid as usize]
    }

    pub fn toggle(&mut self, grid: Grid) {
        self.shown[grid as usize] ^= true;
    }

    pub fn any(&self) -> bool {
        self.shown.contains(&true)
    }

    pub fn clear(&mut self) {
        self.shown.fill(false);
    }

    pub fn paint(&self, painter: &Painter, picture: Rect) {
        let painter = painter.with_clip_rect(picture.intersect(painter.clip_rect()));
        // A dark edge keeps the light lines visible on a bright picture.
        for stroke in [
            Stroke::new(2.6_f32, Color32::BLACK.gamma_multiply(self.opacity * 0.4)),
            Stroke::new(1.1_f32, Color32::WHITE.gamma_multiply(self.opacity)),
        ] {
            for (grid, _) in Grid::ALL {
                if self.is_on(grid) {
                    for points in grid.lines(picture) {
                        painter.add(Shape::line(points, stroke));
                    }
                }
            }
        }
        if self.is_on(Grid::Center) {
            let ink = Color32::WHITE.gamma_multiply(self.opacity);
            painter.circle_stroke(picture.center(), 4.0, Stroke::new(1.1_f32, ink));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn guides_stay_inside_wide_and_tall_pictures() {
        for size in [vec2(1600.0, 900.0), vec2(900.0, 1600.0)] {
            let area = Rect::from_min_size(pos2(120.0, 40.0), size);
            for (grid, name) in Grid::ALL {
                let lines = grid.lines(area);
                assert!(!lines.is_empty(), "{name}");
                for point in lines.into_iter().flatten() {
                    assert!(area.expand(0.5).contains(point), "{name} {point:?}");
                }
            }
            let square = Grid::Square.lines(area);
            assert!((square[1][0].x - square[0][0].x - 112.5).abs() < 0.01);
        }
    }

    #[test]
    fn the_spiral_has_no_breaks_and_starts_in_a_corner() {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(1618.034, 1000.0));
        let path = spiral(area);
        assert!(path[0].distance(area.left_bottom()) < 0.1);
        let longest = path.windows(2).map(|pair| pair[0].distance(pair[1]));
        assert!(longest.fold(0.0, f32::max) < 70.0);
    }
}
