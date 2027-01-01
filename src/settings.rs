//! What people can choose about the program, and the window for it.
use crate::lang::Language;
use crate::lang::{self, say, tr};
use crate::{
    controls, dialog, media,
    media::PreviewQuality,
    onion,
    shortcuts::{Command, GROUPS, Keys, Shortcuts},
    visual::*,
};
use eframe::egui::{self, Align2, Color32, Context, FontId, Key, Rect, Sense, Ui, pos2, vec2};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Home,
    Empty,
    Recent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The language of Windows as long as none was chosen.
    pub language: Option<Language>,
    pub start: Start,
    /// Minutes between automatic saves, or 0.
    pub autosave: u8,
    pub updates: bool,
    pub deck: crate::deck::Deck,
    pub opacity: u8,
    pub accent: u8,
    pub classic: bool,
    pub timeline_style: u8,
    pub animations: bool,
    /// Length of the movements in percent.
    pub motion: u8,
    /// Size of the whole interface in percent.
    pub zoom: u8,
    pub tooltips: bool,
    pub repeat: bool,
    pub quality: PreviewQuality,
    pub volume: u8,
    /// Frames of a large step.
    pub skip: u8,
    pub line_width: u8,
    /// Go back to the selection tool after a shape was drawn.
    pub single_shape: bool,
    pub new_drawings: bool,
    pub onion_tints: [Color32; 2],
    /// Where exported files go, instead of beside the video.
    pub folder: Option<PathBuf>,
    pub open_folder: bool,
    /// Begin with what was chosen for the last export.
    pub remember_export: bool,
    pub last_export: Value,
    pub shortcuts: Shortcuts,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            start: Start::Home,
            autosave: 0,
            updates: true,
            deck: Default::default(),
            opacity: 100,
            accent: 0,
            classic: false,
            timeline_style: 0,
            animations: true,
            motion: 100,
            zoom: 100,
            tooltips: true,
            repeat: true,
            quality: PreviewQuality::default(),
            volume: 100,
            skip: 10,
            line_width: 2,
            single_shape: true,
            new_drawings: true,
            onion_tints: onion::DEFAULT_TINTS,
            folder: None,
            open_folder: false,
            remember_export: true,
            last_export: Value::Null,
            shortcuts: Shortcuts::default(),
        }
    }
}

pub const STARTS: [(Start, &str); 3] = [
    (Start::Home, "홈 화면"),
    (Start::Empty, "빈 프로젝트"),
    (Start::Recent, "최근 프로젝트"),
];
pub const QUALITIES: [(PreviewQuality, &str); 4] = [
    (PreviewQuality::Light, "가벼움"),
    (PreviewQuality::Medium, "중간"),
    (PreviewQuality::High, "높음"),
    (PreviewQuality::Original, "원본"),
];
pub const AUTOSAVES: [(u8, &str); 4] = [(0, "끄기"), (1, "1분"), (5, "5분"), (10, "10분")];
pub const MOTIONS: [(u8, &str); 3] = [(60, "빠르게"), (100, "보통"), (170, "느리게")];
pub const ZOOMS: [(u8, &str); 4] = [(90, "90%"), (100, "100%"), (110, "110%"), (125, "125%")];

/// The value with this index in a list of choices.
fn choice<T: Copy>(value: &Value, choices: &[(T, &str)]) -> Option<T> {
    let at = usize::try_from(value.as_u64()?).ok()?;
    choices.get(at).map(|choice| choice.0)
}

fn place<T: PartialEq>(value: &T, choices: &[(T, &str)]) -> usize {
    let mut choices = choices.iter();
    choices.position(|choice| choice.0 == *value).unwrap_or(0)
}

impl Settings {
    fn file(motion: &Path) -> PathBuf {
        motion.with_file_name("settings.json")
    }

    /// `motion` is the file older versions kept their only setting in. It is still used for that.
    pub fn load(motion: Option<&Path>) -> Self {
        let read = motion.and_then(|motion| std::fs::read(Self::file(motion)).ok());
        let value = read.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self {
            animations: load_animations(motion),
            ..Self::read(&value.unwrap_or(Value::Null))
        }
    }

    pub fn save(&self, motion: Option<&Path>) -> std::io::Result<()> {
        save_animations(motion, self.animations)?;
        let file = motion.map(Self::file);
        let file =
            file.ok_or_else(|| std::io::Error::other("preferences directory unavailable"))?;
        write_file(&file, &serde_json::to_vec_pretty(&self.write())?)
    }

