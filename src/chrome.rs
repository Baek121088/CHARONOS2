use crate::lang::{roomy, tr};
use crate::{
    analysis::Mode,
    controls,
    dock::{Dock, Panel, Place},
    grid::{Grid, Grids},
    menu,
    shortcuts::{Command, hint},
    visual::*,
};
use eframe::egui::{
    self, Align2, Color32, Context, CursorIcon, FontId, PointerButton, Rect, Sense, Stroke, Ui,
    ViewportCommand, pos2, vec2, viewport::ResizeDirection,
};

pub const CLOSE: Color32 = Color32::from_rgb(157, 53, 58);

/// Commands shared by the menu bar and the workspace.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Home,
    About,
    CheckUpdate,
    Import,
    Download,
    Open,
    Save,
    SaveAs,
    Package,
    Undo,
    Redo,
    EditNote,
    Comment,
    Settings,
    Export,
    ToggleBookmark,
    JumpBookmark(bool),
    Fit,
    ViewerMode,
    FullScreen,
    Pin,
    /// How much of the window covers what is behind it, in percent.
    Opacity(u8),
    ToggleAnnotations,
    UseSelection,
    ResetRange,
    Analysis(Mode),
}

#[derive(Default)]
pub struct MenuState {
    pub analysis: Mode,
    pub has_video: bool,
    /// Something to export.
    pub has_media: bool,
    pub selection: bool,
    pub annotations_visible: bool,
    pub viewer_mode: bool,
    /// The window stays in front of other programs.
    pub pinned: bool,
    pub opacity: u8,
    /// Only the first screen is open, so there is nothing to edit.
    pub home: bool,
}

struct MenuItem {
    name: &'static str,
    keys: String,
    action: Action,
    selected: bool,
    enabled: bool,
}

impl MenuItem {
    fn new(name: &'static str, keys: String, action: Action) -> Self {
        Self {
            name,
            keys,
            action,
            selected: false,
            enabled: true,
        }
    }
}

/// Where the pointer holds the window, in screen pixels. Unknown while a maximized window shrinks.
#[derive(Clone, Copy)]
struct Hold(Option<egui::Vec2>);

/// Move the window along with the pointer. The system can do this too, but the window library
/// ignores every later request once a button was let go a moment too early.
/// With `snaps`, the window fills the screen when it is dropped at the top.
pub fn move_window(ctx: &Context, drag: &egui::Response, area: Rect, maximized: bool, snaps: bool) {
    let id = drag.id.with("hold");
    // A driver can deliver client touch events even on a Windows caption.
    // Its contact position is independent of the desktop mouse cursor.
    let touch = ctx.input(|input| input.any_touches());
    let scale = ctx.pixels_per_point();
    let cursor = if touch {
        ctx.input(|input| {
            let local = input.pointer.interact_pos()?;
            Some((input.viewport().inner_rect?.min + local.to_vec2()) * scale)
        })
    } else {
        crate::dock::desktop_cursor()
    };
    let Some(cursor) = cursor else {
        if drag.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        return;
    };
    if drag.drag_started_by(PointerButton::Primary) {
        let corner = ctx.input(|input| input.viewport().outer_rect.map(|rect| rect.min));
        let hold = if maximized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
            Some(Hold(None))
        } else {
            corner.map(|corner| {
                let moved = ctx.input(|i| {
                    i.pointer
                        .interact_pos()
                        .zip(i.pointer.press_origin())
                        .map_or(egui::Vec2::ZERO, |(at, origin)| at - origin)
                });
                Hold(Some(cursor - (corner * scale + moved * scale)))
            })
        };
        if let Some(hold) = hold {
            ctx.data_mut(|data| data.insert_temp(id, hold));
        }
    }
    let Some(Hold(hold)) = ctx.data(|data| data.get_temp::<Hold>(id)) else {
        return;
    };
    if !drag.dragged() {
        ctx.data_mut(|data| data.remove::<Hold>(id));
        if snaps && drag.drag_stopped() && hold.is_some() && cursor.y <= 1.0 {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
        return;
    }
    if touch
        && !ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Touch { .. }))
        })
    {
        return;
    }
    ctx.request_repaint();
    let hold = match hold {
        Some(hold) => hold,
        None if maximized => return,
        None => {
            // Take the restored window by the middle of its bar.
            let hold = vec2(area.width() / 2.0, area.height() / 2.0) * scale;
            ctx.data_mut(|data| data.insert_temp(id, Hold(Some(hold))));
            hold
        }
    };
    let corner = (cursor - hold) / scale;
    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(corner));
}

