//! A short squash and stretch for things that were just added.
use eframe::egui::{Id, Pos2, Rect, Response, Shape, Ui, Vec2, layers::ShapeIdx, pos2, vec2};
use std::{cell::RefCell, collections::HashMap};

const SECONDS: f64 = 0.42;
const STAGGER: f64 = 0.04;
/// Something that stays out of sight longer than this just appears.
const PATIENCE: f64 = 1.5;

struct Birth {
    added: f64,
    order: usize,
    start: Option<f64>,
}

/// Things that were added a moment ago, by name.
#[derive(Default)]
pub struct Births(RefCell<HashMap<String, Birth>>);

impl Births {
    pub fn add(&self, key: String, now: f64) {
        let mut births = self.0.borrow_mut();
        births.retain(|_, birth| now - birth.start.unwrap_or(birth.added) < PATIENCE);
        let waiting = births.values().filter(|birth| birth.start.is_none());
        let order = waiting.count().min(12);
        let birth = Birth {
            added: now,
            order,
            start: None,
        };
        births.insert(key, birth);
    }

    /// Seconds since the item landed on the screen. The first drawing starts its clock.
    fn age(&self, key: &str, now: f64) -> Option<f64> {
        let mut births = self.0.borrow_mut();
        let birth = births.get_mut(key)?;
        let late = birth.start.is_none() && now - birth.added > PATIENCE;
        let delay = birth.order as f64 * STAGGER;
        let age = now - *birth.start.get_or_insert(now + delay);
        if late || age >= SECONDS {
            births.remove(key);
            return None;
        }
        Some(age)
    }

    /// Draw an item, squashed for a moment if it is new.
    pub fn show(&self, ui: &mut Ui, key: &str, draw: impl FnOnce(&mut Ui) -> Response) -> Response {
        let now = ui.input(|input| input.time);
        let Some(age) = self.age(key, now) else {
            return draw(ui);
        };
        let clip = ui.clip_rect().expand2(vec2(5.0, 0.0));
        let pose = Pose::at((age / SECONDS) as f32);
        let response = posed(ui, pose, Some(clip), |rect| rect.center_bottom(), draw);
        ui.ctx().request_repaint();
        response
    }
}

/// Draw something and put what was painted into the pose.
fn posed(
    ui: &mut Ui,
    pose: Pose,
    clip: Option<Rect>,
    pivot: impl Fn(Rect) -> Pos2,
    draw: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let layer = ui.layer_id();
    let next = |ui: &Ui| {
        ui.ctx()
            .graphics_mut(|graphics| graphics.entry(layer).next_idx().0)
    };
    let first = next(ui);
    let response = draw(ui);
    let last = next(ui);
    let pivot = pivot(response.rect);
    ui.ctx().graphics_mut(|graphics| {
        let list = graphics.entry(layer);
        for index in first..last {
            list.mutate_shape(ShapeIdx(index), |shape| {
                shape.clip_rect = clip.unwrap_or(shape.clip_rect);
                pose.apply(&mut shape.shape, pivot);
            });
        }
    });
    response
}

/// When a button went down, and when it was let go.
#[derive(Clone, Copy)]
struct Tap {
    down: f64,
    up: Option<f64>,
}

const PRESS: f64 = 0.06;
const SPRING: f64 = 0.32;

impl Tap {
    /// Squash while it is held, then spring back a little too far and settle.
    fn scale(self, now: f64) -> Option<Vec2> {
        const HELD: Vec2 = vec2(0.95, 0.87);
        const KEYS: [(f32, Vec2); 4] = [
            (0.0, HELD),
            (0.35, vec2(1.05, 1.09)),
            (0.68, vec2(0.99, 0.98)),
            (1.0, Vec2::splat(1.0)),
        ];
        // A quick click still shows the whole way down.
        let up = self.up.map(|up| up.max(self.down + PRESS));
        let Some(up) = up.filter(|&up| now >= up) else {
            let part = ((now - self.down) / PRESS).clamp(0.0, 1.0) as f32;
            return Some(Vec2::splat(1.0) * (1.0 - part) + HELD * part);
        };
        let part = ((now - up) / SPRING) as f32;
        let next = KEYS.iter().position(|key| part < key.0)?.max(1);
        let (from, to) = (KEYS[next - 1], KEYS[next]);
        let mix = (part - from.0) / (to.0 - from.0);
        let mix = mix * mix * (3.0 - 2.0 * mix);
        Some(from.1 * (1.0 - mix) + to.1 * mix)
    }
}

