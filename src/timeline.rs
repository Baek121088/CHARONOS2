use crate::lang::tr;
use crate::{
    menu::{self, Row},
    shortcuts::{Command, hint, with_hint},
    visual::*,
};
use eframe::egui::{Align2, Rect, Sense, Ui, pos2};

#[cfg(test)]
pub const LAST_FRAME: u32 = 96;

pub struct Marks<'a> {
    pub annotations: &'a [u32],
    pub notes: &'a [u32],
    pub bookmarks: &'a [u32],
}

/// Keys of one range that are being taken to another.
#[derive(Clone, Copy)]
pub struct Retime {
    pub from: (u32, u32),
    pub to: (u32, u32),
    /// The handle was let go.
    pub done: bool,
}

pub struct Timeline {
    pub frame: u32,
    pub playing: bool,
    pub repeat: bool,
    pub last_frame: u32,
    pub fps: f64,
    /// The range or one of its handles is being dragged.
    pub adjusting: bool,
    start: u32,
    end: u32,
    range_drag: Option<(u32, u32, f32)>,
    pub(crate) selection: Option<(u32, u32)>,
    select_from: Option<u32>,
    pub compact: bool,
    pub classic: bool,
    handle: Option<(usize, u32, u32, u32)>,
    /// How far the ends of the selection have to stay apart: each key needs a frame.
    least: u32,
    /// What the handles of the selection do to the keys in it.
    pub retime: Option<Retime>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            frame: 0,
            playing: false,
            repeat: true,
            last_frame: 0,
            fps: 24.0,
            adjusting: false,
            start: 0,
            end: 0,
            range_drag: None,
            selection: None,
            select_from: None,
            compact: false,
            classic: false,
            handle: None,
            least: 0,
            retime: None,
        }
    }
}

impl Timeline {
    pub fn load(&mut self, last_frame: u32, fps: f64) {
        self.frame = 0;
        self.playing = false;
        self.start = 0;
        self.end = last_frame;
        self.last_frame = last_frame;
        self.fps = fps;
        self.adjusting = false;
        self.range_drag = None;
        self.handle = None;
        self.retime = None;
        self.selection = None;
        self.select_from = None;
    }

    /// Go back to a range and a frame that were left before.
    pub fn restore(&mut self, range: Option<(u32, u32)>, frame: u32) {
        let (start, end) = range.unwrap_or((0, self.last_frame));
        self.end = end.min(self.last_frame);
        self.start = start.min(self.end);
        self.frame = frame.clamp(self.start, self.end);
    }

    pub fn toggle_play(&mut self) {
        if !self.playing && (self.frame < self.start || self.frame >= self.end) {
            self.frame = self.start;
        }
        self.playing = !self.playing;
    }

    /// An empty one that remembers whether videos begin repeating.
    pub fn repeating(repeats: bool) -> Self {
        Self {
            repeat: repeats,
            ..Self::default()
        }
    }

    pub fn bounds(&self) -> (u32, u32) {
        (self.start, self.end)
    }

    #[cfg(test)]
    pub fn set_range(&mut self, start: u32, end: u32) {
        (self.start, self.end) = (start, end);
        self.seek(self.frame);
    }

    pub fn use_selection(&mut self) {
        if let Some((first, last)) = self.selection.take() {
            (self.start, self.end) = (
                first.clamp(self.start, self.end),
                last.clamp(self.start, self.end),
            );
            self.seek(self.frame);
        }
    }

    pub fn reset_range(&mut self) {
        (self.start, self.end) = (0, self.last_frame);
        self.selection = None;
        self.seek(self.frame);
    }

    pub fn seek(&mut self, frame: u32) {
        self.frame = frame.clamp(self.start, self.end);
        self.playing = false;
    }

    pub fn step(&mut self, direction: i32) {
        self.seek(self.frame.saturating_add_signed(direction));
    }

    /// Move to the nearest mark inside the range. Returns false when there is none.
    pub fn jump_annotation(&mut self, marks: &[u32], forward: bool) -> bool {
        let in_range = |mark: u32| (self.start..=self.end).contains(&mark);
        let target = if forward {
            marks
                .iter()
                .copied()
                .find(|&mark| in_range(mark) && mark > self.frame)
        } else {
            marks
                .iter()
                .rev()
                .copied()
                .find(|&mark| in_range(mark) && mark < self.frame)
        };
        if let Some(frame) = target {
            self.seek(frame);
        }
        target.is_some()
    }