pub fn show(
    ui: &mut Ui,
    area: Rect,
    title_text: &str,
    dock: &mut Dock,
    grids: &mut Grids,
    state: MenuState,
) -> Option<Action> {
    let painter = ui.painter().clone();
    let ctx = ui.ctx().clone();
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    // The menus and buttons come later, so they stay on top of this.
    let bar = Rect::from_min_max(
        area.min + vec2(5.0, 5.0),
        pos2(area.right() - 138.0, area.bottom()),
    );
    let drag = ui.interact(
        bar,
        ui.id().with("title drag area"),
        Sense::click_and_drag(),
    );
    if drag.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
    move_window(&ctx, &drag, area, maximized, true);
    line(&painter, area.left_bottom(), area.right_bottom(), BORDER);
    fill(&painter, inset(area, (12.0, 10.0), (22.0, 22.0)), 6, RAISED);
    painter.circle_stroke(
        pos2(area.left() + 23.0, area.top() + 21.0),
        5.6,
        Stroke::new(1.9_f32, accent()),
    );
    painter.circle_filled(pos2(area.left() + 27.0, area.top() + 17.0), 2.8, RAISED);
    painter.text(
        pos2(area.left() + 41.0, area.center().y),
        Align2::LEFT_CENTER,
        crate::update::NAME,
        heavy(15.5),
        STRONG,
    );
    let mut action = None;
    let entries = |name, command: Option<Command>, action| {
        let keys = command.map_or(String::new(), |command| hint(&ctx, command));
        MenuItem::new(name, keys, action)
    };
    let file = [
        MenuItem {
            enabled: !state.home,
            ..entries(tr("홈"), None, Action::Home)
        },
        entries(tr("동영상 불러오기"), Some(Command::Open), Action::Import),
        entries(tr("동영상 다운로드"), None, Action::Download),
        entries(tr("프로젝트 열기"), None, Action::Open),
        MenuItem {
            enabled: !state.home,
            ..entries(tr("프로젝트 저장"), Some(Command::Save), Action::Save)
        },
        MenuItem {
            enabled: !state.home,
            ..entries(
                tr("다른 이름으로 저장"),
                Some(Command::SaveAs),
                Action::SaveAs,
            )
        },
        MenuItem {
            enabled: !state.home,
            ..entries(tr("영상 포함 패키지로 저장"), None, Action::Package)
        },
        MenuItem {
            enabled: state.has_media,
            ..entries(tr("내보내기…"), Some(Command::Export), Action::Export)
        },
    ];
    let edit = [
        entries(tr("주석 실행 취소"), Some(Command::Undo), Action::Undo),
        entries(tr("주석 다시 실행"), Some(Command::Redo), Action::Redo),
        entries(tr("댓글 달기"), Some(Command::Comment), Action::Comment),
        entries(
            tr("현재 프레임 메모"),
            Some(Command::Note),
            Action::EditNote,
        ),
        entries(
            tr("북마크 추가 / 삭제"),
            Some(Command::Bookmark),
            Action::ToggleBookmark,
        ),
        entries(
            tr("이전 북마크"),
            Some(Command::PreviousBookmark),
            Action::JumpBookmark(false),
        ),
        entries(
            tr("다음 북마크"),
            Some(Command::NextBookmark),
            Action::JumpBookmark(true),
        ),
        entries(tr("설정"), Some(Command::Settings), Action::Settings),
    ];
    let view = [
        entries(tr("화면 맞추기"), Some(Command::Fit), Action::Fit),
        MenuItem {
            selected: state.annotations_visible,
            ..entries(
                tr("주석 표시"),
                Some(Command::Drawings),
                Action::ToggleAnnotations,
            )
        },
        MenuItem {
            enabled: state.selection,
            ..entries(tr("선택을 재생 구간으로"), None, Action::UseSelection)
        },
        entries(tr("전체 재생 구간"), None, Action::ResetRange),
        MenuItem {
            selected: state.viewer_mode,
            ..entries(tr("뷰어 모드"), Some(Command::Viewer), Action::ViewerMode)
        },
        entries(tr("전체화면"), Some(Command::Full), Action::FullScreen),
        MenuItem {
            selected: state.pinned,
            ..entries(tr("맨 위에 고정"), Some(Command::Pin), Action::Pin)
        },
    ];
    let analysis = Mode::OPTIONS.map(|(mode, name)| MenuItem {
        selected: state.analysis == mode,
        enabled: state.has_video || mode == Mode::Original,
        ..entries(tr(name), None, Action::Analysis(mode))
    });
    let version = concat!("CHARONOS v", env!("CARGO_PKG_VERSION"));
    let about = [
        entries(version, None, Action::About),
        entries(tr("업데이트 확인"), None, Action::CheckUpdate),
        entries(tr("설정"), Some(Command::Settings), Action::Settings),
    ];
    // The other menu with the settings isn't there on the first screen.
    let about = &about[..if state.home { 3 } else { 2 }];
    // Each name takes the room it needs, as they are longer in other languages.
    let mut right = 147.0;
    let mut place = |ui: &Ui, name: &str| {
        let width = (crate::controls::text_width(ui, name, 12.0) + 13.0).max(39.0);
        let rect = inset(area, (right, 7.0), (width, 28.0));
        right += width;
        rect
    };
    let menus: [(_, &[MenuItem], &[usize]); 4] = [
        (tr("파일"), &file, &[1, 3, 7]),
        (tr("편집"), &edit, &[2]),
        (tr("보기"), &view, &[2, 4]),
        (tr("분석"), &analysis, &[1]),
    ];
    let count = if state.home { 1 } else { menus.len() };
    for (name, items, dividers) in menus.into_iter().take(count) {
        let rect = place(ui, name);
        popup_menu(ui, rect, name, |ui| {
            if let Some(chosen) = menu_items(ui, items, dividers) {
                action = Some(chosen);
            }
        });
    }

    if !state.home {
        let menu = place(ui, tr("창"));
        popup_menu(ui, menu, tr("창"), |ui| window_items(ui, dock));
        let menu = place(ui, tr("격자"));
        popup_menu(ui, menu, tr("격자"), |ui| grid_items(ui, grids));
    }
    let rect = place(ui, tr("정보"));
    popup_menu(ui, rect, tr("정보"), |ui| {
        if let Some(chosen) = menu_items(ui, about, &[1]) {
            action = Some(chosen);
        }
    });

    // The update icon, pin and three window buttons remain client controls.
    crate::window::set_caption(
        bar,
        area.with_min_x(area.left() + 145.0)
            .with_max_x(area.left() + right + 2.0),
        area.right() - 231.0,
        ctx.pixels_per_point(),
    );

    let mut title_job = egui::text::LayoutJob::simple_singleline(
        title_text.to_owned(),
        FontId::proportional(12.0),
        MUTED,
    );
    title_job.wrap.max_rows = 1;
    title_job.wrap.break_anywhere = true;
    title_job.wrap.max_width =
        2.0 * (area.center().x - area.left() - right.max(420.0) - 20.0).max(0.0);
    let text = painter.layout_job(title_job);
    painter.galley(area.center() - text.size() / 2.0, text, MUTED);

    let buttons = [
        (tr("최소화"), ViewportCommand::Minimized(true)),
        (
            if maximized {
                tr("이전 크기로")
            } else {
                tr("최대화")
            },
            ViewportCommand::Maximized(!maximized),
        ),
        (tr("닫기"), ViewportCommand::Close),
    ];
    let rect = pin_rect(area);
    let name = if state.pinned {
        tr("맨 위 고정 해제")
    } else {
        tr("맨 위에 고정")
    };
    let pin = ui
        .interact(rect, ui.id().with("pin window"), Sense::click())
        .on_hover_text(name);
    let kind = egui::WidgetType::Checkbox;
    pin.widget_info(|| egui::WidgetInfo::selected(kind, true, state.pinned, tr("맨 위에 고정")));
    let lit = pin.hovered() || pin.has_focus();
    if state.pinned || lit {
        let ink = if state.pinned { accent_fill() } else { RAISED };
        fill(&painter, rect, 6, ink);
    }
    let ink = if state.pinned { accent() } else { TEXT };
    let icon = include_str!("../assets/pin.svg");
    crate::library::paint_svg(&ctx, &painter, rect.center(), icon, 17.0, ink);
    if pin.clicked() {
        action = Some(Action::Pin);
    }
    if let Some(percent) = opacity_button(ui, rect.translate(vec2(-32.0, 0.0)), state.opacity) {
        action = Some(Action::Opacity(percent));
    }
    for (index, (name, command)) in buttons.into_iter().enumerate() {
        let rect = caption_rect(area, index);
        let response = ui
            .interact(
                rect,
                ui.id().with(("window control", index)),
                Sense::click(),
            )
            .on_hover_text(name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        if response.hovered() || response.has_focus() {
            fill(&painter, rect, 0, if index == 2 { CLOSE } else { RAISED });
        }
        let color = if index == 2 && (response.hovered() || response.has_focus()) {
            STRONG
        } else {
            TEXT
        };
        paint_caption_glyph(&painter, rect.center(), index, maximized, color);
        if response.clicked() {
            ctx.send_viewport_cmd(command);
        }
    }
    action
}

/// How far one can look through the whole program, for work over another window.
fn opacity_button(ui: &Ui, rect: Rect, opacity: u8) -> Option<u8> {
    let name = tr("프로그램 투명도");
    let button = ui.interact(rect, ui.id().with("window opacity"), Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let popup = button.id.with("popup");
    let open = ui.memory(|memory| memory.is_popup_open(popup));
    let on = opacity < 100;
    if on || open || button.hovered() || button.has_focus() {
        let plate = if on { accent_fill() } else { RAISED };
        fill(ui.painter(), rect, 6, plate);
    }
    // Two panes, the back one seen through the front one.
    let ink = if on { accent() } else { TEXT };
    let pane =
        |shift: f32| Rect::from_center_size(rect.center() + vec2(shift, shift), vec2(10.0, 10.0));
    let painter = ui.painter();
    let stroke = Stroke::new(1.5_f32, ink);
    painter.rect_stroke(pane(-2.5), 2.5, stroke, egui::StrokeKind::Middle);
    painter.rect_filled(pane(2.5), 2.5, ink.gamma_multiply(0.38));
    painter.rect_stroke(pane(2.5), 2.5, stroke, egui::StrokeKind::Middle);
    let mut clear = 100 - opacity;
    if button.hovered() {
        // The wheel works without opening anything.
        let turn = ui.input_mut(|input| std::mem::take(&mut input.raw_scroll_delta.y));
        if turn != 0.0 {
            let step = if turn > 0.0 { 5 } else { -5 };
            clear = (i32::from(clear) + step).clamp(0, 70) as u8;
        }
    }
    let trigger = (button.clicked() && !open).then(|| rect.left_bottom() + vec2(-90.0, 6.0));
    menu::show(ui, popup, trigger, |ui| {
        let room = egui::Margin::symmetric(10, 8);
        egui::Frame::new().inner_margin(room).show(ui, |ui| {
            controls::amount(ui, &mut clear, 0..=70, name, "%");
        });
        menu::divider(ui);
        [0_u8, 25, 50, 70].into_iter().any(|percent| {
            let text = if percent == 0 {
                tr("투명하지 않게").to_owned()
            } else {
                format!("{percent}%")
            };
            let row = menu::Row::new(&text).ticked(clear == percent).show(ui);
            if row.clicked() {
                clear = percent;
            }
            row.clicked()
        })
    });
    if !open {
        button.on_hover_text(name);
    }
    (clear != 100 - opacity).then_some(100 - clear)
}

/// The menu stays open, so that several guides can be combined.
fn grid_items(ui: &mut Ui, grids: &mut Grids) {
    let wide = roomy(176.0);
    ui.spacing_mut().item_spacing.y = 1.0;
    for (grid, name) in Grid::ALL {
        let (rect, row) = ui.allocate_exact_size(vec2(wide, 24.0), Sense::click());
        let name = tr(name);
        let on = grids.is_on(grid);
        row.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, name));
        if row.hovered() || row.has_focus() {
            fill(ui.painter(), rect, 4, SELECTED);
        }
        crate::controls::check_box(ui.painter(), rect.left_center() + vec2(15.0, 0.0), on);
        let at = rect.left_center() + vec2(31.0, 0.0);
        label(ui.painter(), at, name, 12.0, STRONG);
        if row.clicked() {
            grids.toggle(grid);
        }
    }
    ui.add_space(5.0);
    let inner = egui::Margin::symmetric(8, 4);
    egui::Frame::new().inner_margin(inner).show(ui, |ui| {
        ui.set_width(wide - 16.0);
        let mut percent = (grids.opacity * 100.0).round() as u8;
        let before = percent;
        controls::amount(ui, &mut percent, 10..=100, tr("진하기"), "%");
        if percent != before {
            grids.opacity = f32::from(percent) / 100.0;
        }
    });
    let any = grids.any();
    let sense = if any { Sense::click() } else { Sense::hover() };
    let (rect, clear) = ui.allocate_exact_size(vec2(wide, 24.0), sense);
    clear.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, any, tr("모두 끄기")));
    if any && (clear.hovered() || clear.has_focus()) {
        fill(ui.painter(), rect, 4, SELECTED);
    }
    let ink = if any {
        STRONG
    } else {
        MUTED.gamma_multiply(0.65)
    };
    let left = rect.left_center() + vec2(8.0, 0.0);
    label(ui.painter(), left, tr("모두 끄기"), 12.0, ink);
    if clear.clicked() {
        grids.clear();
    }
}

