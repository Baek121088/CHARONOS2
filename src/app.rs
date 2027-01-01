use crate::lang::{say, tr};
use crate::{
    annotation::PenStyle,
    canvas::{self, AnnotationMenu, Canvas, EraserStyle, Pen, SelectStyle, Sheet, Tool},
    channel::Channel,
    chrome, controls, dialog,
    dock::{self, Dock, Panel, Place},
    download::Downloader,
    grid::Grids,
    home::{self, Home},
    library, media,
    menu::{self, Row},
    motion::{self, Births},
    onion::{self, Onion},
    playback::Movies,
    playblast::{self, Playblast},
    project::{self, Comment, FrameNote, Project},
    rich::{self, Rich},
    settings::{self, Settings, Start},
    shortcuts::{Command, hint, with_hint},
    timeline::{Marks, Modes, Timeline},
    update::{self, Updater},
    visual::*,
};
use eframe::egui::{
    self, Align2, Color32, Context, FontId, Key, Painter, Rect, Stroke, TextureHandle, Ui, pos2,
    vec2,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

const DOCK_HEADER_HEIGHT: f32 = 27.0;
const PLAYBACK_SPEEDS: [(u16, &str); 7] = [
    (25, "0.25×"),
    (50, "0.5×"),
    (75, "0.75×"),
    (100, "1×"),
    (125, "1.25×"),
    (150, "1.5×"),
    (200, "2×"),
];

#[derive(Clone)]
enum ViewerTarget {
    Video(usize),
    Annotation {
        source: usize,
        frame: u32,
        id: String,
    },
    Background,
}
const TOOLS: [&str; 8] = [
    "선택",
    "연필",
    "지우개",
    "텍스트",
    "화살표",
    "직선",
    "사각형",
    "원",
];
const OPACITY_STEP: i32 = 5;
const HINT_SECONDS: f64 = 1.2;
/// How near an edge has to be to catch a card on the board, on the screen.
const SNAP: f32 = 8.0;
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Layout {
    #[default]
    Single,
    Compare,
    Quad,
    Board,
}

// Quantize zoom so small wheel movements don't repeatedly invalidate the frame cache.
fn preview_size(points: f32, density: f32) -> u32 {
    ((points * density).clamp(128.0, 32768.0).ceil() as u32).next_power_of_two()
}

impl Layout {
    fn dimensions(self) -> (usize, usize) {
        match self {
            Self::Single => (1, 1),
            Self::Compare => (2, 1),
            Self::Quad => (2, 2),
            Self::Board => (1, 1),
        }
    }
}

#[derive(Default)]
struct FolderEdit {
    clip: Option<usize>,
    original: Option<String>,
    name: String,
    error: Option<&'static str>,
    focus: bool,
}

/// What feedback is about.
#[derive(Clone, PartialEq)]
enum About {
    /// A whole frame: a memo.
    Frame,
    /// A place of the picture. A new comment has no id yet.
    Place { id: Option<String>, at: egui::Pos2 },
}

/// How writing feedback ends.
#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Save,
    Delete,
    Cancel,
}

/// A comment is a few plain words, a memo is Markdown.
enum Words {
    Comment(String),
    Memo(rich::Editor),
}

impl Words {
    fn is_blank(&self) -> bool {
        match self {
            Self::Comment(text) => text.trim().is_empty(),
            Self::Memo(editor) => editor.rich.is_blank(),
        }
    }
}

struct FeedbackEdit {
    video: PathBuf,
    frame: u32,
    about: About,
    /// Only older projects have one.
    title: String,
    words: Words,
    composing: bool,
    /// Where its pin is on the screen.
    pin: Option<egui::Pos2>,
    opened: bool,
}

/// A comment on the screen.
struct Pin {
    number: usize,
    at: egui::Pos2,
    lit: bool,
    faint: bool,
}

#[derive(Clone, Copy)]
enum LibraryRow {
    Folders(usize),
    Clips(usize, Option<usize>),
    Empty,
}

enum FolderAction {
    Browse(Option<String>),
    Expand(String),
    Rename(String),
    RenameClip(usize),
    Delete(String),
    Move(usize, String),
}

#[derive(Clone, Copy)]
struct Camera {
    offset: egui::Vec2,
    scale: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            offset: egui::Vec2::ZERO,
            scale: 1.0,
        }
    }
}

impl Camera {
    fn input(&mut self, ui: &Ui, bounds: Rect) {
        // A window, a menu or a loose panel above the video keeps the pointer for itself.
        let press = ui.input(|input| input.pointer.press_origin());
        let press = press.and_then(|pos| ui.ctx().layer_id_at(pos));
        let free = ui.rect_contains_pointer(bounds);
        let (pointer, wheel, drag) = ui.input(|input| {
            let mut wheel = egui::Vec2::ZERO;
            for event in &input.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                } = event
                    && !modifiers.ctrl
                    && !modifiers.command
                    && !modifiers.alt
                {
                    let factor = match unit {
                        egui::MouseWheelUnit::Point => 1.0,
                        egui::MouseWheelUnit::Line => 40.0,
                        egui::MouseWheelUnit::Page => bounds.height(),
                    };
                    wheel += if modifiers.shift {
                        vec2(delta.x + delta.y, 0.0)
                    } else {
                        *delta
                    } * factor;
                }
            }
            let drag = if input.pointer.middle_down()
                && input
                    .pointer
                    .press_origin()
                    .is_some_and(|pos| bounds.contains(pos) && press == Some(ui.layer_id()))
            {
                input.pointer.delta()
            } else {
                egui::Vec2::ZERO
            };
            (input.pointer.hover_pos(), wheel, drag)
        });
        self.offset += drag;
        if let Some(pointer) = pointer.filter(|_| free) {
            let zoom = (wheel.y * 0.003).clamp(-4.0, 4.0).exp();
            let next = (self.scale * zoom).clamp(0.05, 20.0);
            let ratio = next / self.scale;
            let anchor = pointer - bounds.center();
            self.offset = anchor + (self.offset - anchor) * ratio + vec2(wheel.x, 0.0);
            self.scale = next;
        }
    }

    fn fitted(self, bounds: Rect, size: egui::Vec2) -> Rect {
        let fit = (bounds.width() / size.x).min(bounds.height() / size.y);
        Rect::from_center_size(bounds.center() + self.offset, size * fit * self.scale)
    }
}

/// Size of a video on the board, before zooming.
fn card_size(aspect: f32) -> egui::Vec2 {
    vec2(322.0, 322.0 / aspect)
}

#[derive(Default)]
struct Board {
    camera: Camera,
    positions: HashMap<usize, egui::Vec2>,
    hidden: HashSet<usize>,
    selected: Option<usize>,
    /// Where the pointer has the moved card, before it catches an edge.
    held: egui::Vec2,
    /// It was shown already, so its view is up to the user.
    seen: bool,
}

impl Board {
    fn position(&self, index: usize) -> egui::Vec2 {
        self.positions.get(&index).copied().unwrap_or_else(|| {
            vec2(
                (index % 3) as f32 * 342.0 - 170.0,
                (index / 3) as f32 * 240.0 - 20.0,
            )
        })
    }

    fn card(&self, stage: Rect, index: usize, aspect: f32) -> Rect {
        let camera = self.camera;
        let center = stage.center() + camera.offset + self.position(index) * camera.scale;
        Rect::from_center_size(center, card_size(aspect) * camera.scale)
    }