    /// Whatever is missing or makes no sense stays as it is by default.
    fn read(value: &Value) -> Self {
        let first = Self::default();
        let on = |name: &str, or: bool| value[name].as_bool().unwrap_or(or);
        let number = |name: &str, low: u8, high: u8, or: u8| {
            let number = value[name].as_u64();
            number.map_or(or, |number| {
                number.clamp(u64::from(low), u64::from(high)) as u8
            })
        };
        Self {
            language: value["language"].as_str().and_then(Language::from_id),
            start: choice(&value["start"], &STARTS).unwrap_or(first.start),
            autosave: choice(&value["autosave"], &AUTOSAVES).unwrap_or(first.autosave),
            updates: on("updates", first.updates),
            deck: crate::deck::Deck::read(&value["deck"]),
            opacity: number("opacity", 30, 100, 100),
            accent: number("accent", 0, 7, 0),
            classic: on("classic", false),
            timeline_style: number("timelineStyle", 0, 2, 0),
            animations: first.animations,
            motion: choice(&value["motion"], &MOTIONS).unwrap_or(first.motion),
            zoom: choice(&value["zoom"], &ZOOMS).unwrap_or(first.zoom),
            tooltips: on("tooltips", first.tooltips),
            repeat: on("repeat", first.repeat),
            quality: choice(&value["quality"], &QUALITIES).unwrap_or(first.quality),
            volume: number("volume", 0, 100, first.volume),
            skip: number("skip", 2, 100, first.skip),
            line_width: number("line_width", 1, 48, first.line_width),
            single_shape: on("single_shape", first.single_shape),
            new_drawings: on("new_drawings", first.new_drawings),
            onion_tints: std::array::from_fn(|index| {
                value["onion_tints"][index]
                    .as_str()
                    .and_then(crate::annotation::color)
                    .filter(|color| color.is_opaque())
                    .unwrap_or(first.onion_tints[index])
            }),
            folder: value["folder"].as_str().map(PathBuf::from),
            open_folder: on("open_folder", first.open_folder),
            remember_export: on("remember_export", first.remember_export),
            last_export: value["last_export"].clone(),
            shortcuts: Shortcuts::read(&value["shortcuts"]),
        }
    }

    fn write(&self) -> Value {
        json!({
            "language": self.language.map(Language::id),
            "start": place(&self.start, &STARTS),
            "autosave": place(&self.autosave, &AUTOSAVES),
            "updates": self.updates,
            "motion": place(&self.motion, &MOTIONS),
            "zoom": place(&self.zoom, &ZOOMS),
            "tooltips": self.tooltips,
            "deck": self.deck.write(),
            "opacity": self.opacity,
            "accent": self.accent,
            "classic": self.classic,
            "timelineStyle": self.timeline_style,
            "repeat": self.repeat,
            "quality": place(&self.quality, &QUALITIES),
            "volume": self.volume,
            "skip": self.skip,
            "line_width": self.line_width,
            "single_shape": self.single_shape,
            "new_drawings": self.new_drawings,
            "onion_tints": self.onion_tints.map(crate::annotation::hex),
            "folder": self.folder.as_ref().map(|folder| folder.to_string_lossy()),
            "open_folder": self.open_folder,
            "remember_export": self.remember_export,
            "last_export": self.last_export,
            "shortcuts": self.shortcuts.write(),
        })
    }

    /// What concerns the whole interface.
    pub fn apply(&self, ctx: &Context) {
        let language = self.language.unwrap_or_else(Language::of_system);
        if language != lang::current() {
            lang::set(language);
            // Other fonts come first for the characters that several countries share.
            set_fonts(ctx);
        }
        apply_accent(ctx, self.accent);
        set_classic(self.classic);
        set_animations(ctx, self.animations);
        ctx.style_mut(|style| {
            style.animation_time *= f32::from(self.motion) / 100.0;
            // Later than anyone waits.
            style.interaction.tooltip_delay = if self.tooltips { 0.5 } else { 1.0e6 };
        });
        let zoom = f32::from(self.zoom) / 100.0;
        if (ctx.zoom_factor() - zoom).abs() > 0.001 {
            ctx.set_zoom_factor(zoom);
        }
        self.shortcuts.publish(ctx);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    General,
    Screen,
    Theme,
    Playback,
    Drawing,
    Export,
    Keys,
}

const PAGES: [(Page, &str); 7] = [
    (Page::General, "일반"),
    (Page::Screen, "화면"),
    (Page::Theme, "테마"),
    (Page::Playback, "재생"),
    (Page::Drawing, "주석"),
    (Page::Export, "내보내기"),
    (Page::Keys, "단축키"),
];

/// The window that changes them.
pub struct Window {
    page: Page,
    /// The command that waits for its new keys.
    capturing: Option<Command>,
    /// What happened to the keys last.
    news: Option<String>,
    /// Asked whether everything really is to be reset.
    sure: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            page: Page::General,
            capturing: None,
            news: None,
            sure: false,
        }
    }
}