fn window_items(ui: &mut Ui, dock: &mut Dock) {
    let expanded_id = ui.id().with("expanded panel positions");
    let mut expanded = ui.data_mut(|data| data.get_temp::<Panel>(expanded_id));
    ui.spacing_mut().item_spacing.y = 2.0;
    let where_width = roomy(68.0);
    let wide = 166.0 + where_width;
    for panel in [
        Panel::Notes,
        Panel::Media,
        Panel::Tools,
        Panel::Viewer,
        Panel::Timeline,
        Panel::Deck,
    ] {
        let position = dock.place(panel);
        let visible = position != Place::Hidden;
        let (row, _) = ui.allocate_exact_size(vec2(wide, 25.0), Sense::hover());
        let cell = |x: f32, width: f32, name: &str, kind: egui::WidgetType| {
            let rect = inset(row, (x, 0.0), (width, row.height()));
            let response = ui.interact(rect, ui.id().with((panel, x as i32)), Sense::click());
            response.widget_info(|| match kind {
                egui::WidgetType::Checkbox => egui::WidgetInfo::selected(kind, true, visible, name),
                _ => egui::WidgetInfo::labeled(kind, true, name),
            });
            let open = x == 132.0 && expanded == Some(panel);
            if response.hovered() || response.has_focus() || open {
                fill(ui.painter(), rect, 4, SELECTED);
            }
            (rect, response)
        };
        let (name, toggle) = cell(0.0, 128.0, panel.title(), egui::WidgetType::Checkbox);
        let (place, choose) = cell(
            132.0,
            where_width,
            position.title(),
            egui::WidgetType::Button,
        );
        let command = if position == Place::Floating {
            tr("다시 붙이기")
        } else {
            tr("별도 창으로 열기")
        };
        let (arrow, detach) = cell(136.0 + where_width, 30.0, command, egui::WidgetType::Button);

        let painter = ui.painter();
        crate::controls::check_box(painter, name.left_center() + vec2(15.0, 0.0), visible);
        label(
            painter,
            name.left_center() + vec2(31.0, 0.0),
            panel.title(),
            12.0,
            STRONG,
        );
        let left = place.left_center() + vec2(10.0, 0.0);
        label(painter, left, position.title(), 12.0, accent());
        let ink = if detach.hovered() { STRONG } else { TEXT };
        let turn = if position == Place::Floating {
            -1.0
        } else {
            1.0
        };
        let at = |x: f32, y: f32| arrow.center() + vec2(x, y) * turn;
        let stroke = Stroke::new(1.3_f32, ink);
        painter.line_segment([at(-3.5, 3.5), at(3.5, -3.5)], stroke);
        painter.add(egui::Shape::line(
            vec![at(-1.5, -3.5), at(3.5, -3.5), at(3.5, 1.5)],
            stroke,
        ));

        if toggle.clicked() {
            dock.toggle(panel);
            ui.memory_mut(|memory| memory.close_popup());
        }
        if choose.clicked() {
            expanded = (expanded != Some(panel)).then_some(panel);
        }
        if detach.on_hover_text(command).clicked() {
            dock.toggle_floating(panel, None);
            ui.memory_mut(|memory| memory.close_popup());
        }
        if expanded == Some(panel) {
            if panel == Panel::Deck
                && ui
                    .add_sized(
                        vec2(wide, 23.),
                        egui::Button::new(Place::UnderMedia.title())
                            .selected(position == Place::UnderMedia),
                    )
                    .clicked()
            {
                dock.set(panel, Place::UnderMedia);
                ui.memory_mut(|m| m.close_popup());
            }
            for places in Place::OPTIONS.chunks(3) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for &place in places {
                        let button = egui::Button::new(place.title()).selected(position == place);
                        if ui
                            .add_sized(vec2((wide - 8.0) / 3.0, 23.0), button)
                            .clicked()
                        {
                            dock.set(panel, place);
                            expanded = None;
                            ui.memory_mut(|memory| memory.close_popup());
                        }
                    }
                });
            }
        }
    }
    ui.data_mut(|data| {
        if let Some(panel) = expanded {
            data.insert_temp(expanded_id, panel);
        } else {
            data.remove::<Panel>(expanded_id);
        }
    });
}