/// Draw a button that gives way under the pointer. Only its picture moves.
pub fn tap(ui: &mut Ui, id: Id, draw: impl FnOnce(&mut Ui) -> Response) -> Response {
    if ui.style().animation_time == 0.0 {
        return draw(ui);
    }
    let now = ui.input(|input| input.time);
    let known = ui.data(|data| data.get_temp::<Tap>(id));
    let scale = known.and_then(|tap| tap.scale(now));
    let response = match scale {
        Some(scale) => {
            let pose = Pose {
                scale,
                drop: 0.0,
                opacity: 1.0,
            };
            posed(ui, pose, None, |rect| rect.center(), draw)
        }
        None => draw(ui),
    };
    let next = match known {
        Some(Tap { down, up: None }) => {
            let held = response.is_pointer_button_down_on();
            let up = (!held).then_some(now);
            Some(Tap { down, up })
        }
        _ if response.is_pointer_button_down_on() => Some(Tap {
            down: now,
            up: None,
        }),
        tap => tap.filter(|_| scale.is_some()),
    };
    match next {
        Some(tap) => {
            ui.data_mut(|data| data.insert_temp(id, tap));
            ui.ctx().request_repaint();
        }
        None if known.is_some() => ui.data_mut(|data| data.remove::<Tap>(id)),
        None => {}
    }
    response
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Pose {
    scale: Vec2,
    drop: f32,
    opacity: f32,
}

impl Pose {
    /// Fall while stretched, squash on landing, overshoot a little and settle.
    fn at(time: f32) -> Self {
        const KEYS: [(f32, f32, f32, f32, f32); 5] = [
            (0.0, 0.94, 1.09, -9.0, 0.0),
            (0.32, 0.96, 1.08, 0.0, 1.0),
            (0.52, 1.035, 0.88, 0.0, 1.0),
            (0.76, 0.988, 1.04, 0.0, 1.0),
            (1.0, 1.0, 1.0, 0.0, 1.0),
        ];
        let time = time.clamp(0.0, 1.0);
        let next = KEYS
            .iter()
            .position(|key| time <= key.0)
            .unwrap_or(4)
            .max(1);
        let (from, to) = (KEYS[next - 1], KEYS[next]);
        let part = (time - from.0) / (to.0 - from.0);
        let part = part * part * (3.0 - 2.0 * part);
        let mix = |a: f32, b: f32| a + (b - a) * part;
        Self {
            scale: vec2(mix(from.1, to.1), mix(from.2, to.2)),
            drop: mix(from.3, to.3),
            opacity: mix(from.4, to.4),
        }
    }

    /// Letters keep their shape and only move along with the rest.
    fn apply(self, shape: &mut Shape, pivot: Pos2) {
        let place = |at: Pos2| {
            pos2(
                pivot.x + (at.x - pivot.x) * self.scale.x,
                pivot.y + (at.y - pivot.y) * self.scale.y + self.drop,
            )
        };
        match shape {
            Shape::Vec(shapes) => {
                for shape in shapes {
                    self.apply(shape, pivot);
                }
                return;
            }
            Shape::Rect(rect) => {
                rect.rect.min = place(rect.rect.min);
                rect.rect.max = place(rect.rect.max);
            }
            Shape::Circle(circle) => circle.center = place(circle.center),
            Shape::LineSegment { points, .. } => {
                for point in points {
                    *point = place(*point);
                }
            }
            Shape::Path(path) => {
                for point in &mut path.points {
                    *point = place(*point);
                }
            }
            Shape::Mesh(mesh) => {
                for vertex in &mut std::sync::Arc::make_mut(mesh).vertices {
                    vertex.pos = place(vertex.pos);
                }
            }
            Shape::Text(text) => {
                let middle = text.galley.rect.center().to_vec2();
                text.pos = place(text.pos + middle) - middle;
                text.opacity_factor *= self.opacity;
                return;
            }
            _ => {}
        }
        eframe::egui::epaint::shape_transform::adjust_colors(shape, move |color| {
            *color = color.gamma_multiply(self.opacity);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_items_squash_once_and_settle_exactly() {
        let births = Births::default();
        assert_eq!(births.age("a", 0.0), None);
        births.add("a".into(), 10.0);
        births.add("b".into(), 10.0);
        assert_eq!(births.age("a", 10.1), Some(0.0));
        assert!(births.age("b", 10.1).unwrap() < 0.0);
        assert!(births.age("a", 10.3).is_some());
        assert_eq!(births.age("a", 10.6), None);
        assert_eq!(births.age("a", 10.7), None);
        births.add("late".into(), 20.0);
        assert_eq!(births.age("late", 30.0), None);

        let end = Pose::at(1.0);
        assert_eq!(
            (end.scale, end.drop, end.opacity),
            (vec2(1.0, 1.0), 0.0, 1.0)
        );
        for step in 0..=100 {
            let scale = Pose::at(step as f32 / 100.0).scale;
            assert!((0.88..=1.09).contains(&scale.x) && (0.88..=1.09).contains(&scale.y));
        }
        assert_eq!(Pose::at(-1.0).opacity, 0.0);
    }

    #[test]
    fn a_pressed_button_gives_way_and_springs_back() {
        let still = Vec2::splat(1.0);
        let held = Tap {
            down: 5.0,
            up: None,
        };
        assert_eq!(held.scale(5.0), Some(still));
        assert!(held.scale(9.0).unwrap().y < 0.9, "squashed while held");
        // Even a click shorter than the way down shows all of it.
        let quick = Tap {
            down: 5.0,
            up: Some(5.01),
        };
        assert!(quick.scale(5.0 + PRESS).unwrap().y < 0.9);
        assert!(quick.scale(5.0 + PRESS + 0.35 * SPRING).unwrap().y > 1.05);
        assert_eq!(quick.scale(5.0 + PRESS + SPRING), None);
    }
}