const NAVIGATION: f32 = 124.0;
const BODY: f32 = 452.0;
const HEIGHT: f32 = 396.0;

impl Window {
    /// Returns whether it stays open. `pinned` belongs to the main window.
    pub fn show(
        &mut self,
        ctx: &Context,
        settings: &mut Settings,
        pinned: &mut bool,
        failed: bool,
    ) -> bool {
        // Before anything else sees the keys: Escape would close the window, Space press a button.
        self.capture(ctx, settings);
        let modal = dialog::show(ctx, "interface settings", NAVIGATION + BODY + 22.0, |ui| {
            dialog::title(ui, tr("설정"));
            let size = vec2(ui.available_width(), HEIGHT);
            let (room, _) = ui.allocate_exact_size(size, Sense::hover());
            self.navigation(ui, Rect::from_min_size(room.min, vec2(NAVIGATION, HEIGHT)));
            let body = Rect::from_min_max(room.min + vec2(NAVIGATION + 22.0, 0.0), room.max);
            let mut ui_body = ui.new_child(egui::UiBuilder::new().max_rect(body));
            ui_body.push_id(self.page as usize, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .max_height(HEIGHT)
                    .show(ui, |ui| {
                        ui.set_width(BODY - 12.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.contents(ui, settings, pinned);
                    });
            });
            if failed {
                dialog::text(ui, tr("설정을 저장하지 못했습니다."), ROSE);
            }
            self.footer(ui, settings, pinned)
        });
        let open = !modal.inner && !modal.should_close();
        if !open {
            let page = self.page;
            *self = Self {
                page,
                ..Self::default()
            };
        }
        open
    }