    /// Let a card that is moved catch the edges of the cards near it.
    fn snapped(&self, index: usize, at: egui::Vec2, aspects: &[f32]) -> egui::Vec2 {
        let reach = SNAP / self.camera.scale;
        let half = card_size(aspects[index]) / 2.0;
        let mut best = [reach; 2];
        let mut by = egui::Vec2::ZERO;
        for (other, &aspect) in aspects.iter().enumerate() {
            if other == index || self.hidden.contains(&other) {
                continue;
            }
            let center = self.position(other);
            let room = card_size(aspect) / 2.0;
            for axis in 0..2 {
                let across = 1 - axis;
                let apart = (at[across] - center[across]).abs() - half[across] - room[across];
                if apart > reach {
                    continue;
                }
                for (mine, its) in [(-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (1.0, 1.0)] {
                    let gap = center[axis] + its * room[axis] - at[axis] - mine * half[axis];
                    if gap.abs() < best[axis] {
                        best[axis] = gap.abs();
                        by[axis] = gap;
                    }
                }
            }
        }
        at + by
    }
}

struct PackageSave {
    project: Project,
    path: PathBuf,
    result: Result<(), String>,
}

enum PendingAction {
    Close,
    Home,
    /// Start the new version that was installed.
    Restart,
    Open(PathBuf, Vec<PathBuf>),
}

pub struct Prototype {
    /// The first screen, until something is opened or started.
    home: Option<Home>,
    recent_file: Option<PathBuf>,
    births: Births,
    library_view: library::View,
    library_rows: Vec<LibraryRow>,
    indexed_library: Option<(usize, usize, bool)>,
    compare_pair: [usize; 2],
    quad: [usize; 4],
    channels: HashMap<usize, Channel>,
    source: usize,
    /// The video whose drawings are being changed; mostly the source itself.
    marked: usize,
    tool: usize,
    ink: Color32,
    stroke_width: u8,
    pen_style: PenStyle,
    eraser_width: u8,
    eraser_style: EraserStyle,
    select_style: SelectStyle,
    layout: Layout,
    library_folder: Option<String>,
    expanded_folders: HashSet<String>,
    view_camera: Camera,
    scrub: Option<crate::scrub::Scrub>,
    board: Board,
    board_stage: Rect,
    preview_limit: u32,
    folder_edit: Option<FolderEdit>,
    package_save: Option<mpsc::Receiver<PackageSave>>,
    import_folders: HashMap<PathBuf, String>,
    dock: Dock,
    grids: Grids,
    /// The annotation panel shows one of its popups.
    tools_popup: bool,
    /// Size to return to after a popup needed a taller annotation window.
    tools_size: Option<egui::Vec2>,
    settings_open: bool,
    updater: Updater,
    about_open: bool,
    downloader: Downloader,
    playblast: Playblast,
    icon: Option<TextureHandle>,
    onion: Onion,
    /// Full screen, and whether only the viewer was shown before.
    full: Option<bool>,
    /// The window stays in front of other programs.
    pinned: bool,
    settings_file: Option<PathBuf>,
    settings: Settings,
    /// What the file holds.
    deck_editor: Option<crate::deck::Editor>,
    applied_opacity: u8,
    settings_kept: Settings,
    settings_window: settings::Window,
    settings_error: bool,
    /// When the project got changes that no file has yet.
    dirty_since: Option<f64>,
    annotation_visible: bool,
    video_opacity: u8,
    clip_opacities: HashMap<PathBuf, u8>,
    hint: Option<(String, f64)>,
    feedback: Option<FeedbackEdit>,
    /// The next click on a picture says where a comment goes.
    placing: bool,
    /// The timeline shows what the project has for this video.
    ranged: Option<PathBuf>,
    /// Keys being moved on the timeline, as they were before.
    retiming: Option<(PathBuf, project::Keys)>,
    pending_action: Option<PendingAction>,
    approved_close: bool,
    timeline: Timeline,
    movies: Movies,
    drawings: Project,
    canvas: Canvas,
    /// A popup was open when the frame began, so a click only closes it.
    popup_open: bool,
    capture_path: Option<PathBuf>,
    capture_requested: bool,
}

impl Prototype {
    pub fn new(ctx: &Context, capture_path: Option<PathBuf>, startup_files: Vec<PathBuf>) -> Self {
        configure(ctx);
        // Tests neither depend on nor change what the user chose.
        let settings_file = motion_preferences().filter(|_| !cfg!(test));
        let settings = Settings::load(settings_file.as_deref());
        settings.apply(ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
        let mut movies = Movies::new(ctx.clone());
        movies.set_quality(settings.quality);
        movies.volume = settings.volume;
        let timeline = Timeline::repeating(settings.repeat);
        let mut app = Self {
            home: None,
            recent_file: home::recent_file(),
            births: Births::default(),
            library_view: library::View::default(),
            library_rows: Vec::new(),
            indexed_library: None,
            compare_pair: [0, 1],
            quad: [0, 1, 2, 3],
            channels: HashMap::new(),
            source: 0,
            marked: 0,
            tool: 0,
            ink: ROSE,
            stroke_width: settings.line_width,
            pen_style: PenStyle::default(),
            eraser_width: 18,
            eraser_style: EraserStyle::default(),
            select_style: SelectStyle::default(),
            layout: Layout::Single,
            library_folder: None,
            expanded_folders: HashSet::new(),
            view_camera: Camera::default(),
            scrub: None,
            board: Board::default(),
            board_stage: Rect::NOTHING,
            preview_limit: u32::MAX,
            folder_edit: None,
            package_save: None,
            import_folders: HashMap::new(),
            dock: Dock::default(),
            grids: Grids::default(),
            tools_popup: false,
            tools_size: None,
            settings_open: false,
            updater: Updater::new(settings.updates && capture_path.is_none() && !cfg!(test)),
            about_open: false,
            downloader: Downloader::default(),
            playblast: Playblast::default(),
            icon: None,
            onion: Onion::default(),
            full: None,
            pinned: false,
            settings_file,
            annotation_visible: settings.new_drawings,
            deck_editor: None,
            applied_opacity: 100,
            settings_kept: settings.clone(),
            settings,
            settings_window: settings::Window::default(),
            settings_error: false,
            dirty_since: None,
            video_opacity: 100,
            clip_opacities: HashMap::new(),
            hint: None,
            feedback: None,
            placing: false,
            ranged: None,
            retiming: None,
            pending_action: None,
            approved_close: false,
            timeline,
            movies,
            drawings: Project::default(),
            canvas: Canvas::default(),
            popup_open: false,
            capture_path,
            capture_requested: false,
        };
        if startup_files.is_empty() {
            let recent = match app.settings.start {
                Start::Recent => app.recent_file.as_deref().and_then(home::latest),
                _ => None,
            };
            let opened = recent.is_some_and(|path| app.load_project(&path, ctx));
            if !opened && app.settings.start != Start::Empty {
                app.home = Some(Home::new(app.recent_file.clone(), ctx));
            }
        }
        app.open_files(startup_files, ctx);
        let pinned = app
            .pin_file()
            .and_then(|file| std::fs::read_to_string(file).ok());
        if pinned.is_some_and(|value| value.trim() == "on") {
            app.apply_pin(true, ctx);
        }
        app
    }

    fn pin_file(&self) -> Option<PathBuf> {
        Some(self.settings_file.as_ref()?.with_file_name("always-on-top"))
    }

    fn apply_pin(&mut self, on: bool, ctx: &Context) {
        self.pinned = on;
        ctx.send_viewport_cmd_to(
            egui::ViewportId::ROOT,
            egui::ViewportCommand::WindowLevel(self.window_level()),
        );
    }

    fn window_level(&self) -> egui::WindowLevel {
        if self.pinned {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        }
    }

    fn toggle_pin(&mut self, ctx: &Context) {
        self.apply_pin(!self.pinned, ctx);
        let value: &[u8] = if self.pinned { b"on" } else { b"off" };
        if let Some(file) = self.pin_file()
            && let Err(error) = write_file(&file, value)
        {
            self.movies.error = Some(say(
                "맨 위에 고정 설정을 저장하지 못했습니다: {}",
                &[&error],
            ));
        }
    }

    /// Only the viewer and the timeline, or everything as it was.
    fn toggle_viewer_mode(&mut self) {
        self.finish_text();
        self.dock.focus(!self.dock.is_focused());
    }

    /// Fill the screen with the viewer and the timeline.
    fn set_full(&mut self, on: bool, ctx: &Context) {
        if on == self.full.is_some() {
            return;
        }
        self.finish_text();
        if on {
            self.full = Some(self.dock.is_focused());
            self.dock.focus(true);
            let now = ctx.input(|input| input.time);
            self.show_hint(tr("전체화면  ·  Esc를 누르면 돌아갑니다").into(), now);
        } else if let Some(before) = self.full.take() {
            self.dock.focus(before);
        }
        ctx.send_viewport_cmd_to(
            egui::ViewportId::ROOT,
            egui::ViewportCommand::Fullscreen(on),
        );
    }

    fn workspace(&mut self, ui: &mut Ui) {
        let area = ui.max_rect();
        let painter = ui.painter().clone();
        fill(&painter, area, 0, WINDOW);
        let full = self.full.is_some();
        let bar_height = if full { 0.0 } else { 43.0 };
        let menu_area = inset(area, (0.0, 0.0), (area.width(), bar_height));
        let mut project = self
            .movies
            .clips
            .get(self.source)
            .map_or(tr("새 프로젝트"), |clip| {
                self.drawings.display_name(clip)
            })
            .to_owned();
        if self.drawings.dirty {
            project.push_str(" •");
        }
        if self.home.is_some() {
            project = tr("홈").into();
        }
        let menu = chrome::MenuState {
            analysis: self.movies.analysis,
            has_video: self
                .movies
                .clips
                .get(self.source)
                .is_some_and(|clip| clip.source.info().has_video()),
            has_media: self.can_export(),
            selection: self.timeline.selection.is_some(),
            annotations_visible: self.annotation_visible,
            viewer_mode: self.dock.is_focused(),
            pinned: self.pinned,
            opacity: self.settings.opacity,
            home: self.home.is_some(),
        };
        let ctx = ui.ctx().clone();
        let now = ui.input(|input| input.time);
        let chosen = if full {
            None
        } else {
            chrome::show(
                ui,
                menu_area,
                &project,
                &mut self.dock,
                &mut self.grids,
                menu,
            )
        };
        match chosen {
            Some(chrome::Action::Opacity(percent)) => self.settings.opacity = percent,
            Some(chrome::Action::Pin) => self.toggle_pin(&ctx),
            Some(chrome::Action::ViewerMode) => self.toggle_viewer_mode(),
            Some(chrome::Action::FullScreen) => self.set_full(true, &ctx),
            Some(chrome::Action::Home) => self.leave(PendingAction::Home, &ctx),
            Some(chrome::Action::About) => self.open_about(),
            Some(chrome::Action::CheckUpdate) => {
                self.open_about();
                self.updater.check(false, &ctx);
            }
            Some(chrome::Action::Download) => self.open_downloader(),
            Some(chrome::Action::Import) => self.open_picker(&ctx),
            Some(chrome::Action::Open) => {
                if let Some(path) = media::choose_project() {
                    self.open_project(&path, &ctx);
                }
            }
            Some(chrome::Action::Save) => _ = self.save(false, &ctx),
            Some(chrome::Action::SaveAs) => _ = self.save(true, &ctx),
            Some(chrome::Action::Package) => self.save_package(&ctx),
            Some(chrome::Action::Undo) => self.undo(false, now),
            Some(chrome::Action::Redo) => self.undo(true, now),
            Some(chrome::Action::EditNote) => self.open_note(),
            Some(chrome::Action::Comment) => self.place_comment(),
            Some(chrome::Action::Settings) => self.open_settings(),
            Some(chrome::Action::Export) => self.open_export(&ctx),
            Some(chrome::Action::ToggleBookmark) => self.toggle_bookmark(),
            Some(chrome::Action::JumpBookmark(forward)) => self.jump_bookmark(forward, now),
            Some(chrome::Action::Fit) => self.fit_view(),
            Some(chrome::Action::ToggleAnnotations) => {
                self.annotation_visible = !self.annotation_visible
            }
            Some(chrome::Action::UseSelection) => self.timeline.use_selection(),
            Some(chrome::Action::ResetRange) => self.timeline.reset_range(),
            Some(chrome::Action::Analysis(mode)) => self.movies.set_analysis(mode),
            None => {}
        }
        if !full && self.updater.show(ui, menu_area) {
            self.leave(PendingAction::Restart, &ctx);
        }

        if self.home.is_some() {
            let body = Rect::from_min_max(menu_area.left_bottom(), area.max);
            self.home_screen(ui, body);
            self.dialogs(ui.ctx(), area);
            return;
        }

        let footer_top = area.bottom() - if full { 0.0 } else { 27.0 };
        let body = Rect::from_min_max(
            pos2(area.left(), menu_area.bottom()),
            pos2(area.right(), footer_top),
        );
        let empty = self.movies.clips.is_empty();
        self.dock.timeline_share = reveal(ui.ctx(), ui.id().with("timeline"), !empty);
        self.dock.legacy = self.settings.timeline_style == 2;
        self.dock.compact = self.settings.timeline_style == 1 || self.dock.is_focused();
        let rects = self.dock.layout(ui, body);
        for (panel, rect) in Panel::ALL.into_iter().zip(rects) {
            if let Some(rect) = rect {
                self.panel(ui, panel, rect, false);
            }
        }
        self.dock.splitters(ui, &rects);
        if full {
            self.dialogs(ui.ctx(), area);
            return;
        }

        line(
            &painter,
            pos2(area.left(), footer_top),
            pos2(area.right(), footer_top),
            BORDER,
        );
        painter.circle_filled(pos2(area.left() + 16.0, footer_top + 13.0), 2.5, accent());
        let status_rect = inset(
            area,
            (25.0, footer_top - area.top()),
            (area.width() - 205.0, 27.0),
        );
        let status = if self.movies.pending != 0 {
            tr("미디어 불러오는 중 · 프레임 분석 중").into()
        } else if let Some(error) = self
            .movies
            .video_error
            .as_ref()
            .or(self.movies.error.as_ref())
            .or(self.movies.audio_warning.as_ref())
        {
            error.clone()
        } else if empty {
            tr("동영상 없음").into()
        } else {
            let clip = &self.movies.clips[self.source];
            if !clip.source.info().has_video() {
                say("미디어 {}개 · 오디오", &[&self.movies.clips.len()])
            } else {
                say(
                    "미디어 {}개 · {}프레임 · {} fps{}",
                    &[
                        &self.movies.clips.len(),
                        &(clip.last_frame + 1),
                        &format!("{:.3}", self.timeline.fps),
                        &if clip.exact_frames {
                            ""
                        } else {
                            " · 프레임률 기준 탐색"
                        },
                    ],
                )
            }
        };
        let color = if self.movies.error.is_some() || self.movies.video_error.is_some() {
            ROSE
        } else {
            MUTED
        };
        ui.put(
            status_rect,
            egui::Label::new(egui::RichText::new(&status).size(11.0).color(color))
                .halign(egui::Align::Min)
                .truncate(),
        )
        .on_hover_text(status);
        painter.text(
            pos2(area.right() - 14.0, footer_top + 13.0),
            Align2::RIGHT_CENTER,
            if empty { "" } else { tr("로컬 재생") },
            FontId::proportional(10.0),
            MUTED,
        );
        self.dialogs(ui.ctx(), area);
    }

    fn dialogs(&mut self, ctx: &Context, area: Rect) {
        if let Some(editor) = &mut self.deck_editor
            && editor.show(ctx, &mut self.settings.deck)
        {
            self.deck_editor = None;
        }
        self.edit_folder(ctx);
        self.feedback_card(ctx, area);
        self.save_dialog(ctx);
        self.settings_dialog(ctx);
        if self.about_open {
            let icon = self.icon.get_or_insert_with(|| update::icon(ctx));
            self.about_open = self.updater.about(ctx, icon);
        }
        self.downloader.show(ctx);
        let opacity = self.opacity_for(self.source);
        self.playblast.show(
            ctx,
            &self.drawings,
            &self.movies.clips,
            self.movies.analysis,
            opacity,
            &mut self.settings,
        );
        self.keep_settings(ctx);
        dialog::farewell(ctx);
        chrome::resize_edges(ctx, area, vec2(170.0, 43.0));
    }

    fn home_screen(&mut self, ui: &mut Ui, area: Rect) {
        let error = self.movies.error.as_deref();
        let choice = self
            .home
            .as_mut()
            .and_then(|home| home.show(ui, area, error));
        match choice {
            Some(home::Choice::Open) => {
                if let Some(paths) = media::choose_anything() {
                    self.open_files(paths, ui.ctx());
                }
            }
            Some(home::Choice::New) => {
                self.movies.error = None;
                self.home = None;
            }
            Some(home::Choice::Download) => self.open_downloader(),
            Some(home::Choice::Project(path)) => self.open_project(&path, ui.ctx()),
            None => {}
        }
    }

    fn open_about(&mut self) {
        self.finish_text();
        self.about_open = true;
    }

    fn open_downloader(&mut self) {
        self.finish_text();
        self.downloader.show_dialog();
    }

    /// Bring a downloaded video into the project, and tell the downloader how it went.
    fn collect_download(&mut self, ctx: &Context) {
        if let Some(path) = self.downloader.poll(ctx) {
            self.import_videos(vec![path], ctx);
        }
        let Some(path) = self.downloader.awaited() else {
            return;
        };
        if self.movies.clips.iter().any(|clip| clip.path == path) {
            self.downloader.imported(None);
        } else if self.movies.pending == 0 {
            let error = self.movies.error.as_deref().unwrap_or_default();
            self.downloader.imported(Some(error));
        }
    }

    fn in_dialog(&self) -> bool {
        self.deck_editor.is_some()
            || self.settings_open
            || self.about_open
            || self.downloader.open
            || self.playblast.is_open()
    }

    /// Leave the open project, after asking about unsaved changes.
    fn leave(&mut self, action: PendingAction, ctx: &Context) {
        self.finish_text();
        self.request_discard(action, ctx);
        if !self.drawings.dirty {
            self.finish_pending(ctx);
        }
    }

    fn finish_pending(&mut self, ctx: &Context) {
        match self.pending_action.take() {
            Some(PendingAction::Close) => {
                self.approved_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(PendingAction::Home) => {
                self.close_project();
                self.set_full(false, ctx);
                self.dock.focus(false);
                self.indexed_library = None;
                self.drawings = Project::default();
                self.births = Births::default();
                self.home = Some(Home::new(self.recent_file.clone(), ctx));
            }
            Some(PendingAction::Restart) => {
                match self.updater.start_new(self.drawings.path.as_deref()) {
                    Ok(()) => {
                        self.approved_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(error) => {
                        self.movies.error =
                            Some(say("새 버전을 시작할 수 없습니다: {}", &[&error]));
                    }
                }
            }
            Some(PendingAction::Open(path, videos)) if self.load_project(&path, ctx) => {
                self.import_videos(videos, ctx);
            }
            _ => {}
        }
    }

    /// Keep an opened or saved project in the list of the first screen.
    fn remember_project(&self, path: &Path, videos: usize) {
        if let Some(file) = &self.recent_file
            && let Err(error) = home::remember(file, path, videos)
        {
            eprintln!("Couldn't update the recent projects: {error}");
        }
    }

    fn open_settings(&mut self) {
        self.finish_text();
        self.settings_open = true;
    }

    fn settings_dialog(&mut self, ctx: &Context) {
        if !self.settings_open {
            return;
        }
        let before = self.settings.clone();
        let mut pinned = self.pinned;
        self.settings_open =
            self.settings_window
                .show(ctx, &mut self.settings, &mut pinned, self.settings_error);
        if pinned != self.pinned {
            self.toggle_pin(ctx);
        }
        let now = &self.settings;
        if *now == before {
            return;
        }
        now.apply(ctx);
        // Only what was changed: the rest may be different in this session on purpose.
        if now.quality != before.quality {
            self.movies.set_quality(now.quality);
        }
        if now.volume != before.volume {
            self.movies.volume = now.volume;
        }
        if now.repeat != before.repeat {
            self.timeline.repeat = now.repeat;
        }
        if now.line_width != before.line_width {
            self.stroke_width = now.line_width;
        }
        if now.updates != before.updates {
            self.updater.set_automatic(now.updates);
        }
    }

    /// Write changed settings, but not at every step of a slider.
    fn keep_settings(&mut self, ctx: &Context) {
        if self.settings == self.settings_kept || ctx.input(|input| input.pointer.any_down()) {
            return;
        }
        let saved = self.settings.save(self.settings_file.as_deref());
        self.settings_error = saved.is_err();
        self.settings_kept = self.settings.clone();
    }

    /// Save a project that already has a file some time after it was changed.
    fn autosave(&mut self, ctx: &Context) {
        let minutes = self.settings.autosave;
        // A package holds the videos themselves, which would be written again every time.
        let skip = self.drawings.packed || self.drawings.path.is_none();
        if minutes == 0 || !self.drawings.dirty || skip {
            self.dirty_since = None;
            return;
        }
        let now = ctx.input(|input| input.time);
        let since = *self.dirty_since.get_or_insert(now);
        let left = f64::from(minutes) * 60.0 - (now - since);
        if left > 0.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(left));
            return;
        }
        if !self.canvas.is_idle() || self.in_dialog() || self.movies.pending > 0 {
            ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        if let Some(path) = self.drawings.path.clone() {
            // After a failure it waits as long again.
            self.dirty_since = None;
            self.save_to(&path, now);
        }
    }

    fn can_export(&self) -> bool {
        self.home.is_none()
            && !self.in_dialog()
            && self
                .movies
                .clips
                .get(self.source)
                .is_some_and(|clip| clip.size().is_some() || clip.has_audio())
    }

    /// The window with all formats.
    fn open_export(&mut self, ctx: &Context) {
        if self.can_export() {
            self.open_playblast(true, ctx);
        } else if self.movies.clips.is_empty() {
            let now = ctx.input(|input| input.time);
            self.show_hint(tr("내보낼 동영상을 먼저 불러오세요").into(), now);
        }
    }

    fn open_playblast(&mut self, full: bool, ctx: &Context) {
        self.finish_text();
        self.timeline.playing = false;
        let place = playblast::Place {
            clip: &self.movies.clips[self.source],
            timeline: self.timeline.bounds(),
            selected: self.timeline.selection,
            shown: self.timeline.frame,
            drawings: self.annotation_visible,
            notes: self.drawings.review_drawings(
                &self.movies.clips[self.source].path,
                0,
                self.movies.clips[self.source].last_frame,
            ),
        };
        self.playblast.open(place, full.then_some(&self.settings));
        if ctx.viewport_id() != egui::ViewportId::ROOT {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    fn panel(&mut self, parent: &mut Ui, panel: Panel, area: Rect, floating: bool) {
        let mut ui = parent.new_child(egui::UiBuilder::new().id_salt(panel).max_rect(area));
        ui.set_clip_rect(area.intersect(parent.clip_rect()));
        match panel {
            Panel::Media => self.project(&mut ui, area),
            Panel::Deck => {
                self.quick_actions(&mut ui, area, false, floating);
            }
            Panel::Tools => {
                let horizontal = if floating {
                    !self.dock.upright_tools()
                } else {
                    matches!(self.dock.place(panel), Place::Top | Place::Bottom)
                        || area.width() > 2.0 * area.height()
                };
                self.annotation_tools(&mut ui, area, horizontal, floating);
            }
            Panel::Viewer => self.viewer(&mut ui, area),
            Panel::Notes => self.inspector(&mut ui, area),
            Panel::Timeline => self.timeline_panel(&mut ui, area),
        }
        if !floating && !self.dock.is_focused() {
            self.dock.handle(&mut ui, panel, area);
        }
    }

    fn timeline_panel(&mut self, ui: &mut Ui, area: Rect) {
        if self.movies.clips.is_empty() {
            fill(ui.painter(), area, 0, WINDOW);
            line(ui.painter(), area.left_top(), area.right_top(), BORDER);
            return;
        }
        let annotations = self.annotated_frames();
        let (video, project) = self.review();
        let notes: Vec<_> = project.remarks(video).into_iter().collect();
        let bookmarks: Vec<_> = project
            .bookmarks(video)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        let mut modes = Modes {
            viewer: self.dock.is_focused(),
            full: self.full.is_some(),
            can_playblast: !self.in_dialog() && self.movies.clips[self.source].size().is_some(),
            can_export: self.can_export(),
            playblast: false,
            export: false,
        };
        self.timeline.compact = self.dock.compact && area.width() >= 465.;
        self.timeline.classic = self.settings.timeline_style == 2;
        self.timeline.show(
            ui,
            area,
            Marks {
                annotations: &annotations,
                notes: &notes,
                bookmarks: &bookmarks,
            },
            &mut modes,
        );
        self.move_keys();
        if modes.viewer != self.dock.is_focused() {
            self.toggle_viewer_mode();
        }
        self.set_full(modes.full, ui.ctx());
        if modes.playblast {
            self.open_playblast(false, ui.ctx());
        } else if modes.export {
            self.open_export(ui.ctx());
        }
    }

    /// Take the keys of the selected range along with its handles.
    fn move_keys(&mut self) {
        let Some(change) = self.timeline.retime.take() else {
            return;
        };
        if self.retiming.is_none() {
            self.finish_text();
            let Some(clip) = self.movies.clips.get(self.source) else {
                return;
            };
            self.retiming = Some((clip.path.clone(), self.drawings.keys(&clip.path)));
        }
        let Some((video, before)) = &self.retiming else {
            return;
        };
        self.drawings.retime(video, before, change.from, change.to);
        if change.done {
            let frame = self.timeline.frame;
            self.drawings.commit_keys(video, frame, before);
            self.retiming = None;
        }
    }

    fn quick_actions(&mut self, ui: &mut Ui, area: Rect, nested: bool, floating: bool) -> f32 {
        let editing = self.deck_editor.is_some();
        let (deck_height, run) =
            self.settings
                .deck
                .show(ui, area, &mut self.deck_editor, nested, floating);
        if let Some(command) = run {
            if command.is_general() {
                self.general_command(command, ui.ctx());
            } else {
                self.command(command, ui.ctx());
            }
        }
        if nested && deck_height > 0. {
            self.dock.handle(
                ui,
                Panel::Deck,
                area.with_min_y(area.bottom() - deck_height),
            );
        }
        if floating && ((!editing && self.deck_editor.is_some()) || run.is_some()) {
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
        deck_height
    }

    fn project(&mut self, ui: &mut Ui, area: Rect) {
        let painter = ui.painter().clone();
        fill(&painter, area, 0, PANEL);
        line(&painter, area.right_top(), area.right_bottom(), BORDER);
        self.panel_header(&painter, area, tr("미디어"));
        for (view, icon, name, offset) in [
            (
                library::View::List,
                library::Icon::List,
                tr("목록 보기"),
                54.0,
            ),
            (
                library::View::Grid,
                library::Icon::Grid,
                tr("그리드 보기"),
                31.0,
            ),
        ] {
            let control = inset(area, (area.width() - offset, 3.0), (22.0, 20.0));
            if library::icon_button(ui, control, icon, name, self.library_view == view).clicked() {
                self.library_view = view;
            }
        }

        let deck_height = if self.dock.place(Panel::Deck) == Place::UnderMedia {
            self.quick_actions(ui, area, true, false)
        } else {
            0.
        };
        let area = area.with_max_y(area.bottom() - deck_height);
        let footer_top = area.bottom() - 35.0;
        line(
            &painter,
            pos2(area.left() + 12.0, footer_top),
            pos2(area.right() - 12.0, footer_top),
            BORDER,
        );
        let file = inset(area, (8.0, footer_top - area.top() + 4.0), (25.0, 27.0));
        let folder = file.translate(vec2(29.0, 0.0));
        if library::icon_button(ui, file, library::Icon::FileAdd, tr("파일 추가"), false).clicked()
        {
            self.open_picker(ui.ctx());
        }
        if library::icon_button(
            ui,
            folder,
            library::Icon::FolderAdd,
            tr("폴더 만들기"),
            false,
        )
        .clicked()
        {
            self.folder_edit = Some(FolderEdit {
                focus: true,
                ..FolderEdit::default()
            });
        }
        let folders = self.drawings.folders();
        let grid = self.library_view == library::View::Grid;
        let current = self
            .library_folder
            .as_deref()
            .filter(|_| grid)
            .unwrap_or_default();
        // Imports append. Folder edits and navigation explicitly invalidate this index.
        let key = (self.movies.clips.len(), folders.len(), grid);
        if self.indexed_library != Some(key) {
            let rows = &mut self.library_rows;
            rows.clear();
            let mut groups: HashMap<&str, Vec<usize>> = HashMap::new();
            for (index, clip) in self.movies.clips.iter().enumerate() {
                groups
                    .entry(self.drawings.folder_of(&clip.path))
                    .or_default()
                    .push(index);
            }
            if current.is_empty() {
                for i in (0..folders.len()).step_by(if grid { 2 } else { 1 }) {
                    rows.push(LibraryRow::Folders(i));
                    if !grid
                        && self.expanded_folders.contains(&folders[i])
                        && let Some(children) = groups.get(folders[i].as_str())
                    {
                        rows.extend(children.iter().map(|&i| LibraryRow::Clips(i, None)));
                    }
                }
            }
            if let Some(clips) = groups.get(current) {
                rows.extend(
                    clips
                        .chunks(if grid { 2 } else { 1 })
                        .map(|pair| LibraryRow::Clips(pair[0], pair.get(1).copied())),
                );
            } else if !current.is_empty() {
                rows.push(LibraryRow::Empty);
            }
            self.indexed_library = Some(key);
        }
        let mut item_top = area.top() + DOCK_HEADER_HEIGHT + 5.0;
        let mut action = None;
        if !current.is_empty() {
            let back = inset(area, (8.0, item_top - area.top()), (23.0, 22.0));
            let response =
                library::icon_button(ui, back, library::Icon::Back, tr("미디어 루트로"), false);
            if response.clicked() {
                action = Some(FolderAction::Browse(None));
            }
            let location = ui
                .put(
                    inset(
                        area,
                        (35.0, item_top - area.top()),
                        (area.width() - 43.0, 22.0),
                    ),
                    egui::Label::new(egui::RichText::new(current).size(11.5).color(TEXT))
                        .truncate(),
                )
                .on_hover_text(current);
            if let Some(index) =
                library::accept_clip(ui, &location).or_else(|| library::accept_clip(ui, &response))
            {
                action = Some(FolderAction::Move(index, String::new()));
            }
            item_top += 26.0;
        }
        let list = Rect::from_min_max(
            pos2(area.left() + 7.0, item_top),
            pos2(area.right() - 7.0, footer_top - 5.0),
        );
        let mut selected = self.source;
        let mut thumbnails = Vec::new();
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(list)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_clip_rect(list);
                let width = (list.width() - ui.spacing().item_spacing.x - 8.0) / 2.0;
                let size = vec2(width, width * 9.0 / 16.0 + 21.0);
                egui::ScrollArea::vertical()
                    .id_salt(("media", current, grid))
                    .max_height(list.height())
                    .show_rows(
                        ui,
                        if grid { size.y } else { 24.0 },
                        self.library_rows.len(),
                        |ui, range| {
                            let show_clip =
                                |ui: &mut Ui,
                                 index: usize,
                                 folder: &str,
                                 action: &mut Option<FolderAction>,
                                 selected: &mut usize,
                                 thumbnails: &mut Vec<usize>| {
                                    let name =
                                        self.drawings.display_name(&self.movies.clips[index]);
                                    let active = self.source == index;
                                    let key = clip_key(&self.movies.clips[index].path);
                                    let response = self.births.show(ui, &key, |ui| {
                                        if grid {
                                            let texture = self.movies.thumbnail(index);
                                            library::tile(ui, name, texture, size, active, false)
                                        } else {
                                            let icon = if folder.is_empty() {
                                                library::Icon::Clip
                                            } else {
                                                library::Icon::ChildClip
                                            };
                                            library::row(ui, name, active, icon)
                                        }
                                    });
                                    if response.clicked() {
                                        *selected = index;
                                    }
                                    if !ui.is_rect_visible(response.rect) {
                                        return;
                                    }
                                    response.dnd_set_drag_payload(library::MediaDrag(index));
                                    if grid && !self.timeline.playing {
                                        thumbnails.push(index);
                                    }
                                    menu::attach(ui, &response, |ui| {
                                        let clip = &self.movies.clips[index];
                                        menu::header(ui, name, "");
                                        if menu::item(ui, tr("재생 대상으로 선택")) {
                                            *selected = index;
                                            return true;
                                        }
                                        if menu::item(ui, tr("이름 바꾸기")) {
                                            *action = Some(FolderAction::RenameClip(index));
                                            return true;
                                        }
                                        if menu::item(ui, tr("파일 경로 복사")) {
                                            let path = clip.path.to_string_lossy().into_owned();
                                            ui.ctx().copy_text(path);
                                            return true;
                                        }
                                        let any = !folders.is_empty();
                                        menu::list(ui, tr("폴더로 이동"), "", any, |ui| {
                                            let mut moved = false;
                                            for name in std::iter::once("")
                                                .chain(folders.iter().map(String::as_str))
                                            {
                                                let title = if name.is_empty() {
                                                    tr("미디어 루트")
                                                } else {
                                                    name
                                                };
                                                let here = name == folder;
                                                let row = Row::new(title).ticked(here).show(ui);
                                                if row.clicked() {
                                                    moved = true;
                                                    if !here {
                                                        *action = Some(FolderAction::Move(
                                                            index,
                                                            name.to_owned(),
                                                        ));
                                                    }
                                                }
                                            }
                                            moved
                                        })
                                    });
                                };
                            for &row in &self.library_rows[range] {
                                let mut draw = |ui: &mut Ui| match row {
                                    LibraryRow::Folders(first) => {
                                        for name in folders.iter().skip(first).take(if grid {
                                            2
                                        } else {
                                            1
                                        }) {
                                            let response =
                                                self.births.show(ui, &folder_key(name), |ui| {
                                                    if grid {
                                                        library::tile(
                                                            ui, name, None, size, false, true,
                                                        )
                                                    } else {
                                                        library::folder_row(
                                                            ui,
                                                            name,
                                                            self.expanded_folders.contains(name),
                                                        )
                                                    }
                                                });
                                            self.media_folder_control(
                                                ui,
                                                &response,
                                                name,
                                                grid,
                                                &mut action,
                                            );
                                        }
                                    }
                                    LibraryRow::Clips(first, second) => {
                                        for index in std::iter::once(first).chain(second) {
                                            let folder = self
                                                .drawings
                                                .folder_of(&self.movies.clips[index].path);
                                            show_clip(
                                                ui,
                                                index,
                                                folder,
                                                &mut action,
                                                &mut selected,
                                                &mut thumbnails,
                                            );
                                        }
                                    }
                                    LibraryRow::Empty => {
                                        ui.label(
                                            egui::RichText::new(tr("빈 폴더"))
                                                .size(11.0)
                                                .color(MUTED),
                                        );
                                    }
                                };
                                if grid {
                                    ui.horizontal(draw);
                                } else {
                                    draw(ui);
                                }
                            }
                        },
                    );
            },
        );
        for index in thumbnails {
            self.movies.request_thumbnail(index, ui.ctx());
        }
        if self.layout == Layout::Board
            && selected != self.source
            && self.board.hidden.contains(&selected)
        {
            self.put_card(
                selected,
                -self.board.camera.offset / self.board.camera.scale,
            );
        }
        self.select_source(selected);
        if action.is_some() {
            self.indexed_library = None;
        }
        match action {
            Some(FolderAction::Browse(folder)) => self.library_folder = folder,
            Some(FolderAction::Expand(name)) => {
                if !self.expanded_folders.remove(&name) {
                    self.expanded_folders.insert(name);
                }
            }
            Some(FolderAction::RenameClip(index)) => {
                self.folder_edit = Some(FolderEdit {
                    clip: Some(index),
                    name: self.source_name(index).to_owned(),
                    focus: true,
                    ..Default::default()
                });
            }
            Some(FolderAction::Rename(name)) => {
                self.folder_edit = Some(FolderEdit {
                    clip: None,
                    original: Some(name.clone()),
                    name,
                    error: None,
                    focus: true,
                });
            }
            Some(FolderAction::Delete(name)) => {
                self.expanded_folders.remove(&name);
                self.drawings.remove_folder(&name);
                self.import_folders.retain(|_, folder| *folder != name);
            }
            Some(FolderAction::Move(index, folder)) => {
                if let Some(clip) = self.movies.clips.get(index) {
                    self.drawings.move_video(&clip.path, &folder);
                    if !folder.is_empty() {
                        self.expanded_folders.insert(folder);
                    }
                }
            }
            None => {}
        }
    }

    fn media_folder_control(
        &self,
        ui: &Ui,
        response: &egui::Response,
        name: &str,
        grid: bool,
        action: &mut Option<FolderAction>,
    ) {
        if !ui.is_rect_visible(response.rect) {
            return;
        }
        if response.clicked() {
            *action = Some(if grid {
                FolderAction::Browse(Some(name.to_owned()))
            } else {
                FolderAction::Expand(name.to_owned())
            });
        }
        if let Some(index) = library::accept_clip(ui, response) {
            *action = Some(FolderAction::Move(index, name.to_owned()));
        }
        menu::attach(ui, response, |ui| {
            menu::header(ui, name, "");
            if menu::item(ui, tr("이름 바꾸기")) {
                *action = Some(FolderAction::Rename(name.to_owned()));
            } else if menu::item(ui, tr("폴더 삭제")) {
                *action = Some(FolderAction::Delete(name.to_owned()));
            } else {
                return false;
            }
            true
        });
    }

    fn edit_folder(&mut self, ctx: &Context) {
        let Some(edit) = &mut self.folder_edit else {
            return;
        };
        let creating = edit.original.is_none();
        let unnamed = self.drawings.new_folder_name();
        let modal = dialog::show(ctx, "edit media folder", 376.0, |ui| {
            let (title, confirm) = if edit.clip.is_some() {
                (tr("이름 바꾸기"), tr("확인"))
            } else if creating {
                (tr("폴더 만들기"), tr("만들기"))
            } else {
                (tr("폴더 이름 바꾸기"), tr("확인"))
            };
            dialog::title(ui, title);
            let hint = if let Some(index) = edit.clip {
                &self.movies.clips[index].name
            } else if creating {
                &unnamed
            } else {
                tr("폴더 이름")
            };
            let field = dialog::field(
                ui,
                egui::TextEdit::singleline(&mut edit.name).hint_text(faint(hint)),
            );
            if std::mem::take(&mut edit.focus) {
                field.request_focus();
            }
            if field.changed() {
                edit.error = None;
            }
            if let Some(error) = edit.error {
                ui.add_space(5.0);
                dialog::text(ui, error, ROSE);
            }
            let enter = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            dialog::buttons(ui, |ui| {
                let save = dialog::button(ui, confirm, 93.0, dialog::Kind::Primary).clicked();
                let cancel = dialog::button(ui, tr("취소"), 62.0, dialog::Kind::Plain).clicked();
                (save || enter, cancel)
            })
        });
        let (save, cancel) = modal.inner;
        if cancel || modal.should_close() {
            self.folder_edit = None;
        } else if save {
            if let Some(index) = edit.clip {
                let clip = &self.movies.clips[index];
                let alias = if edit.name.trim() == clip.name {
                    ""
                } else {
                    &edit.name
                };
                self.drawings.rename_video(&clip.path, alias);
                self.folder_edit = None;
                return;
            }
            if creating && edit.name.trim().is_empty() {
                edit.name = unnamed;
            }
            match self
                .drawings
                .edit_folder(edit.original.as_deref(), &edit.name)
            {
                Ok(()) => {
                    self.indexed_library = None;
                    if let Some(old) = &edit.original {
                        if self.expanded_folders.remove(old) {
                            self.expanded_folders.insert(edit.name.trim().to_owned());
                        }
                        if self.library_folder.as_ref() == Some(old) {
                            self.library_folder = Some(edit.name.trim().to_owned());
                        }
                        for folder in self
                            .import_folders
                            .values_mut()
                            .filter(|folder| *folder == old)
                        {
                            *folder = edit.name.trim().to_owned();
                        }
                    } else if self.settings.animations {
                        let now = ctx.input(|input| input.time);
                        self.births.add(folder_key(edit.name.trim()), now);
                    }
                    self.folder_edit = None;
                }
                Err(error) => {
                    edit.error = Some(error);
                    edit.focus = true;
                }
            }
        }
    }

    fn comparison(&self) -> &[usize] {
        match self.layout {
            Layout::Compare => &self.compare_pair,
            Layout::Quad => &self.quad,
            _ => &[],
        }
    }

    fn comparison_mut(&mut self) -> &mut [usize] {
        match self.layout {
            Layout::Compare => &mut self.compare_pair,
            Layout::Quad => &mut self.quad,
            _ => &mut [],
        }
    }

    fn select_source(&mut self, selected: usize) {
        if selected == self.source {
            return;
        }
        self.finish_text();
        self.keep_playhead();
        self.canvas.reset();
        // Several videos stay where they are: only the chosen one changes.
        if self.layout == Layout::Single {
            self.view_camera = Camera::default();
        }
        if !self.comparison().contains(&selected)
            && let Some(slot) = self.comparison().iter().position(|&i| i == self.source)
        {
            self.comparison_mut()[slot] = selected;
        }
        self.source = selected;
        self.marked = selected;
        if !self.movies.clips.is_empty() {
            self.movies.open_clip(selected, &mut self.timeline);
            self.restore_range();
        }
    }

    /// Keep the part to play with the video it belongs to.
    fn keep_range(&mut self) {
        let Some(clip) = self.movies.clips.get(self.source) else {
            return;
        };
        if self.ranged.as_ref() != Some(&clip.path)
            || self.timeline.last_frame != clip.last_frame
            || self.timeline.adjusting
        {
            return;
        }
        let range = self.timeline.bounds();
        let range = (range != (0, clip.last_frame)).then_some(range);
        self.drawings.set_range(&clip.path, range);
    }

    /// Show the part and the frame of the chosen video as they were left.
    fn restore_range(&mut self) {
        let Some(clip) = self.movies.clips.get(self.source) else {
            return;
        };
        let (range, frame) = self.drawings.view(&clip.path);
        self.timeline.restore(range, frame);
        self.ranged = Some(clip.path.clone());
    }

    fn keep_playhead(&mut self) {
        self.keep_range();
        if let Some(clip) = self.movies.clips.get(self.source)
            && self.ranged.as_ref() == Some(&clip.path)
        {
            self.drawings.set_playhead(&clip.path, self.timeline.frame);
        }
    }

    fn set_layout(&mut self, layout: Layout) {
        if self.layout != layout {
            self.view_camera = Camera::default();
        }
        self.layout = layout;
        if !self.comparison().is_empty() && !self.comparison().contains(&self.source) {
            self.comparison_mut()[0] = self.source;
        }
    }

    fn preview_sources(&self, count: usize) -> Vec<usize> {
        let mut sources = vec![self.source];
        if !self.comparison().is_empty() {
            sources.extend(
                self.comparison()
                    .iter()
                    .copied()
                    .filter(|&index| index < count && index != self.source),
            );
            return sources;
        }
        let others = (0..count).filter(|&index| index != self.source);
        if self.layout == Layout::Board {
            if self.board.hidden.contains(&self.source) {
                return Vec::new();
            }
            sources.extend(others.filter(|&index| {
                !self.board.hidden.contains(&index)
                    && self
                        .board
                        .card(self.board_stage, index, self.aspect_of(index))
                        .intersects(self.board_stage)
            }));
        }
        sources
    }

    fn fit_view(&mut self) {
        if self.layout != Layout::Board {
            self.view_camera = Camera::default();
            return;
        }
        let count = self.movies.clips.len();
        if count == 0 {
            return;
        }
        let bounds = (0..count).filter(|i| !self.board.hidden.contains(i)).fold(
            Rect::NOTHING,
            |bounds, index| {
                let position = self.board.position(index).to_pos2();
                let size = card_size(self.aspect_of(index));
                bounds.union(Rect::from_center_size(position, size))
            },
        );
        if !bounds.is_positive() {
            return;
        }
        let mut available = self.board_stage.shrink(14.0);
        // The names stand above the cards.
        available.min.y += 24.0;
        let scale = (available.width() / bounds.width())
            .min(available.height() / bounds.height())
            .clamp(0.05, 4.0);
        self.board.camera = Camera {
            offset: available.center()
                - self.board_stage.center()
                - bounds.center().to_vec2() * scale,
            scale,
        };
    }

    fn aspect_of(&self, source: usize) -> f32 {
        self.movies
            .clips
            .get(source)
            .and_then(media::Clip::size)
            .map_or(16.0 / 9.0, |(width, height)| width as f32 / height as f32)
    }

    fn annotation_tools(&mut self, ui: &mut Ui, area: Rect, horizontal: bool, floating: bool) {
        let painter = ui.painter().clone();
        let mut room = area;
        if floating && !horizontal {
            // Use the space of the name, which is in the title bar.
            room.min.y -= 26.0;
        }
        let strip = AnnotationStrip::new(room, horizontal);
        fill(&painter, area, 0, WINDOW);
        if !floating {
            line(&painter, area.right_top(), area.right_bottom(), BORDER);
            line(&painter, area.left_bottom(), area.right_bottom(), BORDER);
        }
        for [from, to] in strip.dividers.into_iter().flatten() {
            line(&painter, from, to, BORDER);
        }
        // The title bar of a separate window already has the name.
        if !floating {
            painter.text(
                if horizontal {
                    pos2(area.left() + 32.0, area.center().y)
                } else {
                    pos2(area.center().x, area.top() + 19.0)
                },
                Align2::CENTER_CENTER,
                tr("주석"),
                FontId::proportional(10.0),
                MUTED,
            );
        }
        self.tools_popup = false;

        for (index, name) in TOOLS.into_iter().enumerate() {
            let tool = strip.tools[index];
            let lasso = index == 0 && self.select_style == SelectStyle::Lasso;
            let options = matches!(
                canvas::TOOLS[index],
                Tool::Select | Tool::Pencil | Tool::Eraser
            );
            let name = tr(name);
            let named = if lasso { tr("올가미 선택") } else { name };
            let mut help = with_hint(ui.ctx(), named, Command::Tool(index));
            if options {
                help.push_str(tr(" · 우클릭으로 설정"));
            }
            let response = ui
                .interact(
                    tool,
                    ui.id().with(("annotation tool", index)),
                    egui::Sense::click(),
                )
                .on_hover_text(help);
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
            if response.clicked() {
                self.tool = index;
            }
            if options {
                let kind = canvas::TOOLS[index];
                let popup = ui.id().with(("tool options", index));
                if response.secondary_clicked() {
                    ui.memory_mut(|memory| memory.toggle_popup(popup));
                }
                self.tool_popup(ui, &response, popup, kind);
                self.tools_popup |= ui.memory(|memory| memory.is_popup_open(popup));
            }
            let press = response.id.with("press");
            motion::tap(ui, press, |ui| {
                let selected = self.tool == index;
                if selected || response.hovered() || response.has_focus() {
                    fill(
                        ui.painter(),
                        tool,
                        5,
                        if selected { accent_fill() } else { RAISED },
                    );
                }
                if lasso {
                    let scale = (tool.width() / 23.0).min(1.05);
                    let color = if selected { accent() } else { TEXT };
                    paint_lasso(
                        ui.painter(),
                        tool.center(),
                        scale,
                        Stroke::new(1.4 * scale, color),
                    );
                } else {
                    let svg = match index {
                        0 => include_str!("../assets/select.svg"),
                        1 => include_str!("../assets/deck/brush.svg"),
                        2 => include_str!("../assets/deck/eraser.svg"),
                        3 => include_str!("../assets/deck/type.svg"),
                        4 => include_str!("../assets/deck/move-up-right.svg"),
                        5 => include_str!("../assets/line.svg"),
                        6 => include_str!("../assets/deck/square.svg"),
                        _ => include_str!("../assets/deck/circle.svg"),
                    };
                    library::paint_svg(
                        ui.ctx(),
                        ui.painter(),
                        tool.center(),
                        svg,
                        17.,
                        if selected { accent() } else { TEXT },
                    );
                }
                response.clone()
            });
        }

        let swatch = strip.color;
        let settings = ui
            .interact(
                swatch,
                ui.id().with("stroke settings"),
                egui::Sense::click(),
            )
            .on_hover_text(tr("주석 색상"));
        settings.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("주석 색상"))
        });
        let popup = ui.id().with("stroke settings popup");
        if settings.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(popup));
        }
        let palette_open = ui.memory(|memory| memory.is_popup_open(popup));
        self.tools_popup |= palette_open;
        let fade = reveal(ui.ctx(), popup.with("reveal"), palette_open);
        if settings.hovered()
            || settings.has_focus()
            || ui.memory(|memory| memory.is_popup_open(popup))
        {
            fill(&painter, swatch, 5, RAISED);
        }
        motion::tap(ui, settings.id.with("press"), |ui| {
            let size = (swatch.width() * 0.55).min(13.0);
            let chip = Rect::from_center_size(swatch.center(), egui::Vec2::splat(size));
            fill(ui.painter(), chip, 4, self.ink);
            settings.clone()
        });
        ui.scope(|ui| {
            dialog::popup(ui);
            egui::popup_above_or_below_widget(
                ui,
                popup,
                &settings,
                if swatch.bottom() + 290.0 > ui.ctx().screen_rect().bottom() {
                    egui::AboveOrBelow::Above
                } else {
                    egui::AboveOrBelow::Below
                },
                egui::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    ui.set_opacity(0.70 + 0.30 * fade);
                    ui.label(egui::RichText::new(tr("주석 색상")).strong());
                    crate::palette::show(ui, &mut self.ink);
                },
            );
        });
        self.onion_button(ui, strip.onion);
        let views = [
            (Layout::Single, library::Icon::Single, tr("단일 보기")),
            (Layout::Compare, library::Icon::Compare, tr("두 영상 비교")),
            (Layout::Quad, library::Icon::Quad, tr("4분할 보기")),
            (
                Layout::Board,
                library::Icon::Board,
                tr("캔버스 모드 (F: 전체 맞춤)"),
            ),
        ];
        for (index, (layout, icon, name)) in views.into_iter().enumerate() {
            let rect = strip.views[index];
            let press = ui.id().with(("press view", index));
            let button = motion::tap(ui, press, |ui| {
                library::icon_button(ui, rect, icon, name, self.layout == layout)
            });
            if button.clicked() {
                self.set_layout(layout);
            }
        }
    }

    fn onion_button(&mut self, ui: &mut Ui, rect: Rect) {
        let button = ui
            .interact(rect, ui.id().with("onion"), egui::Sense::click())
            .on_hover_text(say(
                "{} · 우클릭으로 설정",
                &[&with_hint(ui.ctx(), "어니언 스케치", Command::Onion)],
            ));
        button.widget_info(|| {
            let kind = egui::WidgetType::Checkbox;
            egui::WidgetInfo::selected(kind, true, self.onion.on, tr("어니언 스케치"))
        });
        if button.clicked() {
            self.onion.on = !self.onion.on;
        }
        let popup = ui.id().with("onion settings");
        if button.secondary_clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(popup));
        }
        let open = ui.memory(|memory| memory.is_popup_open(popup));
        if !open {
            self.onion.reset_menu();
        }
        self.tools_popup |= open;
        motion::tap(ui, button.id.with("press"), |ui| {
            let on = self.onion.on;
            if on || open || button.hovered() || button.has_focus() {
                fill(
                    ui.painter(),
                    rect,
                    5,
                    if on { accent_fill() } else { RAISED },
                );
            }
            let ink = if on { accent() } else { TEXT };
            let scale = (rect.width() / 23.0).min(1.05);
            onion::paint_icon(ui.painter(), rect.center(), scale, ink);
            button.clone()
        });
        ui.scope(|ui| {
            dialog::popup(ui);
            let below = rect.bottom() + 330.0 <= ui.ctx().screen_rect().bottom();
            egui::popup_above_or_below_widget(
                ui,
                popup,
                &button,
                if below {
                    egui::AboveOrBelow::Below
                } else {
                    egui::AboveOrBelow::Above
                },
                egui::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    ui.set_width(TOOL_MENU);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.onion.menu(ui, &mut self.settings.onion_tints);
                },
            );
        });
    }

    fn tool_popup(&mut self, ui: &mut Ui, response: &egui::Response, id: egui::Id, tool: Tool) {
        if !ui.memory(|memory| memory.is_popup_open(id)) {
            return;
        }
        ui.scope(|ui| {
            dialog::popup(ui);
            egui::popup_below_widget(
                ui,
                id,
                response,
                egui::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    ui.set_width(TOOL_MENU);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if tool == Tool::Select {
                        controls::heading(ui, tr("선택"));
                        style_cards(
                            ui,
                            &mut self.select_style,
                            &SelectStyle::OPTIONS,
                            select_sample,
                        );
                        ui.label(
                            egui::RichText::new(tr("Shift를 누르면 선택에 더하거나 뺍니다"))
                                .size(11.5)
                                .color(MUTED),
                        );
                    } else if tool == Tool::Eraser {
                        controls::heading(ui, tr("지우개"));
                        style_cards(
                            ui,
                            &mut self.eraser_style,
                            &EraserStyle::OPTIONS,
                            eraser_sample,
                        );
                        controls::amount(ui, &mut self.eraser_width, 2..=60, tr("크기"), " px");
                    } else {
                        controls::heading(ui, tr("획"));
                        let (width, ink) = (self.stroke_width, self.ink);
                        style_cards(
                            ui,
                            &mut self.pen_style,
                            &PenStyle::OPTIONS,
                            |painter, rect, style| pen_sample(painter, rect, style, width, ink),
                        );
                        controls::amount(ui, &mut self.stroke_width, 1..=48, tr("두께"), " px");
                        controls::divider(ui);
                        controls::switch(ui, &mut self.annotation_visible, tr("주석 표시"));
                        controls::switch(ui, &mut self.onion.on, tr("어니언 스케치"));
                    }
                },
            );
        });
    }

    fn review(&self) -> (&Path, &Project) {
        let video = self
            .movies
            .clips
            .get(self.source)
            .map_or(Path::new(""), |clip| clip.path.as_path());
        (video, &self.drawings)
    }

    fn toggle_bookmark(&mut self) {
        if let Some(clip) = self.movies.clips.get(self.source) {
            self.drawings
                .toggle_bookmark(&clip.path, self.timeline.frame);
        }
    }

    fn jump_bookmark(&mut self, forward: bool, now: f64) {
        let (video, project) = self.review();
        let marks: Vec<_> = project
            .bookmarks(video)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        if !self.timeline.jump_annotation(&marks, forward) {
            self.show_hint(tr("재생 구간에 이동할 북마크가 없습니다").into(), now);
        }
    }

    /// Ask for the place of a new comment, or stop asking.
    fn place_comment(&mut self) {
        if self.movies.clips.is_empty() || self.movies.shown().is_none() {
            return;
        }
        self.finish_text();
        self.timeline.playing = false;
        self.placing = !self.placing;
        if self.placing {
            self.annotation_visible = true;
        }
    }

    /// Show where a comment would go, and begin one at a click. Returns whether that goes on.
    fn place_here(
        &mut self,
        ui: &Ui,
        stage: Rect,
        tiles: &[(usize, Rect)],
        press: Option<egui::Pos2>,
    ) -> bool {
        if !self.placing {
            return false;
        }
        if self.in_dialog() || menu::secondary_at(ui, stage).is_some() {
            self.placing = false;
            return false;
        }
        for &(source, image) in tiles {
            if let Some(sheet) = sheet(&self.movies, self.source, source, image, stage) {
                for drawing in self.drawings.shown(sheet.video, sheet.frame) {
                    let opacity = self.drawings.layer_opacity(drawing);
                    sheet.paint(ui.painter(), drawing, opacity);
                }
            }
        }
        let (pins, _) = self.pins(ui, stage, tiles);
        let painter = ui.painter().with_clip_rect(stage);
        paint_pins(&painter, &pins);
        let text = painter.layout_no_wrap(
            tr("댓글을 달 곳을 클릭하세요 · Esc로 취소").into(),
            FontId::proportional(12.5),
            STRONG,
        );
        let at = pos2(stage.center().x, stage.top() + 24.0);
        let plate = Rect::from_center_size(at, text.size() + vec2(26.0, 14.0));
        fill(&painter, plate, 8, RAISED);
        outline(&painter, plate, 8, accent());
        painter.galley(at - text.size() / 2.0, text, STRONG);
        let hover = ui.input(|input| input.pointer.hover_pos());
        if let Some(at) = hover
            .filter(|&at| stage.contains(at) && ui.ctx().layer_id_at(at) == Some(ui.layer_id()))
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            let number = pins.len() + 1;
            paint_pins(
                &painter,
                &[Pin {
                    number,
                    at,
                    lit: false,
                    faint: true,
                }],
            );
        }
        if let Some(at) = press {
            let tile = tiles.iter().rev().find(|(_, image)| image.contains(at));
            let tile = tile.or_else(|| tiles.iter().find(|tile| tile.0 == self.source));
            if let Some(&(source, image)) = tile {
                self.begin_comment(source, image, at);
            }
        }
        true
    }

    /// Write a new comment at a point of the screen.
    fn begin_comment(&mut self, source: usize, image: Rect, at: egui::Pos2) {
        self.placing = false;
        let Some(frame) = frame_of(&self.movies, self.source, source) else {
            return;
        };
        self.finish_text();
        if let Some(shown) = self.movies.shown() {
            self.timeline.seek(shown);
        }
        self.annotation_visible = true;
        self.feedback = Some(FeedbackEdit {
            video: self.movies.clips[source].path.clone(),
            frame,
            about: About::Place {
                id: None,
                at: ((at - image.min) / image.size()).to_pos2(),
            },
            title: String::new(),
            words: Words::Comment(String::new()),
            composing: false,
            pin: Some(at),
            opened: false,
        });
    }

    fn edit_comment(&mut self, video: &Path, comment: &Comment) {
        self.finish_text();
        self.annotation_visible = true;
        self.feedback = Some(FeedbackEdit {
            video: video.into(),
            frame: comment.frame,
            about: About::Place {
                id: Some(comment.id.clone()),
                at: comment.at.into(),
            },
            title: String::new(),
            words: Words::Comment(comment.text.clone()),
            composing: false,
            pin: None,
            opened: false,
        });
    }

    /// Write the memo of the shown frame.
    fn open_note(&mut self) {
        let frame = self.timeline.frame;
        let (start, end) = self.timeline.bounds();
        if self.movies.clips.is_empty() || !(start..=end).contains(&frame) {
            return;
        }
        self.placing = false;
        self.timeline.seek(frame);
        let (video, project) = self.review();
        let note = project.notes(video).and_then(|notes| notes.get(&frame));
        let (video, note) = (video.to_owned(), note.cloned().unwrap_or_default());
        self.edit_note(&video, frame, note);
    }

    fn edit_note(&mut self, video: &Path, frame: u32, note: FrameNote) {
        self.finish_text();
        self.feedback = Some(FeedbackEdit {
            video: video.into(),
            frame,
            about: About::Frame,
            title: note.title,
            words: Words::Memo(rich::Editor::new(&note.text)),
            composing: false,
            pin: None,
            opened: false,
        });
    }

    /// The comments on the shown frames: opened with a click and moved by dragging. Also returns
    /// whether the pointer is on one.
    fn pins(&mut self, ui: &Ui, stage: Rect, tiles: &[(usize, Rect)]) -> (Vec<Pin>, bool) {
        let mut pins = Vec::new();
        let mut over = false;
        if !self.annotation_visible {
            return (pins, over);
        }
        let free = self.takes_drawing() && self.canvas.is_idle();
        let (mut open, mut change, mut remove) = (None, None, None);
        for &(source, image) in tiles {
            let Some(frame) = frame_of(&self.movies, self.source, source) else {
                continue;
            };
            let video = self.movies.clips[source].path.as_path();
            let comments = self.drawings.comments(video);
            let place = |at: [f32; 2]| image.min + vec2(at[0], at[1]) * image.size();
            for (index, comment) in comments.iter().enumerate() {
                if comment.frame != frame {
                    continue;
                }
                let mut at = place(comment.at);
                let editing = self.feedback.as_ref().is_some_and(
                    |edit| matches!(&edit.about, About::Place { id: Some(id), .. } if *id == comment.id),
                );
                if editing && let Some(edit) = &mut self.feedback {
                    edit.pin = Some(at);
                }
                let id = ui.id().with(("comment", &comment.id));
                let mut lit = editing;
                let mut trigger = None;
                if free && stage.contains(at) {
                    let area = Rect::from_center_size(at, vec2(26.0, 26.0));
                    let response = ui
                        .interact(area, id, egui::Sense::click_and_drag())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    response.widget_info(|| {
                        let name = format!("{} {}", tr("피드백"), index + 1);
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
                    });
                    lit |= response.hovered() || response.dragged();
                    over |= response.contains_pointer() || response.dragged();
                    let held = ui.data(|data| data.get_temp::<egui::Pos2>(id));
                    if response.dragged_by(egui::PointerButton::Primary)
                        && let Some(pointer) = response.interact_pointer_pos()
                    {
                        ui.data_mut(|data| data.insert_temp(id, pointer));
                        at = pointer;
                    } else if let Some(at) = held {
                        ui.data_mut(|data| data.remove::<egui::Pos2>(id));
                        let at = (at - image.min) / image.size();
                        change = Some((
                            video.to_owned(),
                            Comment {
                                at: [at.x, at.y],
                                ..comment.clone()
                            },
                        ));
                    }
                    trigger = response
                        .secondary_clicked()
                        .then(|| response.interact_pointer_pos())
                        .flatten();
                    if response.clicked() {
                        open = Some((video.to_owned(), comment.clone()));
                    }
                    if !response.dragged() {
                        response.on_hover_ui(|ui| {
                            ui.set_max_width(280.0);
                            ui.label(&comment.text);
                        });
                    }
                }
                // It stays while the pins themselves take no clicks.
                menu::show(ui, id.with("menu"), trigger, |ui| {
                    if menu::item(ui, tr("댓글 편집")) {
                        open = Some((video.to_owned(), comment.clone()));
                        return true;
                    }
                    let delete = menu::item(ui, tr("댓글 삭제"));
                    if delete {
                        remove = Some((video.to_owned(), comment.id.clone()));
                    }
                    delete
                });
                pins.push(Pin {
                    number: index + 1,
                    at,
                    lit,
                    faint: false,
                });
            }
            let new = self
                .feedback
                .as_mut()
                .filter(|edit| edit.video == video && edit.frame == frame);
            if let Some(edit) = new
                && let About::Place { id: None, at } = edit.about
            {
                let at = place(at.into());
                edit.pin = Some(at);
                let before = comments.iter().filter(|comment| comment.frame <= frame);
                pins.push(Pin {
                    number: before.count() + 1,
                    at,
                    lit: true,
                    faint: false,
                });
            }
        }
        if let Some((video, comment)) = change {
            self.drawings.set_comment(&video, comment);
        }
        if let Some((video, id)) = remove {
            self.drawings.remove_comment(&video, &id);
        } else if let Some((video, comment)) = open {
            self.edit_comment(&video, &comment);
        }
        (pins, over)
    }

    /// Everything written about the chosen video, in the order of its frames.
    fn inspector(&mut self, ui: &mut Ui, area: Rect) {
        enum Act {
            Seek(u32),
            Edit(Item),
            Remove(Item),
        }
        #[derive(Clone)]
        enum Item {
            Note(u32, FrameNote),
            Comment(Comment),
        }
        let painter = ui.painter().clone();
        fill(&painter, area, 0, PANEL);
        line(&painter, area.left_top(), area.left_bottom(), BORDER);
        self.panel_header(&painter, area, tr("피드백"));
        let frame = self.timeline.frame;
        let (start, end) = self.timeline.bounds();
        let (video, project) = self.review();
        let bookmarked = project
            .bookmarks(video)
            .is_some_and(|bookmarks| bookmarks.contains(&frame));
        let toolbar = inset(
            area,
            (11.0, DOCK_HEADER_HEIGHT + 9.0),
            (area.width() - 22.0, 27.0),
        );
        let part = (toolbar.width() - 10.0) / 3.0;
        let place = |index: f32| {
            let left = toolbar.min + vec2((part + 5.0) * index, 0.0);
            Rect::from_min_size(left, vec2(part, toolbar.height()))
        };
        let writing = if self.placing {
            egui::Button::new(egui::RichText::new(tr("댓글")).color(accent())).fill(accent_fill())
        } else {
            egui::Button::new(egui::RichText::new(tr("댓글")).strong().color(VIEWER)).fill(accent())
        };
        let noted = project
            .notes(video)
            .is_some_and(|notes| notes.contains_key(&frame));
        let add = ui
            .put(place(0.0), writing.corner_radius(5))
            .on_hover_text(with_hint(
                ui.ctx(),
                tr("영상의 원하는 곳에 댓글 달기"),
                Command::Comment,
            ))
            .clicked();
        let memo = ui
            .put(
                place(1.0),
                egui::Button::new(tr("메모"))
                    .corner_radius(5)
                    .selected(noted),
            )
            .on_hover_text(with_hint(ui.ctx(), tr("현재 프레임 메모"), Command::Note))
            .clicked();
        let bookmark = ui
            .put(
                place(2.0),
                egui::Button::new(tr("북마크"))
                    .corner_radius(5)
                    .selected(bookmarked),
            )
            .on_hover_text(with_hint(
                ui.ctx(),
                tr("현재 프레임 북마크"),
                Command::Bookmark,
            ))
            .clicked();
        let list = Rect::from_min_max(
            pos2(area.left() + 10.0, toolbar.bottom() + 9.0),
            pos2(area.right() - 10.0, area.bottom() - 8.0),
        );
        let notes = project.notes(video).into_iter().flatten();
        let notes = notes.map(|(&at, note)| (at, None, Item::Note(at, note.clone())));
        let comments = project.comments(video).iter().enumerate();
        let comments = comments.map(|(index, comment)| {
            (
                comment.frame,
                Some(index + 1),
                Item::Comment(comment.clone()),
            )
        });
        let mut items: Vec<_> = notes.chain(comments).collect();
        items.sort_by_key(|item| item.0);
        let video = video.to_owned();
        let mut act = None;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(list)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_clip_rect(list);
                egui::ScrollArea::vertical()
                    .id_salt(("frame notes", &video))
                    .max_height(list.height())
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for (at, number, item) in &items {
                            let inside = (start..=end).contains(at);
                            let (title, text) = match item {
                                Item::Note(_, note) => (note.title.trim(), &note.text),
                                Item::Comment(comment) => ("", &comment.text),
                            };
                            let width = ui.available_width();
                            let room = (width - 22.0).max(1.0);
                            let ink = if inside { TEXT } else { MUTED };
                            let mut job = match item {
                                Item::Note(..) => Rich::parse(text).job(12.5, ink, room),
                                Item::Comment(_) => egui::text::LayoutJob::simple(
                                    text.clone(),
                                    FontId::proportional(12.5),
                                    ink,
                                    room,
                                ),
                            };
                            let (edit, delete) = match item {
                                Item::Note(..) => (tr("메모 편집"), tr("메모 삭제")),
                                Item::Comment(_) => (tr("댓글 편집"), tr("댓글 삭제")),
                            };
                            job.wrap.max_rows = 7;
                            let body = ui.painter().layout_job(job);
                            let title = (!title.is_empty()).then(|| {
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    title.into(),
                                    heavy(13.0),
                                    STRONG,
                                );
                                job.wrap = egui::text::TextWrapping::truncate_at_width(room);
                                ui.painter().layout_job(job)
                            });
                            let above = title.as_ref().map_or(0.0, |title| title.size().y + 3.0);
                            let (row, response) = ui.allocate_exact_size(
                                vec2(width, 38.0 + above + body.size().y),
                                egui::Sense::click(),
                            );
                            menu::attach(ui, &response, |ui| {
                                if menu::item(ui, edit) {
                                    act = Some(Act::Edit(item.clone()));
                                    return true;
                                }
                                let delete = menu::item(ui, delete);
                                if delete {
                                    act = Some(Act::Remove(item.clone()));
                                }
                                delete
                            });
                            if !ui.is_rect_visible(row) {
                                continue;
                            }
                            let active = frame == *at;
                            let hovered = response.contains_pointer();
                            let paint = ui.painter().with_clip_rect(row.intersect(ui.clip_rect()));
                            fill(&paint, row, 7, if hovered { SELECTED } else { RAISED });
                            if active {
                                outline(&paint, row, 7, accent().gamma_multiply(0.6));
                            }
                            let mut left = row.left() + 11.0;
                            let line = row.top() + 17.0;
                            if let Some(number) = number {
                                let center = pos2(left + 9.0, line);
                                paint_badge(&paint, center, 9.0, *number, active);
                                left += 25.0;
                            }
                            mono(
                                &paint,
                                pos2(left, line),
                                Align2::LEFT_CENTER,
                                format!("F {at}"),
                                10.5,
                                if active { accent() } else { MUTED },
                            );
                            let mut y = row.top() + 30.0;
                            if let Some(title) = title {
                                paint.galley(pos2(row.left() + 11.0, y), title, STRONG);
                                y += above;
                            }
                            paint.galley(pos2(row.left() + 11.0, y), body, TEXT);
                            if response.clicked() {
                                act = Some(Act::Seek(*at));
                            }
                            if response.double_clicked() && inside {
                                act = Some(Act::Edit(item.clone()));
                            }
                            if !hovered {
                                continue;
                            }
                            for (index, (icon, name)) in [
                                (include_str!("../assets/deck/trash-2.svg"), delete),
                                (include_str!("../assets/deck/pencil.svg"), edit),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                let center = pos2(row.right() - 18.0 - 24.0 * index as f32, line);
                                let area = Rect::from_center_size(center, vec2(22.0, 22.0));
                                let id = response.id.with(index);
                                let button = ui.interact(area, id, egui::Sense::click());
                                if button.hovered() {
                                    fill(&paint, area, 5, BORDER);
                                }
                                library::paint_svg(ui.ctx(), &paint, center, icon, 14.0, TEXT);
                                if button.on_hover_text(name).clicked() {
                                    act = Some(if index == 0 {
                                        Act::Remove(item.clone())
                                    } else {
                                        Act::Edit(item.clone())
                                    });
                                }
                            }
                        }
                        if items.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(tr("아직 피드백이 없습니다"))
                                    .size(12.5)
                                    .color(TEXT),
                            );
                            ui.label(
                                egui::RichText::new(tr(
                                    "댓글은 영상의 원하는 곳에, 메모는 프레임에 남습니다.",
                                ))
                                .size(11.5)
                                .color(MUTED),
                            );
                        }
                    });
            },
        );
        if bookmark {
            self.toggle_bookmark();
        }
        if add {
            self.place_comment();
        }
        if memo {
            self.open_note();
        }
        let go = |state: &mut Self, at: u32| {
            if (start..=end).contains(&at) {
                state.timeline.seek(at);
            } else {
                let now = ui.input(|input| input.time);
                state.show_hint(tr("재생 구간 밖의 피드백입니다").into(), now);
            }
        };
        match act {
            Some(Act::Seek(at)) => go(self, at),
            Some(Act::Edit(Item::Note(at, note))) => {
                go(self, at);
                self.edit_note(&video, at, note);
            }
            Some(Act::Edit(Item::Comment(comment))) => {
                go(self, comment.frame);
                self.edit_comment(&video, &comment);
            }
            Some(Act::Remove(Item::Note(at, _))) => self.drawings.set_note(&video, at, None),
            Some(Act::Remove(Item::Comment(comment))) => {
                self.drawings.remove_comment(&video, &comment.id);
            }
            None => {}
        }
    }

    /// The card beside a pin in which feedback is written. A click outside keeps it.
    fn feedback_card(&mut self, ctx: &Context, area: Rect) {
        const WIDTH: f32 = 316.0;
        let Some(edit) = self.feedback.as_mut() else {
            return;
        };
        let memo = edit.about == About::Frame;
        let old = match &edit.about {
            About::Place { id, .. } => id.is_some(),
            About::Frame => {
                let notes = self.drawings.notes(&edit.video);
                notes.is_some_and(|notes| notes.contains_key(&edit.frame))
            }
        };
        let (name, delete) = if memo {
            (tr("메모"), tr("메모 삭제"))
        } else {
            (tr("댓글"), tr("댓글 삭제"))
        };
        let at = edit
            .pin
            .map_or(area.center() - vec2(WIDTH / 2.0 + 12.0, 130.0), |pin| {
                // On the other side where there is no room.
                let right = pin + vec2(22.0, -18.0);
                if right.x + WIDTH + 34.0 > area.right() {
                    pos2(pin.x - WIDTH - 52.0, right.y)
                } else {
                    right
                }
            });
        let id = egui::Id::new("feedback card");
        let card = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .constrain_to(area.shrink(8.0))
            .fixed_pos(at)
            .show(ctx, |ui| {
                let frame = egui::Frame::new()
                    .fill(RAISED)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(10)
                    .inner_margin(14)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: Color32::from_black_alpha(130),
                    });
                frame
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        ui.horizontal(|ui| {
                            let name = egui::RichText::new(name).font(heavy(15.0));
                            ui.label(name.color(STRONG));
                            let frame = say("프레임 {}", &[&edit.frame]);
                            ui.label(egui::RichText::new(frame).size(11.5).color(MUTED));
                        });
                        ui.add_space(7.0);
                        if !edit.title.is_empty() {
                            dialog::field(ui, egui::TextEdit::singleline(&mut edit.title));
                            ui.add_space(6.0);
                        }
                        // Keys that belong to letters still being composed are not for the card.
                        let composing = rich::composing(ui, edit.composing);
                        edit.composing = composing;
                        let pressed = |modifiers, key| {
                            !composing && ui.input_mut(|input| input.consume_key(modifiers, key))
                        };
                        let none = egui::Modifiers::NONE;
                        // Shift+Enter begins another line of a comment.
                        let shift = ctx.input(|input| input.modifiers.shift);
                        let enter = pressed(egui::Modifiers::COMMAND, Key::Enter)
                            || (!memo && !shift && pressed(none, Key::Enter));
                        let escape = pressed(none, Key::Escape);
                        let text = id.with("text");
                        match &mut edit.words {
                            Words::Memo(editor) => {
                                editor.show(ui, text, tr("메모 입력"), 240.0);
                            }
                            Words::Comment(words) => {
                                let field = egui::TextEdit::multiline(words)
                                    .id(text)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(2)
                                    .hint_text(tr("댓글 입력"));
                                let field = dialog::field(ui, field);
                                if !edit.opened {
                                    field.request_focus();
                                }
                            }
                        }
                        let ready = !edit.words.is_blank();
                        let choice = dialog::buttons(ui, |ui| {
                            let save = ui
                                .add_enabled_ui(ready, |ui| {
                                    dialog::button(ui, tr("저장"), 72.0, dialog::Kind::Primary)
                                })
                                .inner
                                .on_hover_text(if memo { "Ctrl+Enter" } else { "Enter" });
                            let plain = dialog::Kind::Plain;
                            let cancel = dialog::button(ui, tr("취소"), 60.0, plain).clicked();
                            let delete = old && dialog::button(ui, delete, 60.0, plain).clicked();
                            if save.clicked() {
                                Some(Choice::Save)
                            } else if cancel {
                                Some(Choice::Cancel)
                            } else {
                                delete.then_some(Choice::Delete)
                            }
                        });
                        if enter && ready {
                            Some(Choice::Save)
                        } else if escape {
                            Some(Choice::Cancel)
                        } else {
                            choice
                        }
                    })
                    .inner
            });
        let outside = std::mem::replace(&mut edit.opened, true)
            && ctx.input(|input| {
                input.pointer.any_pressed()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|at| !card.response.rect.contains(at))
            });
        let ready = !edit.words.is_blank();
        let Some(choice) =
            card.inner
                .or(outside.then_some(if ready { Choice::Save } else { Choice::Cancel }))
        else {
            return;
        };
        ctx.memory_mut(|memory| memory.surrender_focus(id.with("text")));
        self.end_feedback(choice);
        ctx.request_repaint();
    }

    fn end_feedback(&mut self, choice: Choice) {
        let Some(edit) = self.feedback.take() else {
            return;
        };
        let (video, project) = (edit.video.as_path(), &mut self.drawings);
        let text = match edit.words {
            Words::Comment(text) => text.trim().to_owned(),
            Words::Memo(editor) => editor.rich.markdown(),
        };
        match (choice, edit.about) {
            (Choice::Cancel, _) | (Choice::Delete, About::Place { id: None, .. }) => {}
            (Choice::Save, About::Frame) => {
                let title = edit.title;
                project.set_note(video, edit.frame, Some(FrameNote { title, text }));
            }
            (Choice::Save, About::Place { id, at }) => {
                let id = id.unwrap_or_else(|| project::new_id("c"));
                let comment = Comment {
                    id,
                    frame: edit.frame,
                    at: at.into(),
                    text,
                };
                project.set_comment(video, comment);
            }
            (Choice::Delete, About::Frame) => project.set_note(video, edit.frame, None),
            (Choice::Delete, About::Place { id: Some(id), .. }) => {
                project.remove_comment(video, &id);
            }
        }
    }

    /// Invite the first video of a project.
    fn viewer(&mut self, ui: &mut Ui, area: Rect) {
        let painter = ui.painter().clone();
        fill(&painter, area, 0, VIEWER);
        if self.movies.clips.is_empty() {
            if self.movies.pending != 0 {
                let spinner =
                    Rect::from_center_size(area.center() - vec2(0.0, 18.0), vec2(26.0, 26.0));
                ui.put(spinner, egui::Spinner::new().size(26.0).color(accent()));
                painter.text(
                    area.center() + vec2(0.0, 18.0),
                    Align2::CENTER_CENTER,
                    tr("영상을 불러오는 중"),
                    FontId::proportional(13.0),
                    MUTED,
                );
            }
            return;
        }
        let stage = area.shrink(if self.full.is_some() { 0.0 } else { 13.0 });
        let allowed = self.takes_camera() && self.canvas.is_idle();
        let scrubbing =
            crate::scrub::Scrub::update(&mut self.scrub, ui, area, &mut self.timeline, allowed);
        if self.layout == Layout::Board {
            self.board_stage = stage;
            self.board_view(ui, stage, scrubbing);
            self.paint_hint(ui, stage);
            return;
        }
        if !scrubbing && self.takes_camera() {
            self.view_camera.input(ui, stage);
        }
        let tiles = self.tiles(stage, ui.ctx().pixels_per_point());
        self.preview_limit = if tiles.len() > 1 {
            let largest = tiles
                .iter()
                .map(|(_, rect)| rect.width().max(rect.height()))
                .fold(0.0_f32, f32::max);
            preview_size(largest, ui.ctx().pixels_per_point())
        } else {
            u32::MAX
        };
        let painter = painter.with_clip_rect(stage);
        for &(source, tile) in &tiles {
            self.paint_source(&painter, tile, source);
        }
        let comparing = !self.comparison().is_empty();
        let mut change = None;
        let mut over_label = false;
        if comparing {
            for (slot, &(index, tile)) in tiles.iter().enumerate() {
                let visible = tile.intersect(stage);
                if !visible.is_positive() {
                    continue;
                }
                // Include the letterbox above and below each picture in its drop zone.
                let mut zone = stage;
                if slot % 2 == 1 {
                    zone.min.x = visible.left();
                } else if slot + 1 < tiles.len() {
                    zone.max.x = visible.right();
                }
                if slot >= 2 {
                    zone.min.y = visible.top();
                } else if tiles.len() > 2 {
                    zone.max.y = visible.bottom();
                }
                let target = ui.interact(
                    zone,
                    ui.id().with(("compare drop", slot)),
                    egui::Sense::hover(),
                );
                if target.dnd_hover_payload::<library::MediaDrag>().is_some() {
                    fill(&painter, visible, 3, accent().gamma_multiply(0.08));
                    painter.rect_stroke(
                        visible,
                        3,
                        Stroke::new(2.0_f32, accent()),
                        egui::StrokeKind::Inside,
                    );
                }
                if let Some(drag) = target.dnd_release_payload::<library::MediaDrag>() {
                    change = Some((slot, drag.0));
                }
                if visible.width() < 66.0 {
                    continue;
                }
                let width = (controls::text_width(ui, self.source_name(index), 11.5) + 48.0)
                    .clamp(76.0, 200.0)
                    .min(visible.width() - 10.0);
                let top = if slot >= 2 {
                    visible.top() + 4.0
                } else {
                    (visible.top() - 26.0).max(stage.top() + 3.0)
                };
                let rect = Rect::from_min_size(pos2(visible.left() + 5.0, top), vec2(width, 23.0));
                let side = ["A", "B", "C", "D"][slot];
                let button = ui
                    .interact(
                        rect,
                        ui.id().with(("compare change", slot)),
                        egui::Sense::click(),
                    )
                    .on_hover_text(format!("{} · {}", tr("영상 변경"), self.source_name(index)));
                over_label |= button.contains_pointer();
                fill(
                    &painter,
                    rect,
                    4,
                    if button.hovered() {
                        SELECTED
                    } else {
                        PANEL.gamma_multiply(0.91)
                    },
                );
                label(
                    &painter,
                    rect.left_center() + vec2(7.0, 0.0),
                    side,
                    12.0,
                    accent(),
                );
                let mut job = egui::text::LayoutJob::simple_singleline(
                    self.source_name(index).into(),
                    FontId::proportional(11.5),
                    TEXT,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(width - 46.0);
                let text = painter.layout_job(job);
                painter.galley(
                    rect.left_center() + vec2(22.0, -text.size().y / 2.0),
                    text,
                    TEXT,
                );
                let at = rect.right_center() - vec2(13.0, 0.0);
                for sign in [-1.0, 1.0] {
                    let end = at + vec2(sign * 5.0, -sign * 2.5);
                    painter.add(egui::Shape::line(
                        vec![
                            end - vec2(sign * 10.0, 0.0),
                            end,
                            end - vec2(sign * 3.0, sign * 3.0),
                        ],
                        Stroke::new(1.25_f32, TEXT),
                    ));
                }
                menu::show(
                    ui,
                    button.id.with("picker"),
                    (!scrubbing && button.clicked()).then_some(rect.left_bottom()),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(260.0)
                            .show_rows(ui, menu::ROW, self.movies.clips.len(), |ui, range| {
                                for i in range {
                                    if Row::new(self.source_name(i))
                                        .ticked(index == i)
                                        .show(ui)
                                        .on_hover_text(self.source_name(i))
                                        .clicked()
                                    {
                                        change = Some((slot, i));
                                        return true;
                                    }
                                }
                                false
                            })
                            .inner
                    },
                );
            }
        }
        self.annotate(ui, stage, &tiles, !over_label && change.is_none());
        if let Some((slot, index)) = change {
            self.assign_compare(slot, index);
        }
        self.paint_hint(ui, stage);
    }

    fn assign_compare(&mut self, slot: usize, index: usize) {
        let Some(&old) = self.comparison().get(slot) else {
            return;
        };
        if index >= self.movies.clips.len() || old == index {
            return;
        }
        if let Some(other) = self.comparison().iter().position(|&i| i == index) {
            self.comparison_mut().swap(slot, other);
        } else {
            self.comparison_mut()[slot] = index;
            if old == self.source {
                let time = self.movies.clips[old].time(self.timeline.frame);
                self.select_source(index);
                self.timeline.seek(self.movies.clips[index].frame_at(time));
            }
        }
    }

    fn takes_camera(&self) -> bool {
        !self.canvas.is_drawing()
            && !self.popup_open
            && self.feedback.is_none()
            && self.folder_edit.is_none()
            && !self.in_dialog()
            && self.pending_action.is_none()
    }

    /// The videos of this view joined without gaps, as one picture that zooms as a whole.
    fn tiles(&self, stage: Rect, pixels_per_point: f32) -> Vec<(usize, Rect)> {
        // Slot order is independent of which video drives playback.
        let sources = if self.comparison().is_empty() {
            vec![self.source]
        } else {
            self.comparison()
                .iter()
                .copied()
                .filter(|&i| i < self.movies.clips.len())
                .collect()
        };
        let (columns, _) = self.layout.dimensions();
        // Full rows are equally wide. A shorter last one is as high as the row above it.
        let mut rows: Vec<(f32, f32, &[usize])> = Vec::new();
        for row in sources.chunks(columns) {
            let aspects: f32 = row.iter().map(|&source| self.aspect_of(source)).sum();
            let (height, width) = rows.last().map_or((1.0, aspects), |above| {
                let width = rows[0].1;
                let height = width / aspects;
                if row.len() == columns {
                    (height, width)
                } else {
                    let height = height.min(above.0);
                    (height, height * aspects)
                }
            });
            rows.push((height, width, row));
        }
        let whole = vec2(rows[0].1, rows.iter().map(|row| row.0).sum());
        let picture = self.view_camera.fitted(stage, whole);
        let scale = picture.width() / whole.x;
        // Neighbours share an edge on a whole pixel, so nothing shines through between them.
        let snap = |at: f32| (at * pixels_per_point).round() / pixels_per_point;
        let single = sources.len() == 1;
        let mut tiles = Vec::new();
        let mut y = 0.0;
        for (height, _, row) in rows {
            let mut x = 0.0;
            for &source in row {
                let width = height * self.aspect_of(source);
                let min = picture.min + vec2(x, y) * scale;
                let max = picture.min + vec2(x + width, y + height) * scale;
                let tile = Rect::from_min_max(min, max);
                let joined = Rect::from_min_max(
                    pos2(snap(min.x), snap(min.y)),
                    pos2(snap(max.x), snap(max.y)),
                );
                tiles.push((source, if single { tile } else { joined }));
                x += width;
            }
            y += height;
        }
        tiles
    }

    /// Drawings go across all videos of the view. A new one belongs to the chosen video; what
    /// is already there can be changed on every one of them.
    fn annotate(&mut self, ui: &mut Ui, stage: Rect, tiles: &[(usize, Rect)], enabled: bool) {
        let image_of = |source| {
            tiles
                .iter()
                .find(|tile| tile.0 == source)
                .map(|tile| tile.1)
        };
        if image_of(self.marked).is_none() {
            self.marked = self.source;
        }
        let press = ui.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => Some(*pos),
                _ => None,
            })
        });
        let press = press
            .filter(|&at| stage.contains(at) && ui.ctx().layer_id_at(at) == Some(ui.layer_id()));
        if self.place_here(ui, stage, tiles, press.filter(|_| enabled)) {
            return;
        }
        let (pins, over_pin) = self.pins(ui, stage, tiles);
        let enabled = enabled && !over_pin && self.takes_drawing();
        if let Some(at) = press
            && enabled
            && self.annotation_visible
            && self.canvas.is_idle()
        {
            let tool = canvas::TOOLS[self.tool];
            let reach = f32::from(self.eraser_width) / 2.0;
            let order = [self.marked, self.source];
            let order = order
                .into_iter()
                .chain(tiles.iter().rev().map(|tile| tile.0));
            let hit = order.into_iter().find(|&source| {
                let sheet = image_of(source)
                    .and_then(|image| sheet(&self.movies, self.source, source, image, stage));
                sheet.is_some_and(|sheet| {
                    self.canvas
                        .reaches(ui.painter(), &sheet, &self.drawings, tool, at, reach)
                })
            });
            let marked = hit.unwrap_or(self.source);
            if marked != self.marked {
                self.canvas.deselect(&mut self.drawings);
                self.marked = marked;
            }
        }
        if self.annotation_visible {
            for &(source, image) in tiles {
                if source != self.marked
                    && let Some(sheet) = sheet(&self.movies, self.source, source, image, stage)
                {
                    self.onion.paint(
                        ui.painter(),
                        &sheet,
                        &self.drawings,
                        self.settings.onion_tints,
                    );
                    for drawing in self.drawings.shown(sheet.video, sheet.frame) {
                        let opacity = self.drawings.layer_opacity(drawing);
                        sheet.paint(ui.painter(), drawing, opacity);
                    }
                }
            }
        }
        if let Some(image) = image_of(self.marked) {
            self.draw_on(ui, image, stage, enabled);
        }
        paint_pins(&ui.painter().with_clip_rect(stage), &pins);
        if !over_pin {
            self.viewer_context(ui, stage, tiles);
        }
    }

    fn viewer_context(&mut self, ui: &mut Ui, stage: Rect, tiles: &[(usize, Rect)]) {
        let popup = ui.id().with("viewer context");
        let target_id = popup.with("target");
        let already_open = ui.memory(|memory| memory.is_popup_open(popup));
        let trigger = menu::secondary_at(ui, stage)
            .filter(|_| self.canvas.is_idle() && (self.takes_drawing() || already_open));
        if let Some(at) = trigger {
            let annotation = self
                .annotation_visible
                .then(|| {
                    tiles.iter().rev().find_map(|&(source, image)| {
                        let sheet = sheet(&self.movies, self.source, source, image, stage)?;
                        let canvas = &self.canvas;
                        let group = canvas.group_at(ui.painter(), &sheet, &self.drawings, at);
                        if source == self.marked
                            && let Some(id) = group
                        {
                            return Some((source, sheet.frame, id));
                        }
                        let id = Canvas::annotation_at(ui.painter(), &sheet, &self.drawings, at)?;
                        Some((source, sheet.frame, id.to_owned()))
                    })
                })
                .flatten();
            let target = if let Some((source, frame, id)) = annotation {
                self.canvas.select_for_menu(id.clone(), &mut self.drawings);
                self.marked = source;
                self.tool = 0;
                if let Some(shown) = self.movies.shown() {
                    self.timeline.seek(shown);
                }
                ViewerTarget::Annotation { source, frame, id }
            } else {
                tiles
                    .iter()
                    .rev()
                    .find(|(_, rect)| rect.contains(at))
                    .map_or(ViewerTarget::Background, |(source, _)| {
                        ViewerTarget::Video(*source)
                    })
            };
            ui.data_mut(|data| data.insert_temp(target_id, target));
        }
        let target = ui.data_mut(|data| data.get_temp::<ViewerTarget>(target_id));
        menu::show(ui, popup, trigger, |ui| match target {
            Some(ViewerTarget::Annotation { source, frame, id }) => {
                let Some((_, image)) = tiles.iter().find(|(index, _)| *index == source) else {
                    return true;
                };
                let Some(sheet) = sheet(&self.movies, self.source, source, *image, stage) else {
                    return true;
                };
                if sheet.frame != frame {
                    return true;
                }
                match self
                    .canvas
                    .annotation_menu(ui, &sheet, &mut self.drawings, &id)
                {
                    AnnotationMenu::KeepOpen => false,
                    AnnotationMenu::Close => true,
                    AnnotationMenu::EditText => {
                        self.tool = canvas::TOOLS
                            .iter()
                            .position(|tool| *tool == Tool::Text)
                            .unwrap_or(0);
                        true
                    }
                }
            }
            Some(ViewerTarget::Video(source)) if source < self.movies.clips.len() => {
                self.video_menu(ui, source, popup, tiles)
            }
            Some(ViewerTarget::Background) => {
                if menu::item(ui, tr("화면 맞추기")) {
                    self.fit_view();
                    return true;
                }
                let shown = Row::new(tr("주석 표시")).ticked(self.annotation_visible);
                let toggled = shown.show(ui).clicked();
                self.annotation_visible ^= toggled;
                toggled
            }
            _ => true,
        });
    }

    fn video_menu(
        &mut self,
        ui: &mut Ui,
        source: usize,
        popup: egui::Id,
        tiles: &[(usize, Rect)],
    ) -> bool {
        menu::header(ui, self.source_name(source), "");
        let keys = hint(ui.ctx(), Command::Comment);
        if Row::new(tr("여기에 댓글 달기"))
            .detail(&keys)
            .show(ui)
            .clicked()
        {
            // The menu opened where the click was.
            let at = ui.data(|data| data.get_temp::<egui::Pos2>(popup));
            let tile = tiles.iter().find(|tile| tile.0 == source);
            if let (Some(at), Some((_, image))) = (at, tile) {
                self.begin_comment(source, *image, at);
            }
            return true;
        }
        if self.layout == Layout::Board && menu::item(ui, tr("캔버스에서 제거")) {
            self.remove_card(source);
            return true;
        }
        if self.movies.clips.len() > 1
            && Row::new(tr("재생 대상으로 선택"))
                .ticked(source == self.source)
                .show(ui)
                .clicked()
        {
            self.select_source(source);
            return true;
        }
        let play = if self.timeline.playing {
            tr("일시정지")
        } else {
            tr("재생")
        };
        let keys = hint(ui.ctx(), Command::Play);
        if Row::new(play).detail(&keys).show(ui).clicked() {
            self.timeline.toggle_play();
            return true;
        }
        if Row::new(tr("구간 반복"))
            .ticked(self.timeline.repeat)
            .show(ui)
            .clicked()
        {
            self.timeline.repeat = !self.timeline.repeat;
            return true;
        }
        let name = self.movies.speed_name();
        let current = format!("{name}×");
        let mut chosen = menu::list(ui, tr("재생 속도"), &current, true, |ui| {
            let (text, done) = menu::number(ui, tr("직접 입력"), &name, "×");
            if let Some(speed) = text.as_deref().and_then(Movies::read_speed) {
                self.movies.speed = speed;
            }
            menu::divider(ui);
            menu::pick(ui, &mut self.movies.speed, &PLAYBACK_SPEEDS) || done
        });
        let picture = self.movies.clips[source].size().is_some();
        if picture {
            let mut quality = self.movies.quality();
            let current = media::PreviewQuality::OPTIONS
                .iter()
                .find(|(value, _)| *value == quality)
                .and_then(|(_, name)| tr(name).split(" · ").next())
                .unwrap_or_default();
            chosen |= menu::list(ui, tr("미리보기 화질"), current, true, |ui| {
                menu::pick(ui, &mut quality, &media::PreviewQuality::OPTIONS)
            });
            self.movies.set_quality(quality);
            let channel = self.channels.entry(source).or_default();
            let current = tr(channel.name());
            chosen |= menu::list(ui, tr("색상 채널"), current, true, |ui| {
                menu::pick(ui, channel, &Channel::OPTIONS)
            });
            menu::divider(ui);
            let before = self.opacity_for(source);
            let mut opacity = before;
            menu::amount(ui, &mut opacity, 100, tr("영상 불투명도"));
            if Row::new(tr("불투명도 되돌리기"))
                .enabled(opacity != 100)
                .show(ui)
                .clicked()
            {
                opacity = 100;
            }
            if opacity != before {
                let path = self.movies.clips[source].path.clone();
                self.clip_opacities.insert(path, opacity);
            }
        }
        if self.movies.clips[self.source].has_audio() {
            menu::divider(ui);
            menu::amount(ui, &mut self.movies.volume, 100, tr("음량"));
            let muted = Row::new(tr("음소거")).ticked(self.movies.muted);
            self.movies.muted ^= muted.show(ui).clicked();
        }
        menu::divider(ui);
        let keys = hint(ui.ctx(), Command::Fit);
        if Row::new(tr("화면 맞추기")).detail(&keys).show(ui).clicked() {
            self.fit_view();
            return true;
        }
        if source == self.source {
            let keys = hint(ui.ctx(), Command::Export);
            let row = Row::new(tr("내보내기…")).detail(&keys);
            if row.enabled(self.can_export()).show(ui).clicked() {
                self.open_export(ui.ctx());
                return true;
            }
        }
        chosen
    }

    fn takes_drawing(&self) -> bool {
        self.scrub.is_none()
            && !self.popup_open
            && self.folder_edit.is_none()
            && self.feedback.is_none()
            && !self.placing
            && !self.in_dialog()
            && self.pending_action.is_none()
    }

    fn board_view(&mut self, ui: &mut Ui, stage: Rect, scrubbing: bool) {
        if !std::mem::replace(&mut self.board.seen, true) {
            // Begin with every card and its name in view.
            let inside = (0..self.movies.clips.len()).all(|index| {
                let card = self.board.card(stage, index, self.aspect_of(index));
                self.board.hidden.contains(&index)
                    || stage.contains_rect(card.union(board_handle(card)))
            });
            if !inside {
                self.fit_view();
            }
        }
        if !scrubbing && self.takes_camera() {
            self.board.camera.input(ui, stage);
        }
        let painter = ui.painter().with_clip_rect(stage);
        let camera = self.board.camera;
        let spacing = (32.0 * camera.scale).max(19.0);
        let center = stage.center() + camera.offset;
        let first = stage.min
            + vec2(
                (center.x - stage.left()).rem_euclid(spacing),
                (center.y - stage.top()).rem_euclid(spacing),
            );
        for row in 0..=(stage.height() / spacing) as usize {
            for column in 0..=(stage.width() / spacing) as usize {
                painter.circle_filled(
                    first + vec2(column as f32, row as f32) * spacing,
                    0.7,
                    BORDER,
                );
            }
        }
        let count = self.movies.clips.len();
        let aspects: Vec<_> = (0..count).map(|index| self.aspect_of(index)).collect();
        if self.board.hidden.contains(&self.source)
            && let Some(next) = (0..count).find(|i| !self.board.hidden.contains(i))
        {
            self.select_source(next);
        }
        if !scrubbing && ui.input(|i| i.pointer.primary_pressed()) {
            self.board.selected = None;
        }
        let mut chosen = self.source;
        let mut handles = Vec::new();
        let mut tiles = Vec::new();
        let source = self.source;
        let order = (0..count)
            .filter(|&index| index != source)
            .chain(std::iter::once(source));
        for index in order {
            if self.board.hidden.contains(&index) {
                continue;
            }
            let mut rect = self.board.card(stage, index, aspects[index]);
            if rect.union(board_handle(rect)).intersects(stage) {
                let handle = board_handle(rect).intersect(stage);
                let control = ui
                    .interact(
                        handle,
                        ui.id().with(("board handle", index)),
                        egui::Sense::click_and_drag(),
                    )
                    .on_hover_cursor(egui::CursorIcon::Grab);
                control.widget_info(|| {
                    let name = say("{} 옮기기", &[&self.source_name(index)]);
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
                });
                if !scrubbing && (control.clicked() || control.drag_started()) {
                    self.finish_text();
                    self.canvas.deselect(&mut self.drawings);
                    self.board.selected = Some(index);
                    chosen = index;
                }
                if !scrubbing
                    && control.dragged_by(egui::PointerButton::Primary)
                    && !self.canvas.is_drawing()
                {
                    let mut delta = control.drag_delta();
                    if control.drag_started() {
                        self.board.held = self.board.position(index);
                        let way = ui.input(|input| {
                            let start = input.pointer.press_origin();
                            let end = input.pointer.interact_pos();
                            start.zip(end).map(|(start, end)| end - start)
                        });
                        delta = way.unwrap_or(delta);
                    }
                    self.board.held += delta / camera.scale;
                    let position = self.board.snapped(index, self.board.held, &aspects);
                    self.put_card(index, position);
                    rect = self.board.card(stage, index, aspects[index]);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                let lit = control.hovered() || control.dragged() || control.has_focus();
                handles.push((index, board_handle(rect), lit));
                tiles.push((index, rect));
            } else if index == source {
                tiles.push((index, rect));
            }
        }
        let mut largest = 0.0_f32;
        for &(index, rect) in &tiles {
            if rect.intersects(stage) {
                largest = largest.max(rect.width().max(rect.height()));
                self.paint_source(&painter, rect, index);
            }
        }
        self.preview_limit = preview_size(largest, ui.ctx().pixels_per_point());
        let target = ui.interact(stage, ui.id().with("board surface"), egui::Sense::hover());
        if let Some(index) = library::accept_clip(ui, &target)
            && let Some(at) = ui.input(|input| input.pointer.interact_pos())
        {
            self.put_card(index, (at - stage.center() - camera.offset) / camera.scale);
            chosen = index;
        }
        let on_handle = ui
            .input(|input| input.pointer.hover_pos())
            .is_some_and(|at| handles.iter().any(|handle| handle.1.contains(at)));
        self.annotate(ui, stage, &tiles, !on_handle);
        let mut remove = None;
        for (index, rect, lit) in handles {
            if self.board.hidden.contains(&index) || !rect.intersects(stage) {
                continue;
            }
            let ink = if lit {
                STRONG
            } else if index == self.source {
                accent()
            } else {
                MUTED
            };
            let mut job = egui::text::LayoutJob::simple_singleline(
                self.source_name(index).into(),
                FontId::proportional(11.0),
                ink,
            );
            let wide = rect.width() > 65.;
            let pad = if wide { 46. } else { 10. };
            job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - pad).max(1.));
            let text = painter.layout_job(job);
            let plate = Rect::from_center_size(rect.center(), vec2(text.size().x + pad, 20.));
            fill(&painter, plate, 6, if lit { RAISED } else { PANEL });
            outline(
                &painter,
                plate,
                6,
                if self.board.selected == Some(index) {
                    accent()
                } else {
                    BORDER
                },
            );
            painter.galley(plate.center() - text.size() / 2., text, ink);
            if wide {
                library::paint_svg(
                    ui.ctx(),
                    &painter,
                    plate.left_center() + vec2(12., 0.),
                    include_str!("../assets/deck/film.svg"),
                    12.,
                    ink,
                );
                let close =
                    Rect::from_center_size(plate.right_center() - vec2(11., 0.), vec2(19., 19.));
                let x = ui
                    .interact(
                        close.intersect(stage),
                        ui.id().with(("remove card", index)),
                        egui::Sense::click(),
                    )
                    .on_hover_text(tr("캔버스에서 제거"));
                let color = if x.hovered() { ROSE } else { MUTED };
                for dy in [-3., 3.] {
                    let d = vec2(3., dy);
                    line(&painter, close.center() - d, close.center() + d, color);
                }
                if !scrubbing && x.clicked() {
                    remove = Some(index);
                }
            }
        }
        if !self.board.hidden.contains(&chosen) {
            self.select_source(chosen);
        }
        if let Some(index) = remove {
            self.remove_card(index);
        }
    }

    fn remove_card(&mut self, index: usize) {
        self.finish_text();
        self.canvas.deselect(&mut self.drawings);
        let Some(clip) = self.movies.clips.get(index) else {
            return;
        };
        self.drawings.hide_card(&clip.path, true);
        self.board.hidden.insert(index);
        self.board.selected = None;
        if self.source == index {
            if let Some(next) =
                (0..self.movies.clips.len()).find(|i| !self.board.hidden.contains(i))
            {
                self.select_source(next);
            } else {
                self.timeline.playing = false;
                self.canvas.reset();
                self.movies.change_view();
            }
        }
    }

    fn put_card(&mut self, index: usize, position: egui::Vec2) {
        if self.board.hidden.remove(&index) {
            self.drawings
                .hide_card(&self.movies.clips[index].path, false);
        }
        self.board.positions.insert(index, position);
        if let Some(clip) = self.movies.clips.get(index) {
            self.drawings
                .move_board_card(&clip.path, [position.x, position.y]);
        }
    }

    fn source_name(&self, source: usize) -> &str {
        self.drawings.display_name(&self.movies.clips[source])
    }

    fn paint_source(&self, painter: &Painter, tile: Rect, source: usize) {
        let single = self.layout == Layout::Single;
        let say = |message: &str| {
            if !single {
                fill(painter, tile, 0, PANEL);
            }
            if tile.width() > 120.0 && tile.height() > 30.0 {
                painter.text(
                    tile.center(),
                    Align2::CENTER_CENTER,
                    message,
                    FontId::proportional(12.0),
                    MUTED,
                );
            }
        };
        if !self.movies.clips[source].source.info().has_video() {
            return say(tr("오디오"));
        }
        let channel = self.channels.get(&source).copied().unwrap_or_default();
        if let Some(texture) = self.movies.picture(source) {
            channel.paint(painter, texture.id(), tile, self.video_tint(source));
            if single {
                outline(painter, tile, 0, Color32::from_white_alpha(27));
            }
            self.grids.paint(painter, tile);
        } else if let Some(texture) = self.movies.thumbnail(source).filter(|_| !single) {
            channel.paint(painter, texture.id(), tile, self.video_tint(source));
        } else if self.movies.video_error.is_some() {
            say(tr("프레임을 표시할 수 없습니다"));
        } else {
            say(tr("첫 프레임 준비 중"));
        }
    }

    fn annotated_frames(&self) -> Vec<u32> {
        self.movies
            .clips
            .get(self.source)
            .map_or_else(Vec::new, |clip| self.drawings.marks(&clip.path))
    }

    fn finish_text(&mut self) {
        self.canvas.finish_text(&mut self.drawings);
    }

    /// Anchor the annotations to the video, while accepting input across its entire view.
    fn draw_on(&mut self, ui: &mut Ui, image: Rect, bounds: Rect, enabled: bool) {
        let Some(sheet) = sheet(&self.movies, self.source, self.marked, image, bounds) else {
            return;
        };
        let project = &mut self.drawings;
        let pen = Pen {
            tool: canvas::TOOLS[self.tool],
            color: self.ink,
            width: f32::from(self.stroke_width),
            style: self.pen_style,
            eraser_width: f32::from(self.eraser_width),
            eraser_style: self.eraser_style,
            select_style: self.select_style,
        };
        if !self.annotation_visible && pen.tool == Tool::Select {
            return;
        }
        if self.annotation_visible {
            self.onion
                .paint(ui.painter(), &sheet, project, self.settings.onion_tints);
        }
        let outcome = self
            .canvas
            .show(ui, &sheet, project, pen, enabled, self.annotation_visible);
        if outcome.touched {
            self.annotation_visible = true;
            if let Some(frame) = self.movies.shown() {
                self.timeline.seek(frame);
            }
        }
        if outcome.write_text {
            let text = canvas::TOOLS.iter().position(|tool| *tool == Tool::Text);
            self.tool = text.unwrap_or(0);
        }
        let shape = matches!(
            canvas::TOOLS[self.tool],
            Tool::Arrow | Tool::Line | Tool::Rect | Tool::Circle
        );
        if outcome.select_tool && (self.settings.single_shape || !shape) {
            self.tool = 0;
        }
        if let Some(message) = outcome.message {
            let now = ui.input(|input| input.time);
            self.show_hint(message.into(), now);
        }
    }

    fn opacity_for(&self, source: usize) -> u8 {
        self.movies
            .clips
            .get(source)
            .and_then(|clip| self.clip_opacities.get(&clip.path))
            .copied()
            .unwrap_or(self.video_opacity)
    }

    fn video_tint(&self, source: usize) -> Color32 {
        Color32::WHITE.gamma_multiply(f32::from(self.opacity_for(source)) / 100.0)
    }

    fn show_hint(&mut self, text: String, now: f64) {
        self.hint = Some((text, now + HINT_SECONDS));
    }

    fn paint_hint(&mut self, ui: &Ui, stage: Rect) {
        let Some((text, until)) = &self.hint else {
            return;
        };
        let remaining = until - ui.input(|input| input.time);
        if remaining <= 0.0 {
            self.hint = None;
            return;
        }
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(remaining));
        let painter = ui.painter();
        let text = painter.layout_no_wrap(text.clone(), FontId::proportional(13.0), STRONG);
        let center = pos2(stage.center().x, stage.bottom() - 26.0);
        let plate = Rect::from_center_size(center, text.size() + vec2(24.0, 12.0));
        fill(painter, plate, 7, RAISED);
        outline(painter, plate, 7, BORDER);
        painter.galley(center - text.size() / 2.0, text, STRONG);
    }

    fn panel_header(&self, painter: &Painter, area: Rect, title: &str) {
        let bar = inset(area, (0.0, 0.0), (area.width(), DOCK_HEADER_HEIGHT));
        line(
            painter,
            bar.left_bottom() + vec2(12.0, 0.0),
            bar.right_bottom() - vec2(12.0, 0.0),
            BORDER,
        );
        label(
            painter,
            pos2(bar.left() + 14.0, bar.center().y),
            // A separate window has the name in its title bar.
            if painter.ctx().viewport_id() == egui::ViewportId::ROOT {
                title
            } else {
                ""
            },
            11.5,
            STRONG,
        );
    }

    fn handle_keyboard_and_playback(&mut self, ctx: &Context) {
        self.popup_open = ctx.memory(|memory| memory.any_popup_open());
        if let Some(edit) = &self.feedback
            && ctx.input(|input| input.viewport().close_requested())
        {
            // What was written so far is kept.
            let blank = edit.words.is_blank();
            self.end_feedback(if blank { Choice::Cancel } else { Choice::Save });
        }
        if self.feedback.is_some() || self.pending_action.is_some() {
            if ctx.input(|input| input.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            return;
        }
        if self.updater.poll(ctx) {
            // Nothing gets lost and nobody is in the middle of something.
            let kept = !self.drawings.dirty
                && (self.drawings.path.is_some() || self.movies.clips.is_empty());
            if kept && self.canvas.is_idle() && !self.in_dialog() && self.folder_edit.is_none() {
                self.leave(PendingAction::Restart, ctx);
                return;
            }
        }
        if !self.in_dialog() {
            self.file_shortcuts(ctx);
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.approved_close {
            if self.playblast.cancel_work() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                return;
            }
            if self.downloader.is_busy() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.downloader.refuse_to_close();
                return;
            }
            self.deck_editor = None;
            self.downloader.open = false;
            self.settings_open = false;
            self.about_open = false;
            self.finish_text();
            if self.drawings.dirty {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.request_discard(PendingAction::Close, ctx);
                return;
            }
        }
        if !self.in_dialog() {
            self.import_dropped_files(ctx);
        }
        self.movies.collect_thumbnail(ctx);
        let first_import = self.movies.clips.len();
        let pending = self.movies.pending;
        let opened = self.movies.collect_imports();
        if opened {
            self.canvas.reset();
            self.source = 0;
            self.marked = 0;
            self.movies.open_clip(0, &mut self.timeline);
        }
        if self.movies.pending > 0 && self.movies.pending < pending {
            ctx.request_repaint();
        }
        self.collect_download(ctx);
        for (index, clip) in self.movies.clips.iter().enumerate().skip(first_import) {
            if self.drawings.attach_import(&clip.path) && self.settings.animations {
                let now = ctx.input(|input| input.time);
                self.births.add(clip_key(&clip.path), now);
            }
            if self.drawings.board_hidden(&clip.path) {
                self.board.hidden.insert(index);
            }
            if let Some([x, y]) = self.drawings.board_position(&clip.path) {
                self.board.positions.entry(index).or_insert(vec2(x, y));
            }
            if let Some(folder) = self.import_folders.remove(&clip.path) {
                self.drawings.move_video(&clip.path, &folder);
            }
        }
        if opened {
            self.restore_range();
        }
        self.keep_range();
        if self.movies.pending == 0 {
            self.import_folders.clear();
        }
        if !self.in_dialog() && self.home.is_none() {
            self.shortcuts(ctx);
        }
        self.autosave(ctx);
        if !self.movies.clips.is_empty() {
            self.movies.advance(
                self.source,
                &mut self.timeline,
                ctx.input(|input| input.time),
            );
            self.movies.update_pictures(ctx);
            if self.movies.pictures.is_empty() && self.movies.video_error.is_some() {
                self.timeline.playing = false;
            }
            if self.timeline.playing {
                // Twice per frame, so a picture is never held back by nearly a whole frame.
                ctx.request_repaint_after(Duration::from_secs_f64(
                    0.5 / (self.timeline.fps * self.movies.speed_factor()),
                ));
            }
        }
    }

    /// The keys that work on every screen and beside a text field.
    fn file_shortcuts(&mut self, ctx: &Context) {
        for command in self.settings.shortcuts.take(ctx, true) {
            self.general_command(command, ctx);
        }
    }
    fn general_command(&mut self, command: Command, ctx: &Context) {
        match command {
            Command::Open => self.open_picker(ctx),
            Command::Save | Command::SaveAs if self.home.is_none() => {
                self.save(command == Command::SaveAs, ctx);
            }
            Command::Export if self.home.is_none() => self.open_export(ctx),
            Command::Settings => self.open_settings(),
            _ => {}
        }
    }

    fn import_dropped_files(&mut self, ctx: &Context) {
        let dropped: Vec<_> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        self.open_files(dropped, ctx);
    }

    /// Playhead keys go through the timeline, which keeps them inside the selected range.
    fn shortcuts(&mut self, ctx: &Context) {
        if self.folder_edit.is_some()
            || self.canvas.is_drawing()
            || ctx.wants_keyboard_input()
            || ctx.memory(|memory| memory.any_popup_open())
            || !ctx.input(|input| input.focused)
        {
            return;
        }
        if ctx.input(|input| input.key_pressed(Key::Escape)) && !std::mem::take(&mut self.placing) {
            self.set_full(false, ctx);
        }
        for command in self.settings.shortcuts.take(ctx, false) {
            self.command(command, ctx);
        }
    }

    fn command(&mut self, command: Command, ctx: &Context) {
        let now = ctx.input(|input| input.time);
        let skip = i32::from(self.settings.skip);
        let (start, end) = self.timeline.bounds();
        let state = |on: bool| if on { tr("켬") } else { tr("끔") };
        match command {
            Command::Play if !self.movies.clips.is_empty() => self.timeline.toggle_play(),
            Command::Back => self.timeline.step(-1),
            Command::Forward => self.timeline.step(1),
            Command::SkipBack => self.timeline.step(-skip),
            Command::SkipForward => self.timeline.step(skip),
            Command::First => self.timeline.seek(start),
            Command::Last => self.timeline.seek(end),
            Command::Repeat => {
                self.timeline.repeat ^= true;
                let state = state(self.timeline.repeat);
                self.show_hint(say("구간 반복 {}", &[&state]), now);
            }
            Command::Mute => {
                self.movies.muted ^= true;
                let state = state(self.movies.muted);
                self.show_hint(say("음소거 {}", &[&state]), now);
            }
            Command::Undo => self.undo(false, now),
            Command::Redo => self.undo(true, now),
            Command::Delete if self.layout == Layout::Board && !self.canvas.has_selection() => {
                if let Some(index) = self.board.selected {
                    self.remove_card(index);
                }
            }
            Command::Delete => {
                if let Some(frame) = frame_of(&self.movies, self.source, self.marked) {
                    let video = &self.movies.clips[self.marked].path;
                    self.canvas
                        .delete_selected(&mut self.drawings, video, frame);
                }
            }
            Command::PreviousDrawing | Command::NextDrawing => {
                let forward = command == Command::NextDrawing;
                let marks = self.annotated_frames();
                if !self.timeline.jump_annotation(&marks, forward) {
                    let side = if forward { tr("다음") } else { tr("이전") };
                    self.show_hint(say("재생 구간 안에 {} 주석이 없습니다", &[&side]), now);
                }
            }
            Command::Drawings => {
                self.annotation_visible ^= true;
                let state = state(self.annotation_visible);
                self.show_hint(say("주석 표시 {}", &[&state]), now);
            }
            Command::Onion => {
                self.onion.on ^= true;
                let state = state(self.onion.on);
                self.show_hint(say("어니언 스케치 {}", &[&state]), now);
            }
            Command::Tool(index) => self.tool = index.min(TOOLS.len() - 1),
            Command::Bookmark => self.toggle_bookmark(),
            Command::PreviousBookmark => self.jump_bookmark(false, now),
            Command::NextBookmark => self.jump_bookmark(true, now),
            Command::Note => self.open_note(),
            Command::Comment => self.place_comment(),
            Command::Fit => self.fit_view(),
            Command::Viewer => self.toggle_viewer_mode(),
            Command::Full => self.set_full(self.full.is_none(), ctx),
            Command::Pin => self.toggle_pin(ctx),
            Command::Red | Command::Green | Command::Blue | Command::Luma => {
                let wanted = match command {
                    Command::Red => Channel::Red,
                    Command::Green => Channel::Green,
                    Command::Blue => Channel::Blue,
                    _ => Channel::Luma,
                };
                if self.movies.clips.is_empty() {
                    return;
                }
                // The same keys go back to all of them.
                let channel = self.channels.entry(self.source).or_default();
                *channel = if *channel == wanted {
                    Channel::All
                } else {
                    wanted
                };
                let name = tr(channel.name());
                self.show_hint(format!("{}: {name}", tr("색상 채널")), now);
            }
            Command::Brighter | Command::Fainter => {
                let step = if command == Command::Brighter {
                    OPACITY_STEP
                } else {
                    -OPACITY_STEP
                };
                let nudge = |level: u8| (i32::from(level) + step).clamp(0, 100) as u8;
                if let Some(level) = self
                    .movies
                    .clips
                    .get(self.source)
                    .and_then(|clip| self.clip_opacities.get_mut(&clip.path))
                {
                    *level = nudge(*level);
                } else {
                    self.video_opacity = nudge(self.video_opacity);
                }
                let level = self.opacity_for(self.source);
                self.show_hint(say("영상 불투명도 {}%", &[&level]), now);
            }
            _ => {}
        }
    }

    fn undo(&mut self, redo: bool, now: f64) {
        self.canvas.finish_styling(&mut self.drawings);
        let mut videos = vec![self.marked];
        if self.marked != self.source {
            videos.push(self.source);
        }
        let clips = &self.movies.clips;
        let changed = videos.into_iter().find_map(|video| {
            let clip = clips.get(video)?;
            let frame = self.drawings.undo(&clip.path, redo)?;
            // The playhead counts the frames of the chosen video.
            Some(if video == self.source {
                frame
            } else {
                clips[self.source].frame_at(clip.time(frame))
            })
        });
        match changed {
            Some(frame) => self.timeline.seek(frame),
            None if redo => self.show_hint(tr("다시 실행할 주석이 없습니다").into(), now),
            None => self.show_hint(tr("실행 취소할 주석이 없습니다").into(), now),
        }
    }

    fn open_picker(&mut self, ctx: &Context) {
        if let Some(paths) = media::choose_files() {
            self.timeline.playing = false;
            self.import_videos(paths, ctx);
        }
    }

    /// Open a project if there is one among the files, and add the videos.
    fn open_files(&mut self, paths: Vec<PathBuf>, ctx: &Context) {
        let (projects, videos): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| {
            path.extension()
                .is_some_and(|name| name.eq_ignore_ascii_case(project::EXTENSION))
        });
        if let Some(path) = projects.first() {
            self.open_project_with_media(path, videos, ctx);
        } else {
            self.import_videos(videos, ctx);
        }
    }

    fn import_videos(&mut self, paths: Vec<PathBuf>, ctx: &Context) {
        if !paths.is_empty() {
            self.home = None;
        }
        if let Some(folder) = self
            .library_folder
            .as_ref()
            .filter(|_| self.library_view == library::View::Grid)
        {
            for path in &paths {
                if !self.movies.clips.iter().any(|clip| clip.path == *path) {
                    self.import_folders
                        .entry(path.clone())
                        .or_insert_with(|| folder.clone());
                }
            }
        }
        self.movies.import(paths, ctx);
    }

    fn open_project(&mut self, path: &Path, ctx: &Context) {
        self.open_project_with_media(path, Vec::new(), ctx);
    }

    fn open_project_with_media(&mut self, path: &Path, videos: Vec<PathBuf>, ctx: &Context) {
        self.finish_text();
        if self.drawings.dirty {
            self.request_discard(PendingAction::Open(path.to_owned(), videos), ctx);
        } else if self.load_project(path, ctx) {
            self.import_videos(videos, ctx);
        }
    }

    /// Forget the videos and everything that belongs to them.
    fn close_project(&mut self) {
        self.canvas.reset();
        self.indexed_library = None;
        self.movies.clear();
        self.clip_opacities.clear();
        self.channels.clear();
        self.compare_pair = [0, 1];
        self.quad = [0, 1, 2, 3];
        self.timeline = Timeline::repeating(self.settings.repeat);
        self.source = 0;
        self.marked = 0;
        self.layout = Layout::Single;
        self.library_folder = None;
        self.expanded_folders.clear();
        self.view_camera = Camera::default();
        self.scrub = None;
        self.board = Board::default();
        self.folder_edit = None;
        self.feedback = None;
        self.placing = false;
        self.retiming = None;
        self.ranged = None;
        self.movies.set_analysis(crate::analysis::Mode::Original);
        self.import_folders.clear();
    }

    fn load_project(&mut self, path: &Path, ctx: &Context) -> bool {
        let project = match Project::load(path) {
            Ok(project) => project,
            Err(error) => {
                self.movies.error = Some(format!("{}: {error}", media::file_name(path)));
                return false;
            }
        };
        self.close_project();
        self.movies.import_inputs(project.inputs(), ctx);
        let missing = project.missing().join(", ");
        let mut notes = Vec::new();
        if !missing.is_empty() {
            notes.push(say(
                "영상을 찾을 수 없음: {} — 같은 이름의 영상을 추가하면 주석이 연결됩니다",
                &[&missing],
            ));
        }
        if project.unsupported() > 0 {
            notes.push(say(
                "아직 표시할 수 없는 소스 {}개는 파일에 그대로 보존됩니다",
                &[&project.unsupported()],
            ));
        }
        if !notes.is_empty() {
            self.movies.error = Some(notes.join(" · "));
        }
        self.remember_project(path, project.inputs().len() + project.missing().len());
        self.drawings = project;
        self.home = None;
        true
    }

    fn request_discard(&mut self, action: PendingAction, ctx: &Context) {
        self.pending_action = Some(action);
        self.timeline.playing = false;
        if !self.movies.clips.is_empty() {
            self.movies.advance(
                self.source,
                &mut self.timeline,
                ctx.input(|input| input.time),
            );
        }
    }

    fn save_dialog(&mut self, ctx: &Context) {
        if self.pending_action.is_none() {
            return;
        }
        #[derive(Clone, Copy)]
        enum Choice {
            Save,
            Discard,
            Cancel,
        }
        let (consequence, confirm) = match self.pending_action {
            Some(PendingAction::Close) => (
                tr("그대로 종료하면 이번 변경 사항이 사라집니다."),
                tr("저장 후 종료"),
            ),
            Some(PendingAction::Home) => (
                tr("그대로 홈으로 가면 이번 변경 사항이 사라집니다."),
                tr("저장 후 홈으로"),
            ),
            Some(PendingAction::Restart) => (
                tr("그대로 다시 시작하면 이번 변경 사항이 사라집니다."),
                tr("저장 후 시작"),
            ),
            _ => (
                tr("다른 프로젝트를 열면 이번 변경 사항이 사라집니다."),
                tr("저장 후 열기"),
            ),
        };
        let modal = dialog::show(ctx, "unsaved changes", 376.0, |ui| {
            dialog::title(ui, tr("변경 사항을 저장할까요?"));
            dialog::text(
                ui,
                tr("현재 프로젝트에 저장하지 않은 변경 사항이 있습니다."),
                TEXT,
            );
            dialog::text(ui, consequence, MUTED);
            dialog::buttons(ui, |ui| {
                let save = dialog::button(ui, confirm, 108.0, dialog::Kind::Primary);
                let discard = dialog::button(ui, tr("저장 안 함"), 93.0, dialog::Kind::Danger);
                let cancel = dialog::button(ui, tr("취소"), 62.0, dialog::Kind::Plain);
                if save.clicked() {
                    Some(Choice::Save)
                } else if discard.clicked() {
                    Some(Choice::Discard)
                } else {
                    cancel.clicked().then_some(Choice::Cancel)
                }
            })
        });
        let Some(choice) = modal
            .inner
            .or_else(|| modal.should_close().then_some(Choice::Cancel))
        else {
            return;
        };
        match choice {
            Choice::Cancel => {
                self.pending_action = None;
                return;
            }
            Choice::Save if !self.save(false, ctx) => return,
            _ => {}
        }
        self.finish_pending(ctx);
    }

    fn save(&mut self, elsewhere: bool, ctx: &Context) -> bool {
        self.finish_text();
        let now = ctx.input(|input| input.time);
        let first = self.movies.clips.first();
        let path = match self.drawings.path.clone().filter(|_| !elsewhere) {
            Some(path) => path,
            None => {
                let name = self.drawings.name().unwrap_or_else(|| {
                    let name = first
                        .and_then(|clip| Path::new(&clip.name).file_stem())
                        .unwrap_or(tr("새 프로젝트").as_ref());
                    name.to_string_lossy().into_owned()
                });
                match media::choose_project_target(first.and_then(|clip| clip.path.parent()), &name)
                {
                    Some(path) => path,
                    None => return false,
                }
            }
        };
        self.save_to(&path, now)
    }

    fn save_package(&mut self, ctx: &Context) {
        self.finish_text();
        if self.movies.pending > 0 || self.movies.clips.is_empty() {
            self.show_hint(
                tr("패키지에 넣을 동영상을 먼저 불러오세요").into(),
                ctx.input(|input| input.time),
            );
            return;
        }
        let first = &self.movies.clips[0];
        let name = self.drawings.name().unwrap_or_else(|| {
            Path::new(&first.name)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        let folder = self
            .drawings
            .path
            .as_deref()
            .and_then(Path::parent)
            .or_else(|| first.path.parent());
        if let Some(path) = media::choose_project_target(folder, &format!("{name}-package")) {
            self.start_packaging(path, ctx);
        }
    }

    fn start_packaging(&mut self, path: PathBuf, ctx: &Context) {
        self.timeline.playing = false;
        self.movies.advance(
            self.source,
            &mut self.timeline,
            ctx.input(|input| input.time),
        );
        let (send, receive) = mpsc::channel();
        self.package_save = Some(receive);
        let mut project = std::mem::take(&mut self.drawings);
        let videos: Vec<_> = self
            .movies
            .clips
            .iter()
            .map(media::Clip::describe)
            .collect();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = project.save_media(&path, &videos, true);
            let _ = send.send(PackageSave {
                project,
                path,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn packaging(&mut self, ctx: &Context) -> bool {
        let Some(task) = self.package_save.as_ref() else {
            return false;
        };
        if let Ok(saved) = task.try_recv() {
            self.package_save = None;
            self.indexed_library = None;
            self.drawings = saved.project;
            if let Err(error) = saved.result {
                self.movies.error = Some(say("패키지 저장 실패: {}", &[&error]));
            } else {
                self.movies.error = None;
                self.remember_project(&saved.path, self.movies.clips.len());
                self.show_hint(
                    say("패키지 저장됨 · {}", &[&media::file_name(&saved.path)]),
                    ctx.input(|input| input.time),
                );
            }
            return false;
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                fill(ui.painter(), ui.max_rect(), 0, WINDOW);
            });
        dialog::show(ctx, "package progress", 310.0, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add(egui::Spinner::new().size(20.0).color(accent()));
                dialog::text(ui, tr("동영상을 프로젝트 파일에 담는 중"), TEXT);
            });
        });
        true
    }

    fn save_to(&mut self, path: &Path, now: f64) -> bool {
        self.write_project(path, now, false)
    }

    fn write_project(&mut self, path: &Path, now: f64, pack: bool) -> bool {
        let videos: Vec<_> = self
            .movies
            .clips
            .iter()
            .map(media::Clip::describe)
            .collect();
        self.keep_playhead();
        if let Err(error) = self.drawings.save_media(path, &videos, pack) {
            self.movies.error = Some(say("저장 실패: {}", &[&error]));
            return false;
        }
        self.movies.error = None;
        self.remember_project(path, videos.len());
        self.show_hint(say("저장됨 · {}", &[&media::file_name(path)]), now);
        true
    }

    fn capture(&mut self, ctx: &Context) {
        let Some(path) = self.capture_path.as_ref() else {
            return;
        };
        if self.movies.pending != 0
            || self.home.as_ref().is_some_and(Home::is_busy)
            || (!self.movies.clips.is_empty()
                && self.movies.pictures.is_empty()
                && self.movies.video_error.is_none())
        {
            ctx.request_repaint_after(Duration::from_millis(20));
            return;
        }
        if !self.capture_requested {
            self.capture_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            return;
        }
        let screenshot = ctx.input(|input| {
            input.events.iter().find_map(|event| {
                if let egui::Event::Screenshot { image, .. } = event {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(screenshot) = screenshot {
            let pixels: Vec<u8> = screenshot
                .pixels
                .iter()
                .flat_map(|color| color.to_array())
                .collect();
            if let Err(error) = image::save_buffer(
                path,
                &pixels,
                screenshot.width() as u32,
                screenshot.height() as u32,
                image::ColorType::Rgba8,
            ) {
                eprintln!("Couldn't write screenshot: {error}");
            }
            self.approved_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for Prototype {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.run(ctx);
        #[cfg(windows)]
        if self.applied_opacity != self.settings.opacity
            || (self.settings.opacity < 100 && self.dock.has_windows())
        {
            if crate::window::opacity(_frame, self.settings.opacity) {
                self.applied_opacity = self.settings.opacity;
            } else {
                self.settings.opacity = self.applied_opacity;
                self.settings_error = true;
            }
        }
        self.capture(ctx);
    }
}

impl Prototype {
    fn run(&mut self, ctx: &Context) {
        crate::window::clear_caption();
        if self.packaging(ctx) {
            return;
        }
        self.handle_keyboard_and_playback(ctx);
        let was_playing = self.timeline.playing;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.workspace(ui));
        if self.full.is_some()
            || ctx.memory(|m| m.top_modal_layer().is_some() || m.any_popup_open())
        {
            crate::window::clear_caption();
        }
        if self.home.is_none() && !self.dock.is_focused() {
            self.floating_panels(ctx);
        } else {
            self.dock.close_windows();
            self.tools_size = None;
        }
        if !self.movies.clips.is_empty() {
            let sources = self.preview_sources(self.movies.clips.len());
            let limit = if self.layout != Layout::Single
                && self.movies.quality() != media::PreviewQuality::Original
            {
                self.preview_limit
            } else {
                u32::MAX
            };
            if sources.is_empty() {
                self.timeline.playing = false;
                self.movies.change_view();
            } else {
                self.movies.request_preview(&sources, &self.timeline, limit);
            }
            if was_playing && !self.timeline.playing {
                self.movies.advance(
                    self.source,
                    &mut self.timeline,
                    ctx.input(|input| input.time),
                );
            }
        }
        if self.settings.repeat != self.timeline.repeat {
            self.settings.repeat = self.timeline.repeat;
            self.keep_settings(ctx);
            ctx.request_repaint();
        }
        if was_playing != self.timeline.playing {
            ctx.request_repaint();
        }
    }

    fn floating_panels(&mut self, ctx: &Context) {
        self.dock.follow(ctx);
        for panel in Panel::ALL {
            if self.dock.place(panel) != Place::Floating {
                continue;
            }
            let (size, min) = self.dock.float_sizes(panel);
            let mut builder = egui::ViewportBuilder::default()
                .with_title(Dock::window_title(panel))
                .with_icon(app_icon())
                .with_inner_size(size)
                .with_min_inner_size(min)
                .with_decorations(false)
                .with_window_level(self.window_level())
                .with_visible(self.dock.is_visible(panel))
                .with_active(true);
            if let Some(at) = self.dock.position(panel) {
                builder = builder.with_position(at);
            }
            ctx.show_viewport_immediate(panel.viewport(), builder, |ctx, class| {
                if class == egui::ViewportClass::Embedded {
                    let mut open = true;
                    egui::Window::new(panel.title())
                        .id(panel.viewport().0)
                        .open(&mut open)
                        .default_size(size)
                        .min_size(min)
                        .show(ctx, |ui| self.panel(ui, panel, ui.max_rect(), true));
                    if !open {
                        self.dock.set(panel, Place::Hidden);
                    }
                    return;
                }
                if ctx.input(|input| input.viewport().close_requested()) {
                    self.dock.set(panel, Place::Hidden);
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                    return;
                }
                if self.feedback.is_none() && self.pending_action.is_none() && !self.in_dialog() {
                    self.file_shortcuts(ctx);
                    self.import_dropped_files(ctx);
                    self.shortcuts(ctx);
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(WINDOW))
                    .show(ctx, |ui| self.floating_window(ui, panel));
                self.dock.adopt(ctx, panel);
            });
        }
    }

    fn floating_window(&mut self, ui: &mut Ui, panel: Panel) {
        let ctx = ui.ctx().clone();
        let area = ui.max_rect();
        let mut content = area.shrink(1.0);
        content.min.y = area.top() + dock::TITLE_HEIGHT;
        if panel == Panel::Tools {
            // Popups can't leave the window, so it grows beyond the tools while one is open.
            if let Some(size) = self.tools_size {
                content.max = content.max.min(area.min + size - vec2(1.0, 1.0));
            }
            self.tools_popup = false;
        }
        self.panel(ui, panel, content, true);
        if panel == Panel::Tools && self.tools_popup != self.tools_size.is_some() {
            let size = if self.tools_popup {
                self.tools_size = Some(area.size());
                let below = if self.dock.upright_tools() {
                    area.height()
                } else {
                    content.bottom() + 330.0
                };
                vec2(area.width().max(280.0), area.height().max(below))
            } else {
                self.tools_size.take().unwrap_or(area.size())
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            ctx.request_repaint();
        }
        let bar = Rect::from_min_size(area.min, vec2(area.width(), dock::TITLE_HEIGHT));
        self.dock.title_bar(ui, panel, bar);
        outline(ui.painter(), area, 0, BORDER);
        chrome::resize_edges(
            &ctx,
            area,
            vec2(dock::title_buttons(area.width()), dock::TITLE_HEIGHT),
        );
    }
}

/// A round mark with the number of a comment.
fn paint_badge(painter: &Painter, center: egui::Pos2, radius: f32, number: usize, lit: bool) {
    let (plate, ink) = if lit {
        (accent(), VIEWER)
    } else {
        (accent_fill(), accent())
    };
    painter.circle_filled(center, radius, plate);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        number,
        heavy(radius * if number > 99 { 0.85 } else { 1.15 }),
        ink,
    );
}

/// Comments on the picture: numbered, with a light rim that shows on any video.
fn paint_pins(painter: &Painter, pins: &[Pin]) {
    for pin in pins {
        let radius = if pin.lit { 13.0 } else { 11.0 };
        let strength = if pin.faint { 0.6 } else { 1.0 };
        painter.circle_filled(pin.at + vec2(0.0, 1.5), radius + 2.0, {
            Color32::from_black_alpha((70.0 * strength) as u8)
        });
        painter.circle_filled(pin.at, radius + 1.5, STRONG.gamma_multiply(strength));
        painter.circle_filled(pin.at, radius, accent().gamma_multiply(strength));
        painter.text(
            pin.at,
            Align2::CENTER_CENTER,
            pin.number,
            heavy(if pin.number > 99 { 9.5 } else { 12.5 }),
            VIEWER,
        );
    }
}

/// The frame of a video that is on the screen while the playhead follows the chosen one.
fn frame_of(movies: &Movies, chosen: usize, video: usize) -> Option<u32> {
    let shown = movies.shown()?;
    let clip = movies.clips.get(video)?;
    if video == chosen {
        return Some(shown);
    }
    Some(clip.frame_at(movies.clips.get(chosen)?.time(shown)))
}

fn sheet<'a>(
    movies: &'a Movies,
    chosen: usize,
    video: usize,
    image: Rect,
    bounds: Rect,
) -> Option<Sheet<'a>> {
    movies.picture(video)?;
    let clip = movies.clips.get(video)?;
    let (width, height) = clip.size()?;
    Some(Sheet {
        video: &clip.path,
        frame: frame_of(movies, chosen, video)?,
        media: vec2(width as f32, height as f32),
        image,
        bounds,
    })
}

/// The name above a card moves it. It belongs to the card and leaves the view with it.
fn board_handle(card: Rect) -> Rect {
    let size = vec2(card.width().clamp(36.0, 190.0), 22.0);
    let at = pos2(card.center().x, card.top() - 13.0);
    Rect::from_center_size(at, size)
}

/// The mark from the title bar, also used for the program file.
pub fn app_icon() -> std::sync::Arc<egui::IconData> {
    static ICON: std::sync::LazyLock<std::sync::Arc<egui::IconData>> =
        std::sync::LazyLock::new(|| {
            let image = image::load_from_memory(include_bytes!("../assets/icon.png"));
            let image = image.map(|image| image.into_rgba8()).unwrap_or_default();
            let (width, height) = image.dimensions();
            std::sync::Arc::new(egui::IconData {
                rgba: image.into_raw(),
                width,
                height,
            })
        });
    ICON.clone()
}

fn faint(text: &str) -> egui::RichText {
    egui::RichText::new(text).color(MUTED.gamma_multiply(0.8))
}

fn clip_key(path: &Path) -> String {
    format!("clip {}", path.display())
}

fn folder_key(name: &str) -> String {
    format!("folder {name}")
}

/// Width of the menu a drawing tool opens on a right click.
const TOOL_MENU: f32 = 232.0;

/// Choices next to each other, each with a sample above its name.
fn style_cards<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
    sample: impl Fn(&Painter, Rect, T),
) {
    const GAP: f32 = 7.0;
    let count = options.len() as f32;
    let width = (TOOL_MENU - GAP * (count - 1.0)) / count;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for &(option, name) in options {
            let (rect, response) = ui.allocate_exact_size(vec2(width, 62.0), egui::Sense::click());
            let chosen = *value == option;
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, chosen, name)
            });
            if response.clicked() {
                *value = option;
            }
            let lit = response.hovered() || response.has_focus();
            let (back, edge) = match (chosen, lit) {
                (true, _) => (chosen_fill(), accent()),
                (false, true) => (SELECTED, MUTED.gamma_multiply(0.55)),
                (false, false) => (SELECTED, SELECTED),
            };
            let painter = ui.painter();
            fill(painter, rect, 7, back);
            outline(painter, rect, 7, edge);
            let top = Rect::from_min_size(rect.min, vec2(width, 38.0)).shrink2(vec2(13.0, 8.0));
            sample(&painter.with_clip_rect(rect), top, option);
            painter.text(
                pos2(rect.center().x, rect.bottom() - 15.0),
                Align2::CENTER_CENTER,
                name,
                FontId::proportional(11.5),
                if chosen { STRONG } else { TEXT },
            );
        }
    });
    ui.add_space(14.0);
}

