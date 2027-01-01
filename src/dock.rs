use crate::lang::tr;
use crate::visual::*;
use eframe::egui::{
    self, Context, CursorIcon, Pos2, Rect, Sense, Ui, Vec2, ViewportCommand, ViewportId, pos2, vec2,
};

/// Height of the title bar of a separate window.
pub const TITLE_HEIGHT: f32 = 28.0;
const TOOLS_HEIGHT: f32 = TITLE_HEIGHT + 41.0;
/// Annotation window with its tools below each other.
const UPRIGHT_TOOLS: Vec2 = vec2(88.0, TITLE_HEIGHT + 456.0);
/// How close the pointer or a window edge must come to an edge to attach there.
const POINTER_REACH: f32 = 30.0;
const INNER_REACH: f32 = 14.0;
const WINDOW_REACH: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Panel {
    Media,
    Tools,
    Viewer,
    Notes,
    Timeline,
    Deck,
}

impl Panel {
    pub const ALL: [Self; 6] = [
        Self::Media,
        Self::Tools,
        Self::Viewer,
        Self::Notes,
        Self::Timeline,
        Self::Deck,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Deck => tr("빠른 실행"),
            Self::Media => tr("미디어"),
            Self::Tools => tr("주석"),
            Self::Viewer => tr("뷰어"),
            Self::Notes => tr("피드백"),
            Self::Timeline => tr("타임라인"),
        }
    }

    fn home(self) -> Place {
        match self {
            Self::Deck => Place::UnderMedia,
            Self::Media | Self::Tools => Place::Left,
            Self::Viewer => Place::Center,
            Self::Notes => Place::Right,
            Self::Timeline => Place::Bottom,
        }
    }

    fn float_size(self) -> egui::Vec2 {
        match self {
            Self::Deck => vec2(230., TITLE_HEIGHT + 100.),
            Self::Media => vec2(300.0, 480.0),
            Self::Tools => vec2(440.0, TOOLS_HEIGHT),
            Self::Viewer => vec2(720.0, 450.0),
            Self::Notes => vec2(300.0, 330.0),
            Self::Timeline => vec2(660.0, TITLE_HEIGHT + 120.0),
        }
    }

    fn float_min(self) -> Vec2 {
        match self {
            Self::Deck => vec2(108., TITLE_HEIGHT + 54.),
            Self::Tools => vec2(280.0, TOOLS_HEIGHT),
            Self::Timeline => vec2(300.0, TITLE_HEIGHT + 118.0),
            _ => vec2(180.0, TITLE_HEIGHT + 120.0),
        }
    }

    pub fn viewport(self) -> ViewportId {
        ViewportId::from_hash_of(("charonos floating panel", self))
    }

    /// The narrowest strip that still shows everything the panel needs.
    fn min_extent(self, place: Place) -> f32 {
        let [flat, side] = match self {
            Self::Deck => [80., 110.],
            Self::Media => [84.0, 140.0],
            Self::Tools => [36.0, 40.0],
            Self::Viewer => [120.0, 200.0],
            Self::Notes => [110.0, 170.0],
            Self::Timeline => [100.0, 240.0],
        };
        if place.is_side() { side } else { flat }
    }

    fn extent(self, place: Place) -> f32 {
        let side = place.is_side();
        match self {
            Self::Deck => {
                if side {
                    181.
                } else {
                    112.
                }
            }
            Self::Media => {
                if side {
                    181.0
                } else {
                    148.0
                }
            }
            Self::Tools => self.min_extent(place),
            Self::Viewer => {
                if side {
                    350.0
                } else {
                    200.0
                }
            }
            Self::Notes => {
                if side {
                    238.0
                } else {
                    160.0
                }
            }
            Self::Timeline => {
                if side {
                    366.0
                } else {
                    118.0
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Left,
    Right,
    Top,
    Bottom,
    Center,
    Floating,
    Hidden,
    UnderMedia,
}

impl Place {
    fn is_side(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    pub const OPTIONS: [Self; 6] = [
        Self::Left,
        Self::Right,
        Self::Top,
        Self::Bottom,
        Self::Center,
        Self::Floating,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Left => tr("왼쪽"),
            Self::Right => tr("오른쪽"),
            Self::Top => tr("위쪽"),
            Self::Bottom => tr("아래쪽"),
            Self::Center => tr("가운데"),
            Self::Floating => tr("별도 창"),
            Self::Hidden => tr("숨김"),
            Self::UnderMedia => tr("미디어 아래"),
        }
    }
}

/// A panel that follows the pointer. The viewport where the button went down keeps the mouse.
struct Move {
    panel: Panel,
    owner: ViewportId,
    /// From the corner of the window to the pointer.
    grab: Vec2,
    /// Frames since the system saw the button up without the window noticing.
    released: u8,
    /// Frames until a new window has reached its place and may be seen.
    unseen: u8,
}

pub struct Dock {
    places: [Place; 6],
    previous: [Place; 6],
    /// Panels on the same side, from the edge of the window inwards.
    order: [Panel; 6],
    /// Chosen sizes, separately for top or bottom and for the sides.
    sizes: [[Option<f32>; 2]; 6],
    positions: [Option<Pos2>; 6],
    main: Rect,
    room: Rect,
    /// Corner of the main window on the desktop, in pixels, and its display scale.
    root_origin: Vec2,
    root_scale: f32,
    moving: Option<Move>,
    /// The annotation tools were last docked at a side, so their window is upright too.
    upright: bool,
    /// Separate windows that already belong to the main window.
    owned: [bool; 6],
    /// How much of its height the timeline has: none without a video.
    pub legacy: bool,
    deck_target: Option<Rect>,
    pub compact: bool,
    pub timeline_share: f32,
    /// Only the viewer and the timeline are shown; the places of the others are kept.
    focused: bool,
}

impl Default for Dock {
    fn default() -> Self {
        let previous = Panel::ALL.map(Panel::home);
        let mut places = previous;
        places[Panel::Notes as usize] = Place::Hidden;
        Self {
            places,
            previous,
            order: Panel::ALL,
            sizes: [[None; 2]; 6],
            positions: [None; 6],
            main: Rect::ZERO,
            room: Rect::ZERO,
            root_origin: Vec2::ZERO,
            root_scale: 1.0,
            moving: None,
            upright: true,
            owned: [false; 6],
            legacy: false,
            deck_target: None,
            compact: false,
            timeline_share: 1.0,
            focused: false,
        }
    }
}

impl Dock {
    pub fn place(&self, panel: Panel) -> Place {
        self.places[panel as usize]
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn focus(&mut self, on: bool) {
        if self.focused != on {
            self.focused = on;
            self.close_windows();
        }
    }

    /// Where a panel is right now, which is not its own place while only the viewer is shown.
    fn current(&self, panel: Panel) -> Place {
        match (panel, self.place(panel)) {
            (_, place) if !self.focused => place,
            (Panel::Viewer, _) => Place::Center,
            (Panel::Timeline, Place::Hidden) => Place::Hidden,
            (Panel::Timeline, _) => Place::Bottom,
            _ => Place::Hidden,
        }
    }

    pub fn set(&mut self, panel: Panel, place: Place) {
        self.focus(false);
        let index = panel as usize;
        if self.places[index] != Place::Hidden {
            self.previous[index] = self.places[index];
        }
        self.places[index] = place;
        if panel == Panel::Tools && !matches!(place, Place::Floating | Place::Hidden) {
            self.upright = place.is_side();
        }
        self.owned[index] = false;
        self.positions[index] = None;
    }

    pub fn reveal(&mut self, panel: Panel) {
        if self.place(panel) == Place::Hidden {
            self.set(panel, self.previous[panel as usize]);
        }
    }

    pub fn toggle(&mut self, panel: Panel) {
        if self.current(panel) == Place::Hidden {
            self.focus(false);
            self.reveal(panel);
        } else {
            self.set(panel, Place::Hidden);
        }
    }

    pub fn toggle_floating(&mut self, panel: Panel, origin: Option<Pos2>) {
        if self.place(panel) == Place::Floating {
            let prior = self.previous[panel as usize];
            self.set(
                panel,
                if prior == Place::Floating {
                    panel.home()
                } else {
                    prior
                },
            );
        } else {
            self.detach(panel, origin);
        }
    }

    pub fn position(&self, panel: Panel) -> Option<Pos2> {
        self.positions[panel as usize]
    }

    pub fn upright_tools(&self) -> bool {
        self.upright
    }

    /// First and smallest size of a separate window.
    pub fn float_sizes(&self, panel: Panel) -> (Vec2, Vec2) {
        if panel == Panel::Tools && self.upright {
            (UPRIGHT_TOOLS, vec2(UPRIGHT_TOOLS.x, 300.0))
        } else {
            (panel.float_size(), panel.float_min())
        }
    }

    pub fn layout(&mut self, ui: &Ui, area: Rect) -> [Option<Rect>; 6] {
        self.main = area;
        self.root_scale = ui.ctx().pixels_per_point();
        self.root_origin = window_corner(ui.ctx(), ViewportId::ROOT) * self.root_scale;
        let (rects, room) = self.arrange(area);
        self.deck_target =
            rects[Panel::Media as usize].map(|r| r.with_min_y((r.bottom() - 112.).max(r.top())));
        self.room = room;
        rects
    }

    fn extent(&self, panel: Panel, place: Place) -> f32 {
        if panel == Panel::Timeline && self.compact && !place.is_side() {
            return 46. * self.timeline_share;
        }
        if panel == Panel::Timeline && self.legacy && !place.is_side() {
            return self.sizes[panel as usize][0].map_or(76., |h| (h - 42.).max(76.))
                * self.timeline_share;
        }
        self.sizes[panel as usize][usize::from(place.is_side())]
            .unwrap_or_else(|| panel.extent(place))
            * if panel == Panel::Timeline {
                self.timeline_share
            } else {
                1.0
            }
    }

    fn is_shown(&self, panel: Panel) -> bool {
        panel != Panel::Timeline || self.timeline_share > 0.0
    }

    /// Rectangles of the docked panels and what is left between them.
    fn arrange(&self, mut room: Rect) -> ([Option<Rect>; 6], Rect) {
        let mut rects = [None; 6];
        // Keep the full-width timeline and existing media/sidebar order at startup.
        for place in [Place::Bottom, Place::Top, Place::Left, Place::Right] {
            let panels = self
                .order
                .into_iter()
                .filter(|&panel| self.current(panel) == place && self.is_shown(panel));
            let wanted: f32 = panels.clone().map(|panel| self.extent(panel, place)).sum();
            if wanted == 0.0 {
                continue;
            }
            let available = (span(room, place) - reserve(room, place)).max(0.0);
            let scale = (available / wanted).min(1.0);
            for panel in panels {
                let length = self.extent(panel, place) * scale;
                let mut rect = room;
                match place {
                    Place::Left => {
                        rect.max.x = room.left() + length;
                        room.min.x = rect.right();
                    }
                    Place::Right => {
                        rect.min.x = room.right() - length;
                        room.max.x = rect.left();
                    }
                    Place::Top => {
                        rect.max.y = room.top() + length;
                        room.min.y = rect.bottom();
                    }
                    Place::Bottom => {
                        rect.min.y = room.bottom() - length;
                        room.max.y = rect.top();
                    }
                    _ => unreachable!(),
                }
                rects[panel as usize] = Some(rect);
            }
        }
        let center = self
            .order
            .into_iter()
            .filter(|&panel| self.current(panel) == Place::Center && self.is_shown(panel));
        let width = room.width() / center.clone().count().max(1) as f32;
        for (index, panel) in center.enumerate() {
            rects[panel as usize] = Some(Rect::from_min_size(
                pos2(room.left() + index as f32 * width, room.top()),
                vec2(width, room.height()),
            ));
        }
        (rects, room)
    }

    /// Let the inner edge of every docked panel be dragged. A double click restores its size.
    pub fn splitters(&mut self, ui: &Ui, rects: &[Option<Rect>; 6]) {
        for panel in Panel::ALL {
            if self.compact && panel == Panel::Timeline && !self.current(panel).is_side() {
                continue;
            }
            let place = self.current(panel);
            let Some(rect) = rects[panel as usize] else {
                continue;
            };
            let edge = match place {
                Place::Left => Rect::from_min_max(rect.right_top(), rect.right_bottom()),
                Place::Right => Rect::from_min_max(rect.left_top(), rect.left_bottom()),
                Place::Top => Rect::from_min_max(rect.left_bottom(), rect.right_bottom()),
                Place::Bottom => Rect::from_min_max(rect.left_top(), rect.right_top()),
                _ => continue,
            };
            let side = place.is_side();
            let (reach, cursor) = if side {
                (vec2(3.0, 0.0), CursorIcon::ResizeHorizontal)
            } else {
                (vec2(0.0, 3.0), CursorIcon::ResizeVertical)
            };
            let response = ui
                .interact(
                    edge.expand2(reach),
                    ui.id().with(("panel edge", panel)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(cursor);
            let size = &mut self.sizes[panel as usize][usize::from(side)];
            if response.double_clicked() {
                *size = None;
                ui.ctx().request_repaint();
            } else if response.dragged()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let length = match place {
                    Place::Left => pointer.x - rect.left(),
                    Place::Right => rect.right() - pointer.x,
                    Place::Top => pointer.y - rect.top(),
                    _ => rect.bottom() - pointer.y,
                };
                let free = span(self.room, place) - if side { 165.0 } else { 100.0 };
                let least = if panel == Panel::Timeline && self.legacy && !side {
                    76.
                } else {
                    panel.min_extent(place)
                };
                let size_value = length.clamp(least, (span(rect, place) + free).max(least));
                *size = Some(if panel == Panel::Timeline && self.legacy && !side {
                    size_value + 42.
                } else {
                    size_value
                });
                ui.ctx().request_repaint();
            }
            if response.hovered() || response.dragged() {
                fill(ui.painter(), edge.expand2(reach / 3.0), 0, accent());
            }
        }
    }

    /// The small mark that pulls a docked panel out into its own window.
    pub fn handle(&mut self, ui: &mut Ui, panel: Panel, area: Rect) {
        let (hitbox, mark) = Self::grip_rects(panel, area);
        let grip = ui.interact(
            hitbox,
            ui.id().with(("dock handle", panel)),
            Sense::click_and_drag(),
        );
        grip.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("별도 창으로 분리"))
        });
        fill(
            ui.painter(),
            mark,
            1,
            if grip.hovered() { accent() } else { SELECTED },
        );
        let grip = grip.on_hover_cursor(CursorIcon::Grab);
        if grip.double_clicked() {
            let at = hitbox.center() + self.root_origin / self.root_scale;
            self.toggle_floating(panel, Some(at + vec2(16.0, 18.0)));
            ui.ctx().request_repaint();
            return;
        }
        if let Some(press) = pulled(ui, &grip) {
            let width = self.float_sizes(panel).0.x;
            let buttons = title_buttons(width);
            let grab = vec2(
                (press.x - area.left()).clamp(12.0, width - buttons - 6.0),
                TITLE_HEIGHT / 2.0,
            );
            self.detach(panel, None);
            self.start_move(ui.ctx(), panel, grab, 3);
        }
    }

    /// Title bar of a separate window: drag it, double-click it to attach, minimize or close.
    pub fn title_bar(&mut self, ui: &mut Ui, panel: Panel, bar: Rect) {
        let ctx = ui.ctx().clone();
        fill(ui.painter(), bar, 0, PANEL);
        line(ui.painter(), bar.left_bottom(), bar.right_bottom(), BORDER);
        label(
            ui.painter(),
            pos2(bar.left() + 11.0, bar.center().y),
            panel.title(),
            11.5,
            STRONG,
        );
        let buttons = title_buttons(bar.width());
        let drag = ui.interact(
            bar.with_max_x(bar.right() - buttons),
            ui.id().with("panel title"),
            Sense::click_and_drag(),
        );
        if drag.double_clicked() {
            self.toggle_floating(panel, None);
            ctx.request_repaint_of(ViewportId::ROOT);
        } else if let Some(press) = pulled(ui, &drag) {
            self.start_move(&ctx, panel, press.to_vec2(), 0);
        }
        for (index, name) in [tr("최소화"), tr("닫기")].into_iter().enumerate() {
            let rect = Rect::from_min_size(
                pos2(bar.right() - buttons / 2.0 * (2 - index) as f32, bar.top()),
                vec2(buttons / 2.0, bar.height()),
            );
            let button = ui.interact(rect, ui.id().with(("panel button", index)), Sense::click());
            button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
            let close = index == 1;
            let active = button.hovered() || button.has_focus();
            if active {
                fill(
                    ui.painter(),
                    rect,
                    0,
                    if close {
                        crate::chrome::CLOSE
                    } else {
                        SELECTED
                    },
                );
            }
            crate::chrome::paint_caption_glyph(
                ui.painter(),
                rect.center(),
                if close { 2 } else { 0 },
                false,
                if active { STRONG } else { MUTED },
            );
            if button.clicked() {
                if close {
                    self.set(panel, Place::Hidden);
                    ctx.request_repaint_of(ViewportId::ROOT);
                } else {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
            }
        }
    }

    fn start_move(&mut self, ctx: &Context, panel: Panel, grab: Vec2, unseen: u8) {
        self.moving = Some(Move {
            panel,
            owner: ctx.viewport_id(),
            grab,
            released: 0,
            unseen,
        });
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    pub fn is_visible(&self, panel: Panel) -> bool {
        self.owned[panel as usize]
            && !matches!(&self.moving, Some(moving) if moving.panel == panel && moving.unseen > 0)
    }

    pub fn window_title(panel: Panel) -> String {
        format!("{} · CHARONOS", panel.title())
    }

    /// The separate windows are gone until the workspace opens again.
    pub fn has_windows(&self) -> bool {
        Panel::ALL
            .into_iter()
            .any(|panel| self.place(panel) == Place::Floating)
    }

    pub fn close_windows(&mut self) {
        self.owned = [false; 6];
        self.moving = None;
    }

    /// Keep a new separate window in front of the main window.
    pub fn adopt(&mut self, ctx: &Context, panel: Panel) {
        if !self.owned[panel as usize] {
            put_in_front(&Self::window_title(panel));
            self.owned[panel as usize] = true;
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    /// Keep the dragged window under the pointer and attach it where it is let go.
    pub fn follow(&mut self, ctx: &Context) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        moving.unseen = moving.unseen.saturating_sub(1);
        let Move {
            panel, owner, grab, ..
        } = *moving;
        let (scale, local, down) = ctx.input_for(owner, |input| {
            (
                input.pixels_per_point,
                input.pointer.latest_pos().unwrap_or_default(),
                input.pointer.primary_down(),
            )
        });
        let cursor = desktop_cursor()
            .unwrap_or_else(|| (local.to_vec2() + window_corner(ctx, owner)).to_pos2() * scale);
        let corner = cursor / scale - grab;
        self.positions[panel as usize] = Some(corner);
        ctx.request_repaint();
        // Let the window that holds the mouse see the release before it may be closed.
        let waiting = match &mut self.moving {
            Some(moving) if !button_down() => {
                moving.released += 1;
                moving.released < 20
            }
            _ => true,
        };
        let size = ctx
            .input_for(panel.viewport(), |input| input.viewport().outer_rect)
            .map_or(self.float_sizes(panel).0, |rect| rect.size());
        let on_main = |at: Pos2| ((at.to_vec2() - self.root_origin) / self.root_scale).to_pos2();
        let window = Rect::from_min_max(on_main(corner * scale), on_main((corner + size) * scale));
        let target = self.landing(panel, on_main(cursor), window);
        if down && waiting {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            if let Some((place, outermost)) = target {
                self.paint_guide(ctx, place, outermost);
            }
            return;
        }
        self.moving = None;
        if let Some((place, outermost)) = target {
            self.attach(panel, place, outermost);
        }
    }

    fn paint_guide(&self, ctx: &Context, place: Place, outermost: bool) {
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("dock guide"),
        ));
        if place == Place::UnderMedia
            && let Some(r) = self.deck_target
        {
            fill(&painter, r.shrink(3.), 5, accent().gamma_multiply(0.12));
            outline(&painter, r.shrink(3.), 5, accent());
            return;
        }
        let bounds = if outermost { self.main } else { self.room };
        let edge = bounds.shrink(3.0);
        if !edge.is_positive() {
            return;
        }
        let (from, to) = match place {
            Place::Left => (edge.left_top(), edge.left_bottom()),
            Place::Right => (edge.right_top(), edge.right_bottom()),
            Place::Top => (edge.left_top(), edge.right_top()),
            Place::Bottom => (edge.left_bottom(), edge.right_bottom()),
            Place::Center => {
                fill(&painter, edge, 5, accent().gamma_multiply(0.08));
                outline(&painter, edge, 5, accent());
                return;
            }
            _ => return,
        };
        let painter = painter.with_clip_rect(bounds);
        for (width, opacity) in [(18.0_f32, 0.08), (9.0, 0.14), (3.0, 0.94)] {
            painter.line_segment(
                [from, to],
                egui::Stroke::new(width, accent().gamma_multiply(opacity)),
            );
        }
    }

    /// Where a window that was let go attaches, and whether it goes outside the panels there.
    fn landing(&self, panel: Panel, pointer: Pos2, window: Rect) -> Option<(Place, bool)> {
        if panel == Panel::Deck && self.deck_target.is_some_and(|r| r.contains(pointer)) {
            return Some((Place::UnderMedia, false));
        }
        let sides = [Place::Left, Place::Right, Place::Top, Place::Bottom];
        // Positive inside the rectangle.
        let depth = |rect: Rect, place| match place {
            Place::Left => pointer.x - rect.left(),
            Place::Right => rect.right() - pointer.x,
            Place::Top => pointer.y - rect.top(),
            _ => rect.bottom() - pointer.y,
        };
        let nearest = |found: Option<(f32, Place)>| found.map(|(_, place)| place);
        let least = |a: &(f32, Place), b: &(f32, Place)| a.0.total_cmp(&b.0);
        // The menu and the status line belong to the edge next to them.
        let outer = self.main.expand(48.0).contains(pointer).then(|| {
            let near = sides.map(|place| (depth(self.main, place), place));
            nearest(
                near.into_iter()
                    .filter(|near| near.0 <= POINTER_REACH)
                    .min_by(least),
            )
        });
        let touching = || {
            let near = sides.map(|place| {
                let main = self.main;
                let (edge, [a, b], shared) = match place {
                    Place::Left => (main.left(), [window.left(), window.right()], true),
                    Place::Right => (main.right(), [window.left(), window.right()], true),
                    Place::Top => (main.top(), [window.top(), window.bottom()], false),
                    _ => (main.bottom(), [window.top(), window.bottom()], false),
                };
                let shared = if shared {
                    window.bottom().min(main.bottom()) - window.top().max(main.top())
                } else {
                    window.right().min(main.right()) - window.left().max(main.left())
                };
                let distance = (a - edge).abs().min((b - edge).abs());
                (
                    if shared > 0.0 {
                        distance
                    } else {
                        f32::INFINITY
                    },
                    place,
                )
            });
            nearest(
                near.into_iter()
                    .filter(|near| near.0 <= WINDOW_REACH)
                    .min_by(least),
            )
        };
        let inner = || {
            let near = sides.map(|place| (depth(self.room, place).abs(), place));
            let close = self.room.expand(INNER_REACH).contains(pointer);
            let near = near
                .into_iter()
                .filter(|near| close && near.0 <= INNER_REACH);
            nearest(near.min_by(least))
        };
        let found = outer
            .flatten()
            .map(|place| (place, true))
            .or_else(|| inner().map(|place| (place, false)))
            .or_else(|| touching().map(|place| (place, true)))?;
        let vacant = Panel::ALL
            .into_iter()
            .all(|other| other == panel || self.place(other) != Place::Center);
        if panel == Panel::Viewer && vacant {
            return Some((Place::Center, false));
        }
        Some(found)
    }

    fn attach(&mut self, panel: Panel, place: Place, outermost: bool) {
        self.set(panel, place);
        let mut order: Vec<_> = self
            .order
            .into_iter()
            .filter(|&other| other != panel)
            .collect();
        order.insert(if outermost { 0 } else { order.len() }, panel);
        self.order.copy_from_slice(&order);
    }

    fn grip_rects(panel: Panel, area: Rect) -> (Rect, Rect) {
        if panel == Panel::Deck {
            let center = pos2(area.center().x + 8., area.top() + 13.);
            return (
                Rect::from_center_size(center, vec2(36., 15.)),
                Rect::from_center_size(center, vec2(20., 2.)),
            );
        }
        let strip = panel == Panel::Tools && area.width() > 2.0 * area.height();
        let (center, hit, mark) = if panel == Panel::Timeline || strip {
            let length = (area.height() * 0.5).min(25.0);
            (
                pos2(area.left() + 9.0, area.center().y),
                vec2(12.0, length + 13.0),
                vec2(2.0, length),
            )
        } else {
            (
                pos2(area.center().x, area.top() + 7.0),
                vec2(37.0, 13.0),
                vec2(20.0, 2.0),
            )
        };
        (
            Rect::from_center_size(center, hit),
            Rect::from_center_size(center, mark),
        )
    }

    fn detach(&mut self, panel: Panel, origin: Option<Pos2>) {
        self.set(panel, Place::Floating);
        self.positions[panel as usize] = origin;
    }
}

/// Width of both title bar buttons, smaller in a narrow window.
pub fn title_buttons(window: f32) -> f32 {
    if window < 150.0 { 46.0 } else { 68.0 }
}

fn span(rect: Rect, place: Place) -> f32 {
    if place.is_side() {
        rect.width()
    } else {
        rect.height()
    }
}

/// Room that the docked panels leave for the picture.
fn reserve(room: Rect, place: Place) -> f32 {
    let wanted: f32 = if place.is_side() { 165.0 } else { 100.0 };
    wanted.min(span(room, place) * 0.42)
}

/// Where the button went down, once the pointer has clearly moved away from there.
fn pulled(ui: &Ui, response: &egui::Response) -> Option<Pos2> {
    let pointer = response
        .interact_pointer_pos()
        .filter(|_| response.dragged())?;
    let press = ui.input(|input| input.pointer.press_origin())?;
    (press.distance(pointer) > 5.0).then_some(press)
}

fn window_corner(ctx: &Context, viewport: ViewportId) -> Vec2 {
    let inner = ctx.input_for(viewport, |input| input.viewport().inner_rect);
    inner.map_or(Vec2::ZERO, |rect| rect.min.to_vec2())
}

/// Pointer on the desktop in pixels. A window that moves with the pointer sees it standing still,
/// so its own coordinates are no use for dragging it.
#[cfg(all(windows, not(test)))]
pub fn desktop_cursor() -> Option<Pos2> {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
    }
    let mut point = Point { x: 0, y: 0 };
    // SAFETY: the function only writes to the point, which lives through the call.
    (unsafe { GetCursorPos(&mut point) } != 0).then(|| pos2(point.x as f32, point.y as f32))
}

#[cfg(not(all(windows, not(test))))]
pub fn desktop_cursor() -> Option<Pos2> {
    None
}

/// Also ask the system, in case the release went to another window.
#[cfg(all(windows, not(test)))]
fn button_down() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    // Either physical button, because they may be swapped.
    // SAFETY: the function takes a plain number and has no other requirements.
    [1, 2]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(key) } < 0)
}