    fn capture(&mut self, ctx: &Context, settings: &mut Settings) {
        let Some(command) = self.capturing else {
            return;
        };
        let pressed = ctx.input_mut(|input| {
            let mut pressed = None;
            input.events.retain(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } => {
                    pressed = pressed.or(Some(Ok((*key, *modifiers))));
                    false
                }
                // These never arrive as keys.
                egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) => {
                    pressed = pressed.or(Some(Err(())));
                    false
                }
                egui::Event::Key { .. } | egui::Event::Text(_) => false,
                _ => true,
            });
            pressed
        });
        let (key, modifiers) = match pressed {
            None => return,
            Some(Err(())) => {
                self.news = Some(tr("Ctrl+C, Ctrl+X, Ctrl+V는 텍스트에 쓰입니다.").into());
                return;
            }
            Some(Ok(pressed)) => pressed,
        };
        if key == Key::Escape {
            self.capturing = None;
            return;
        }
        if key == Key::Tab || key == Key::Enter {
            self.news = Some(tr("Tab과 Enter는 쓸 수 없습니다.").into());
            return;
        }
        let keys = Keys::new(key, modifiers);
        let before = settings.shortcuts.assign(command, Some(keys));
        self.moved(command, before);
        self.capturing = None;
    }

    fn moved(&mut self, command: Command, before: Option<Command>) {
        self.news = before.map(|before| {
            say(
                "‘{}’에서 ‘{}’(으)로 옮겼습니다.",
                &[&before.name(), &command.name()],
            )
        });
    }

    fn navigation(&mut self, ui: &mut Ui, room: Rect) {
        const ROW: f32 = 34.0;
        let id = ui.id().with("settings pages");
        let row = |index: f32, size: f32| {
            let top = room.top() + index * (ROW + 2.0);
            Rect::from_min_max(
                pos2(room.left(), top),
                pos2(room.right(), top + size * (ROW + 2.0) - 2.0),
            )
        };
        let at = place(&self.page, &PAGES) as f32;
        // One end moves ahead of the other, which stretches the plate on its way.
        let time = ui.style().animation_time;
        let ahead = ui.ctx().animate_value_with_time(id.with(0), at, time);
        let behind = ui.ctx().animate_value_with_time(id.with(1), at, time * 1.8);
        let plate = row(ahead.min(behind), 1.0 + (ahead - behind).abs());
        fill(ui.painter(), plate, 6, accent_fill());
        for (index, (page, name)) in PAGES.into_iter().enumerate() {
            let name = tr(name);
            let rect = row(index as f32, 1.0);
            let response = ui.interact(rect, id.with(("page", index)), Sense::click());
            let on = self.page == page;
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, name)
            });
            if response.has_focus() {
                outline(ui.painter(), rect, 6, accent());
            }
            let ink = if on || response.hovered() {
                STRONG
            } else {
                MUTED
            };
            let left = rect.left_center() + vec2(13.0, 0.0);
            let size = controls::fitting(ui, name, 13.5, rect.width() - 18.0);
            label(ui.painter(), left, name, size, ink);
            if response.clicked() && !on {
                let news = None;
                *self = Self {
                    page,
                    news,
                    ..Self::default()
                };
            }
        }
        let x = room.right() + 10.0;
        line(
            ui.painter(),
            pos2(x, room.top()),
            pos2(x, room.bottom()),
            BORDER,
        );
    }

    fn contents(&mut self, ui: &mut Ui, settings: &mut Settings, pinned: &mut bool) {
        match self.page {
            Page::General => {
                let mut language = settings.language.unwrap_or_else(lang::current);
                pick(ui, tr("언어"), "", &mut language, &Language::ALL);
                if language != settings.language.unwrap_or_else(lang::current) {
                    settings.language = Some(language);
                }
                pick(ui, tr("시작 화면"), "", &mut settings.start, &STARTS);
                pick(
                    ui,
                    tr("자동 저장"),
                    tr("저장한 적 있는 프로젝트만. 영상 포함 패키지는 제외합니다."),
                    &mut settings.autosave,
                    &AUTOSAVES,
                );
                toggle(ui, tr("업데이트 자동 확인"), "", &mut settings.updates);
                toggle(
                    ui,
                    tr("맨 위에 고정"),
                    tr("창을 다른 프로그램보다 앞에 둡니다."),
                    pinned,
                );
            }
            Page::Theme => {
                theme_controls(ui, settings);
                pick(
                    ui,
                    tr("타임라인 테마"),
                    "",
                    &mut settings.timeline_style,
                    &[(0, "Studio"), (2, "Legacy"), (1, "간결하게")],
                );
                let mut clear = 100 - settings.opacity;
                number(ui, tr("프로그램 투명도"), &mut clear, 0..=70, "%");
                settings.opacity = 100 - clear;
            }
            Page::Screen => {
                toggle(
                    ui,
                    tr("인터페이스 애니메이션"),
                    tr("메뉴와 창, 새로 추가한 항목이 짧게 움직입니다."),
                    &mut settings.animations,
                );
                ui.add_enabled_ui(settings.animations, |ui| {
                    if !settings.animations {
                        ui.set_opacity(0.45);
                    }
                    pick(
                        ui,
                        tr("애니메이션 속도"),
                        "",
                        &mut settings.motion,
                        &MOTIONS,
                    );
                });
                pick(ui, tr("인터페이스 크기"), "", &mut settings.zoom, &ZOOMS);
                toggle(
                    ui,
                    tr("도움말 표시"),
                    tr("버튼 위에 마우스를 두면 설명이 나옵니다."),
                    &mut settings.tooltips,
                );
            }
            Page::Playback => {
                pick(
                    ui,
                    tr("미리보기 화질"),
                    tr("낮을수록 큰 영상을 가볍게 재생합니다."),
                    &mut settings.quality,
                    &QUALITIES,
                );
                toggle(
                    ui,
                    tr("구간 반복으로 시작"),
                    tr("영상을 고를 때마다 반복을 켭니다."),
                    &mut settings.repeat,
                );
                number(ui, tr("기본 음량"), &mut settings.volume, 0..=100, "%");
                number(
                    ui,
                    tr("여러 프레임 이동 간격"),
                    &mut settings.skip,
                    2..=100,
                    tr(" 프레임"),
                );
            }
            Page::Drawing => {
                number(
                    ui,
                    tr("기본 선 두께"),
                    &mut settings.line_width,
                    1..=48,
                    " px",
                );
                toggle(
                    ui,
                    tr("도형을 그린 뒤 선택 도구로"),
                    tr("끄면 같은 도형을 이어서 그릴 수 있습니다."),
                    &mut settings.single_shape,
                );
                toggle(
                    ui,
                    tr("주석을 켠 채로 시작"),
                    "",
                    &mut settings.new_drawings,
                );
            }
            Page::Export => {
                let mut fixed = settings.folder.is_some();
                let folder = settings.folder.clone();
                let caption = folder.as_ref().map(|folder| folder.to_string_lossy());
                pick(
                    ui,
                    tr("저장 폴더"),
                    caption.as_deref().unwrap_or(tr("원본 영상이 있는 폴더")),
                    &mut fixed,
                    &[(false, tr("영상 폴더")), (true, tr("지정 폴더"))],
                );
                if fixed != settings.folder.is_some() {
                    settings.folder = fixed.then(|| choose_folder(None)).flatten();
                }
                if settings.folder.is_some() {
                    ui.horizontal(|ui| {
                        let change =
                            dialog::button(ui, tr("폴더 바꾸기…"), 110.0, dialog::Kind::Plain);
                        if change.clicked()
                            && let Some(folder) = choose_folder(folder.as_deref())
                        {
                            settings.folder = Some(folder);
                        }
                    });
                    ui.add_space(12.0);
                }
                toggle(
                    ui,
                    tr("끝나면 폴더 열기"),
                    tr("저장한 파일을 탐색기에서 보여 줍니다."),
                    &mut settings.open_folder,
                );
                toggle(
                    ui,
                    tr("마지막 내보내기 설정 기억"),
                    tr("형식과 해상도, 품질을 다음에도 그대로 씁니다."),
                    &mut settings.remember_export,
                );
            }
            Page::Keys => self.keys(ui, &mut settings.shortcuts),
        }
    }

    fn keys(&mut self, ui: &mut Ui, shortcuts: &mut Shortcuts) {
        let mut commands = Command::all();
        let text = match (&self.news, self.capturing) {
            (Some(news), _) => (news.as_str(), SAND),
            (None, Some(_)) => (tr("새 키를 누르세요. Esc를 누르면 취소합니다."), accent()),
            (None, None) => (tr("바꿀 키를 클릭한 뒤 새 키를 누르세요."), MUTED),
        };
        dialog::text(ui, text.0, text.1);
        ui.add_space(12.0);
        for (index, (group, count)) in GROUPS.into_iter().enumerate() {
            if index > 0 {
                ui.add_space(16.0);
            }
            controls::heading(ui, tr(group));
            for command in commands.by_ref().take(count) {
                self.key_row(ui, shortcuts, command);
            }
        }
        ui.add_space(6.0);
    }

    fn key_row(&mut self, ui: &mut Ui, shortcuts: &mut Shortcuts, command: Command) {
        const CAP: f32 = 124.0;
        let size = vec2(ui.available_width(), 32.0);
        let (row, _) = ui.allocate_exact_size(size, Sense::hover());
        if !ui.is_rect_visible(row) {
            return;
        }
        let id = ui.id().with(command.name());
        let name = command.name();
        label(ui.painter(), row.left_center(), name, 13.0, TEXT);
        let cap = Rect::from_min_size(
            pos2(row.right() - CAP - 28.0, row.top() + 3.0),
            vec2(CAP, 26.0),
        );
        let clear = Rect::from_min_size(pos2(row.right() - 24.0, cap.top()), vec2(24.0, 26.0));
        let waiting = self.capturing == Some(command);
        let keys = shortcuts.keys(command);
        let button = ui.interact(cap, id.with("keys"), Sense::click());
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, say("{} 단축키", &[&name]))
        });
        let lit = button.hovered() || button.has_focus();
        fill(
            ui.painter(),
            cap,
            5,
            if waiting { chosen_fill() } else { SELECTED },
        );
        let edge = if waiting {
            accent()
        } else if lit {
            MUTED
        } else {
            SELECTED
        };
        outline(ui.painter(), cap, 5, edge);
        let (text, ink) = match keys {
            _ if waiting => (tr("키 입력…").into(), STRONG),
            Some(keys) => (keys.text(), STRONG),
            None => (tr("없음").into(), MUTED),
        };
        ui.painter().text(
            cap.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(12.5),
            ink,
        );
        if button.clicked() {
            self.capturing = (!waiting).then_some(command);
            self.news = None;
            // Otherwise Space and Enter would press the button again.
            button.surrender_focus();
        }
        if !shortcuts.is_default(command) {
            let rect = Rect::from_min_size(pos2(cap.left() - 58.0, cap.top()), vec2(52.0, 26.0));
            if small(
                ui,
                rect,
                id.with("restore"),
                tr("기본값"),
                tr("처음 단축키로"),
            ) {
                let before = shortcuts.restore(command);
                self.moved(command, before);
                self.capturing = None;
            }
        }
        if keys.is_some() && small(ui, clear, id.with("clear"), "×", tr("단축키 지우기")) {
            shortcuts.assign(command, None);
            self.capturing = None;
            self.news = None;
        }
    }

    /// Returns true to close the window.
    fn footer(&mut self, ui: &mut Ui, settings: &mut Settings, pinned: &mut bool) -> bool {
        dialog::buttons(ui, |ui| {
            let close = dialog::button(ui, tr("닫기"), 78.0, dialog::Kind::Plain).clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if self.sure {
                    ui.label(
                        egui::RichText::new(tr("모든 설정과 단축키를 처음으로 되돌릴까요?"))
                            .color(TEXT),
                    );
                    if dialog::button(ui, tr("초기화"), 78.0, dialog::Kind::Primary).clicked() {
                        *settings = Settings {
                            language: settings.language,
                            ..Settings::default()
                        };
                        *pinned = false;
                        self.sure = false;
                    }
                    if dialog::button(ui, tr("취소"), 66.0, dialog::Kind::Plain).clicked() {
                        self.sure = false;
                    }
                    return;
                }
                let page = PAGES[place(&self.page, &PAGES)].1;
                let name = say("{} 초기화", &[&tr(page)]);
                if dialog::button(ui, &name, 118.0, dialog::Kind::Plain).clicked() {
                    self.reset(settings, pinned);
                }
                if dialog::button(ui, tr("모두 초기화"), 104.0, dialog::Kind::Plain).clicked()
                {
                    self.sure = true;
                    self.capturing = None;
                }
            });
            close
        })
    }

    /// Everything on the open page as it was in the beginning.
    fn reset(&mut self, settings: &mut Settings, pinned: &mut bool) {
        let first = Settings::default();
        let now = settings.clone();
        self.capturing = None;
        self.news = None;
        *settings = match self.page {
            Page::General => {
                *pinned = false;
                Settings {
                    start: first.start,
                    autosave: first.autosave,
                    updates: first.updates,
                    ..now
                }
            }
            Page::Theme => Settings {
                classic: false,
                accent: 0,
                timeline_style: 0,
                opacity: 100,
                ..now
            },
            Page::Screen => Settings {
                animations: first.animations,
                motion: first.motion,
                zoom: first.zoom,
                tooltips: first.tooltips,
                ..now
            },
            Page::Playback => Settings {
                repeat: first.repeat,
                quality: first.quality,
                volume: first.volume,
                skip: first.skip,
                ..now
            },
            Page::Drawing => Settings {
                line_width: first.line_width,
                single_shape: first.single_shape,
                new_drawings: first.new_drawings,
                ..now
            },
            Page::Export => Settings {
                folder: first.folder,
                open_folder: first.open_folder,
                remember_export: first.remember_export,
                last_export: first.last_export,
                ..now
            },
            Page::Keys => Settings {
                shortcuts: first.shortcuts,
                ..now
            },
        };
    }
}