    #[cfg(test)]
    pub fn advance(&mut self, frames: u32) {
        if frames == 0 {
            return;
        }
        if self.repeat {
            let offset = if (self.start..=self.end).contains(&self.frame) {
                self.frame - self.start
            } else {
                0
            };
            let length = u64::from(self.end - self.start) + 1;
            self.frame = self.start + ((u64::from(offset) + u64::from(frames)) % length) as u32;
        } else {
            let next = self.frame.saturating_add(frames);
            self.frame = next.min(self.end);
            self.playing = next <= self.end;
        }
    }

    pub fn show(&mut self, ui: &mut Ui, area: Rect, marks: Marks<'_>, modes: &mut Modes) {
        let painter = ui.painter();
        fill(painter, area, 0, WINDOW);
        line(painter, area.left_top(), area.right_top(), BORDER);
        if self.compact {
            let y = area.center().y;
            let rect = Rect::from_min_max(
                pos2(area.left() + 13., y - 17.),
                pos2(area.right() - 218., y + 17.),
            );
            self.ruler(ui, rect, marks, modes);
            mono(
                ui.painter(),
                pos2(area.right() - 179., y),
                Align2::CENTER_CENTER,
                format!("{:.2} fps", self.fps),
                10.5,
                MUTED,
            );
            for (i, (action, on, title)) in [
                (
                    Transport::Play,
                    self.playing,
                    if self.playing {
                        tr("일시정지")
                    } else {
                        tr("재생")
                    },
                ),
                (Transport::Repeat, self.repeat, tr("구간 반복")),
                (Transport::Viewer, modes.viewer, tr("뷰어 모드")),
                (Transport::Full, modes.full, tr("전체화면")),
            ]
            .into_iter()
            .enumerate()
            {
                if action == Transport::Viewer && modes.full {
                    continue;
                }
                let hit = Rect::from_center_size(
                    pos2(area.right() - 123. + 29. * i as f32, y),
                    egui_size(26., 27.),
                );
                if transport_control(ui, hit, action, on, title).clicked() {
                    match action {
                        Transport::Full => modes.full = !modes.full,
                        Transport::Viewer => modes.viewer = !modes.viewer,
                        _ => self.activate(action),
                    }
                }
            }
            return;
        }
        let side_controls = area.width() >= 465.0;
        let ruler_width = area.width() - if side_controls { 235.0 } else { 28.0 };
        let room_for_range = ruler_width >= 123.0
            && area.height()
                >= if self.classic && side_controls {
                    70.
                } else {
                    89.
                };
        let reserved = match (side_controls, room_for_range) {
            (true, true) if self.classic => 35.,
            (true, true) => 47.0,
            (true, false) => 20.0,
            (false, true) => 76.0,
            (false, false) => 49.0,
        };
        let ruler_height = (area.height() - reserved).max(12.0);
        let ruler = inset(
            area,
            (14.0, if self.classic { 6. } else { 13.0 }),
            (ruler_width.max(26.0), ruler_height),
        );
        if room_for_range {
            self.range(
                ui,
                inset(
                    area,
                    (14.0, ruler.bottom() - area.top() + 4.0),
                    (ruler.width(), 23.0),
                ),
            );
        }
        self.ruler(ui, ruler, marks, modes);
        let controls = if side_controls {
            let left = ruler.right() + 9.0;
            let bottom = area.bottom() - 7.0;
            let top = (ruler.center().y - 14.5).min(bottom - 55.0);
            Rect::from_min_max(pos2(left, top), pos2(left + 198.0, bottom))
        } else {
            Rect::from_min_size(
                pos2(
                    area.left() + 9.0,
                    ruler.bottom() + if room_for_range { 29.0 } else { 3.0 },
                ),
                egui_size((area.width() - 18.0).max(54.0), 34.0),
            )
        };
        self.controls(ui, controls, !side_controls, modes);
    }