/// Part of a gentle wave through the area, from 0 to 1.
fn wave(rect: Rect, from: f32, to: f32) -> Vec<egui::Pos2> {
    (0..=20)
        .map(|step| {
            let t = egui::lerp(from..=to, step as f32 / 20.0);
            let y = rect.center().y - (t * std::f32::consts::TAU).sin() * rect.height() * 0.26;
            pos2(egui::lerp(rect.x_range(), t), y)
        })
        .collect()
}

fn pen_sample(painter: &Painter, rect: Rect, style: PenStyle, width: u8, ink: Color32) {
    let width = (f32::from(width) * 0.5).clamp(1.4, 7.0);
    let (width, ink) = match style {
        PenStyle::Pencil => (width * 0.75, ink.gamma_multiply(0.8)),
        PenStyle::Solid => (width, ink),
        PenStyle::Highlighter => (width + 6.0, ink.gamma_multiply(0.42)),
    };
    painter.add(egui::Shape::line(
        wave(rect, 0.0, 1.0),
        Stroke::new(width, ink),
    ));
}

fn select_sample(painter: &Painter, rect: Rect, style: SelectStyle) {
    let stroke = Stroke::new(1.4_f32, accent());
    match style {
        SelectStyle::Box => {
            let area = Rect::from_center_size(rect.center(), vec2(34.0, 20.0));
            fill(painter, area, 2, accent().gamma_multiply(0.16));
            let corners = [
                area.left_top(),
                area.right_top(),
                area.right_bottom(),
                area.left_bottom(),
                area.left_top(),
            ];
            painter.extend(egui::Shape::dashed_line(&corners, stroke, 4.0, 3.0));
        }
        SelectStyle::Lasso => paint_lasso(painter, rect.center(), 1.7, stroke),
    }
}

