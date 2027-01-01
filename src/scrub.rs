//! Alt-drag seeks by distance. Native positions stay in physical desktop pixels
//! even when an adjacent screen has a different scale or a negative origin.
use crate::{dock::desktop_cursor, timeline::Timeline};
use eframe::egui::{self, Pos2, Rect, Ui, pos2};

pub struct Scrub {
    last: Pos2,
    displays: Vec<Rect>,
    scale: f32,
    remainder: f32,
    native: bool,
}

impl Scrub {
    pub fn update(
        active: &mut Option<Self>,
        ui: &Ui,
        area: Rect,
        timeline: &mut Timeline,
        enabled: bool,
    ) -> bool {
        let (start, down, local, focused, touch) = ui.input(|i| {
            (
                i.modifiers.alt
                    && i.pointer.primary_pressed()
                    && i.pointer.press_origin().is_some_and(|p| area.contains(p)),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
                i.focused,
                i.any_touches(),
            )
        });
        if !enabled || !focused || !down {
            return active.take().is_some();
        }
        if active.is_none()
            && start
            && let Some(at) = local
            && ui.ctx().layer_id_at(at) == Some(ui.layer_id())
        {
            let cursor = if touch { None } else { desktop_cursor() };
            let native = cursor.is_some();
            *active = Some(Self {
                last: cursor.unwrap_or(at),
                native,
                displays: if native { displays() } else { Vec::new() },
                scale: if native {
                    ui.ctx().pixels_per_point()
                } else {
                    1.
                },
                remainder: 0.,
            });
            timeline.playing = false;
        }
        let Some(drag) = active else {
            return false;
        };
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        if let Some(at) = if drag.native { desktop_cursor() } else { local } {
            let dx = at.x - drag.last.x;
            drag.remainder += dx / (5. * drag.scale);
            let steps = drag.remainder.trunc() as i32;
            if steps != 0 {
                timeline.step(steps);
                drag.remainder -= steps as f32;
            }
            drag.last = at;
            if drag.native
                && let Some(target) = wrap(&drag.displays, at, dx)
                && set_cursor(target)
            {
                // Exclude the synthetic motion from the next frame's delta.
                drag.last = target;
            }
        }
        ui.ctx().request_repaint();
        true
    }
}

fn wrap(screens: &[Rect], at: Pos2, dx: f32) -> Option<Pos2> {
    let contains =
        |r: &&Rect| at.x >= r.left() && at.x < r.right() && at.y >= r.top() && at.y < r.bottom();
    let screen = screens.iter().find(contains)?;
    let right = dx > 0.;
    if dx == 0. || (right && at.x < screen.right() - 1.) || (!right && at.x > screen.left()) {
        return None;
    }
    // Let Windows cross a shared edge naturally. For misaligned displays,
    // choose the next horizontal screen and clamp to its real vertical extent.
    let next = screens
        .iter()
        .filter(|r| {
            if right {
                r.left() >= screen.right()
            } else {
                r.right() <= screen.left()
            }
        })
        .min_by_key(|r| {
            (
                (if right { r.left() } else { -r.right() }) as i32,
                (r.clamp(at).y - at.y).abs() as i32,
            )
        });
    let target = next.or_else(|| {
        screens
            .iter()
            .filter(|r| r.top() <= at.y && at.y < r.bottom() || r.intersects(*screen))
            .min_by_key(|r| {
                if right {
                    r.left() as i32
                } else {
                    -r.right() as i32
                }
            })
    })?;
    if next.is_some()
        && (if right {
            target.left() == screen.right()
        } else {
            target.right() == screen.left()
        })
        && at.y >= target.top()
        && at.y < target.bottom()
    {
        return None;
    }
    Some(pos2(
        if right {
            target.left() + 2.
        } else {
            target.right() - 3.
        },
        at.y.clamp(target.top(), target.bottom() - 1.),
    ))
}

#[cfg(all(windows, not(test)))]
fn displays() -> Vec<Rect> {
    use windows_sys::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
    };
    unsafe extern "system" fn collect(_: HMONITOR, _: HDC, r: *mut RECT, data: isize) -> i32 {
        // SAFETY: EnumDisplayMonitors synchronously supplies a monitor rect and our vector.
        let (r, list) = unsafe { (&*r, &mut *(data as *mut Vec<Rect>)) };
        list.push(Rect::from_min_max(
            pos2(r.left as f32, r.top as f32),
            pos2(r.right as f32, r.bottom as f32),
        ));
        1
    }
    let mut list = Vec::<Rect>::new();
    // SAFETY: list lives for the whole synchronous enumeration.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect),
            &mut list as *mut _ as isize,
        );
    }
    list
}

#[cfg(all(windows, not(test)))]
fn set_cursor(p: Pos2) -> bool {
    // SAFETY: SetCursorPos takes two integer screen coordinates.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(p.x as i32, p.y as i32) != 0
    }
}
#[cfg(any(not(windows), test))]
fn displays() -> Vec<Rect> {
    Vec::new()
}
#[cfg(any(not(windows), test))]
fn set_cursor(_: Pos2) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uneven_dual_monitors() {
        let screens = [
            Rect::from_min_max(pos2(-1920., 120.), pos2(0., 1200.)),
            Rect::from_min_max(pos2(0., 0.), pos2(2560., 1440.)),
        ];
        assert_eq!(wrap(&screens, pos2(-1., 350.), 8.), None);
        assert_eq!(
            wrap(&screens, pos2(2559., 350.), 8.),
            Some(pos2(-1918., 350.))
        );
        assert_eq!(
            wrap(&screens, pos2(-1920., 350.), -2.),
            Some(pos2(2557., 350.))
        );
        assert_eq!(wrap(&screens, pos2(0., 20.), -2.), Some(pos2(-3., 120.)));
        assert_eq!(
            wrap(&screens[1..], pos2(2559., 320.), 2.),
            Some(pos2(2., 320.))
        );
    }
}