#[cfg(not(all(windows, not(test))))]
fn button_down() -> bool {
    true
}

/// Make the main window the owner of the window with this title: it then stays in front of it and
/// is minimized with it, but keeps its own taskbar button to come back from.
#[cfg(all(windows, not(test)))]
fn put_in_front(title: &str) {
    use std::ptr::null;
    type Window = *const std::ffi::c_void;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowExW(
            parent: Window,
            after: Window,
            class: *const u16,
            title: *const u16,
        ) -> Window;
        fn GetWindowThreadProcessId(window: Window, process: *mut u32) -> u32;
        fn GetWindowLongPtrW(window: Window, index: i32) -> isize;
        fn SetWindowLongPtrW(window: Window, index: i32, value: isize) -> isize;
    }
    const EXTENDED_STYLE: i32 = -20;
    const OWNER: i32 = -8;
    const APP_WINDOW: isize = 0x40000;
    let find = |title: &str| {
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let mut window = null();
        loop {
            // SAFETY: the title ends with a zero and the other arguments may be null.
            window = unsafe { FindWindowExW(null(), window, null(), title.as_ptr()) };
            let mut process = 0;
            // SAFETY: a stale window only makes the call fail; `process` outlives it.
            if window.is_null()
                || unsafe { GetWindowThreadProcessId(window, &mut process) } != 0
                    && process == std::process::id()
            {
                return window;
            }
        }
    };
    let (main, window) = (find(crate::MAIN_TITLE), find(title));
    if !main.is_null() && !window.is_null() {
        // SAFETY: both windows belong to this process and only their attributes change.
        unsafe {
            let style = GetWindowLongPtrW(window, EXTENDED_STYLE);
            SetWindowLongPtrW(window, EXTENDED_STYLE, style | APP_WINDOW);
            SetWindowLongPtrW(window, OWNER, main as isize);
        }
    }
}