/// A loop with its loose end.
fn paint_lasso(painter: &Painter, center: egui::Pos2, scale: f32, stroke: Stroke) {
    let turn = |step: usize| {
        let unit = egui::Vec2::angled(step as f32 / 24.0 * std::f32::consts::TAU);
        center + (unit * vec2(7.2, 4.7) + vec2(0.0, -1.8)) * scale
    };
    painter.add(egui::Shape::closed_line(
        (0..24).map(turn).collect(),
        stroke,
    ));
    let end = [(-3.6, 2.3), (-4.6, 4.2), (-3.4, 5.6), (-4.4, 7.4)];
    let end = end.map(|(x, y)| center + vec2(x, y) * scale);
    painter.add(egui::Shape::line(end.to_vec(), stroke));
}

/// Pixels takes a bite out of a line, object removes all of it.
fn eraser_sample(painter: &Painter, rect: Rect, style: EraserStyle) {
    let line = |from, to, color| {
        let stroke = Stroke::new(2.6_f32, color);
        painter.add(egui::Shape::line(wave(rect, from, to), stroke));
    };
    match style {
        EraserStyle::Pixels => {
            line(0.0, 0.36, TEXT);
            line(0.64, 1.0, TEXT);
            painter.circle_stroke(rect.center(), 8.0, Stroke::new(1.2_f32, accent()));
        }
        EraserStyle::Object => {
            let stroke = Stroke::new(2.0_f32, MUTED.gamma_multiply(0.75));
            painter.extend(egui::Shape::dashed_line(
                &wave(rect, 0.0, 1.0),
                stroke,
                3.0,
                4.0,
            ));
        }
    }
}