fn choose_folder(present: Option<&Path>) -> Option<PathBuf> {
    let picker = media::file_dialog().set_title(tr("내보낼 폴더 선택"));
    match present {
        Some(folder) if folder.is_dir() => picker.set_directory(folder),
        _ => picker,
    }
    .pick_folder()
}

/// A flat button inside a row.
fn small(ui: &Ui, rect: Rect, id: egui::Id, name: &str, help: &str) -> bool {
    let response = ui.interact(rect, id, Sense::click()).on_hover_text(help);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, help));
    let lit = response.hovered() || response.has_focus();
    if lit {
        fill(ui.painter(), rect, 5, SELECTED);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        name,
        FontId::proportional(12.0),
        if lit { STRONG } else { MUTED },
    );
    response.clicked()
}

/// A setting on one row, with its explanation below the name.
fn row(ui: &mut Ui, name: &str, caption: &str, contents: impl FnOnce(&mut Ui, Rect)) {
    let height = if caption.is_empty() { 28.0 } else { 40.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    contents(ui, rect);
    let y = if caption.is_empty() {
        rect.center().y
    } else {
        rect.top() + 11.0
    };
    label(ui.painter(), pos2(rect.left(), y), name, 13.5, TEXT);
    if !caption.is_empty() {
        let mut job = egui::text::LayoutJob::simple_singleline(
            caption.into(),
            FontId::proportional(11.5),
            MUTED,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 44.0);
        let text = ui.painter().layout_job(job);
        ui.painter()
            .galley(rect.left_top() + vec2(0.0, 22.0), text, MUTED);
    }
    ui.add_space(15.0);
}

pub fn theme_controls(ui: &mut Ui, settings: &mut Settings) {
    let previous = settings.classic;
    pick(
        ui,
        tr("인터페이스 테마"),
        "",
        &mut settings.classic,
        &[(false, "Studio"), (true, "Legacy")],
    );
    row(ui, tr("강조색"), "", |ui, rect| {
        for (i, color) in ACCENTS.iter().enumerate() {
            let center = pos2(rect.right() - 12. - (7 - i) as f32 * 27., rect.center().y);
            let hit = Rect::from_center_size(center, vec2(25., 25.));
            let response = ui.interact(hit, ui.id().with(("accent", i)), Sense::click());
            if response.clicked() {
                settings.accent = i as u8;
            }
            ui.painter().circle_filled(center, 8., *color);
            if settings.accent == i as u8 || response.hovered() {
                ui.painter()
                    .circle_stroke(center, 11., egui::Stroke::new(1.5_f32, TEXT));
            }
        }
    });
    if settings.classic != previous {
        settings.timeline_style = if settings.classic { 2 } else { 0 };
    }
}

pub fn toggle(ui: &mut Ui, name: &str, caption: &str, on: &mut bool) {
    row(ui, name, caption, |ui, rect| {
        controls::switch_in(ui, rect, on, name);
    });
}

pub fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    name: &str,
    caption: &str,
    chosen: &mut T,
    choices: &[(T, &str)],
) {
    let height = 44.0 + if caption.is_empty() { 14.0 } else { 34.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    inner.spacing_mut().item_spacing.y = 0.0;
    row(&mut inner, name, caption, |_, _| {});
    let under = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 28.0), rect.max);
    let mut under = ui.new_child(egui::UiBuilder::new().max_rect(under).id_salt(name));
    controls::segments_over(&mut under, name, rect.width(), chosen, choices);
    ui.add_space(17.0);
}