/// Left of the window buttons. The update button comes next to it.
fn pin_rect(area: Rect) -> Rect {
    let center = pos2(area.right() - 132.0 - 19.0, area.center().y);
    Rect::from_center_size(center, vec2(28.0, 26.0))
}

fn caption_rect(area: Rect, index: usize) -> Rect {
    inset(
        area,
        (area.width() - 44.0 * (3 - index) as f32, 0.0),
        (44.0, area.height()),
    )
}

/// Fit every caption mark to the same physical-pixel box, including its stroke.
fn caption_box(center: egui::Pos2, pixels_per_point: f32) -> (Rect, f32) {
    let stroke_pixels = pixels_per_point.round().max(1.0);
    let side = ((11.0 * pixels_per_point - stroke_pixels) / 2.0).round() * 2.0 + stroke_pixels;
    let top_left = ((center.to_vec2() * pixels_per_point - vec2(side, side) / 2.0).round()
        / pixels_per_point)
        .to_pos2();
    let rect = Rect::from_min_size(top_left, vec2(side, side) / pixels_per_point);
    (rect, stroke_pixels / pixels_per_point)
}

pub fn paint_caption_glyph(
    painter: &egui::Painter,
    center: egui::Pos2,
    index: usize,
    maximized: bool,
    ink: Color32,
) {
    let (rect, thickness) = caption_box(center, painter.pixels_per_point());
    let stroke = Stroke::new(thickness, ink);
    let outline = |rect| painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Inside);
    match index {
        0 => fill(
            painter,
            Rect::from_center_size(rect.center(), vec2(rect.width(), thickness)),
            0,
            ink,
        ),
        1 if maximized => {
            let shift = vec2(2.0 * thickness, 2.0 * thickness);
            let front =
                Rect::from_min_max(rect.min + vec2(0.0, shift.y), rect.max - vec2(shift.x, 0.0));
            let rear = front.translate(vec2(shift.x, -shift.y));
            outline(front);
            let path = rear.shrink(thickness / 2.0);
            painter.add(egui::Shape::line(
                vec![
                    pos2(path.left(), front.top()),
                    path.left_top(),
                    path.right_top(),
                    path.right_bottom(),
                    pos2(front.right(), path.bottom()),
                ],
                stroke,
            ));
        }
        1 => {
            outline(rect);
        }
        _ => {
            let cross = rect.shrink(thickness / 2.0);
            painter.line_segment([cross.left_top(), cross.right_bottom()], stroke);
            painter.line_segment([cross.right_top(), cross.left_bottom()], stroke);
        }
    }
}