    fn ruler(&mut self, ui: &mut Ui, rect: Rect, marks: Marks<'_>, modes: &mut Modes) {
        let start = self.start;
        let span = self.end - start;
        let digits = self.end.max(1).ilog10() + 1;
        let label_width = (digits as f32 * 7.0 + 7.0).max(25.0);
        let axis = rect.shrink2(egui_size(label_width / 2.0, 0.0));
        let x_at = |frame| {
            if span == 0 {
                rect.center().x
            } else {
                frame_x(axis, frame - start, span)
            }
        };
        let pointer = ui.interact(rect, ui.id().with("time slider"), Sense::click_and_drag());
        let shift = ui.input(|input| input.modifiers.shift);
        let frame_here = |x| start + frame_at(axis, x, span);
        let handles = |(a, b): (u32, u32)| {
            let l = x_at(a.clamp(start, start + span));
            let r = x_at(b.clamp(start, start + span));
            let mid =
                ((l + r) * 0.5).clamp(rect.left() + 30., rect.right().max(rect.left() + 60.) - 30.);
            let make = |x, w| Rect::from_center_size(pos2(x, rect.center().y), egui_size(w, 18.));
            [
                make(l.min(mid - 20.), 16.),
                make(mid, 22.),
                make(r.max(mid + 20.), 16.),
            ]
        };
        let selected = self
            .selection
            .filter(|&(a, b)| b >= start && a <= start + span && rect.width() >= 64.);
        if pointer.drag_started()
            && !shift
            && let Some((a, b)) = selected
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
            && let Some(which) = handles((a, b)).iter().position(|r| r.contains(at))
        {
            let (a, b) = (a.max(start), b.min(start + span));
            self.handle = Some((which, a, b, frame_here(at.x)));
            let keys = marks.annotations.iter();
            let keys = keys.filter(|&&frame| (a..=b).contains(&frame)).count() as u32;
            self.least = keys.saturating_sub(1);
            self.playing = false;
        }
        if pointer.drag_started() && shift {
            self.select_from = ui
                .input(|input| input.pointer.press_origin())
                .map(|pos| start + frame_at(axis, pos.x, span));
            self.playing = false;
        }
        if let Some((which, a, b, origin)) = self.handle {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let delta = i64::from(frame_here(pos.x)) - i64::from(origin);
                let shift = |v: u32| {
                    (i64::from(v) + delta).clamp(start as i64, (start + span) as i64) as u32
                };
                let least = self.least;
                self.selection = Some(match which {
                    0 => (shift(a).min(b - least), b),
                    2 => (a, shift(b).max(a + least)),
                    _ => {
                        let left = shift(a).min(start + span - (b - a));
                        (left, left + (b - a))
                    }
                });
            }
            self.retime = self.selection.map(|to| Retime {
                from: (a, b),
                to,
                done: !pointer.dragged(),
            });
            if !pointer.dragged() {
                self.handle = None;
            }
        } else if let Some(anchor) = self.select_from {
            if let Some(pos) = ui.input(|input| input.pointer.interact_pos()) {
                let frame = start + frame_at(axis, pos.x, span);
                self.selection = Some((anchor.min(frame), anchor.max(frame)));
            }
            if !pointer.dragged() {
                self.select_from = None;
            }
        } else if (pointer.clicked() || pointer.dragged())
            && let Some(pos) = pointer.interact_pointer_pos()
        {
            let frame = start + frame_at(axis, pos.x, span);
            if !shift && selected.is_some_and(|s| handles(s).iter().any(|h| h.contains(pos))) {
                // A tap on a handle keeps the selection.
            } else if shift {
                self.selection = Some((self.frame.min(frame), self.frame.max(frame)));
                self.playing = false;
            } else {
                self.selection = None;
                self.seek(frame);
            }
        }