fn number(
    ui: &mut Ui,
    name: &str,
    value: &mut u8,
    limits: std::ops::RangeInclusive<u8>,
    unit: &str,
) {
    controls::amount(ui, value, limits, name, unit);
    ui.add_space(15.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::new_id;

    #[test]
    fn legacy_keeps_the_selected_accent() {
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        for (index, &color) in ACCENTS.iter().enumerate() {
            settings.accent = index as u8;
            for classic in [false, true, false] {
                settings.classic = classic;
                settings.apply(&ctx);
                assert_eq!(accent(), color);
            }
        }
        Settings::default().apply(&ctx);
    }

    #[test]
    fn settings_are_kept_and_nonsense_in_the_file_does_no_harm() {
        let folder = std::env::temp_dir().join(new_id("charonos-settings-"));
        let file = folder.join("interface-motion");
        assert_eq!(Settings::load(Some(&file)), Settings::default());
        let mut settings = Settings {
            start: Start::Recent,
            opacity: 68,
            accent: 3,
            classic: true,
            timeline_style: 2,
            autosave: 5,
            animations: false,
            motion: 170,
            zoom: 110,
            quality: PreviewQuality::Light,
            volume: 35,
            folder: Some("D:/영상/내보내기".into()),
            single_shape: false,
            onion_tints: [Color32::YELLOW, Color32::GREEN],
            ..Settings::default()
        };
        settings.shortcuts.assign(Command::Play, None);
        settings.save(Some(&file)).unwrap();
        assert_eq!(Settings::load(Some(&file)), settings);
        // Older versions read their setting where it always was.
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "off");

        let broken = json!({"start": 9, "volume": 900, "zoom": "big", "shortcuts": []});
        let read = Settings::read(&broken);
        assert_eq!(read, Settings::default());
        std::fs::write(Settings::file(&file), b"{ not json").unwrap();
        assert_eq!(Settings::load(Some(&file)).volume, 100);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