fn menu_items(ui: &mut Ui, items: &[MenuItem], dividers: &[usize]) -> Option<Action> {
    ui.set_width(roomy(menu::WIDTH));
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut action = None;
    for (index, item) in items.iter().enumerate() {
        if dividers.contains(&index) {
            menu::divider(ui);
        }
        let row = menu::Row::new(item.name)
            .detail(&item.keys)
            .ticked(item.selected)
            .enabled(item.enabled);
        if row.show(ui).clicked() {
            action = Some(item.action);
            ui.memory_mut(|memory| memory.close_popup());
        }
    }
    action
}

fn popup_menu(ui: &mut Ui, rect: Rect, title: &str, contents: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(("menu popup", title));
    let response = ui.interact(rect, ui.id().with(("menu button", title)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    if response.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(id));
    }
    let open = ui.memory(|memory| memory.is_popup_open(id));
    if response.hovered() || open {
        fill(ui.painter(), rect, 5, RAISED);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        title,
        FontId::proportional(12.0),
        TEXT,
    );
    let motion = reveal(ui.ctx(), id.with("reveal"), open);
    if open {
        let anchor = rect.left_bottom() + vec2(0.0, 1.0 - (1.0 - motion) * 8.0);
        let frame = egui::Frame::popup(ui.style())
            .fill(RAISED)
            .stroke(Stroke::new(1.0_f32, SELECTED))
            .corner_radius(6);
        let popup = egui::Area::new(id)
            .kind(egui::UiKind::Popup)
            .order(egui::Order::Foreground)
            .fixed_pos(anchor)
            .fade_in(false)
            .show(ui.ctx(), |ui| {
                ui.set_opacity(0.66 + motion * 0.34);
                frame.show(ui, contents);
            });
        if ui.input(|input| input.key_pressed(egui::Key::Escape))
            || (response.clicked_elsewhere() && popup.response.clicked_elsewhere())
        {
            ui.memory_mut(|memory| memory.close_popup());
        }
    }
}