        let painter = ui.painter().with_clip_rect(rect);
        fill(
            &painter,
            rect,
            4,
            if self.classic { WINDOW } else { VIEWER },
        );
        if let Some((first, last)) = self
            .selection
            .filter(|&(first, last)| first <= self.end && last >= start)
        {
            let band = Rect::from_min_max(
                pos2(x_at(first.max(start)) - 2.0, rect.top() + 2.0),
                pos2(x_at(last.min(self.end)) + 2.0, rect.bottom() - 2.0),
            );
            fill(&painter, band, 2, accent_fill());
        }
        if self.classic {
            // Charonos 1: 7px rail, white cursor, red ticks below and flags above.
            use eframe::egui::{Color32, Shape, Stroke};
            let y = rect.center().y + 4.;
            let x = x_at(self.frame);
            fill(
                &painter,
                Rect::from_center_size(pos2(axis.center().x, y), egui_size(axis.width(), 7.)),
                2,
                Color32::from_rgb(42, 41, 39),
            );
            for &f in marks
                .bookmarks
                .iter()
                .filter(|&&f| f >= start && f <= start + span)
            {
                let x = x_at(f);
                painter.add(Shape::convex_polygon(
                    vec![
                        pos2(x - 3.5, y - 10.),
                        pos2(x + 3.5, y - 10.),
                        pos2(x, y - 5.),
                    ],
                    TEXT,
                    Stroke::NONE,
                ));
            }
            for (frames, ink) in [(marks.notes, SAND), (marks.annotations, ROSE)] {
                for &f in frames.iter().filter(|&&f| f >= start && f <= start + span) {
                    fill(
                        &painter,
                        Rect::from_center_size(pos2(x_at(f), y + 8.), egui_size(2., 4.)),
                        0,
                        ink,
                    );
                }
            }
            fill(
                &painter,
                Rect::from_center_size(pos2(x, y), egui_size(3., 15.)),
                2,
                STRONG,
            );
            mono(
                &painter,
                pos2(x, (y - 17.).max(rect.top() + 7.)),
                Align2::CENTER_CENTER,
                self.frame,
                12.,
                if marks.annotations.contains(&self.frame) {
                    Color32::from_rgb(166, 220, 181)
                } else {
                    STRONG
                },
            );
        } else if self.compact {
            let x = x_at(self.frame);
            let y = rect.bottom() - 7.;
            let rail = |l, r| Rect::from_min_max(pos2(l, y - 3.), pos2(r, y + 3.));
            fill(&painter, rail(axis.left(), axis.right()), 3, SELECTED);
            fill(&painter, rail(axis.left(), x), 3, accent_fill());
            for (points, color) in [
                (marks.notes, SAND),
                (marks.bookmarks, accent()),
                (marks.annotations, ROSE),
            ] {
                for &frame in points.iter().filter(|&&f| f >= start && f <= start + span) {
                    let x = x_at(frame);
                    line(&painter, pos2(x, y - 4.), pos2(x, y + 4.), color);
                }
            }
            fill(
                &painter,
                Rect::from_center_size(pos2(x, y), egui_size(3., 13.)),
                2,
                accent(),
            );
            mono(
                &painter,
                pos2(x, rect.top() + 9.),
                Align2::CENTER_CENTER,
                self.frame,
                11.,
                STRONG,
            );
        } else {
            let tick_end = rect.bottom() - 5.0;
            let mark_bottom = tick_end - 1.0;
            let major_height = (rect.height() * 0.42).clamp(8.0, (rect.height() - 24.0).max(8.0));
            let playhead = x_at(self.frame);
            let major = tick_interval(span, axis.width(), label_width + 8.0);
            let minor = tick_interval(span, axis.width(), 6.0).min(major);
            if let Some(first) = first_tick(self.start, minor) {
                for frame in (first..=self.end).step_by(minor as usize) {
                    if frame % major != 0 {
                        let x = x_at(frame);
                        line(
                            &painter,
                            pos2(x, tick_end - major_height * 0.45),
                            pos2(x, tick_end),
                            BORDER,
                        );
                    }
                }
            }
            let mut last_label_x = f32::NEG_INFINITY;
            let interior = first_tick(self.start, major)
                .into_iter()
                .flat_map(|first| (first..=self.end).step_by(major as usize))
                .filter(|&frame| frame > self.start && frame < self.end);
            for frame in std::iter::once(self.start)
                .chain(interior)
                .chain((span > 0).then_some(self.end))
            {
                let x = x_at(frame);
                line(
                    &painter,
                    pos2(x, tick_end - major_height),
                    pos2(x, tick_end),
                    MUTED.gamma_multiply(0.58),
                );
                let clear_of_end =
                    frame == self.start || frame == self.end || (x_at(self.end) - x >= label_width);
                if clear_of_end
                    && (x - last_label_x >= label_width)
                    && (x - playhead).abs() >= label_width
                {
                    mono(
                        &painter,
                        pos2(x, rect.top() + 10.0),
                        Align2::CENTER_CENTER,
                        frame,
                        10.5,
                        MUTED,
                    );
                    last_label_x = x;
                }
            }
            for &frame in marks
                .notes
                .iter()
                .filter(|&&frame| (self.start..=self.end).contains(&frame))
            {
                let x = x_at(frame);
                line(&painter, pos2(x, tick_end - 7.0), pos2(x, tick_end), SAND);
            }
            for &frame in marks
                .annotations
                .iter()
                .filter(|&&frame| (self.start..=self.end).contains(&frame))
            {
                let x = x_at(frame);
                painter.line_segment(
                    [pos2(x, rect.top() + 18.0), pos2(x, mark_bottom)],
                    eframe::egui::Stroke::new(1.35_f32, ROSE),
                );
            }

            for &frame in marks
                .bookmarks
                .iter()
                .filter(|&&frame| (self.start..=self.end).contains(&frame))
            {
                let x = x_at(frame);
                let y = rect.top() + 25.0;
                painter.add(eframe::egui::Shape::convex_polygon(
                    vec![
                        pos2(x, y - 4.0),
                        pos2(x + 4.0, y),
                        pos2(x, y + 4.0),
                        pos2(x - 4.0, y),
                    ],
                    accent(),
                    eframe::egui::Stroke::NONE,
                ));
            }

            line(
                &painter,
                pos2(playhead, rect.top() + 12.0),
                pos2(playhead, tick_end + 2.0),
                accent(),
            );
            let tag = Rect::from_center_size(
                pos2(playhead, rect.top() + 10.0),
                egui_size(label_width, 16.0),
            );
            fill(&painter, tag, 4, accent());
            mono(
                &painter,
                tag.center(),
                Align2::CENTER_CENTER,
                self.frame,
                10.5,
                VIEWER,
            );
            outline(&painter, rect, 4, BORDER);
        }
        if let Some(pair) = self
            .selection
            .filter(|&(a, b)| b >= start && a <= start + span && rect.width() >= 64.)
        {
            for (i, hit) in handles(pair).into_iter().enumerate() {
                let hot = pointer.hover_pos().is_some_and(|p| hit.contains(p))
                    || self.handle.is_some_and(|h| h.0 == i);
                if hot {
                    ui.ctx().set_cursor_icon(if i == 1 {
                        eframe::egui::CursorIcon::Grab
                    } else {
                        eframe::egui::CursorIcon::ResizeHorizontal
                    });
                }
                let pill = hit.shrink(1.);
                fill(
                    &painter,
                    pill,
                    8,
                    if hot { accent() } else { chosen_fill() },
                );
                for sign in [-1., 1.] {
                    if (i == 0 && sign > 0.) || (i == 2 && sign < 0.) {
                        continue;
                    }
                    let c = hit.center() + egui_size(sign * if i == 1 { 4. } else { 0. }, 0.);
                    painter.add(eframe::egui::Shape::line(
                        vec![
                            c + egui_size(-1.5 * sign, -3.5),
                            c + egui_size(1.8 * sign, 0.),
                            c + egui_size(-1.5 * sign, 3.5),
                        ],
                        eframe::egui::Stroke::new(1.5_f32, if hot { VIEWER } else { STRONG }),
                    ));
                }
            }
        }
        let popup = ui.id().with("timeline context");
        let trigger = menu::secondary_at(ui, rect);
        if let Some(at) = trigger {
            let frame = start + frame_at(axis, at.x, span);
            ui.data_mut(|data| data.insert_temp(popup.with("frame"), frame));
        }
        let target = ui.data_mut(|data| data.get_temp::<u32>(popup.with("frame")));
        menu::show(ui, popup, trigger, |ui| {
            let Some(frame) = target else { return true };
            menu::header(ui, tr("프레임"), &frame.to_string());
            let mut close = true;
            if menu::item(ui, tr("이 프레임으로 이동")) {
                self.seek(frame);
            } else if menu::item(ui, tr("재생 시작점으로 설정")) {
                self.start = frame.min(self.end);
                self.seek(self.frame);
            } else if menu::item(ui, tr("재생 끝점으로 설정")) {
                self.end = frame.max(self.start).min(self.last_frame);
                self.seek(self.frame);
            } else {
                close = false;
            }
            menu::divider(ui);
            let selected = self.selection.is_some();
            if Row::new(tr("선택을 재생 구간으로"))
                .enabled(selected)
                .show(ui)
                .clicked()
            {
                self.use_selection();
                close = true;
            }
            if menu::item(ui, tr("전체 재생 구간")) {
                self.reset_range();
                close = true;
            }
            if Row::new(tr("구간 반복"))
                .ticked(self.repeat)
                .show(ui)
                .clicked()
            {
                self.repeat = !self.repeat;
                close = true;
            }
            menu::divider(ui);
            if Row::new(tr("플레이블라스트…"))
                .enabled(modes.can_playblast)
                .show(ui)
                .clicked()
            {
                modes.playblast = true;
                close = true;
            }
            if Row::new(tr("내보내기…"))
                .detail(&hint(ui.ctx(), Command::Export))
                .enabled(modes.can_export)
                .show(ui)
                .clicked()
            {
                modes.export = true;
                close = true;
            }
            close
        });
    }

    fn range(&mut self, ui: &mut Ui, area: Rect) {
        use eframe::egui::CursorIcon;
        let digits = self.last_frame.max(1).ilog10() + 1;
        let field = (digits as f32 * 7.0 + 10.0).max(34.0);
        let offset = field + 6.0;
        let bar = inset(area, (offset, 3.0), (area.width() - 2.0 * offset, 17.0));
        let left = frame_x(bar, self.start, self.last_frame);
        let right = frame_x(bar, self.end, self.last_frame);
        let grip = 7.0;
        let center_x = (left + right) / 2.0;
        let edges = [
            (0, left - grip, (left + grip).min(center_x)),
            (1, left + grip, (right - grip).max(left + grip)),
            (2, (right - grip).max(center_x), right + grip),
        ];
        self.adjusting = false;
        for (part, min, max) in edges {
            if max <= min || self.last_frame == 0 {
                continue;
            }
            let hit = Rect::from_min_max(pos2(min, area.top()), pos2(max, area.bottom()));
            let cursor = if part == 1 {
                CursorIcon::Grab
            } else {
                CursorIcon::ResizeHorizontal
            };
            let response = ui
                .interact(hit, ui.id().with(("range grip", part)), Sense::drag())
                .on_hover_cursor(cursor);
            if response.drag_started()
                && let Some(origin) = ui.input(|input| input.pointer.press_origin())
            {
                self.range_drag = Some((self.start, self.end, origin.x));
            }
            self.adjusting |= response.dragged();
            if (response.dragged() || response.drag_stopped())
                && let Some((start, end, origin)) = self.range_drag
                && let Some(pos) = ui.input(|input| input.pointer.interact_pos())
            {
                let unit = f64::from((bar.width() - 10.0).max(1.0));
                let delta =
                    (f64::from(pos.x - origin) * f64::from(self.last_frame) / unit).round() as i64;
                let shift = |frame| i64::from(frame) + delta;
                match part {
                    0 => {
                        self.start = shift(start).clamp(0, i64::from(end.saturating_sub(1))) as u32
                    }
                    1 => {
                        let span = end - start;
                        self.start =
                            shift(start).clamp(0, i64::from(self.last_frame - span)) as u32;
                        self.end = self.start + span;
                    }
                    _ => {
                        self.end = shift(end).clamp(
                            i64::from(start.saturating_add(1).min(self.last_frame)),
                            i64::from(self.last_frame),
                        ) as u32
                    }
                }
                self.frame = self.frame.clamp(self.start, self.end);
            }
        }
        if !self.adjusting {
            self.range_drag = None;
        }

        let painter = ui.painter();
        for (value, x) in [(0, 0.0), (self.last_frame, area.width() - field)] {
            let rect = inset(area, (x, 2.0), (field, 19.0));
            fill(painter, rect, 3, PANEL);
            mono(
                painter,
                rect.center(),
                Align2::CENTER_CENTER,
                value,
                10.5,
                MUTED,
            );
        }
        fill(painter, bar, 4, VIEWER);
        outline(painter, bar, 4, BORDER);
        let left = frame_x(bar, self.start, self.last_frame);
        let right = frame_x(bar, self.end, self.last_frame);
        let band = Rect::from_min_max(pos2(left, bar.top() + 1.0), pos2(right, bar.bottom() - 1.0));
        fill(painter, band, 3, accent_fill());
        for x in [left, right] {
            let cap = Rect::from_center_size(pos2(x, bar.center().y), egui_size(4.0, 13.0));
            fill(painter, cap, 1, accent());
        }
        if band.width() >= field * 2.0 + 16.0 {
            mono(
                painter,
                pos2(left + 9.0, bar.center().y),
                Align2::LEFT_CENTER,
                self.start,
                10.5,
                TEXT,
            );
            mono(
                painter,
                pos2(right - 9.0, bar.center().y),
                Align2::RIGHT_CENTER,
                self.end,
                10.5,
                TEXT,
            );
        } else {
            let mid = if bar.right() - right > left - bar.left() {
                right + field * 0.75 + 8.0
            } else {
                left - field * 0.75 - 8.0
            };
            let value = if self.start == self.end {
                self.start.to_string()
            } else {
                format!("{}–{}", self.start, self.end)
            };
            mono(
                painter,
                pos2(mid, bar.center().y),
                Align2::CENTER_CENTER,
                value,
                10.5,
                SAND,
            );
        }
    }

    fn controls(&mut self, ui: &mut Ui, area: Rect, inline: bool, modes: &mut Modes) {
        let painter = ui.painter().clone();
        let frame = inset(area, (0.0, 0.0), (42.0, 29.0));
        mono(
            &painter,
            frame.center(),
            Align2::CENTER_CENTER,
            self.frame,
            12.0,
            accent(),
        );
        line(
            &painter,
            pos2(frame.right() + 1.0, frame.top() + 7.0),
            pos2(frame.right() + 1.0, frame.bottom() - 7.0),
            BORDER,
        );

        let named = |name: &str, command| with_hint(ui.ctx(), name, command);
        let play = if self.playing {
            tr("일시정지")
        } else {
            tr("재생")
        };
        let actions = [
            (Transport::First, named(tr("처음으로"), Command::First)),
            (Transport::Previous, named(tr("이전 프레임"), Command::Back)),
            (Transport::Play, named(play, Command::Play)),
            (Transport::Next, named(tr("다음 프레임"), Command::Forward)),
            (Transport::Last, named(tr("끝으로"), Command::Last)),
        ];
        let repeat = named(tr("구간 반복"), Command::Repeat);
        let full = named(tr("전체화면"), Command::Full);
        let pitch = if inline {
            ((area.width() - 51.0) / 8.0).clamp(10.0, 29.0)
        } else {
            29.0
        };
        for (index, (action, tooltip)) in actions.into_iter().enumerate() {
            let rect = inset(
                area,
                (47.0 + index as f32 * pitch, 0.0),
                (pitch - 2.0, 29.0),
            );
            let active = action == Transport::Play && self.playing;
            if transport_control(ui, rect, action, active, &tooltip).clicked() {
                self.activate(action);
            }
        }

        // The second row stands below the last three buttons of the first one.
        let second = |index: f32| {
            if inline {
                inset(
                    area,
                    (47.0 + (5.0 + index) * pitch, 3.0),
                    (pitch - 2.0, 23.0),
                )
            } else {
                inset(
                    area,
                    (47.0 + (2.0 + index) * pitch, area.height() - 23.0),
                    (pitch - 2.0, 23.0),
                )
            }
        };
        let name = if modes.viewer {
            tr("뷰어 모드 끄기")
        } else {
            tr("뷰어 모드")
        };
        if !modes.full
            && transport_control(ui, second(1.0), Transport::Viewer, modes.viewer, name).clicked()
        {
            modes.viewer = !modes.viewer;
        }
        let name = if modes.full {
            tr("전체화면 끝내기 (Esc)")
        } else {
            &full
        };
        if transport_control(ui, second(2.0), Transport::Full, modes.full, name).clicked() {
            modes.full = !modes.full;
        }
        if transport_control(ui, second(0.0), Transport::Repeat, self.repeat, &repeat).clicked() {
            self.activate(Transport::Repeat);
            ui.ctx().request_repaint();
        }
        let rate = if self.fps.fract().abs() < 0.001 {
            format!("{:.0} fps", self.fps)
        } else {
            format!("{:.2} fps", self.fps)
        };
        if !inline || area.width() >= 350.0 {
            let (at, align) = if inline {
                (
                    pos2(area.right() + 4.0, area.top() + 15.0),
                    Align2::RIGHT_CENTER,
                )
            } else {
                (
                    pos2(area.left() + 5.0, area.bottom() - 11.5),
                    Align2::LEFT_CENTER,
                )
            };
            mono(&painter, at, align, rate, 11.0, MUTED);
        }
    }

    fn activate(&mut self, action: Transport) {
        match action {
            Transport::First => self.seek(self.start),
            Transport::Previous => self.step(-1),
            Transport::Play => self.toggle_play(),
            Transport::Next => self.step(1),
            Transport::Last => self.seek(self.end),
            Transport::Repeat => self.repeat = !self.repeat,
            Transport::Viewer | Transport::Full => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Transport {
    First,
    Previous,
    Play,
    Next,
    Last,
    Repeat,
    Viewer,
    Full,
}

/// What of the program is shown around the viewer.
pub struct Modes {
    pub viewer: bool,
    pub full: bool,
    pub can_playblast: bool,
    pub can_export: bool,
    pub playblast: bool,
    /// The window with all formats.
    pub export: bool,
}

fn transport_control(
    ui: &mut Ui,
    rect: Rect,
    icon: Transport,
    active: bool,
    name: &str,
) -> eframe::egui::Response {
    let response = ui.interact(
        rect,
        ui.id().with(("transport", icon)),
        eframe::egui::Sense::click(),
    );
    let repeat = icon == Transport::Repeat;
    let active = if repeat {
        active ^ response.clicked()
    } else {
        active
    };
    let response = if repeat {
        response.widget_info(|| {
            eframe::egui::WidgetInfo::selected(
                eframe::egui::WidgetType::Checkbox,
                true,
                active,
                name,
            )
        });
        response.on_hover_text(if active {
            tr("구간 반복 켜짐 · 클릭해 끄기")
        } else {
            tr("구간 반복 꺼짐 · 클릭해 켜기")
        })
    } else {
        response.widget_info(|| {
            eframe::egui::WidgetInfo::labeled(eframe::egui::WidgetType::Button, true, name)
        });
        response.on_hover_text(name)
    };
    let painter = ui.painter();
    let lit = response.hovered() || response.has_focus();
    if repeat && (active || lit) {
        fill(painter, rect, 4, if active { accent() } else { RAISED });
        if response.has_focus() {
            outline(painter, rect, 4, if active { STRONG } else { accent() });
        }
    }
    let color = if repeat && active {
        VIEWER
    } else if lit || active {
        accent()
    } else if matches!(
        icon,
        Transport::Repeat | Transport::Viewer | Transport::Full
    ) {
        MUTED
    } else {
        TEXT
    };
    let scale = if repeat {
        (rect.width() / 18.0).min(1.0)
    } else {
        1.0
    };
    let point = |(x, y): (f32, f32)| rect.center() + egui_size(x, y) * scale;
    let stroke = eframe::egui::Stroke::new(1.4_f32, color);
    let draw = |points: &[(f32, f32)]| {
        painter.add(eframe::egui::Shape::line(
            points.iter().copied().map(point).collect(),
            stroke,
        ));
    };
    let triangle = |points: [(f32, f32); 3]| {
        painter.add(eframe::egui::Shape::convex_polygon(
            points.into_iter().map(point).collect(),
            color,
            eframe::egui::Stroke::NONE,
        ));
    };
    match icon {
        Transport::First | Transport::Last => {
            let direction = if icon == Transport::First { -1.0 } else { 1.0 };
            draw(&[(direction * 5.8, -4.5), (direction * 5.8, 4.5)]);
            triangle([
                (direction * 3.6, 0.0),
                (-direction * 3.8, -4.3),
                (-direction * 3.8, 4.3),
            ]);
        }
        Transport::Previous | Transport::Next => {
            let direction = if icon == Transport::Previous {
                -1.0
            } else {
                1.0
            };
            draw(&[
                (-direction * 2.2, -3.9),
                (direction * 2.2, 0.0),
                (-direction * 2.2, 3.9),
            ]);
        }
        Transport::Play if active => {
            draw(&[(-2.1, -4.5), (-2.1, 4.5)]);
            draw(&[(2.1, -4.5), (2.1, 4.5)]);
        }
        Transport::Play => triangle([(-3.7, -5.1), (5.4, 0.0), (-3.7, 5.1)]),
        Transport::Repeat => {
            draw(&[(-6.2, -0.4), (-6.2, -2.8), (-4.6, -4.2), (5.7, -4.2)]);
            draw(&[(3.0, -6.7), (5.7, -4.2), (3.0, -1.7)]);
            draw(&[(6.2, 0.4), (6.2, 2.8), (4.6, 4.2), (-5.7, 4.2)]);
            draw(&[(-3.0, 6.7), (-5.7, 4.2), (-3.0, 1.7)]);
        }
        Transport::Viewer => {
            let icon = include_str!("../assets/eye.svg");
            crate::library::paint_svg(ui.ctx(), painter, rect.center(), icon, 18.0, color);
        }
        Transport::Full => {
            crate::library::paint_svg(
                ui.ctx(),
                painter,
                rect.center(),
                include_str!("../assets/deck/maximize.svg"),
                16.,
                color,
            );
        }
    }
    response
}

fn egui_size(x: f32, y: f32) -> eframe::egui::Vec2 {
    eframe::egui::vec2(x, y)
}

fn frame_x(rect: Rect, frame: u32, last_frame: u32) -> f32 {
    let usable = rect.shrink2(egui_size(5.0, 0.0));
    usable.left() + usable.width() * (f64::from(frame) / f64::from(last_frame.max(1))) as f32
}

fn frame_at(rect: Rect, x: f32, last_frame: u32) -> u32 {
    let usable = rect.shrink2(egui_size(5.0, 0.0));
    let offset = ((x - usable.left()) / usable.width()).clamp(0.0, 1.0);
    (f64::from(offset) * f64::from(last_frame)).round() as u32
}

fn tick_interval(span: u32, width: f32, spacing: f32) -> u32 {
    let target = (f64::from(span) * f64::from(spacing) / f64::from(width.max(1.0)))
        .ceil()
        .max(1.0) as u32;
    let magnitude = 10_u32.pow(target.ilog10());
    [1_u32, 2, 5, 10]
        .map(|step| step.saturating_mul(magnitude))
        .into_iter()
        .find(|&step| step >= target)
        .unwrap_or(u32::MAX)
}

fn first_tick(start: u32, interval: u32) -> Option<u32> {
    start.div_ceil(interval).checked_mul(interval)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_range_wraps_inclusively() {
        let mut timeline = Timeline {
            frame: 72,
            start: 24,
            end: 72,
            repeat: true,
            ..Timeline::default()
        };
        timeline.advance(1);
        assert_eq!(timeline.frame, 24);
        timeline.advance(50);
        assert_eq!(timeline.frame, 25);
    }

    #[test]
    fn slider_round_trips_every_frame() {
        let bar = Rect::from_min_size(pos2(12.0, 20.0), egui_size(670.0, 40.0));
        for frame in 0..=LAST_FRAME {
            assert_eq!(
                frame_at(bar, frame_x(bar, frame, LAST_FRAME), LAST_FRAME),
                frame
            );
        }
        assert_eq!(frame_at(bar, 0.0, LAST_FRAME), 0);
        assert_eq!(frame_at(bar, 2000.0, LAST_FRAME), LAST_FRAME);
    }
}