#[cfg(not(all(windows, not(test))))]
fn put_in_front(_title: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn dock() -> Dock {
        let mut dock = Dock {
            main: Rect::from_min_max(pos2(0.0, 43.0), pos2(1380.0, 815.0)),
            ..Dock::default()
        };
        dock.room = dock.arrange(dock.main).1;
        dock
    }

    #[test]
    fn windows_attach_at_the_edge_they_are_let_go_on() {
        let dock = dock();
        let far = Rect::from_min_size(pos2(400.0, 300.0), vec2(300.0, 200.0));
        let at = |pointer, window| dock.landing(Panel::Tools, pointer, window);
        assert_eq!(at(pos2(600.0, 400.0), far), None);
        assert_eq!(at(pos2(600.0, 60.0), far), Some((Place::Top, true)));
        assert_eq!(at(pos2(600.0, 20.0), far), Some((Place::Top, true)));
        assert_eq!(at(pos2(5.0, 400.0), far), Some((Place::Left, true)));
        assert_eq!(at(pos2(1375.0, 400.0), far), Some((Place::Right, true)));
        assert_eq!(at(pos2(600.0, 830.0), far), Some((Place::Bottom, true)));
        // Next to the picture, inside the media list.
        let inner = pos2(dock.room.left() + 4.0, 400.0);
        assert_eq!(at(inner, far), Some((Place::Left, false)));
        // The window touches the edge although the pointer is far from it.
        let beside = Rect::from_min_size(pos2(1384.0, 300.0), vec2(300.0, 200.0));
        assert_eq!(at(pos2(1500.0, 310.0), beside), Some((Place::Right, true)));
        let away = beside.translate(vec2(0.0, 900.0));
        assert_eq!(at(pos2(1500.0, 1210.0), away), None);
        // The picture returns to the middle.
        let viewer = dock.landing(Panel::Viewer, pos2(5.0, 400.0), far);
        assert_eq!(viewer, Some((Place::Center, false)));
    }

    #[test]
    fn the_last_window_goes_outside_or_inside_its_neighbours() {
        let mut dock = dock();
        dock.attach(Panel::Tools, Place::Left, true);
        let rects = dock.arrange(dock.main).0;
        assert_eq!(rects[Panel::Tools as usize].unwrap().left(), 0.0);
        dock.attach(Panel::Tools, Place::Left, false);
        let rects = dock.arrange(dock.main).0;
        assert_eq!(rects[Panel::Media as usize].unwrap().left(), 0.0);
        dock.attach(Panel::Tools, Place::Top, true);
        let rects = dock.arrange(dock.main).0;
        assert_eq!(rects[Panel::Tools as usize].unwrap().height(), 36.0);
    }

    #[test]
    fn tools_keep_the_direction_they_were_pulled_out_with() {
        let mut dock = dock();
        for (place, upright) in [
            (Place::Left, true),
            (Place::Top, false),
            (Place::Right, true),
            (Place::Bottom, false),
        ] {
            dock.attach(Panel::Tools, place, true);
            dock.toggle_floating(Panel::Tools, None);
            // Closing and opening the window again changes nothing.
            dock.toggle(Panel::Tools);
            dock.toggle(Panel::Tools);
            assert_eq!(dock.place(Panel::Tools), Place::Floating);
            let size = dock.float_sizes(Panel::Tools).0;
            assert_eq!(size.y > size.x, upright, "{place:?}");
        }
    }
}