/// `caption` is the size of the window buttons in the corner, which keep their clicks.
pub fn resize_edges(ctx: &Context, area: Rect, caption: egui::Vec2) {
    let (maximized, pointer, pressed) = ctx.input(|input| {
        (
            input.viewport().maximized.unwrap_or(false)
                || input.viewport().fullscreen.unwrap_or(false),
            input.pointer.hover_pos(),
            input.pointer.button_pressed(PointerButton::Primary),
        )
    });
    let Some(pointer) = pointer.filter(|pointer| !maximized && area.contains(*pointer)) else {
        return;
    };
    if pointer.y < area.top() + caption.y && pointer.x >= area.right() - caption.x {
        return;
    }
    let edge = 5.0;
    let left = pointer.x - area.left() < edge;
    let right = area.right() - pointer.x < edge;
    let top = pointer.y - area.top() < edge;
    let bottom = area.bottom() - pointer.y < edge;
    let (direction, cursor) = match (left, right, top, bottom) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        (_, true, true, _) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (true, _, _, true) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (true, _, _, _) => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (_, true, _, _) => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (ResizeDirection::North, CursorIcon::ResizeVertical),
        (_, _, _, true) => (ResizeDirection::South, CursorIcon::ResizeVertical),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &Context, dock: &mut Dock, events: Vec<egui::Event>) -> egui::FullOutput {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(930.0, 640.0));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    show(
                        ui,
                        inset(screen, (0.0, 0.0), (930.0, 43.0)),
                        "Test",
                        dock,
                        &mut Grids::default(),
                        MenuState::default(),
                    );
                });
        })
    }

    fn click(ctx: &Context, dock: &mut Dock, pos: egui::Pos2) -> egui::FullOutput {
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(ctx, dock, vec![egui::Event::PointerMoved(pos)]);
        frame(ctx, dock, vec![event(true)]);
        frame(ctx, dock, vec![event(false)])
    }

    #[test]
    fn caption_glyphs_share_pixel_rows_at_windows_display_scales() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(930.0, 43.0));
        let [min, max, close] = [0, 1, 2].map(|index| caption_rect(area, index));
        assert_eq!(min.right(), max.left());
        assert_eq!(max.right(), close.left());
        assert_eq!(close.right_top(), area.right_top());
        assert_eq!(close.bottom(), area.bottom());
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            let boxes = [820.0, 864.0, 908.0].map(|x| caption_box(pos2(x, 21.5), scale));
            let (glyph, stroke) = boxes[0];
            let center_stroke_top = (glyph.center().y - stroke / 2.0) * scale;
            assert!((center_stroke_top - center_stroke_top.round()).abs() < 0.001);
            assert!(
                boxes
                    .iter()
                    .all(|(rect, _)| rect.y_range() == glyph.y_range())
            );
        }
    }

    #[test]
    fn caption_buttons_send_native_window_commands() {
        for (x, expected) in [
            (820.0, ViewportCommand::Minimized(true)),
            (864.0, ViewportCommand::Maximized(true)),
            (908.0, ViewportCommand::Close),
        ] {
            let ctx = Context::default();
            configure(&ctx);
            let mut dock = Dock::default();
            let output = click(&ctx, &mut dock, pos2(x, 22.0));
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&expected)
            );
        }
    }

    #[test]
    fn window_menu_toggles_frame_notes() {
        let ctx = Context::default();
        configure(&ctx);
        let mut dock = Dock::default();
        for expected in [true, false] {
            click(&ctx, &mut dock, pos2(320.0, 20.0));
            frame(&ctx, &mut dock, Vec::new());
            click(&ctx, &mut dock, pos2(326.0, 50.0));
            assert_eq!(dock.place(Panel::Notes) != Place::Hidden, expected);
        }
    }

    #[test]
    fn grid_menu_combines_guides_and_clears_them() {
        let ctx = Context::default();
        configure(&ctx);
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(930.0, 640.0));
        let mut grids = Grids::default();
        let mut run = |events| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let bar = inset(screen, (0.0, 0.0), (930.0, 43.0));
                    let mut dock = Dock::default();
                    show(ui, bar, "Test", &mut dock, &mut grids, MenuState::default());
                });
            });
            Grid::ALL.map(|(grid, _)| grids.is_on(grid))
        };
        let mut click = |y: f32| {
            let pos = pos2(367.0, y);
            let event = |pressed| egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            run(vec![egui::Event::PointerMoved(pos)]);
            run(vec![event(true)]);
            run(vec![event(false)]);
            run(Vec::new())
        };
        click(20.0);
        click(55.0);
        let shown = click(80.0);
        assert_eq!(shown.map(usize::from).iter().sum::<usize>(), 2);
        assert!(shown[Grid::Thirds as usize] && shown[Grid::Golden as usize]);
        assert!(!click(415.0).contains(&true));
    }

    #[test]
    fn file_menu_drops_to_its_final_position_only_with_motion_enabled() {
        let positions = |motion| {
            let ctx = Context::default();
            configure(&ctx);
            let mut dock = Dock::default();
            set_animations(&ctx, motion);
            click(&ctx, &mut dock, pos2(167.0, 21.0));
            let y = |output: egui::FullOutput| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.job.text == "동영상 불러오기" => {
                            Some(text.pos.y)
                        }
                        _ => None,
                    })
                    .expect("file menu row")
            };
            let first = y(frame(&ctx, &mut dock, Vec::new()));
            for _ in 0..12 {
                frame(&ctx, &mut dock, Vec::new());
            }
            (first, y(frame(&ctx, &mut dock, Vec::new())))
        };
        let (first, last) = positions(true);
        let (still, settled) = positions(false);
        assert!(last - first >= 2.0);
        assert_eq!(still, settled);
        assert_eq!(last, settled);
    }
}