struct AnnotationStrip {
    tools: [Rect; TOOLS.len()],
    color: Rect,
    onion: Rect,
    views: [Rect; 4],
    dividers: [Option<[egui::Pos2; 2]>; 2],
}

impl AnnotationStrip {
    fn new(area: Rect, horizontal: bool) -> Self {
        if !horizontal {
            let density = ((area.height() - 22.0) / 486.0).clamp(0.0, 1.0);
            let x = area.center().x;
            let y = |offset: f32| area.top() + 22.0 + (offset - 22.0) * density;
            let bottom_group = area.bottom() - 128.0 * density;
            let size = egui::Vec2::splat((28.0 * density).min(area.width() - 4.0).max(0.0));
            let rule = |y| [pos2(x - 10.0, y), pos2(x + 10.0, y)];
            return Self {
                tools: std::array::from_fn(|i| {
                    Rect::from_center_size(pos2(x, y(47.5 + i as f32 * 32.0)), size)
                }),
                color: Rect::from_center_size(pos2(x, y(321.5)), size),
                onion: Rect::from_center_size(pos2(x, y(353.5)), size),
                views: std::array::from_fn(|i| {
                    Rect::from_center_size(
                        pos2(x, bottom_group + (15.0 + i as f32 * 30.0) * density),
                        size,
                    )
                }),
                dividers: [
                    Some(rule(y(298.0))),
                    Some(rule(bottom_group - 4.0 * density)),
                ],
            };
        }

        // Wide strips keep both ends free for the grip and the name.
        let end = if area.width() >= 554.0 { 50.0 } else { 7.0 };
        let row_area = area.shrink2(vec2(end, 3.0));
        let single = row_area.width() >= 423.0 || row_area.height() < 48.0;
        let columns: f32 = if single { 14.0 } else { 8.0 };
        let gaps = if single { 12.0 } else { 0.0 };
        let pitch = ((row_area.width() - gaps) / columns).clamp(0.0, 31.0);
        let row_height = if single {
            row_area.height()
        } else {
            row_area.height() / 2.0
        };
        let size = egui::Vec2::splat((pitch.min(row_height) - 3.0).clamp(0.0, 28.0));
        let left = row_area.center().x - (columns * pitch + gaps) / 2.0;
        let cell = |column: f32, row: f32, gap: f32| {
            Rect::from_center_size(
                pos2(
                    left + (column + 0.5) * pitch + gap,
                    row_area.top() + (row + 0.5) * row_height,
                ),
                size,
            )
        };
        let rule = |x| {
            let y = row_area.center().y;
            [pos2(x, y - 9.0), pos2(x, y + 9.0)]
        };
        Self {
            tools: std::array::from_fn(|i| cell(i as f32, 0.0, 0.0)),
            color: if single {
                cell(8.0, 0.0, 6.0)
            } else {
                cell(0.0, 1.0, 0.0)
            },
            onion: if single {
                cell(9.0, 0.0, 6.0)
            } else {
                cell(1.0, 1.0, 0.0)
            },
            views: std::array::from_fn(|i| {
                if single {
                    cell(10.0 + i as f32, 0.0, 12.0)
                } else {
                    cell(2.0 + i as f32, 1.0, 0.0)
                }
            }),
            dividers: if single {
                [
                    Some(rule(left + 8.0 * pitch + 3.0)),
                    Some(rule(left + 10.0 * pitch + 9.0)),
                ]
            } else {
                [None, None]
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct App {
        ctx: Context,
        state: Prototype,
        size: egui::Vec2,
        modifiers: egui::Modifiers,
    }

    impl App {
        fn new() -> Self {
            let ctx = Context::default();
            let mut state = Prototype::new(&ctx, None, Vec::new());
            state.home = None;
            let size = vec2(1380.0, 842.0);
            let mut app = Self {
                ctx,
                state,
                size,
                modifiers: egui::Modifiers::NONE,
            };
            app.frame(Vec::new());
            app
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.frame_at(events, None);
        }

        /// The toolbar that is open on the picture, as the only area with its height.
        fn toolbar(&self) -> Rect {
            self.ctx.memory(|memory| {
                let layers = memory.areas().visible_layer_ids();
                let mut bars = layers
                    .into_iter()
                    .filter_map(|layer| memory.area_rect(layer.id))
                    .filter(|rect| (rect.height() - 38.0).abs() < 6.0);
                bars.next().expect("an open toolbar")
            })
        }

        fn frame_at(&mut self, events: Vec<egui::Event>, time: Option<f64>) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), self.size)),
                events,
                time,
                modifiers: self.modifiers,
                ..Default::default()
            };
            let state = &mut self.state;
            self.ctx.run(input, |ctx| state.run(ctx))
        }

        fn press_with(&mut self, key: Key, modifiers: egui::Modifiers) {
            self.frame(vec![key_event(key, true, modifiers)]);
            self.frame(vec![key_event(key, false, modifiers)]);
        }

        fn press(&mut self, key: Key) -> u32 {
            self.press_with(key, egui::Modifiers::NONE);
            self.state.timeline.frame
        }

        fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
            let event = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.frame(vec![event(from, true)]);
            for part in [0.3, 0.7, 1.0] {
                self.frame(vec![egui::Event::PointerMoved(from + (to - from) * part)]);
            }
            self.frame(vec![event(to, false)]);
        }

        fn click(&mut self, pos: egui::Pos2) {
            self.pointer_click(pos, egui::PointerButton::Primary);
        }

        fn pointer_click(&mut self, pos: egui::Pos2, button: egui::PointerButton) {
            let event = |pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![event(true)]);
            self.frame(vec![event(false)]);
        }

        fn menu_row(&mut self, name: &str) -> egui::Pos2 {
            let output = self.frame_at(Vec::new(), None);
            output
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Text(text) if text.galley.job.text == name => {
                        Some(text.pos + text.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing menu row {name}"))
        }
    }

    fn key_event(key: Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn timeline_grip_can_detach_inside_the_main_window() {
        let mut app = App::with_timeline();
        let grip = pos2(9.0, app.size.y - 27.0 - 59.0);
        app.drag(grip, pos2(470.0, 300.0));
        assert_eq!(app.state.dock.place(Panel::Timeline), Place::Floating);
        app.state.dock.toggle_floating(Panel::Timeline, None);
        assert_eq!(app.state.dock.place(Panel::Timeline), Place::Bottom);
        let bottom = pos2(app.size.x / 2.0, app.size.y - 27.0 - 29.0);
        app.drag(grip, bottom);
        assert_eq!(app.state.dock.place(Panel::Timeline), Place::Bottom);
    }

    #[test]
    fn relocated_annotation_icons_stay_aligned_and_inside_their_panel() {
        for (size, horizontal) in [
            (vec2(40.0, 308.0), false),
            (vec2(86.0, 449.0), false),
            (vec2(1000.0, 36.0), true),
            (vec2(438.0, 40.0), true),
            (vec2(280.0, 40.0), true),
            (vec2(280.0, 90.0), true),
        ] {
            let area = Rect::from_min_size(pos2(81.0, 27.0), size);
            let strip = AnnotationStrip::new(area, horizontal);
            let controls: Vec<_> = strip
                .tools
                .into_iter()
                .chain([strip.color, strip.onion])
                .chain(strip.views)
                .collect();
            for (i, rect) in controls.iter().enumerate() {
                assert!(area.contains_rect(*rect));
                assert!((rect.width() - rect.height()).abs() < 0.001);
                assert!(controls[..i].iter().all(|other| !other.intersects(*rect)));
            }
            for tool in strip.tools {
                if horizontal {
                    assert_eq!(tool.center().y, strip.tools[0].center().y);
                } else {
                    assert_eq!(tool.center().x, strip.color.center().x);
                }
            }
        }
    }

    #[test]
    fn settings_take_effect_at_once_and_are_remembered() {
        let mut app = App::new();
        let directory = std::env::temp_dir().join(project::new_id("charonos-prefs-"));
        let path = directory.join("interface-motion");
        app.state.settings_file = Some(path.clone());
        set_animations(&app.ctx, true);

        app.click(pos2(206.0, 21.0));
        app.frame(Vec::new());
        let row = app.menu_row("설정");
        app.click(row);
        assert!(app.state.settings_open);
        let page = app.menu_row("화면");
        app.click(page);
        let toggle = app.menu_row("인터페이스 애니메이션");
        app.click(toggle);
        assert!(!app.state.settings.animations);
        assert_eq!(app.ctx.style().animation_time, 0.0);
        assert!(!load_animations(Some(&path)));
        app.click(toggle);
        assert!(app.ctx.style().animation_time > 0.0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "on");
        let slow = app.menu_row("느리게");
        app.click(slow);
        assert_eq!(app.state.settings.motion, 170);
        assert_eq!(Settings::load(Some(&path)), app.state.settings);
        // A button of a page brings back only that page.
        app.state.settings.skip = 25;
        let reset = app.menu_row("화면 초기화");
        app.click(reset);
        assert_eq!(
            (app.state.settings.motion, app.state.settings.skip),
            (100, 25)
        );
    }

    #[test]
    fn a_key_can_be_given_to_another_command_in_the_settings() {
        let mut app = App::with_timeline();
        app.state.open_settings();
        app.frame(Vec::new());
        let page = app.menu_row("단축키");
        app.click(page);
        app.frame(Vec::new());
        // The row of a command has its keys at the right.
        let cap = app.menu_row("Ctrl+O");
        app.click(cap);
        app.press(Key::Escape);
        assert!(app.state.settings_open, "Escape only ends the waiting");
        app.click(cap);
        app.press(Key::B);
        let keys = |app: &App, command| app.state.settings.shortcuts.keys(command);
        assert_eq!(keys(&app, Command::Open).unwrap().text(), "B");
        app.click(cap);
        app.press(Key::K);
        assert_eq!(keys(&app, Command::Open).unwrap().text(), "K");
        assert!(keys(&app, Command::Bookmark).is_none());
        // Nothing happens behind the window.
        let frame = app.state.timeline.frame;
        app.press(Key::ArrowRight);
        assert_eq!(app.state.timeline.frame, frame);
        app.press(Key::Escape);
        assert!(!app.state.settings_open);
        app.press(Key::ArrowRight);
        assert_eq!(app.state.timeline.frame, frame + 1);
    }

    #[test]
    fn new_keys_reach_their_commands() {
        let mut app = App::with_timeline();
        app.press(Key::R);
        assert!(canvas::TOOLS[app.state.tool] == Tool::Rect);
        app.press(Key::V);
        assert_eq!(app.state.tool, 0);
        let (start, end) = app.state.timeline.bounds();
        app.press(Key::End);
        assert_eq!(app.state.timeline.frame, end);
        app.press(Key::Home);
        assert_eq!(app.state.timeline.frame, start);
        app.frame(vec![key_event(
            Key::ArrowRight,
            true,
            egui::Modifiers::SHIFT,
        )]);
        assert_eq!(app.state.timeline.frame, (start + 10).min(end));
        app.press(Key::H);
        assert!(!app.state.annotation_visible);
        app.frame(vec![key_event(Key::E, true, egui::Modifiers::COMMAND)]);
        assert!(app.state.playblast.is_open());
        app.press(Key::Escape);
        assert!(!app.state.playblast.is_open());
    }

    #[test]
    fn the_export_window_changes_with_the_kind_of_file() {
        let mut app = App::with_timeline();
        let ctx = app.ctx.clone();
        app.state.open_export(&ctx);
        for _ in 0..3 {
            app.frame(Vec::new());
        }
        for (name, there, gone) in [
            ("이미지", "WebP", "GIF"),
            ("오디오", "FLAC", "해상도"),
            ("영상", "MOV · ProRes", "FLAC"),
        ] {
            // The window moves to the middle again after its size has changed.
            app.frame(Vec::new());
            app.frame(Vec::new());
            let kind = app.menu_row(name);
            app.click(kind);
            let output = app.frame_at(Vec::new(), None);
            let shows = |wanted: &str| {
                output.shapes.iter().any(|item| {
                    matches!(&item.shape, egui::Shape::Text(text) if text.galley.job.text == wanted)
                })
            };
            assert!(shows(there) && !shows(gone), "{name}");
        }
    }

    #[test]
    fn a_changed_project_with_a_file_saves_itself() {
        let mut app = App::with_timeline();
        let path = clip_folder().join("auto.charonos");
        app.state.settings.autosave = 1;
        app.state.drawings.dirty = true;
        app.state.dirty_since = Some(-100.0);
        app.frame(Vec::new());
        assert!(app.state.drawings.dirty, "it has no file");
        assert!(app.state.save_to(&path, 0.0));
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        app.state.toggle_bookmark();
        assert!(app.state.drawings.dirty);
        app.frame(Vec::new());
        assert!(app.state.drawings.dirty, "not yet");
        app.state.dirty_since = Some(-100.0);
        app.frame(Vec::new());
        assert!(!app.state.drawings.dirty);
        assert!(std::fs::metadata(&path).unwrap().modified().unwrap() >= before);
    }

    #[test]
    fn space_plays_only_when_a_video_exists_and_preserves_view_layout() {
        let mut empty = App::new();
        assert!(empty.state.movies.clips.is_empty());
        assert!(empty.state.drawings.folders().is_empty());
        empty.press(Key::Space);
        assert!(!empty.state.timeline.playing);
        let mut app = App::with_timeline();
        app.click(pos2(204.0, app.size.y - 228.0));
        assert_eq!(app.state.layout, Layout::Compare);
        app.press(Key::Space);
        assert!(app.state.timeline.playing);
        app.press(Key::Space);
        assert!(!app.state.timeline.playing);
        assert_eq!(app.state.layout, Layout::Compare);
        app.click(pos2(204.0, app.size.y - 198.0));
        assert_eq!(app.state.layout, Layout::Quad);
    }

    #[test]
    fn range_band_pans_and_ruler_seeks_over_its_new_bounds() {
        let mut app = App::with_timeline();
        app.drag(pos2(585.0, 789.0), pos2(715.0, 789.0));
        let (start, end) = app.state.timeline.bounds();
        assert_eq!(end - start, 48);
        assert!(start > 24);
        app.click(pos2(16.0, 750.0));
        assert_eq!(app.state.timeline.frame, start);
        app.click(pos2(585.0, 750.0));
        assert_eq!(app.state.timeline.frame, (start + end) / 2);
        app.click(pos2(1157.0, 750.0));
        assert_eq!(app.state.timeline.frame, end);
    }

    #[test]
    fn shift_drag_selects_frames_without_moving_the_playhead_or_trim() {
        let mut app = App::with_timeline();
        app.modifiers = egui::Modifiers::SHIFT;
        app.drag(pos2(300.0, 740.0), pos2(775.0, 740.0));
        let (first, last) = app.state.timeline.selection.expect("timeline selection");
        assert!((34..=37).contains(&first), "{first}");
        assert!((55..=57).contains(&last), "{last}");
        assert_eq!(app.state.timeline.bounds(), (24, 72));
        assert_eq!(app.state.timeline.frame, 48);
        app.modifiers = egui::Modifiers::NONE;
        app.click(pos2(600.0, 740.0));
        assert_eq!(app.state.timeline.selection, None);
    }

    #[test]
    fn selection_handles_resize_and_slide_in_bounds() {
        let mut app = App::with_timeline();
        app.state.timeline.selection = Some((36, 60));
        app.frame(Vec::new());
        let mid = pos2(586., 737.);
        app.drag(mid, mid + vec2(94., 0.));
        assert_eq!(app.state.timeline.selection, Some((40, 64)));
        app.drag(pos2(399., 737.), pos2(446., 737.));
        assert_eq!(app.state.timeline.selection, Some((42, 64)));
        app.drag(pos2(959., 737.), pos2(1350., 737.));
        assert_eq!(app.state.timeline.selection, Some((42, 72)));
        assert_eq!(app.state.timeline.bounds(), (24, 72));
    }

    #[test]
    fn remove_and_restore_board_clip_without_losing_media() {
        let mut app = two_videos(Layout::Board);
        let index = app.state.source;
        let path = app.state.movies.clips[index].path.clone();
        let card = app
            .state
            .board
            .card(app.state.board_stage, index, app.state.aspect_of(index));
        app.click(card.center_top() - vec2(0., 13.));
        app.press(Key::Delete);
        assert!(app.state.drawings.board_hidden(&path));
        assert_eq!(app.state.movies.clips.len(), 2);
        assert!(!app.state.preview_sources(2).contains(&index));
        let other = 1 - index;
        let card = app
            .state
            .board
            .card(app.state.board_stage, other, app.state.aspect_of(other));
        let name = app.state.source_name(other);
        let width = app.ctx.fonts(|f| {
            f.layout_no_wrap(name.to_owned(), FontId::proportional(11.), TEXT)
                .size()
                .x
        });
        app.click(card.center_top() + vec2(width / 2. + 12., -13.));
        app.frame(Vec::new());
        assert!(app.state.preview_sources(2).is_empty());
        app.state.library_view = library::View::List;
        let name = app.state.source_name(index).to_owned();
        let from = app.menu_row(&name);
        app.drag(from, app.state.board_stage.center());
        app.frame(Vec::new());
        assert_eq!(app.state.preview_sources(2), vec![index]);
        assert!(!app.state.drawings.board_hidden(&path));
    }

    #[test]
    fn alt_drag_seeks_without_drawing() {
        let mut app = App::with_timeline();
        app.tool(Tool::Pencil);
        app.modifiers = egui::Modifiers::ALT;
        let from = app.at(0.4, 0.5);
        app.drag(from, from + vec2(50., 0.));
        assert_eq!(app.state.timeline.frame, 58);
        app.drag(from, from - vec2(400., 0.));
        assert_eq!(app.state.timeline.frame, 24);
        assert!(app.drawn().is_empty());
        assert!(app.state.scrub.is_none());
    }
    #[test]
    fn board_cards_move_and_unmodified_wheel_zooms_at_the_pointer() {
        let mut app = App::with_timeline();
        app.click(pos2(204.0, app.size.y - 168.0));
        assert_eq!(app.state.layout, Layout::Board);
        let position = app.state.board.position(0);
        let stage = app.state.board_stage;
        let card = app.state.board.card(stage, 0, app.state.aspect_of(0));
        let header = card.center_top() - vec2(0.0, 8.0);
        let delta = vec2(85.0, -40.0);
        app.tool(Tool::Pencil);
        app.drag(header, header + delta);
        assert_eq!(app.state.board.position(0), position + delta);
        assert!(app.drawn().is_empty(), "the handle draws nothing");
        let wheel = |modifiers| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 96.0),
            modifiers,
        };
        let pointer = header + delta;
        let before = app.state.board.camera;
        app.frame(vec![wheel(egui::Modifiers::NONE)]);
        let after = app.state.board.camera;
        assert!(after.scale > before.scale);
        let relative = |camera: Camera| (pointer - stage.center() - camera.offset) / camera.scale;
        assert!((relative(before) - relative(after)).length() < 0.01);
        app.frame(vec![wheel(egui::Modifiers::CTRL)]);
        assert_eq!(app.state.board.camera.scale, after.scale);
        app.frame(vec![wheel(egui::Modifiers::SHIFT)]);
        assert!(app.state.board.camera.offset.x > after.offset.x);
        assert_eq!(app.state.board.camera.scale, after.scale);
    }

    #[test]
    fn the_wheel_over_a_window_leaves_the_video_alone() {
        let mut app = App::with_timeline();
        let at = pos2(app.size.x / 2.0, 330.0);
        let wheel = || egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, 2.0),
            modifiers: egui::Modifiers::NONE,
        };
        let turn = |app: &mut App| {
            let before = app.state.view_camera.scale;
            app.frame(vec![egui::Event::PointerMoved(at)]);
            app.frame(vec![wheel()]);
            app.frame(vec![]);
            app.state.view_camera.scale != before
        };
        assert!(turn(&mut app), "the plain video zooms");
        app.state.open_settings();
        assert!(!turn(&mut app), "settings");
        app.state.settings_open = false;
        app.state.about_open = true;
        assert!(!turn(&mut app), "about");
        app.state.about_open = false;
        app.state.open_playblast(true, &app.ctx.clone());
        assert!(!turn(&mut app), "export");
        app.state.playblast = Default::default();
        app.state.pending_action = Some(PendingAction::Home);
        app.state.drawings.dirty = true;
        assert!(!turn(&mut app), "unsaved changes");
        app.state.pending_action = None;
        app.frame(vec![]);
        assert!(turn(&mut app), "zooms again");
        // Something that nobody told the video about.
        let ctx = app.ctx.clone();
        let cover = |ctx: &Context| {
            egui::Area::new("cover".into())
                .order(egui::Order::Foreground)
                .fixed_pos(at - vec2(60.0, 60.0))
                .show(ctx, |ui| ui.allocate_space(vec2(120.0, 120.0)));
        };
        let before = app.state.view_camera.scale;
        for events in [vec![], vec![egui::Event::PointerMoved(at)], vec![wheel()]] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), app.size)),
                events,
                ..Default::default()
            };
            let state = &mut app.state;
            let _ = ctx.run(input, |ctx| {
                state.run(ctx);
                cover(ctx);
            });
        }
        assert_eq!(app.state.view_camera.scale, before);
    }

    fn two_videos(layout: Layout) -> App {
        let mut app = App::new();
        let folder = clip_folder();
        let other = folder.join("other.mp4");
        std::fs::copy(folder.join("clip.mp4"), &other).expect("copy");
        app.open(folder.join("clip.mp4"));
        app.open(other);
        while app.state.movies.clips.len() < 2 {
            app.frame(Vec::new());
            std::thread::sleep(Duration::from_millis(2));
        }
        app.state.set_layout(layout);
        app.go(3);
        app
    }

    /// The videos as they are on the screen in the main window.
    fn shown_tiles(app: &App) -> Vec<(usize, Rect)> {
        let size = app.size;
        let stage = Rect::from_min_max(pos2(221.0, 43.0), pos2(size.x, size.y - 145.0));
        app.state.tiles(stage.shrink(13.0), 1.0)
    }

    #[test]
    fn compared_videos_are_one_canvas_without_gaps() {
        for layout in [Layout::Compare, Layout::Quad] {
            let mut app = two_videos(layout);
            for scale in [0.37, 1.0, 2.9] {
                app.state.view_camera.scale = scale;
                let tiles = shown_tiles(&app);
                assert_eq!(tiles.len(), 2);
                assert_eq!(tiles[0].1.right(), tiles[1].1.left());
                assert_eq!(tiles[0].1.y_range(), tiles[1].1.y_range());
            }
            // Choosing the other video leaves everything in its place.
            let before = shown_tiles(&app);
            app.state.select_source(1);
            app.settle();
            assert_eq!(shown_tiles(&app), before);
        }
    }

    #[test]
    fn compare_drops_and_picker_replace_only_the_target_tile() {
        let mut app = two_videos(Layout::Compare);
        app.state.library_view = library::View::List;
        let folder = clip_folder();
        let third = folder.join("third.mp4");
        std::fs::copy(folder.join("clip.mp4"), &third).unwrap();
        app.open(third);
        while app.state.movies.pending > 0 {
            app.frame(Vec::new());
            std::thread::sleep(Duration::from_millis(2));
        }
        for _ in 0..24 {
            app.frame(Vec::new());
        }
        let tiles = shown_tiles(&app);
        app.drag(pos2(70.0, 139.0), pos2(tiles[1].1.center().x, 92.0));
        assert_eq!(app.state.compare_pair, [0, 2]);
        app.drag(pos2(70.0, 139.0), tiles[0].1.center());
        assert_eq!(app.state.compare_pair, [2, 0]);
        let picker = tiles[1].1.left_top() + vec2(45.0, -14.0);
        app.click(picker);
        app.frame(Vec::new());
        assert!(app.ctx.memory(|m| m.any_popup_open()));
        let output = app.frame_at(Vec::new(), None);
        let other = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.pos.x > 221.0 && text.galley.job.text == "other.mp4" =>
                {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .expect("picker entry");
        app.click(other);
        assert_eq!(app.state.compare_pair, [2, 1]);
        assert_eq!(app.state.source, 1);
    }

    #[test]
    fn quad_library_only_builds_visible_rows_and_keeps_four_sources() {
        let mut app = two_videos(Layout::Quad);
        let clip = app.state.movies.clips[0].clone();
        for i in 2..501 {
            let mut copy = clip.clone();
            copy.name = format!("shot{i}.mp4");
            copy.path = clip.path.with_file_name(&copy.name);
            app.state.movies.clips.push(copy);
        }
        for (view, rows) in [(library::View::List, 501), (library::View::Grid, 251)] {
            app.state.library_view = view;
            app.frame(Vec::new());
            assert_eq!(app.state.library_rows.len(), rows);
            assert_eq!(app.state.preview_sources(501), vec![0, 1, 2, 3]);
            assert!(app.state.preview_limit < 1920);
            assert!(app.state.preview_limit.is_power_of_two());
            app.menu_row("shot2.mp4");
        }
        app.state.set_layout(Layout::Single);
        app.frame(Vec::new());
        assert_eq!(app.state.preview_limit, u32::MAX);
    }

    #[test]
    fn quad_drop_targets_are_distinct_and_swapping_keeps_playback_order() {
        let mut app = two_videos(Layout::Quad);
        app.state.library_view = library::View::List;
        let folder = clip_folder();
        for name in ["third.mp4", "fourth.mp4", "fifth.mp4"] {
            let copy = folder.join(name);
            std::fs::copy(folder.join("clip.mp4"), &copy).unwrap();
            app.open(copy);
            app.settle();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.state.movies.pending > 0 {
            assert!(std::time::Instant::now() < deadline);
            app.frame(Vec::new());
        }
        for _ in 0..24 {
            app.frame(Vec::new());
        }
        let tiles = shown_tiles(&app);
        let fifth = app.menu_row("fifth.mp4");
        app.drag(fifth, tiles[3].1.center());
        assert_eq!(app.state.quad, [0, 1, 2, 4]);
        app.drag(fifth, tiles[2].1.center());
        assert_eq!(app.state.quad, [0, 1, 4, 2]);
        app.drag(fifth, tiles[0].1.center());
        assert_eq!(app.state.quad, [4, 1, 0, 2]);
        assert_eq!(app.state.preview_sources(5), vec![0, 4, 1, 2]);
        let button = tiles[3].1.left_top() + vec2(40.0, 15.0);
        app.click(button);
        assert!(app.ctx.memory(|memory| memory.any_popup_open()));
    }

    #[test]
    fn a_stroke_goes_across_compared_videos_and_can_be_changed_from_both() {
        let mut app = two_videos(Layout::Compare);
        let tiles = shown_tiles(&app);
        let at = |tile: usize, x: f32, y: f32| {
            let tile = tiles[tile].1;
            tile.min + vec2(x, y) * tile.size()
        };
        app.tool(Tool::Line);
        app.drag(at(0, 0.5, 0.5), at(1, 0.5, 0.5));
        let crate::annotation::Shape::Line(from, to) = app.drawn()[0].shape else {
            panic!("expected a line");
        };
        assert!((from.x - 0.5).abs() < 0.02 && (to.x - 1.5).abs() < 0.02);

        // With the other video chosen it is still there and can be deleted and brought back.
        app.state.select_source(1);
        app.go(3);
        app.tool(Tool::Select);
        app.click(at(1, 0.25, 0.5));
        assert_eq!((app.state.source, app.state.marked), (1, 0));
        app.press(Key::Delete);
        assert!(app.drawn().is_empty());
        app.press_with(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(app.drawn().len(), 1);
        assert_eq!(app.state.timeline.frame, 3);

        // A new one belongs to the chosen video.
        app.draw_between(Tool::Pencil, at(1, 0.2, 0.8), at(0, 0.8, 0.8));
        assert_eq!(app.drawn().len(), 1);
        let other = app.state.movies.clips[1].path.clone();
        assert_eq!(app.state.drawings.shown(&other, 3).len(), 1);
    }

    #[test]
    fn board_cards_catch_the_edges_of_their_neighbours() {
        let mut board = Board::default();
        let size = card_size(1.6);
        board.positions.insert(0, egui::Vec2::ZERO);
        let aspects = [1.6, 1.6];
        let near = board.snapped(1, vec2(size.x + 5.0, -6.0), &aspects);
        assert!((near - vec2(size.x, 0.0)).length() < 0.01, "{near:?}");
        let far = vec2(size.x + 40.0, 60.0);
        assert_eq!(board.snapped(1, far, &aspects), far);
    }

    #[test]
    fn viewer_mode_and_full_screen_bring_the_panels_back() {
        let mut app = App::with_timeline();
        let places = Panel::ALL.map(|panel| app.state.dock.place(panel));
        let root = egui::ViewportId::ROOT;
        // The buttons below the transport.
        let (viewer, full) = (
            pos2(app.size.x - 65.0, app.size.y - 50.0),
            pos2(app.size.x - 36.0, app.size.y - 50.0),
        );
        app.click(viewer);
        assert!(app.state.dock.is_focused());
        app.click(full);
        assert_eq!(app.state.full, Some(true));
        app.press(Key::Escape);
        assert_eq!(app.state.full, None);
        assert!(app.state.dock.is_focused(), "it was in viewer mode before");
        app.click(viewer);
        assert!(!app.state.dock.is_focused());
        let output = app.frame_at(vec![key_event(Key::F11, true, egui::Modifiers::NONE)], None);
        let sent = &output.viewport_output[&root].commands;
        assert!(sent.contains(&egui::ViewportCommand::Fullscreen(true)));
        app.frame(vec![key_event(Key::F11, false, egui::Modifiers::NONE)]);
        app.press(Key::F11);
        assert!(!app.state.dock.is_focused() && app.state.full.is_none());
        assert_eq!(places, Panel::ALL.map(|panel| app.state.dock.place(panel)));
    }

    #[test]
    fn the_pin_keeps_the_window_in_front_and_is_remembered() {
        let mut app = App::new();
        let folder = clip_folder();
        app.state.settings_file = Some(folder.join("interface-motion"));
        app.click(pos2(app.size.x - 151.0, 21.5));
        assert!(app.state.pinned);
        let saved = std::fs::read_to_string(folder.join("always-on-top"));
        assert_eq!(saved.expect("saved"), "on");
        app.click(pos2(app.size.x - 151.0, 21.5));
        assert!(!app.state.pinned);
    }

    #[test]
    fn media_drag_moves_a_clip_into_the_folder_row() {
        let folder = clip_folder();
        let path = folder.join("clip.mp4");
        let mut app = App::new();
        app.state.library_view = library::View::List;
        app.open(path.clone());
        app.state
            .drawings
            .edit_folder(None, "Shots")
            .expect("folder");
        app.frame(Vec::new());
        app.drag(pos2(72.0, 116.0), pos2(73.0, 86.0));
        assert_eq!(app.state.drawings.folder_of(&path), "Shots");
        assert!(app.state.expanded_folders.contains("Shots"));
    }

    #[test]
    fn real_annotations_start_outside_the_picture() {
        let mut app = App::new();
        let folder = clip_folder();
        app.open(folder.join("clip.mp4"));
        app.size.x = 1100.0;
        app.frame(Vec::new());
        app.tool(Tool::Pencil);
        let end = app.at(0.3, 0.15);
        app.drag(pos2(340.0, 68.0), end);
        let crate::annotation::Shape::Stroke(points) = &app.drawn()[0].shape else {
            panic!("expected freehand stroke");
        };
        assert!(points[0].y < 0.0, "{points:?}");
        assert!(points.last().unwrap().y > 0.0);
    }

    #[test]
    fn keyboard_note_and_bookmark_reopen_on_their_video_frame() {
        let folder = clip_folder();
        let path = folder.join("clip.mp4");
        let mut app = App::new();
        app.open(path);
        assert_eq!(app.state.dock.place(Panel::Notes), Place::Hidden);
        app.go(12);
        app.press(Key::K);
        app.press_with(Key::N, egui::Modifiers::SHIFT);
        assert!(app.state.placing);
        app.click(app.at(0.25, 0.5));
        assert!(!app.state.placing && app.drawn().is_empty());
        app.frame(Vec::new());
        app.frame(Vec::new());
        app.frame(vec![egui::Event::Text("도약 *확인*".into())]);
        app.press(Key::Enter);
        assert!(app.state.feedback.is_none());
        app.press(Key::N);
        app.frame(Vec::new());
        app.frame(vec![egui::Event::Paste("**도약** 프레임 확인".into())]);
        app.press_with(Key::Enter, egui::Modifiers::COMMAND);
        assert!(app.state.feedback.is_none());
        let (video, project) = app.state.review();
        let [comment] = project.comments(video) else {
            panic!("one comment");
        };
        // A comment is plain, a memo is Markdown.
        assert_eq!(comment.text, "도약 *확인*");
        let memo = &project.notes(video).unwrap()[&12];
        assert_eq!(memo.text, "**도약** 프레임 확인");
        assert!((comment.at[0] - 0.25).abs() < 0.01 && (comment.at[1] - 0.5).abs() < 0.01);
        assert_eq!(comment.frame, 12);
        let file = folder.join("메모.frvm");
        assert!(app.state.save_to(&file, 0.0));
        let mut reopened = App::new();
        reopened.open(file);
        assert_eq!(reopened.state.dock.place(Panel::Notes), Place::Hidden);
        reopened.state.jump_bookmark(true, 0.0);
        assert_eq!(reopened.state.timeline.frame, 12);
        let (video, project) = reopened.state.review();
        let [comment] = project.comments(video) else {
            panic!("one comment");
        };
        // A comment is plain, a memo is Markdown.
        assert_eq!(comment.text, "도약 *확인*");
        let memo = &project.notes(video).unwrap()[&12];
        assert_eq!(memo.text, "**도약** 프레임 확인");
        assert!((comment.at[0] - 0.25).abs() < 0.01 && (comment.at[1] - 0.5).abs() < 0.01);
        assert_eq!(comment.frame, 12);
    }

    #[test]
    fn analysis_menu_selects_the_real_video_filter() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.click(pos2(282.0, 21.0));
        app.frame(Vec::new());
        let row = app.menu_row("이전 프레임 겹쳐 보기");
        app.click(row);
        assert!(app.state.movies.analysis == crate::analysis::Mode::Onion);
        app.go(22);
        assert_eq!(app.state.movies.shown(), Some(22));
    }

    #[test]
    fn packaged_video_decodes_after_its_original_is_removed() {
        let folder = clip_folder();
        let original = folder.join("원본 #1 %.mp4");
        std::fs::rename(folder.join("clip.mp4"), &original).expect("name");
        let mut app = App::new();
        app.open(original.clone());
        let packed = folder.join("포장.frvm");
        app.state.start_packaging(packed.clone(), &app.ctx);
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while app.state.package_save.is_some() {
            app.frame(Vec::new());
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.state.movies.error, None);
        drop(app);
        std::fs::remove_file(&original).expect("remove original");
        let mut reopened = App::new();
        reopened.open(packed);
        assert_eq!(reopened.state.movies.clips[0].name, "원본 #1 %.mp4");
        assert!(reopened.state.drawings.packed);
        reopened.go(25);
        assert_eq!(reopened.state.movies.shown(), Some(25));
    }

    #[test]
    fn resize_and_float_quick_actions() {
        let mut app = App::new();
        let top = app.size.y - 27. - 112.;
        app.drag(pos2(65., top), pos2(65., top - 55.));
        assert_eq!(app.state.settings.deck.write()["height"], 167);
        app.frame(Vec::new());
        app.drag(pos2(99., top - 55. + 13.), pos2(590., 345.));
        assert_eq!(app.state.dock.place(Panel::Deck), Place::Floating);
    }

    #[test]
    fn quick_actions_live_below_the_media_footer_and_collapse() {
        let mut app = App::new();
        let bottom = app.size.y - 27.;
        let muted = app.state.movies.muted;
        app.click(pos2(153., bottom - 64.));
        assert_ne!(app.state.movies.muted, muted);
        app.pointer_click(pos2(28., bottom - 64.), egui::PointerButton::Secondary);
        assert!(app.state.deck_editor.is_some());
        app.state.deck_editor = None;
        app.frame(Vec::new());
        app.click(pos2(40., bottom - 98.));
        app.frame(Vec::new());
        app.click(pos2(49., bottom - 45.));
        assert!(app.state.folder_edit.is_some());
    }

    #[test]
    fn folder_button_creates_a_media_folder_with_a_text_field() {
        let mut app = App::new();
        app.state.library_view = library::View::List;
        app.click(pos2(49.0, app.size.y - 44.0 - 112.0));
        app.frame(Vec::new());
        assert!(app.state.folder_edit.is_some());
        app.frame(vec![egui::Event::Text("Review".into())]);
        app.press(Key::Enter);
        assert_eq!(app.state.drawings.folders(), &["Review"]);
        app.click(pos2(39.0, 84.0));
        assert!(app.state.expanded_folders.contains("Review"));
        app.click(pos2(20.0, 86.0));
        assert!(!app.state.expanded_folders.contains("Review"));
    }

    #[test]
    fn the_timeline_comes_with_the_first_video() {
        let mut app = App::new();
        app.frame(Vec::new());
        assert_eq!(app.state.dock.timeline_share, 0.0);
        app.open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/playback.mp4"));
        for _ in 0..30 {
            app.frame(Vec::new());
        }
        assert_eq!(app.state.dock.timeline_share, 1.0);
    }

    #[test]
    fn the_repeat_button_shows_the_saved_toggle_and_wraps_the_range() {
        let mut app = App::with_timeline();
        for _ in 0..15 {
            app.frame(Vec::new());
        }
        let repeat = pos2(app.size.x - 93.5, app.size.y - 50.5);
        let lit = |output: egui::FullOutput| {
            output.shapes.iter().any(|item| match &item.shape {
                egui::Shape::Rect(shape) => shape.rect.contains(repeat) && shape.fill == accent(),
                _ => false,
            })
        };
        assert!(lit(app.frame_at(Vec::new(), None)));
        assert!(app.state.timeline.repeat);
        app.frame(vec![egui::Event::PointerMoved(pos2(500.0, 60.0))]);
        assert!(lit(app.frame_at(Vec::new(), None)));
        let timeline = &mut app.state.timeline;
        timeline.seek(72);
        timeline.advance(1);
        assert_eq!(timeline.frame, 24);
        let prefs = clip_folder().join("interface-motion");
        app.state.settings_file = Some(prefs.clone());
        app.click(repeat);
        assert!(!Settings::load(Some(&prefs)).repeat);
        assert!(!app.state.timeline.repeat);
        assert!(!app.state.settings.repeat);
        app.state.timeline.load(50, 24.0);
        assert!(!app.state.timeline.repeat);
        assert!(!lit(app.frame_at(Vec::new(), None)));
    }

    #[test]
    fn folders_without_a_name_are_numbered() {
        let mut app = App::new();
        let mut create = |name: &str| {
            app.click(pos2(49.0, app.size.y - 44.0 - 112.0));
            app.frame(Vec::new());
            if !name.is_empty() {
                app.frame(vec![egui::Event::Text(name.into())]);
            }
            app.press(Key::Enter);
            assert!(app.state.folder_edit.is_none());
            app.state.drawings.folders().last().cloned().unwrap()
        };
        assert_eq!(create(""), "new folder1");
        assert_eq!(create("New Folder2"), "New Folder2");
        assert_eq!(create("  "), "new folder3");
        app.state.drawings.remove_folder("new folder1");
        assert_eq!(app.state.drawings.new_folder_name(), "new folder1");
    }

    #[test]
    fn home_opens_a_recent_project_and_stays_when_it_cannot() {
        let folder = clip_folder();
        let (good, bad) = (folder.join("review.frvm"), folder.join("bad.frvm"));
        Project::default().save(&good, &[]).unwrap();
        std::fs::write(&bad, "broken").unwrap();
        let recent = folder.join("recent-projects.json");
        home::remember(&recent, &good, 0).unwrap();
        home::remember(&recent, &bad, 0).unwrap();
        let mut app = App::new();
        app.state.recent_file = Some(recent.clone());
        app.state.home = Some(Home::new(Some(recent), &app.ctx));
        app.frame(Vec::new());
        // Editor keys do nothing here, and the newest project comes first.
        app.press(Key::K);
        app.click(pos2(400.0, 200.0));
        assert!(app.state.home.is_some() && app.state.movies.error.is_some());
        // Switch from the default grid to the list and open its second row.
        app.click(pos2(app.size.x - 75.0, 82.0));
        app.click(pos2(400.0, 201.0));
        assert!(app.state.home.is_none());
        assert_eq!(app.state.drawings.path.as_ref(), Some(&good));

        app.state.home = Some(Home::new(None, &app.ctx));
        app.frame(Vec::new());
        app.click(pos2(130.0, 187.0));
        assert!(app.state.home.is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn arrows_step_one_frame_inside_the_range() {
        let mut app = App::with_timeline();
        app.state.timeline.set_range(47, 50);
        assert_eq!(app.press(Key::ArrowRight), 49);
        assert_eq!([(); 3].map(|()| app.press(Key::ArrowRight)), [50; 3]);
        assert_eq!(
            [(); 5].map(|()| app.press(Key::ArrowLeft)),
            [49, 48, 47, 47, 47]
        );
        app.press_with(Key::ArrowRight, egui::Modifiers::CTRL);
        assert_eq!(app.state.timeline.frame, 47);
    }

    #[test]
    fn angle_brackets_visit_annotations_inside_the_range() {
        let mut app = App::with_timeline();
        app.insert_test_marks();
        // Marks are at 32, 48 and 80; the playhead starts on 48 with the range 24..=72.
        assert_eq!(app.press(Key::Period), 48);
        assert!(app.state.hint.is_some());
        assert_eq!(app.press(Key::Comma), 32);
        assert_eq!(app.press(Key::Comma), 32);
        app.press_with(Key::Period, egui::Modifiers::SHIFT);
        assert_eq!(app.state.timeline.frame, 48);
        app.state.timeline.set_range(24, 96);
        assert_eq!(app.press(Key::Period), 80);
        app.press_with(Key::Comma, egui::Modifiers::SHIFT);
        assert_eq!(app.state.timeline.frame, 48);
        app.state.timeline.set_range(40, 60);
        assert_eq!(app.press(Key::Comma), 48);
    }

    #[test]
    fn vertical_arrows_fade_the_video_without_stopping_it() {
        let mut app = App::with_timeline();
        app.press(Key::Space);
        app.press(Key::ArrowUp);
        assert_eq!(app.state.video_opacity, 100);
        app.press(Key::ArrowDown);
        assert_eq!(app.state.video_opacity, 95);
        assert!(app.state.timeline.playing);
        for _ in 0..25 {
            app.press(Key::ArrowDown);
        }
        assert_eq!(app.state.video_opacity, 0);
        assert_eq!(app.state.video_tint(app.state.source), Color32::TRANSPARENT);
        app.press(Key::ArrowUp);
        assert_eq!(app.state.video_opacity, 5);
    }

    #[test]
    fn shortcuts_work_after_clicking_buttons_but_not_inside_a_popup() {
        let mut app = App::with_timeline();
        app.click(pos2(204.0, 43.0 + 47.0)); // annotation tool
        app.click(pos2(60.0, 43.0 + 45.0)); // media row
        assert_eq!(app.press(Key::ArrowRight), 49);
        app.click(pos2(204.0, 43.0 + 321.0)); // stroke settings
        assert!(app.ctx.memory(|memory| memory.any_popup_open()));
        assert_eq!(app.press(Key::ArrowRight), 49);
    }

    #[test]
    fn dragging_the_range_handles_limits_the_keys() {
        let mut app = App::with_timeline();
        app.insert_test_marks();
        assert_eq!(app.state.timeline.bounds(), (24, 72));
        app.drag(pos2(846.0, 789.0), pos2(640.0, 789.0));
        app.drag(pos2(323.0, 789.0), pos2(480.0, 789.0));
        let (start, end) = app.state.timeline.bounds();
        assert!(
            (33..48).contains(&start) && (49..63).contains(&end),
            "{start}..{end}"
        );

        for _ in 0..30 {
            app.press(Key::ArrowRight);
        }
        assert_eq!(app.state.timeline.frame, end);
        assert_eq!(app.press(Key::Period), end); // 80 is outside
        for _ in 0..40 {
            app.press(Key::ArrowLeft);
        }
        assert_eq!(app.state.timeline.frame, start);
        assert_eq!(app.press(Key::Comma), start); // 32 is outside
        assert_eq!(app.press(Key::Period), 48);
    }

    /// A folder with one numbered clip of 128x72 pixels.
    fn clip_folder() -> PathBuf {
        let folder = std::env::temp_dir().join(project::new_id("charonos-app-"));
        std::fs::create_dir_all(&folder).expect("folder");
        let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/numbered-silent.mp4");
        std::fs::copy(clip, folder.join("clip.mp4")).expect("fixture");
        folder
    }

    impl App {
        fn with_timeline() -> Self {
            let mut app = Self::new();
            let path =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/numbered-vfr.mp4");
            app.open(path);
            app.state.timeline.last_frame = 96;
            app.state.timeline.set_range(24, 72);
            app.go(48);
            app
        }

        fn insert_test_marks(&mut self) {
            let path = self.state.movies.clips[0].path.clone();
            for frame in [32, 48, 80] {
                let stroke = crate::annotation::Shape::Stroke(vec![pos2(0.3, 0.3)]);
                let annotation = crate::annotation::Annotation::new(
                    format!("mark-{frame}"),
                    "layer_default",
                    &stroke,
                    TEXT,
                    2.0,
                    1.0,
                );
                self.state
                    .drawings
                    .set(&path, frame, Some(vec![annotation]));
            }
        }

        fn open(&mut self, path: PathBuf) {
            let ctx = self.ctx.clone();
            self.state.open_files(vec![path], &ctx);
            self.settle();
            // The timeline unfolds beside the first video, which moves the picture.
            for _ in 0..20 {
                self.frame(Vec::new());
            }
        }

        /// Wait until the pictures at the playhead are on the screen.
        fn settle(&mut self) {
            let end = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                self.frame(Vec::new());
                let movies = &self.state.movies;
                if movies.all_show(self.state.timeline.frame) {
                    return;
                }
                assert!(std::time::Instant::now() < end, "{:?}", movies.video_error);
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        fn at(&self, x: f32, y: f32) -> egui::Pos2 {
            // The stage as `workspace` and `viewer` lay it out.
            let stage =
                Rect::from_min_max(pos2(221.0, 43.0), pos2(self.size.x, self.size.y - 145.0));
            let stage = stage.shrink(13.0);
            let scale = (stage.width() / 128.0).min(stage.height() / 72.0);
            let image = Rect::from_center_size(stage.center(), vec2(128.0, 72.0) * scale);
            image.min + vec2(x, y) * image.size()
        }

        fn tool(&mut self, tool: Tool) {
            self.state.tool = canvas::TOOLS.iter().position(|t| *t == tool).expect("tool");
        }

        fn draw(&mut self, tool: Tool, from: (f32, f32), to: (f32, f32)) {
            self.tool(tool);
            self.drag(self.at(from.0, from.1), self.at(to.0, to.1));
        }

        fn draw_between(&mut self, tool: Tool, from: egui::Pos2, to: egui::Pos2) {
            self.tool(tool);
            self.drag(from, to);
        }

        fn go(&mut self, frame: u32) {
            self.state.timeline.seek(frame);
            self.settle();
        }

        fn drawn(&self) -> &[crate::annotation::Annotation] {
            let state = &self.state;
            let path = &state.movies.clips[0].path;
            state.drawings.shown(path, state.timeline.frame)
        }
    }

    #[test]
    fn shapes_draw_freely_and_shift_constrains_both_to_equal_sides() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        for tool in [Tool::Rect, Tool::Circle] {
            app.draw(tool, (0.2, 0.3), (0.4, 0.35));
            assert_eq!(canvas::TOOLS[app.state.tool], Tool::Select);
        }
        app.modifiers = egui::Modifiers::SHIFT;
        for tool in [Tool::Rect, Tool::Circle] {
            app.draw(tool, (0.3, 0.4), (0.5, 0.45));
        }
        let media = vec2(128.0, 72.0);
        for (index, drawing) in app.drawn().iter().enumerate() {
            let half = drawing.selection(media, &|_, _, _| 0.0).unwrap().half;
            assert!((half.x - 12.8).abs() < 0.01);
            let expected_y = if index < 2 { 1.8 } else { 12.8 };
            assert!((half.y - expected_y).abs() < 0.01);
        }
    }

    #[test]
    fn completing_a_shape_selects_it_and_a_click_keeps_the_drawing_tool() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        assert_eq!(app.state.ink, ROSE);
        for tool in [Tool::Arrow, Tool::Line, Tool::Rect, Tool::Circle] {
            app.tool(tool);
            app.click(app.at(0.3, 0.3));
            assert_eq!(canvas::TOOLS[app.state.tool], tool);
            assert!(app.drawn().is_empty());
            app.draw(tool, (0.3, 0.3), (0.6, 0.5));
            assert_eq!(canvas::TOOLS[app.state.tool], Tool::Select);
            assert_eq!(app.drawn()[0].color, ROSE);
            app.press(Key::Delete);
            assert!(app.drawn().is_empty(), "the completed shape is selected");
        }
        app.draw(Tool::Pencil, (0.3, 0.3), (0.6, 0.5));
        assert_eq!(canvas::TOOLS[app.state.tool], Tool::Pencil);
    }

    #[test]
    fn video_context_changes_speed_quality_and_opacity() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        let at = app.at(0.4, 0.3);
        app.pointer_click(at, egui::PointerButton::Secondary);
        let speed = app.menu_row("재생 속도");
        app.click(speed);
        let fast = app.menu_row("2×");
        app.click(fast);
        assert_eq!(app.state.movies.speed, 200);
        assert!(!app.ctx.memory(|memory| memory.any_popup_open()));

        app.pointer_click(at, egui::PointerButton::Secondary);
        let quality = app.menu_row("미리보기 화질");
        app.click(quality);
        let light = app.menu_row("가벼움 · 최대 960px");
        app.click(light);
        assert!(app.state.movies.quality() == media::PreviewQuality::Light);
        app.settle();

        app.pointer_click(at, egui::PointerButton::Secondary);
        let opacity = app.menu_row("영상 불투명도");
        // A click in the middle of the slider, beneath the label.
        app.click(opacity + vec2(55.0, 20.0));
        assert!(app.state.opacity_for(0) < 100);
        assert_eq!(app.state.video_opacity, 100);
    }

    #[test]
    fn the_list_beside_a_menu_row_closes_when_the_pointer_goes_elsewhere() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        app.pointer_click(app.at(0.4, 0.3), egui::PointerButton::Secondary);
        let (speed, play) = (app.menu_row("재생 속도"), app.menu_row("재생"));
        let rest = |app: &mut App, at, frames| {
            app.frame(vec![egui::Event::PointerMoved(at)]);
            for _ in 0..frames {
                app.frame(Vec::new());
            }
            let output = app.frame_at(Vec::new(), None);
            output.shapes.iter().any(|item| {
                matches!(&item.shape, egui::Shape::Text(text) if text.galley.job.text == "2×")
            })
        };
        assert!(rest(&mut app, speed, 3), "opens under the pointer");
        // Slanted over the next row towards the list, as one does.
        let slanted = speed + vec2(30.0, menu::ROW);
        assert!(rest(&mut app, slanted, 1), "waits for a slanted way to it");
        let fast = app.menu_row("2×");
        assert!(rest(&mut app, fast, 30), "stays while it is used");
        assert!(!rest(&mut app, play, 30), "closes over another row");
        assert!(rest(&mut app, speed, 3));
        assert!(!rest(&mut app, pos2(3.0, 300.0), 30), "closes outside");
        assert!(app.ctx.memory(|memory| memory.any_popup_open()));
        let quality = app.menu_row("미리보기 화질");
        rest(&mut app, speed, 3);
        assert!(!rest(&mut app, quality, 30), "one list at a time");
    }

    #[test]
    fn a_closed_dialog_fades_away_and_leaves_nothing_behind() {
        let mut app = App::new();
        set_animations(&app.ctx, true);
        app.state.settings_open = true;
        for _ in 0..30 {
            app.frame(Vec::new());
        }
        app.state.settings_open = false;
        let shown = |app: &mut App| {
            let output = app.frame_at(Vec::new(), None);
            output.shapes.iter().any(|item| {
                matches!(&item.shape, egui::Shape::Text(text) if text.galley.job.text == "설정")
            })
        };
        assert!(shown(&mut app), "it is still leaving");
        app.click(pos2(204.0, 90.0));
        for _ in 0..30 {
            app.frame(Vec::new());
        }
        assert!(!shown(&mut app));
        set_animations(&app.ctx, false);
        app.state.settings_open = true;
        app.frame(Vec::new());
        app.state.settings_open = false;
        assert!(!shown(&mut app), "no motion wanted");
    }

    #[test]
    fn every_context_menu_has_equal_rows_that_begin_at_the_same_place() {
        let mut app = App::with_timeline();
        app.draw(Tool::Rect, (0.25, 0.25), (0.49, 0.48));
        let (shape, video) = (app.at(0.32, 0.34), app.at(0.7, 0.7));
        let ruler = pos2(585.0, app.size.y - 104.0);
        let menus: [(_, &[&str]); 3] = [
            (
                shape,
                &["선 두께", "도형 채우기", "불투명도", "복제", "주석 삭제"],
            ),
            (
                video,
                &["재생", "구간 반복", "재생 속도", "음소거", "화면 맞추기"],
            ),
            (
                ruler,
                &[
                    "이 프레임으로 이동",
                    "재생 시작점으로 설정",
                    "구간 반복",
                    "플레이블라스트…",
                ],
            ),
        ];
        for (at, names) in menus {
            app.pointer_click(at, egui::PointerButton::Secondary);
            app.settle();
            let output = app.frame_at(Vec::new(), None);
            let mut lefts = Vec::new();
            let mut tops = Vec::new();
            for name in names {
                let at = output
                    .shapes
                    .iter()
                    .find_map(|item| match &item.shape {
                        egui::Shape::Text(text) if text.galley.job.text == *name => Some(text.pos),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing menu row {name}"));
                lefts.push(at.x);
                tops.push(at.y);
            }
            assert!(lefts.iter().all(|left| *left == lefts[0]), "{lefts:?}");
            // The first two rows follow each other in all three menus.
            assert!((tops[1] - tops[0] - menu::ROW).abs() < 0.6, "{tops:?}");
            app.press(Key::Escape);
            assert!(!app.ctx.memory(|memory| memory.any_popup_open()));
        }
    }

    #[test]
    fn timeline_context_sets_a_range_boundary_at_the_clicked_frame() {
        let mut app = App::with_timeline();
        for _ in 0..15 {
            app.frame(Vec::new());
        }
        let ruler = pos2(585.0, app.size.y - 104.0);
        app.pointer_click(ruler, egui::PointerButton::Secondary);
        let end = app.menu_row("재생 끝점으로 설정");
        app.click(end);
        let (start, end) = app.state.timeline.bounds();
        assert_eq!(start, 24);
        assert!((46..=50).contains(&end));
    }

    #[test]
    fn timeline_menu_aligns_commands_and_opens_playblast_for_the_selection() {
        let mut app = App::with_timeline();
        app.state.timeline.selection = Some((34, 41));
        for _ in 0..15 {
            app.frame(Vec::new());
        }
        app.pointer_click(
            pos2(585.0, app.size.y - 104.0),
            egui::PointerButton::Secondary,
        );
        let output = app.frame_at(Vec::new(), None);
        let left = |name: &str| {
            output
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Text(text) if text.galley.job.text == name => Some(text.pos.x),
                    _ => None,
                })
                .expect("timeline menu label")
        };
        let inset = left("이 프레임으로 이동");
        assert_eq!(left("재생 시작점으로 설정"), inset);
        assert_eq!(left("구간 반복"), inset);
        assert_eq!(left("플레이블라스트…"), inset);
        let launch = app.menu_row("플레이블라스트…");
        app.click(launch);
        assert!(app.state.playblast.is_open());
        let summary = app.menu_row("8프레임");
        assert!(summary.y > 0.0);
        let range = app.menu_row("프레임 범위");
        let output = app.menu_row("출력 설정");
        let overlays = app.menu_row("포함 항목");
        assert!(range.y < output.y && output.y < overlays.y);
        let custom = app.menu_row("직접 지정");
        app.click(custom);
        assert!(app.menu_row("49프레임").y > 0.0);
        app.press(Key::Escape);
        assert!(!app.state.playblast.is_open());
    }

    #[test]
    fn annotation_context_edits_text_and_undoes_a_shape_duplicate() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        app.draw(Tool::Rect, (0.25, 0.25), (0.49, 0.48));
        let shape = app.at(0.32, 0.34);
        app.pointer_click(shape, egui::PointerButton::Secondary);
        let fill = app.menu_row("도형 채우기");
        app.click(fill);
        assert!(app.drawn()[0].look().back.on);
        app.pointer_click(shape, egui::PointerButton::Secondary);
        let duplicate = app.menu_row("복제");
        app.click(duplicate);
        assert_eq!(app.drawn().len(), 2);
        assert_ne!(app.drawn()[0].id(), app.drawn()[1].id());
        app.press_with(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(app.drawn().len(), 1);

        let text = app.at(0.60, 0.58);
        app.tool(Tool::Text);
        app.click(text);
        app.frame(vec![egui::Event::Text("Review".into())]);
        app.press(Key::Enter);
        app.pointer_click(text + vec2(7.0, 8.0), egui::PointerButton::Secondary);
        let edit = app.menu_row("텍스트 편집");
        app.click(edit);
        assert_eq!(canvas::TOOLS[app.state.tool], Tool::Text);
        app.frame(Vec::new());
        app.press(Key::End);
        app.frame(vec![egui::Event::Text(" again".into())]);
        app.press(Key::Enter);
        assert_eq!(app.drawn()[1].to_json()["text"], "Review again");
    }

    #[test]
    fn handles_of_the_selection_take_its_keys_along() {
        let mut app = App::with_timeline();
        app.insert_test_marks();
        let y = app.size.y - 104.0;
        let mut x_of = |frame| {
            let xs: Vec<_> = (240..1300)
                .step_by(4)
                .map(|x| x as f32)
                .filter(|&x| {
                    app.click(pos2(x, y));
                    app.state.timeline.frame == frame
                })
                .collect();
            assert!(!xs.is_empty(), "frame {frame} is on the ruler");
            xs.iter().sum::<f32>() / xs.len() as f32
        };
        let (middle, moved, last, longer) = (x_of(40), x_of(46), x_of(56), x_of(60));
        let video = app.state.movies.clips[0].path.clone();
        app.state.timeline.selection = Some((30, 50));
        app.frame(Vec::new());
        app.drag(pos2(middle, y), pos2(moved, y));
        assert_eq!(app.state.timeline.selection, Some((36, 56)));
        assert_eq!(app.state.drawings.marks(&video), [38, 54, 80]);
        app.drag(pos2(last, y), pos2(longer, y));
        assert_eq!(app.state.timeline.selection, Some((36, 60)));
        assert_eq!(app.state.drawings.marks(&video), [38, 58, 80]);
        app.press_with(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(app.state.drawings.marks(&video), [38, 54, 80]);
        app.press_with(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(app.state.drawings.marks(&video), [32, 48, 80]);

        // Flicked far out and then together, no key gets lost.
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        app.state.timeline.selection = Some((36, 56));
        app.state.drawings.set(
            &video,
            38,
            Some(app.state.drawings.key(&video, 32).unwrap()),
        );
        let from = pos2(last, y);
        app.frame(vec![egui::Event::PointerMoved(from)]);
        app.frame(vec![button(from, true)]);
        app.frame(vec![egui::Event::PointerMoved(pos2(app.size.x, y))]);
        app.frame(vec![egui::Event::PointerMoved(pos2(0.0, y))]);
        app.frame(vec![button(pos2(0.0, y), false)]);
        assert_eq!(app.state.timeline.selection, Some((36, 37)));
        assert_eq!(app.state.drawings.marks(&video), [32, 36, 37, 80]);
    }

    #[test]
    fn a_right_click_is_meant_for_all_selected_drawings() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        app.draw(Tool::Rect, (0.1, 0.2), (0.3, 0.5));
        app.draw(Tool::Rect, (0.5, 0.2), (0.7, 0.5));
        app.draw(Tool::Rect, (0.8, 0.8), (0.9, 0.9));
        app.tool(Tool::Select);
        app.drag(app.at(0.05, 0.1), app.at(0.75, 0.6));
        let on_line = app.at(0.1, 0.35);
        app.pointer_click(on_line, egui::PointerButton::Secondary);
        app.menu_row("주석 2개 선택됨");
        let fill = app.menu_row("도형 채우기");
        app.click(fill);
        let filled =
            |app: &App| -> Vec<_> { app.drawn().iter().map(|a| a.look().back.on).collect() };
        let before = filled(&app);
        assert_eq!(before[0], before[1]);
        assert_ne!(before[0], before[2], "the third one is not selected");
        app.press(Key::Escape);
        app.pointer_click(on_line, egui::PointerButton::Secondary);
        let delete = app.menu_row("주석 삭제");
        app.click(delete);
        assert_eq!(app.drawn().len(), 1);
        app.press_with(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(app.drawn().len(), 3);
    }

    #[test]
    fn a_double_click_on_text_opens_it() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        let text = app.at(0.4, 0.4);
        app.tool(Tool::Text);
        app.click(text);
        app.frame(vec![egui::Event::Text("Review".into())]);
        app.press(Key::Enter);
        // At once, with whatever tool is active then.
        for _ in 0..2 {
            app.click(text + vec2(7.0, 8.0));
        }
        app.frame(Vec::new());
        app.press(Key::End);
        app.frame(vec![egui::Event::Text("!".into())]);
        app.press(Key::Enter);
        assert_eq!(app.drawn().len(), 1);
        assert_eq!(app.drawn()[0].to_json()["text"], "Review!");

        app.tool(Tool::Select);
        for _ in 0..60 {
            app.frame(Vec::new());
        }
        app.click(text + vec2(7.0, 8.0));
        assert_eq!(canvas::TOOLS[app.state.tool], Tool::Select);
        app.click(text + vec2(7.0, 8.0));
        assert_eq!(canvas::TOOLS[app.state.tool], Tool::Text);
        app.frame(Vec::new());
        app.press(Key::End);
        app.frame(vec![egui::Event::Text(" again".into())]);
        app.press(Key::Enter);
        assert_eq!(app.drawn().len(), 1);
        assert_eq!(app.drawn()[0].to_json()["text"], "Review! again");
    }

    #[test]
    fn comment_pins_open_move_and_delete() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        let video = app.state.movies.clips[0].path.clone();
        app.pointer_click(app.at(0.3, 0.4), egui::PointerButton::Secondary);
        let here = app.menu_row("여기에 댓글 달기");
        app.click(here);
        app.frame(Vec::new());
        app.frame(vec![egui::Event::Text("one".into())]);
        // A click outside keeps what was written.
        app.click(app.at(0.05, 0.95));
        assert!(app.state.feedback.is_none());
        assert_eq!(app.state.drawings.comments(&video)[0].text, "one");
        let at = |app: &App| app.state.drawings.comments(&video)[0].at;
        assert!((at(&app)[0] - 0.3).abs() < 0.01 && (at(&app)[1] - 0.4).abs() < 0.01);
        app.tool(Tool::Pencil);
        app.drag(app.at(0.3, 0.4), app.at(0.6, 0.5));
        assert!((at(&app)[0] - 0.6).abs() < 0.01 && (at(&app)[1] - 0.5).abs() < 0.01);
        assert!(app.drawn().is_empty(), "nothing is drawn under a pin");
        app.click(app.at(0.6, 0.5));
        assert!(app.state.feedback.is_some());
        app.frame(vec![egui::Event::Text(" more".into())]);
        app.press(Key::Escape);
        assert!(app.state.feedback.is_none());
        assert_eq!(app.state.drawings.comments(&video)[0].text, "one");
        app.pointer_click(app.at(0.6, 0.5), egui::PointerButton::Secondary);
        let delete = app.menu_row("댓글 삭제");
        app.click(delete);
        assert!(app.state.drawings.comments(&video).is_empty());
    }

    #[test]
    fn enter_keeps_the_last_composed_syllable() {
        use egui::{Event, ImeEvent};
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        let video = app.state.movies.clips[0].path.clone();
        for memo in [false, true] {
            if memo {
                app.press(Key::N);
            } else {
                app.press_with(Key::N, egui::Modifiers::SHIFT);
                app.click(app.at(0.3, 0.4));
            }
            app.frame(Vec::new());
            app.frame(vec![Event::Ime(ImeEvent::Enabled)]);
            app.frame(vec![Event::Ime(ImeEvent::Preedit("하".into()))]);
            let keys = if memo {
                egui::Modifiers::COMMAND
            } else {
                egui::Modifiers::NONE
            };
            app.modifiers = keys;
            app.frame(vec![
                Event::Ime(ImeEvent::Preedit(String::new())),
                Event::Ime(ImeEvent::Commit("하".into())),
                key_event(Key::Enter, true, keys),
            ]);
            app.modifiers = egui::Modifiers::NONE;
            assert!(app.state.feedback.is_none(), "{memo}");
        }
        assert_eq!(app.state.drawings.comments(&video)[0].text, "하");
        let frame = app.state.timeline.frame;
        assert_eq!(app.state.drawings.notes(&video).unwrap()[&frame].text, "하");
    }

    #[test]
    fn the_title_bar_makes_the_program_transparent() {
        let mut app = App::new();
        app.click(pos2(app.size.x - 183.0, 21.5));
        let half = app.menu_row("50%");
        app.click(half);
        assert_eq!(app.state.settings.opacity, 50);
    }

    #[test]
    fn a_range_comes_back_with_its_project_and_with_its_video() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        let file = folder.join("range.frvm");
        assert!(app.state.save_to(&file, 0.0));
        app.frame(Vec::new());
        assert!(!app.state.drawings.dirty);
        app.state.timeline.set_range(12, 20);
        app.go(15);
        assert!(app.state.drawings.dirty, "a new range is worth saving");
        assert!(app.state.save_to(&file, 0.0));
        app.go(17);
        app.frame(Vec::new());
        assert!(!app.state.drawings.dirty, "looking around changes nothing");

        let mut again = App::new();
        again.open(file.clone());
        assert_eq!(again.state.timeline.bounds(), (12, 20));
        assert_eq!(again.state.timeline.frame, 15);
        assert!(!again.state.drawings.dirty);
        again.state.timeline.reset_range();
        again.frame(Vec::new());
        assert!(again.state.save_to(&file, 0.0));
        let mut whole = App::new();
        whole.open(file);
        assert_eq!(whole.state.timeline.bounds().0, 0);

        let mut two = two_videos(Layout::Single);
        let first = two.state.source;
        two.state.timeline.set_range(3, 9);
        two.frame(Vec::new());
        two.state.select_source(1 - first);
        assert_eq!(two.state.timeline.bounds().0, 0);
        two.state.select_source(first);
        assert_eq!(two.state.timeline.bounds(), (3, 9));
    }

    #[test]
    fn a_speed_can_be_typed() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        app.pointer_click(app.at(0.4, 0.3), egui::PointerButton::Secondary);
        let speed = app.menu_row("재생 속도");
        app.click(speed);
        let field = app.menu_row("직접 입력");
        app.click(field + vec2(90.0, 0.0));
        app.frame(Vec::new());
        for letter in ["1", ".", "3", "5"] {
            app.frame(vec![egui::Event::Text(letter.into())]);
        }
        app.press(Key::Enter);
        assert_eq!(app.state.movies.speed, 135);
        assert!(!app.ctx.memory(|memory| memory.any_popup_open()));
    }

    #[test]
    fn channel_keys_turn_one_channel_on_and_off() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        let channel = |app: &App| app.state.channels.get(&0).copied().unwrap_or_default();
        app.press_with(Key::R, egui::Modifiers::ALT);
        assert_eq!(channel(&app), Channel::Red);
        app.press_with(Key::G, egui::Modifiers::ALT);
        assert_eq!(channel(&app), Channel::Green);
        app.press_with(Key::G, egui::Modifiers::ALT);
        assert_eq!(channel(&app), Channel::All);
    }

    #[test]
    fn the_name_of_a_card_leaves_the_view_with_it() {
        let mut app = two_videos(Layout::Board);
        let name = app.state.source_name(app.state.source).to_owned();
        let stage = app.state.board_stage;
        let shown = |app: &mut App| {
            let output = app.frame_at(Vec::new(), None);
            output.shapes.iter().any(|item| {
                matches!(&item.shape, egui::Shape::Text(text)
                    if text.galley.job.text == name && stage.contains(text.pos))
            })
        };
        assert!(shown(&mut app));
        let card = app.state.board.card(
            stage,
            app.state.source,
            app.state.aspect_of(app.state.source),
        );
        app.state.board.camera.offset.y -= card.top() - stage.top() + 10.0;
        assert!(!shown(&mut app));
    }

    #[test]
    fn a_list_beside_the_menu_shows_all_its_rows_everywhere() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        for (x, y) in [(0.3, 0.1), (0.3, 0.95), (0.95, 0.95), (0.3, 0.1)] {
            app.pointer_click(app.at(x, y), egui::PointerButton::Secondary);
            app.frame(Vec::new());
            for (name, last) in [("재생 속도", "2×"), ("색상 채널", "휘도 Y")] {
                let row = app.menu_row(name);
                // Down the menu, as a hand does, not in one jump.
                app.frame(vec![egui::Event::PointerMoved(row - vec2(0.0, 6.0))]);
                app.frame(vec![egui::Event::PointerMoved(row)]);
                // It is there within a few frames.
                for _ in 0..4 {
                    app.frame(Vec::new());
                }
                let output = app.frame_at(Vec::new(), None);
                let shown = output.shapes.iter().any(|item| {
                    matches!(&item.shape, egui::Shape::Text(text)
                        if text.galley.job.text == last
                            && item.clip_rect.contains(text.pos + text.galley.size() / 2.0)
                            && app.ctx.screen_rect().contains(text.pos))
                });
                assert!(shown, "{last} at {x}, {y}");
            }
            app.press(Key::Escape);
            app.frame(Vec::new());
        }
    }

    #[test]
    fn title_drag_with_open_video_uses_contact_and_leaves_canvas_alone() {
        use egui::{Event, TouchPhase, ViewportCommand, ViewportId};
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        app.tool(Tool::Pencil);
        let origin = pos2(-1400., 50.);
        let a = pos2(670., 20.);
        let b = a + vec2(70., 95.);
        for (id, force) in [(1, None), (2, Some(0.7))] {
            let touch = |phase, pos| Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(id),
                phase,
                pos,
                force,
            };
            let button = |pos, pressed| Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            };
            let mut run = |events| {
                let mut input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), app.size)),
                    events,
                    ..Default::default()
                };
                let root = input.viewports.get_mut(&ViewportId::ROOT).unwrap();
                root.outer_rect = Some(Rect::from_min_size(origin, app.size));
                root.inner_rect = root.outer_rect;
                app.ctx.run(input, |ctx| app.state.run(ctx))
            };
            run(vec![Event::PointerMoved(a)]);
            run(vec![touch(TouchPhase::Start, a), button(a, true)]);
            let out = run(vec![touch(TouchPhase::Move, b), Event::PointerMoved(b)]);
            assert!(
                out.viewport_output[&ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::OuterPosition(origin + (b - a)))
            );
            run(vec![
                touch(TouchPhase::End, b),
                button(b, false),
                Event::PointerGone,
            ]);
            assert!(app.drawn().is_empty());
        }
    }

    #[test]
    fn pressure_samples_and_partial_eraser_survive_project_round_trip() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.tool(Tool::Pencil);
        use egui::{Event, TouchPhase};
        let a = app.at(0.25, 0.45);
        let b = app.at(0.7, 0.45);
        let touch = |phase, pos, force| Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(1),
            phase,
            pos,
            force: Some(force),
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        app.frame(vec![Event::PointerMoved(a)]);
        app.frame(vec![touch(TouchPhase::Start, a, 0.2), button(a, true)]);
        app.frame(vec![
            touch(TouchPhase::Move, b, 0.8),
            Event::PointerMoved(b),
        ]);
        app.frame(vec![touch(TouchPhase::End, b, 0.8), button(b, false)]);
        assert_eq!(app.drawn()[0].pressure(), &[0.2, 0.8]);

        app.state.eraser_style = EraserStyle::Pixels;
        app.tool(Tool::Eraser);
        app.click(app.at(0.5, 0.45));
        assert_eq!(app.drawn().len(), 1);
        assert!(app.drawn()[0].has_cutouts());
        let file = folder.join("pen.frvm");
        assert!(app.state.save_to(&file, 0.0));
        let mut reopened = App::new();
        reopened.open(file);
        assert_eq!(reopened.drawn()[0].pressure(), &[0.2, 0.8]);
        assert!(reopened.drawn()[0].has_cutouts());

        reopened.state.eraser_style = EraserStyle::Object;
        reopened.tool(Tool::Eraser);
        reopened.click(reopened.at(0.35, 0.45));
        assert!(reopened.drawn().is_empty());
    }

    #[test]
    fn dirty_close_uses_the_in_app_modal_and_escape_keeps_the_project() {
        let mut app = App::new();
        app.state.drawings.edit_folder(None, "보류").unwrap();
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), app.size)),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        let output = app.ctx.run(input, |ctx| app.state.run(ctx));
        assert!(matches!(
            app.state.pending_action,
            Some(PendingAction::Close)
        ));
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::CancelClose)
        );
        app.frame(Vec::new());
        app.press(Key::Escape);
        assert!(app.state.pending_action.is_none());
        assert!(app.state.drawings.dirty);
    }

    #[test]
    fn handles_resize_one_or_two_axes_and_rotate_the_selection() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.draw(Tool::Rect, (0.25, 0.25), (0.42, 0.4));
        app.tool(Tool::Select);
        app.click(app.at(0.30, 0.34));
        let media = vec2(128.0, 72.0);
        let geometry = |app: &App| app.drawn()[0].selection(media, &|_, _, _| 0.0).unwrap();
        let point = |app: &App, selection: &crate::annotation::Selection, x, y| {
            let at = selection.center + vec2(x, y) * selection.half;
            app.at(at.x / media.x, at.y / media.y)
        };
        let before = geometry(&app);
        let right = point(&app, &before, 1.0, 0.0);
        app.drag(right, right + vec2(55.0, 0.0));
        let wide = geometry(&app);
        assert!(wide.half.x > before.half.x);
        assert_eq!(wide.half.y, before.half.y);
        assert!(((wide.center.x - wide.half.x) - (before.center.x - before.half.x)).abs() < 0.01);
        let corner = point(&app, &wide, 1.0, 1.0);
        app.drag(corner, corner + vec2(30.0, 40.0));
        let resized = geometry(&app);
        assert!(resized.half.x > wide.half.x && resized.half.y > wide.half.y);
        let center = point(&app, &resized, 0.0, 0.0);
        let knob = point(&app, &resized, 0.0, -1.0) - vec2(0.0, 22.0);
        app.drag(knob, center + vec2((knob - center).length(), 0.0));
        let angle = geometry(&app).angle;
        assert!((angle - std::f32::consts::FRAC_PI_2).abs() < 0.01);
        let project = folder.join("transforms.frvm");
        assert!(app.state.save_to(&project, 0.0));
        let mut reopened = App::new();
        reopened.open(project);
        let loaded = geometry(&reopened);
        assert!((loaded.angle - angle).abs() < 0.01);
        assert_eq!(loaded.half, resized.half);
    }

    #[test]
    fn pencil_and_eraser_offer_their_own_right_click_settings() {
        let mut app = App::new();
        for (index, y) in [(0, 91.0), (1, 123.0), (2, 155.0)] {
            let at = pos2(204.0, y);
            let event = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            app.frame(vec![egui::Event::PointerMoved(at)]);
            app.frame(vec![event(true)]);
            app.frame(vec![event(false)]);
            assert!(app.ctx.memory(|m| m.any_popup_open()), "tool {index}");
            app.click(pos2(600.0, 400.0));
        }
        assert_eq!(app.state.tool, 0);
    }

    #[test]
    fn drawings_come_back_from_the_project_file() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.go(10);

        // A quick stroke whose events all arrive in one frame keeps every point.
        app.tool(Tool::Pencil);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let path: Vec<_> = (0..20)
            .map(|i| app.at(0.2 + i as f32 * 0.02, 0.5 + (i as f32 * 0.7).sin() * 0.1))
            .collect();
        let mut events = vec![egui::Event::PointerMoved(path[0]), button(path[0], true)];
        events.extend(path.iter().map(|pos| egui::Event::PointerMoved(*pos)));
        events.push(button(path[19], false));
        app.frame(events);
        let crate::annotation::Shape::Stroke(points) = &app.drawn()[0].shape else {
            panic!("not a stroke");
        };
        assert_eq!(points.len(), 20);
        assert!(
            (points[0] - pos2(0.2, 0.5)).length() < 0.002,
            "{:?}",
            points[0]
        );
        // 2 px at a width of 1080 are thinner on this small video, so it looks the same.
        assert!((app.drawn()[0].width - 2.0 * 128.0 / 1080.0).abs() < 0.001);

        app.draw(Tool::Circle, (0.6, 0.2), (0.8, 0.6));
        assert_eq!(app.drawn().len(), 2);
        app.go(30);
        assert_eq!(app.drawn().len(), 2, "held until the next key");
        app.draw(Tool::Arrow, (0.1, 0.1), (0.4, 0.4));
        app.draw(Tool::Rect, (0.5, 0.5), (0.7, 0.8));
        app.draw(Tool::Line, (0.1, 0.9), (0.4, 0.9));
        assert_eq!(app.drawn().len(), 3, "a new key starts empty");
        assert_eq!(app.state.annotated_frames(), [10, 30]);

        // < and > visit the new drawings and stop at the range.
        app.go(20);
        assert_eq!(app.press(Key::Period), 30);
        assert_eq!(app.press(Key::Comma), 10);
        app.state.timeline.set_range(5, 25);
        assert_eq!(app.press(Key::Period), 10);

        let file = folder.join("clip.frvm");
        assert!(app.state.drawings.dirty);
        assert!(
            app.state.save_to(&file, 0.0),
            "{:?}",
            app.state.movies.error
        );
        assert!(!app.state.drawings.dirty);
        let saved = app.drawn().to_vec();

        let mut again = App::new();
        again.size = vec2(1000.0, 700.0);
        again.open(file);
        assert_eq!(again.state.movies.error, None);
        again.go(10);
        assert_eq!(again.drawn(), saved);
        assert_eq!(again.state.annotated_frames(), [10, 30]);
        // The eraser meets the circle where it is drawn in the other window size.
        again.state.eraser_style = EraserStyle::Object;
        again.draw(Tool::Eraser, (0.7, 0.19), (0.7, 0.21));
        assert_eq!(again.drawn().len(), 1);
        again.press_with(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(again.drawn(), saved);
        drop((app, again));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn box_and_lasso_select_several_drawings() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        for y in [0.2, 0.4, 0.8] {
            app.draw(Tool::Line, (0.2, y), (0.4, y));
        }
        let lines = app.drawn().to_vec();
        let moved = |app: &App| {
            let drawn = app.drawn();
            std::array::from_fn::<_, 3, _>(|index| drawn[index] != lines[index])
        };
        // The box only has to touch a line, and a drag on one of the group moves all of it.
        app.draw(Tool::Select, (0.3, 0.1), (0.35, 0.5));
        app.draw(Tool::Select, (0.25, 0.2), (0.55, 0.25));
        assert_eq!(moved(&app), [true, true, false]);
        app.state.undo(false, 0.0);
        assert_eq!(moved(&app), [false; 3]);
        // A click on one of them leaves only that one.
        app.click(app.at(0.25, 0.2));
        app.draw(Tool::Select, (0.25, 0.2), (0.25, 0.25));
        assert_eq!(moved(&app), [true, false, false]);
        app.state.undo(false, 0.0);

        // Around the first and last line, past the one between them.
        app.state.select_style = SelectStyle::Lasso;
        let loop_points = [
            (0.1, 0.1),
            (0.5, 0.1),
            (0.5, 0.3),
            (0.12, 0.3),
            (0.12, 0.7),
            (0.5, 0.7),
            (0.5, 0.9),
            (0.1, 0.9),
        ]
        .map(|(x, y)| app.at(x, y));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        app.frame(vec![
            egui::Event::PointerMoved(loop_points[0]),
            button(loop_points[0], true),
        ]);
        for at in loop_points {
            app.frame(vec![egui::Event::PointerMoved(at)]);
        }
        app.frame(vec![button(loop_points[7], false)]);
        app.press(Key::Delete);
        assert_eq!(app.drawn(), &lines[1..2]);
        app.state.undo(false, 0.0);
        assert_eq!(app.drawn(), lines);
        // Without a movement the lasso is a click; a click on nothing selects nothing.
        app.click(app.at(0.3, 0.4));
        app.press(Key::Delete);
        assert_eq!(app.drawn().len(), 2);
        app.click(app.at(0.8, 0.5));
        app.press(Key::Delete);
        assert_eq!(app.drawn().len(), 2);
        drop(app);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn select_moves_and_deletes_from_the_shown_frame_on() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.go(5);
        app.draw(Tool::Line, (0.2, 0.2), (0.6, 0.2));
        let line = app.drawn().to_vec();
        app.go(9);
        app.draw(Tool::Select, (0.4, 0.2), (0.4, 0.5));
        let middle = app.at(0.4, 0.5);
        assert_eq!(app.state.annotated_frames(), [5, 9]);
        assert_ne!(app.drawn(), line);
        app.go(8);
        assert_eq!(app.drawn(), line, "earlier frames keep it where it was");
        app.go(9);
        app.click(middle);
        app.press(Key::Delete);
        assert!(app.drawn().is_empty());
        assert_eq!(app.state.annotated_frames(), [5]);
        // Arrow keys do nothing while the button is held.
        app.tool(Tool::Pencil);
        let from = app.at(0.3, 0.3);
        app.frame(vec![
            egui::Event::PointerMoved(from),
            egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        assert_eq!(app.press(Key::ArrowRight), 9);
        drop(app);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn text_is_typed_on_the_picture() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.tool(Tool::Text);
        app.click(app.at(0.3, 0.3));
        app.frame(Vec::new());
        app.frame(vec![egui::Event::Text("발 위치".into())]);
        assert_eq!(app.press(Key::ArrowRight), 0, "keys belong to the text");
        app.click(app.at(0.8, 0.8));
        assert_eq!(app.drawn().len(), 1);
        let text = |app: &App| match &app.drawn()[0].shape {
            crate::annotation::Shape::Text { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(text(&app), "발 위치");
        // A click on it continues the text, Escape gives the change up.
        app.click(app.at(0.32, 0.32));
        app.frame(Vec::new());
        app.frame(vec![egui::Event::Text("!".into())]);
        app.press(Key::Escape);
        assert_eq!(text(&app), "발 위치");
        assert_eq!(app.press(Key::ArrowRight), 1);
        drop(app);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn shift_enter_adds_a_text_line_and_enter_selects_the_finished_annotation() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        app.tool(Tool::Text);
        app.click(app.at(0.3, 0.4));
        app.frame(vec![egui::Event::Text("첫 줄".into())]);
        app.press_with(Key::Enter, egui::Modifiers::SHIFT);
        app.frame(vec![egui::Event::Text("다음 줄".into())]);
        assert!(app.drawn().is_empty());
        app.press(Key::Enter);
        assert_eq!(canvas::TOOLS[app.state.tool], Tool::Select);
        let crate::annotation::Shape::Text { text, .. } = &app.drawn()[0].shape else {
            panic!("expected a text annotation");
        };
        assert_eq!(text, "첫 줄\n다음 줄");
        app.press(Key::Delete);
        assert!(app.drawn().is_empty(), "the completed text is selected");
    }

    #[test]
    fn the_small_editor_changes_a_shape_in_steps_that_can_be_undone() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.tool(Tool::Rect);
        app.drag(app.at(0.35, 0.45), app.at(0.65, 0.75));
        assert_eq!(canvas::TOOLS[app.state.tool], Tool::Select);
        for _ in 0..4 {
            app.frame(Vec::new());
        }
        let button = |app: &App, name: &str| {
            let bar = app.toolbar();
            let x = match name {
                "color" => 18.0,
                "back" => 46.0,
                "width" => 120.0,
                _ => bar.width() - 18.0,
            };
            pos2(bar.left() + x, bar.center().y)
        };
        let before = app.drawn()[0].look();
        assert!(!before.back.on);

        // A whole drag along the slider is one step.
        let at = button(&app, "width");
        app.drag(at, at + vec2(18.0, 0.0));
        let wide = app.drawn()[0].look();
        assert!(wide.width > before.width * 3.0, "{wide:?}");
        assert!(app.state.canvas.is_idle());
        app.press_with(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(app.drawn()[0].look(), before);
        app.press_with(Key::Y, egui::Modifiers::COMMAND);
        assert_eq!(app.drawn()[0].look(), wide);

        // The switch is the first row of the panel below the button.
        let at = button(&app, "back");
        app.click(at);
        app.frame(Vec::new());
        app.click(at + vec2(20.0, 40.0));
        assert!(app.drawn()[0].look().back.on);
        assert!(app.drawn()[0].fill.is_some());
        app.press(Key::Escape);

        let file = folder.join("도형.frvm");
        assert!(app.state.save_to(&file, 0.0));
        let look = app.drawn()[0].look();
        let mut again = App::new();
        again.open(file);
        assert_eq!(again.drawn()[0].look(), look);

        app.frame(Vec::new());
        app.click(button(&app, "delete"));
        assert!(app.drawn().is_empty());
        app.press_with(Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(app.drawn().len(), 1);
    }

    #[test]
    fn a_text_can_have_a_background() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.tool(Tool::Text);
        app.click(app.at(0.3, 0.4));
        app.frame(vec![egui::Event::Text("배경".into())]);
        for _ in 0..4 {
            app.frame(Vec::new());
        }
        let bar = app.toolbar();
        // Next to the button that finishes the text.
        let at = pos2(bar.right() - 54.0, bar.center().y);
        app.click(at);
        app.frame(Vec::new());
        assert!(app.ctx.memory(|memory| memory.any_popup_open()));
        app.click(at + vec2(20.0, 40.0));
        app.click(app.at(0.9, 0.95));
        app.click(app.at(0.9, 0.95));
        let look = app.drawn()[0].look();
        assert!(look.back.on);
        assert_eq!(app.drawn()[0].to_json()["useBg"], true);
        assert_eq!(app.drawn()[0].to_json()["text"], "배경");
    }

    #[test]
    fn onion_shows_neighbours_and_toggles_from_the_annotation_strip() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        for frame in [2, 6, 12] {
            app.go(frame);
            app.tool(Tool::Pencil);
            let x = 0.2 + frame as f32 * 0.03;
            app.drag(app.at(x, 0.3), app.at(x + 0.05, 0.6));
        }
        app.go(8);
        let (video, project) = app.state.review();
        let ids = |keys: &[&[crate::annotation::Annotation]]| -> Vec<usize> {
            keys.iter().map(|drawings| drawings.len()).collect()
        };
        let [before, after] = project.neighbours(video, 8, [2, 2]);
        assert_eq!((ids(&before), ids(&after)), (vec![1], vec![1]));
        assert_eq!(project.neighbours(video, 12, [1, 2])[0].len(), 1);
        assert!(project.neighbours(video, 0, [2, 2])[0].is_empty());

        let ink = |app: &mut App| {
            let output = app.frame_at(Vec::new(), None);
            let stroke = |shape: &egui::Shape| matches!(shape, egui::Shape::Path(path) if path.points.len() > 3);
            let count = output.shapes.iter().filter(|shape| stroke(&shape.shape));
            count.count()
        };
        let plain = ink(&mut app);
        app.press_with(Key::O, egui::Modifiers::SHIFT);
        assert!(app.state.onion.on);
        assert_eq!(ink(&mut app), plain + 2);
        app.press_with(Key::O, egui::Modifiers::SHIFT);
        assert_eq!(ink(&mut app), plain);

        // Its button is below the colour.
        app.click(pos2(204.0, 43.0 + 353.5));
        assert!(app.state.onion.on);

        app.state.settings.onion_tints = [Color32::YELLOW, Color32::LIGHT_GREEN];
        let now = app.ctx.input(|input| input.time);
        app.frame_at(
            vec![key_event(Key::Space, true, egui::Modifiers::NONE)],
            Some(now),
        );
        let playing = app.frame_at(Vec::new(), Some(now));
        assert!(app.state.timeline.playing);
        assert_eq!(app.state.movies.shown(), Some(8));
        let (video, project) = app.state.review();
        let keys = project.neighbours(video, 8, [1, 1]);
        for (color, keys) in app.state.settings.onion_tints.into_iter().zip(keys) {
            let drawing = &keys[0][0];
            let opacity = 0.45 * project.layer_opacity(drawing) * drawing.opacity;
            let tint = egui::epaint::ColorMode::Solid(color.gamma_multiply(opacity));
            assert!(playing.shapes.iter().any(|item| {
                matches!(&item.shape, egui::Shape::Path(path) if path.stroke.color == tint)
            }));
        }
    }

    #[test]
    fn a_downloaded_video_joins_the_project() {
        use crate::ytdlp::{Kind, News, Task};
        let folder = clip_folder();
        let mut app = App::new();
        // From the first screen, and from the menu of a project.
        app.state.home = Some(Home::new(None, &app.ctx));
        app.frame(Vec::new());
        app.click(pos2(130.0, 43.0 + 69.0 + 2.0 * 53.0 + 22.0));
        assert!(app.state.downloader.open && app.state.home.is_some());
        app.press(Key::Escape);
        app.press(Key::Escape);
        assert!(!app.state.downloader.open);
        app.state.home = None;
        app.frame(Vec::new());
        app.click(pos2(166.0, 21.0));
        app.frame(Vec::new());
        let row = app.menu_row("동영상 다운로드");
        app.click(row);
        assert!(app.state.downloader.open);

        let info = serde_json::json!({"title": "영상", "formats": [
            {"vcodec": "a", "height": 1080, "width": 1920},
            {"vcodec": "a", "height": 720, "width": 1280},
        ]});
        app.state.downloader.pretend("https://a.b/c", Ok(info));
        app.frame(Vec::new());
        app.frame(Vec::new());
        // Letters go into the dialog, not to the tools.
        let tool = app.state.tool;
        app.press(Key::P);
        assert_eq!(app.state.tool, tool);
        assert_eq!(app.state.downloader.state(), (Kind::Both, 0, ""));
        // Choose 720p from the list, then the sound alone.
        let window = |app: &App| {
            let id = egui::Id::new("video downloader");
            app.ctx.memory(|memory| memory.area_rect(id)).unwrap()
        };
        let corner = window(&app).right_top();
        app.click(corner + vec2(-79.0, 274.0));
        let output = app.frame_at(Vec::new(), None);
        let height = |name: &str| {
            output
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Text(text) if text.galley.job.text == name => {
                        Some(text.pos + text.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .expect("resolution from the site")
        };
        let _highest = height("1080p");
        app.click(height("720p"));
        assert_eq!(app.state.downloader.state(), (Kind::Both, 720, ""));
        app.frame(Vec::new());
        let corner = window(&app).right_top();
        app.click(corner + vec2(-60.0, 232.0));
        assert_eq!(app.state.downloader.state(), (Kind::Audio, 720, ""));

        let (send, work) = Task::pretend();
        app.state.downloader.pretend_work(work);
        app.press(Key::Escape);
        app.press(Key::Escape);
        assert!(app.state.downloader.open && app.state.downloader.is_busy());
        let clip = folder.join("clip.mp4");
        send.send(News::Done(Ok(clip.clone()))).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while app.state.downloader.awaited().is_some() || app.state.downloader.is_busy() {
            app.frame(Vec::new());
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.state.movies.clips[0].path, clip);
        assert_eq!(app.state.downloader.state().2, "추가했습니다: clip.mp4");

        // A file that can't be read is not passed over in silence.
        let (send, work) = Task::pretend();
        app.state.downloader.pretend_work(work);
        let broken = folder.join("broken.mp4");
        std::fs::write(&broken, "nothing").unwrap();
        send.send(News::Done(Ok(broken))).unwrap();
        while app.state.downloader.awaited().is_some() || app.state.downloader.is_busy() {
            app.frame(Vec::new());
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(2));
        }
        let status = app.state.downloader.state().2;
        assert!(status.contains("추가하지 못했습니다"), "{status}");
        assert_eq!(app.state.movies.clips.len(), 1);
    }

    #[test]
    fn home_asks_about_changes_and_forgets_the_project() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.tool(Tool::Pencil);
        app.drag(app.at(0.2, 0.3), app.at(0.5, 0.6));
        app.click(pos2(166.0, 21.0));
        app.frame(Vec::new());
        let row = app.menu_row("홈");
        app.click(row);
        assert!(app.state.drawings.dirty);
        assert!(matches!(
            app.state.pending_action,
            Some(PendingAction::Home)
        ));
        assert!(app.state.home.is_none());
        app.press(Key::Escape);
        assert!(app.state.pending_action.is_none());

        app.state.dock.toggle_floating(Panel::Notes, None);
        app.frame(Vec::new());
        let file = folder.join("홈.frvm");
        assert!(app.state.save_to(&file, 0.0));
        let ctx = app.ctx.clone();
        app.state.leave(PendingAction::Home, &ctx);
        app.frame(Vec::new());
        assert!(app.state.home.is_some());
        assert!(app.state.movies.clips.is_empty() && !app.state.drawings.dirty);
        app.state.open_project(&file, &ctx);
        assert!(app.state.home.is_none());
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while app.state.movies.clips.is_empty() {
            app.frame(Vec::new());
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.drawn().len(), 1);
    }

    #[test]
    fn colors_are_kept_next_to_the_presets() {
        let ctx = Context::default();
        let mut color = ROSE;
        let run = |events: Vec<egui::Event>, color: &mut Color32| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 300.0))),
                events,
                ..Default::default()
            };
            let mut bottom = 0.0;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        crate::palette::show(ui, color);
                        bottom = ui.cursor().top() - 8.0;
                    });
            });
            bottom
        };
        let y = run(Vec::new(), &mut color) - 12.0;
        let click = |x: f32, button, color: &mut Color32| {
            let pos = pos2(x, y);
            let event = |pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            run(vec![egui::Event::PointerMoved(pos)], color);
            run(vec![event(true)], color);
            run(vec![event(false)], color);
        };
        let first = Color32::from_rgb(10, 200, 30);
        color = first;
        click(13.0, egui::PointerButton::Primary, &mut color);
        color = ROSE;
        click(45.0, egui::PointerButton::Primary, &mut color);
        assert_eq!(color, first);
        click(45.0, egui::PointerButton::Secondary, &mut color);
        color = ROSE;
        click(45.0, egui::PointerButton::Primary, &mut color);
        assert_eq!(color, ROSE, "deleted");
    }

    #[test]
    fn text_inspector_formats_and_commits_from_its_toolbar() {
        let mut app = App::new();
        app.open(clip_folder().join("clip.mp4"));
        let anchor = app.at(0.3, 0.4);
        app.tool(Tool::Text);
        app.click(anchor);
        app.frame(vec![egui::Event::Text("Spacing".into())]);
        for _ in 0..10 {
            app.frame(Vec::new());
        }
        let output = app.frame_at(Vec::new(), None);
        let toolbar = app.toolbar();
        let text_center = |name: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if toolbar.contains(text.pos) && text.galley.job.text == name =>
                    {
                        Some(text.pos + text.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .expect("toolbar label")
        };
        app.click(text_center("B"));
        app.click(text_center("A↑"));
        let tick = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Path(path)
                    if path.points.len() == 3
                        && path.points[1] - path.points[0] == vec2(3.5, 3.5)
                        && path.points[2] - path.points[1] == vec2(7.0, -7.0) =>
                {
                    Some(path.points[1])
                }
                _ => None,
            })
            .expect("confirmation mark");
        app.click(tick);
        assert_eq!(canvas::TOOLS[app.state.tool], Tool::Select);
        let annotation = &app.drawn()[0];
        assert!(annotation.text_style().bold);
        assert_eq!(annotation.to_json()["text"], "Spacing");
    }

    #[test]
    fn composed_hangul_is_kept_when_a_click_ends_the_text() {
        use egui::ImeEvent::{Commit, Enabled, Preedit};
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.tool(Tool::Text);
        app.click(app.at(0.3, 0.3));
        app.frame(Vec::new());
        for event in [
            Enabled,
            Preedit("ㅂ".into()),
            Preedit("발".into()),
            Commit("발".into()),
            Enabled,
            Preedit("ㄲ".into()),
            Preedit("끝".into()),
        ] {
            app.frame(vec![egui::Event::Ime(event)]);
        }
        app.click(app.at(0.8, 0.8));
        app.frame(vec![egui::Event::Ime(Commit("끝".into()))]);
        assert_eq!(app.drawn().len(), 1);
        let crate::annotation::Shape::Text { text, .. } = &app.drawn()[0].shape else {
            panic!("not a text");
        };
        assert_eq!(text, "발끝");
        drop(app);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_stroke_lands_on_the_picture_that_was_seen() {
        let folder = clip_folder();
        let mut app = App::new();
        app.open(folder.join("clip.mp4"));
        app.go(4);
        // The playhead is ahead of the picture, as it is while a jump is being decoded.
        app.tool(Tool::Pencil);
        app.state.timeline.frame = 40;
        let at = app.at(0.5, 0.5);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), app.size)),
            events: vec![egui::Event::PointerMoved(at), button(true), button(false)],
            ..Default::default()
        };
        let state = &mut app.state;
        let _ = app.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| state.workspace(ui));
        });
        assert_eq!(app.state.timeline.frame, 4);
        assert_eq!(app.state.annotated_frames(), [4]);
        drop(app);
        let _ = std::fs::remove_dir_all(folder);
    }
}
