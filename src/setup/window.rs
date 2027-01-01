//! The windows of the setup, in the look of the program itself.

use super::{Choices, PROGRAM, Package, Places, UNINSTALL, own_folder, set_up, take_away};
use crate::{
    chrome, controls, dialog,
    lang::{self, Language, say, tr},
    media,
    settings::{AUTOSAVES, MOTIONS, QUALITIES, STARTS, Settings, ZOOMS, pick, toggle},
    system, update,
    visual::*,
};
use eframe::egui::{
    self, Align2, Color32, Context, FontId, Rect, RichText, Sense, Stroke, Ui, ViewportCommand,
    pos2, vec2,
};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
};

const SIZE: egui::Vec2 = vec2(780.0, 560.0);
const BAR: f32 = 38.0;
const RAIL: f32 = 206.0;
const STEPS: [&str; 4] = ["언어 및 테마", "설치 위치", "초기 설정", "설치"];

/// Show the setup until it is closed. The program may be started at the end.
pub fn install(package: Package) -> eframe::Result {
    show("CHARONOS Setup", move |ctx| {
        Box::new(Setup::new(ctx, Some(package), PathBuf::new()))
    })
}

/// Take the program away. Windows doesn't delete a program that is running, so it continues from a
/// copy: that one is told the folder.
pub fn uninstall(folder: Option<PathBuf>) -> eframe::Result {
    let Some(folder) = folder else {
        if let Err(error) = continue_from_copy() {
            system::message(update::NAME, &error.to_string());
        }
        return Ok(());
    };
    let shown = show("CHARONOS Uninstall", move |ctx| {
        Box::new(Setup::new(ctx, None, folder))
    });
    remove_copy();
    shown
}

fn show(
    title: &str,
    make: impl FnOnce(&Context) -> Box<dyn eframe::App> + 'static,
) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(SIZE)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(crate::app::app_icon())
            .with_decorations(false),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(|creation| {
            crate::window::keep_frameless(creation);
            configure(&creation.egui_ctx);
            Ok(make(&creation.egui_ctx))
        }),
    )
}

const COPY: &str = "charonos-uninstall-";

fn continue_from_copy() -> std::io::Result<()> {
    let program = std::env::current_exe()?;
    let folder = program.parent().unwrap_or(Path::new("")).to_owned();
    let place = std::env::temp_dir().join(format!("{COPY}{}", std::process::id()));
    std::fs::create_dir_all(&place)?;
    let copy = place.join(PROGRAM);
    std::fs::copy(&program, &copy)?;
    // Not in the folder that is to go.
    let mut command = Command::new(copy);
    command.arg(UNINSTALL).arg(folder).current_dir(place);
    command.spawn().map(|_| ())
}

/// Let Windows delete the copy as soon as it has ended.
fn remove_copy() {
    let Some(place) = std::env::current_exe()
        .ok()
        .and_then(|copy| copy.parent().map(Path::to_owned))
        .filter(|place| {
            let name = place.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with(COPY) && place.parent() == Some(&*std::env::temp_dir())
        })
    else {
        return;
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let system = std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into());
        let _ = Command::new(PathBuf::from(system).join("System32\\cmd.exe"))
            // The name goes in as a variable, so that nothing in it is taken for a command.
            .raw_arg("/d /c ping -n 3 127.0.0.1 >nul & rmdir /s /q \"%CHARONOS_COPY%\"")
            .env("CHARONOS_COPY", place)
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

enum News {
    Part(f32, &'static str),
    Done(Result<PathBuf, String>),
}

enum Work {
    Waiting,
    Running(mpsc::Receiver<News>),
    Failed(String),
    /// With the program if there is one now.
    Done(Option<PathBuf>),
}

/// Smooth, clamped progress for each overlapping part of the entrance.
fn reveal_at(time: f32, start: f32, duration: f32) -> f32 {
    let t = ((time - start) / duration).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

struct Setup {
    /// Without one, the program is taken away.
    package: Option<Package>,
    choices: Choices,
    settings: Settings,
    settings_file: Option<PathBuf>,
    /// There is an older one in the folder.
    update: bool,
    forget: bool,
    step: usize,
    /// When this step was opened, for its entrance.
    since: f64,
    /// The first visible frame of the setup, independent of any step.
    opened: Option<f64>,
    work: Work,
    part: f32,
    about: &'static str,
    run: bool,
    icon: egui::TextureHandle,
}

impl Setup {
    fn new(ctx: &Context, package: Option<Package>, folder: PathBuf) -> Self {
        let settings_file = motion_preferences();
        let mut settings = Settings::load(settings_file.as_deref());
        settings.language.get_or_insert_with(Language::of_system);
        let places = Places::of_user();
        let before = places.installed();
        let update = before.is_some();
        let folder = if package.is_some() {
            before.or_else(super::usual_folder).unwrap_or_default()
        } else {
            folder
        };
        let setup = Self {
            package,
            choices: Choices {
                folder,
                desktop: !update || places.has_link(&places.desktop),
                menu: !update || places.has_link(&places.menu),
                projects: !update || places.has_type(super::PROJECT_TYPE),
                videos: !update || places.has_type(super::VIDEO_TYPE),
            },
            settings,
            settings_file,
            update,
            forget: false,
            step: 0,
            since: f64::NEG_INFINITY,
            opened: None,
            work: Work::Waiting,
            part: 0.0,
            about: "",
            run: true,
            icon: update::icon(ctx),
        };
        setup.apply(ctx);
        setup
    }

    /// Show the choices at once, except for the size, which would move the window's contents.
    fn apply(&self, ctx: &Context) {
        Settings {
            zoom: 100,
            tooltips: true,
            ..self.settings.clone()
        }
        .apply(ctx);
    }

    fn elapsed(&self, ctx: &Context, start: f64) -> f32 {
        let speed = ctx.style().animation_time;
        if speed <= 0.0 {
            return f32::INFINITY;
        }
        (ctx.input(|input| input.time) - start) as f32 * MOTION_TIME / speed
    }

    fn is_busy(&self) -> bool {
        matches!(self.work, Work::Running(_))
    }

    fn go(&mut self, ctx: &Context, step: usize) {
        self.step = step;
        self.since = ctx.input(|input| input.time);
    }

    fn start(&mut self, ctx: &Context) {
        let (send, news) = mpsc::channel();
        let ctx = ctx.clone();
        let places = Places::of_user();
        let choices = self.choices.clone();
        self.part = 0.0;
        if let Some(package) = self.package {
            let (settings, file) = (self.settings.clone(), self.settings_file.clone());
            self.about = "파일을 확인하는 중…";
            std::thread::spawn(move || {
                let tell = |part, about| {
                    let _ = send.send(News::Part(part, about));
                    ctx.request_repaint();
                };
                let result = std::env::current_exe()
                    .map_err(|error| error.to_string())
                    .and_then(|setup| package.open(&setup))
                    .and_then(|files| set_up(&files, &choices, &places, tell));
                if result.is_ok() {
                    // The program works without them, so this is no reason to fail.
                    let _ = settings.save(file.as_deref());
                }
                let _ = send.send(News::Done(result));
                ctx.request_repaint();
            });
        } else {
            self.about = "프로그램을 제거하는 중…";
            let settings = self.settings_file.as_deref().and_then(Path::parent);
            let settings = settings.filter(|_| self.forget).map(Path::to_owned);
            std::thread::spawn(move || {
                let result = take_away(&choices.folder, settings.as_deref(), &places);
                let _ = send.send(News::Done(result.map(|()| PathBuf::new())));
                ctx.request_repaint();
            });
        }
        self.work = Work::Running(news);
    }

    fn poll(&mut self) {
        let Work::Running(news) = &self.work else {
            return;
        };
        let mut done = None;
        while let Ok(news) = news.try_recv() {
            match news {
                News::Part(part, about) => (self.part, self.about) = (part, about),
                News::Done(result) => done = Some(result),
            }
        }
        if let Some(result) = done {
            self.work = match result {
                Ok(program) => Work::Done(self.package.map(|_| program)),
                Err(error) => Work::Failed(error),
            };
        }
    }

    fn bar(&self, ui: &mut Ui, area: Rect) {
        let ctx = ui.ctx().clone();
        let bar = Rect::from_min_size(area.min, vec2(area.width(), BAR));
        let drag = ui.interact(bar, ui.id().with("title"), Sense::click_and_drag());
        chrome::move_window(&ctx, &drag, bar, false, false);
        let commands = [
            (0, tr("최소화"), ViewportCommand::Minimized(true)),
            (2, tr("닫기"), ViewportCommand::Close),
        ];
        for (place, (index, name, command)) in commands.into_iter().enumerate() {
            let left = bar.right() - 44.0 * (2 - place) as f32;
            let rect = Rect::from_min_size(pos2(left, bar.top()), vec2(44.0, BAR));
            let close = index == 2;
            let enabled = !(close && self.is_busy());
            let sense = if enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let button = ui.interact(rect, ui.id().with(("window", index)), sense);
            button
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
            let lit = enabled && (button.hovered() || button.has_focus());
            if lit {
                fill(
                    ui.painter(),
                    rect,
                    0,
                    if close { chrome::CLOSE } else { SELECTED },
                );
            }
            let ink = if lit && close { STRONG } else { TEXT };
            let ink = if enabled {
                ink
            } else {
                MUTED.gamma_multiply(0.5)
            };
            chrome::paint_caption_glyph(ui.painter(), rect.center(), index, false, ink);
            if button.clicked() {
                ctx.send_viewport_cmd(command);
            }
        }
    }

    /// The name of the program and how far the setup is, at the left.
    fn rail(&self, ui: &mut Ui, area: Rect, entrance: f32) {
        let rail = Rect::from_min_size(area.min, vec2(RAIL, area.height()));
        let painter = ui.painter().clone();
        let panel = reveal_at(entrance, 0.92, 0.25);
        fill(&painter, rail, 0, PANEL.gamma_multiply(panel));
        line(
            &painter,
            rail.right_top(),
            rail.right_bottom(),
            BORDER.gamma_multiply(panel),
        );

        let appear = reveal_at(entrance, 0.0, 0.30);
        let name = reveal_at(entrance, 0.27, 0.26);
        let travel = reveal_at(entrance, 0.53, 0.52);
        let center = area.center() - vec2(0.0, name * 22.0);
        let target = rail.min + vec2(51.0, 61.0);
        let side = egui::lerp(66.0 + 30.0 * appear..=54.0, travel);
        let picture = Rect::from_center_size(center.lerp(target, travel), egui::Vec2::splat(side));
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(
            self.icon.id(),
            picture,
            whole,
            Color32::WHITE.gamma_multiply(appear),
        );

        let font = heavy(egui::lerp(27.0..=20.0, travel));
        let title = painter.layout_no_wrap(update::NAME.into(), font, STRONG.gamma_multiply(name));
        let start = center + vec2(-title.size().x / 2.0, 80.0 - name * 10.0);
        let end = rail.min + vec2(24.0, 112.0);
        painter.galley(
            start.lerp(end, travel) - vec2(0.0, title.size().y / 2.0),
            title,
            STRONG,
        );
        let version = format!("v{}", update::VERSION);
        label(
            &painter,
            rail.min + vec2(24.0, 135.0),
            version,
            12.0,
            MUTED.gamma_multiply(panel),
        );
        if self.package.is_none() {
            return;
        }

        const ROW: f32 = 38.0;
        let top = rail.top() + 172.0;
        let time = ui.style().animation_time;
        let at = self.step as f32;
        // One end moves ahead of the other, which stretches the plate on its way.
        let id = ui.id().with("steps");
        let ahead = ui.ctx().animate_value_with_time(id.with(0), at, time);
        let behind = ui.ctx().animate_value_with_time(id.with(1), at, time * 1.8);
        let plate = Rect::from_min_max(
            pos2(rail.left() + 12.0, top + ahead.min(behind) * ROW),
            pos2(
                rail.right() - 12.0,
                top + ahead.max(behind) * ROW + ROW - 4.0,
            ),
        );
        let first = reveal_at(entrance, 1.02, 0.22);
        fill(
            &painter,
            plate.translate(vec2(0.0, -13.0 * (1.0 - first))),
            6,
            accent_fill().gamma_multiply(first),
        );
        for (index, name) in STEPS.into_iter().enumerate() {
            let reveal = reveal_at(entrance, 1.02 + index as f32 * 0.065, 0.22);
            let mut painter = painter.clone();
            painter.multiply_opacity(reveal);
            let middle = top + index as f32 * ROW + (ROW - 4.0) / 2.0 - 13.0 * (1.0 - reveal);
            let mark = pos2(rail.left() + 33.0, middle);
            let done = index < self.step || matches!(self.work, Work::Done(_));
            let on = index == self.step;
            let number_ink = if on || done { accent() } else { MUTED };
            painter.text(
                mark,
                Align2::CENTER_CENTER,
                index + 1,
                heavy(13.0),
                number_ink,
            );
            let ink = if on { STRONG } else { MUTED };
            let name = tr(name);
            let size = controls::fitting(ui, name, 13.5, RAIL - 74.0);
            label(&painter, pos2(rail.left() + 52.0, middle), name, size, ink);
        }
    }

    fn page(&mut self, ui: &mut Ui) {
        if self.package.is_none() {
            return self.leaving(ui);
        }
        match self.step {
            0 => self.language(ui),
            1 => self.folder(ui),
            2 => self.first_settings(ui),
            _ => self.finish(ui),
        }
    }

    fn language(&mut self, ui: &mut Ui) {
        title(
            ui,
            tr("언어를 선택하세요"),
            tr("설치 화면과 프로그램에 모두 적용됩니다. 나중에 설정에서 바꿀 수 있습니다."),
        );
        const GREETINGS: [&str; 4] = ["안녕하세요", "Hello", "こんにちは", "你好"];
        const GAP: f32 = 12.0;
        let width = (ui.available_width() - GAP) / 2.0;
        let size = vec2(width, 92.0);
        let (room, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 2.0 * 92.0 + GAP), Sense::hover());
        for (index, (language, name)) in Language::ALL.into_iter().enumerate() {
            let place = vec2((index % 2) as f32, (index / 2) as f32) * (size + vec2(GAP, GAP));
            let card = Rect::from_min_size(room.min + place, size);
            let id = ui.id().with(("language", index));
            let response = ui.interact(card, id, Sense::click());
            let on = self.settings.language == Some(language);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, name)
            });
            let lit = response.hovered() || response.has_focus();
            let part = reveal(ui.ctx(), id, on);
            let painter = ui.painter();
            fill(painter, card, 8, SELECTED.gamma_multiply(0.75));
            fill(painter, card, 8, chosen_fill().gamma_multiply(part));
            let edge = match (on, lit) {
                (true, _) => accent(),
                (_, true) => MUTED,
                _ => SELECTED,
            };
            outline(painter, card, 8, edge);
            let left = card.left() + 18.0;
            painter.text(
                pos2(left, card.top() + 35.0),
                Align2::LEFT_CENTER,
                name,
                heavy(18.0),
                STRONG,
            );
            let ink = if on { TEXT } else { MUTED };
            label(
                painter,
                pos2(left, card.top() + 62.0),
                GREETINGS[index],
                12.5,
                ink,
            );
            if part > 0.0 {
                let mark = pos2(card.right() - 24.0, card.top() + 24.0);
                painter.circle_filled(mark, 9.0 * part, accent());
                let points = [vec2(-3.7, 0.0), vec2(-0.9, 2.8), vec2(3.9, -2.9)];
                let points = points.map(|point| mark + point * part).to_vec();
                painter.add(egui::Shape::line(points, Stroke::new(1.7_f32, VIEWER)));
            }
            if response.clicked() {
                self.settings.language = Some(language);
            }
        }
        ui.add_space(12.);
        ui.spacing_mut().item_spacing.y = 0.;
        crate::settings::theme_controls(ui, &mut self.settings);
    }

    fn folder(&mut self, ui: &mut Ui) {
        title(
            ui,
            tr("설치할 위치를 고르세요"),
            if self.update {
                tr("이미 설치되어 있습니다. 같은 위치에 설치하면 새 버전으로 바뀝니다.")
            } else {
                tr("관리자 권한 없이 이 계정에만 설치합니다.")
            },
        );
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 33.0), Sense::hover());
        let text = tr("바꾸기…");
        let width = controls::text_width(ui, text, 13.0) + 30.0;
        let path = Rect::from_min_max(row.min, pos2(row.right() - width - 8.0, row.bottom()));
        fill(ui.painter(), path, 6, SELECTED);
        let mut job = egui::text::LayoutJob::simple_singleline(
            self.choices.folder.to_string_lossy().into_owned(),
            FontId::proportional(13.0),
            TEXT,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(path.width() - 24.0);
        let line = ui.painter().layout_job(job);
        let at = path.left_center() + vec2(12.0, -line.size().y / 2.0);
        ui.painter().galley(at, line, TEXT);
        let button = Rect::from_min_max(pos2(path.right() + 8.0, row.top()), row.max);
        let mut place = ui.new_child(egui::UiBuilder::new().max_rect(button));
        if dialog::button(&mut place, text, width, dialog::Kind::Plain).clicked() {
            let mut picker = media::file_dialog().set_title(tr("설치할 폴더 선택"));
            if let Some(folder) = self
                .choices
                .folder
                .ancestors()
                .find(|folder| folder.is_dir())
            {
                picker = picker.set_directory(folder);
            }
            if let Some(folder) = picker.pick_folder() {
                self.choices.folder = own_folder(folder);
            }
        }
        ui.add_space(8.0);
        let size = self.package.map_or(0, |package| package.end) as f64 / 1e6;
        let size = say("필요한 공간: 약 {} MB", &[&format!("{size:.0}")]);
        dialog::text(ui, size, MUTED);
        ui.add_space(22.0);
        let elapsed = self.elapsed(ui.ctx(), self.since);
        let choices = &mut self.choices;
        let options = [
            ("바탕 화면에 바로 가기 만들기", "", &mut choices.desktop),
            ("시작 메뉴에 추가", "", &mut choices.menu),
            (
                "프로젝트 파일(.frvm)을 CHARONOS로 열기",
                "",
                &mut choices.projects,
            ),
            (
                "동영상의 연결 프로그램 목록에 추가",
                "설치 후 기본 앱으로 지정할 수 있습니다.",
                &mut choices.videos,
            ),
        ];
        for (index, (name, caption, value)) in options.into_iter().enumerate() {
            let part = reveal_at(elapsed, index as f32 * 0.055, 0.23);
            let offset = 12.0 * (1.0 - part);
            ui.add_space(-offset);
            ui.scope(|ui| {
                ui.multiply_opacity(part);
                if part < 1.0 {
                    ui.disable();
                    ui.ctx().request_repaint();
                }
                toggle(
                    ui,
                    tr(name),
                    if caption.is_empty() { "" } else { tr(caption) },
                    value,
                );
            });
            ui.add_space(offset);
        }
    }

    fn first_settings(&mut self, ui: &mut Ui) {
        title(
            ui,
            tr("처음 설정을 골라 주세요"),
            tr("모두 나중에 설정에서 바꿀 수 있습니다."),
        );
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 14.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                let settings = &mut self.settings;
                pick(ui, tr("시작 화면"), "", &mut settings.start, &STARTS);
                pick(
                    ui,
                    tr("미리보기 화질"),
                    tr("낮을수록 큰 영상을 가볍게 재생합니다."),
                    &mut settings.quality,
                    &QUALITIES,
                );
                pick(
                    ui,
                    tr("자동 저장"),
                    tr("저장한 적 있는 프로젝트만. 영상 포함 패키지는 제외합니다."),
                    &mut settings.autosave,
                    &AUTOSAVES,
                );
                toggle(ui, tr("업데이트 자동 확인"), "", &mut settings.updates);
                pick(ui, tr("인터페이스 크기"), "", &mut settings.zoom, &ZOOMS);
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
                toggle(
                    ui,
                    tr("구간 반복으로 시작"),
                    tr("영상을 고를 때마다 반복을 켭니다."),
                    &mut settings.repeat,
                );
            });
    }

    fn finish(&mut self, ui: &mut Ui) {
        match &self.work {
            Work::Failed(error) => {
                title(ui, tr("설치하지 못했습니다"), "");
                dialog::text(ui, error, ROSE);
            }
            Work::Done(_) => {
                title(
                    ui,
                    tr("설치를 마쳤습니다"),
                    tr("이제 CHARONOS를 쓸 수 있습니다."),
                );
                dialog::text(ui, self.choices.folder.to_string_lossy(), MUTED);
                ui.add_space(20.0);
                toggle(ui, tr("지금 CHARONOS 실행"), "", &mut self.run);
                if self.choices.videos {
                    controls::divider(ui);
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(tr("CHARONOS를 기본 동영상 앱으로 설정할까요?"))
                            .font(heavy(16.0))
                            .color(STRONG),
                    );
                    ui.add_space(5.0);
                    dialog::text(
                        ui,
                        tr("Windows 설정에서 원하는 동영상 형식별로 CHARONOS를 선택하세요."),
                        MUTED,
                    );
                    ui.add_space(12.0);
                    if dialog::button(ui, tr("기본 앱 설정 열기"), 148.0, dialog::Kind::Plain)
                        .clicked()
                    {
                        let result = Command::new("explorer.exe")
                            .arg("ms-settings:defaultapps?registeredAppUser=CHARONOS")
                            .spawn();
                        if result.is_err() {
                            system::message(
                                update::NAME,
                                tr(
                                    "Windows 설정을 열 수 없습니다. 설정에서 ‘기본 앱’을 검색하세요.",
                                ),
                            );
                        }
                    }
                }
            }
            _ => self.running(ui, tr("설치하고 있습니다")),
        }
    }

    fn leaving(&mut self, ui: &mut Ui) {
        match &self.work {
            Work::Waiting => {
                title(
                    ui,
                    tr("CHARONOS를 제거할까요?"),
                    tr("프로젝트와 영상 파일은 지우지 않습니다."),
                );
                dialog::text(ui, self.choices.folder.to_string_lossy(), MUTED);
                ui.add_space(22.0);
                toggle(
                    ui,
                    tr("설정과 최근 프로젝트 목록도 지우기"),
                    tr("다시 설치할 생각이라면 꺼 두세요."),
                    &mut self.forget,
                );
            }
            Work::Failed(error) => {
                title(ui, tr("제거하지 못했습니다"), "");
                dialog::text(ui, error, ROSE);
            }
            Work::Done(_) => title(ui, tr("제거했습니다"), tr("이 창을 닫아도 됩니다.")),
            Work::Running(_) => self.running(ui, tr("제거하고 있습니다")),
        }
    }

    fn running(&self, ui: &mut Ui, name: &str) {
        title(ui, name, "");
        dialog::text(ui, tr(self.about), MUTED);
        ui.add_space(12.0);
        let id = ui.id().with("part");
        let part = ui.ctx().animate_value_with_time(id, self.part, 0.18);
        update::progress(ui, part);
    }

    fn buttons(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let close = || ctx.send_viewport_cmd(ViewportCommand::Close);
        let primary = dialog::Kind::Primary;
        let plain = dialog::Kind::Plain;
        dialog::buttons(ui, |ui| match (&self.work, self.package) {
            (Work::Running(_), _) => {}
            (Work::Done(program), _) => {
                if dialog::button(ui, tr("완료"), 104.0, primary).clicked() {
                    if let Some(program) = program.as_ref().filter(|_| self.run) {
                        let folder = program.parent().unwrap_or(Path::new("."));
                        let _ = Command::new(program).current_dir(folder).spawn();
                    }
                    close();
                }
            }
            (Work::Failed(_), Some(_)) => {
                if dialog::button(ui, tr("다시 시도"), 104.0, primary).clicked() {
                    self.start(&ctx);
                }
                if dialog::button(ui, tr("이전"), 84.0, plain).clicked() {
                    self.work = Work::Waiting;
                    self.go(&ctx, 1);
                }
            }
            (_, None) => {
                if dialog::button(ui, tr("제거"), 104.0, primary).clicked() {
                    self.start(&ctx);
                }
                if dialog::button(ui, tr("취소"), 84.0, plain).clicked() {
                    close();
                }
            }
            (Work::Waiting, Some(_)) => {
                let last = self.step == 2;
                let name = if last { tr("설치") } else { tr("다음") };
                let possible = self.step != 1 || self.choices.folder.is_absolute();
                let next =
                    ui.add_enabled_ui(possible, |ui| dialog::button(ui, name, 104.0, primary));
                if next.inner.clicked() {
                    self.go(&ctx, self.step + 1);
                    if last {
                        self.start(&ctx);
                    }
                }
                if self.step > 0 && dialog::button(ui, tr("이전"), 84.0, plain).clicked() {
                    self.go(&ctx, self.step - 1);
                }
            }
        });
    }
}

fn title(ui: &mut Ui, name: &str, about: &str) {
    ui.label(RichText::new(name).font(heavy(22.0)).color(STRONG));
    if !about.is_empty() {
        ui.add_space(5.0);
        dialog::text(ui, about, MUTED);
    }
    ui.add_space(22.0);
}

impl eframe::App for Setup {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll();
        if self.is_busy() && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        let before = (lang::current(), self.settings.clone());
        let now = ctx.input(|input| input.time);
        let opened = *self.opened.get_or_insert(now);
        let entrance = if self.package.is_some() {
            // Keep the fully visible wordmark still for 1.5 real seconds at every motion speed.
            let elapsed = self.elapsed(ctx, opened);
            if elapsed <= 0.53 {
                elapsed
            } else {
                self.elapsed(ctx, opened + 1.5).max(0.53)
            }
        } else {
            f32::INFINITY
        };
        if entrance < 1.45 {
            ctx.request_repaint();
        } else {
            self.opened = Some(f64::NEG_INFINITY);
        }
        let visible = reveal_at(entrance, 1.04, 0.26);
        let frame = egui::Frame::new().fill(WINDOW);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let area = ui.max_rect();
            self.rail(ui, area, entrance);
            self.bar(ui, area);
            outline(ui.painter(), area, 0, BORDER);

            if visible == 0.0 {
                return;
            }
            // A page comes in from the side and settles.
            let time = f64::from(ctx.style().animation_time) * 2.2;
            let part = if time > 0.0 {
                ((now - self.since) / time).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };
            if part < 1.0 {
                ctx.request_repaint();
            }
            let rest = (1.0 - part).powi(2);
            let slide = 22.0 * rest * (part * 4.0).cos();
            let body = Rect::from_min_max(
                area.min + vec2(RAIL + 34.0, BAR + 14.0),
                area.max - vec2(34.0, 78.0),
            );
            let mut page = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("page", self.step))
                    .max_rect(body.translate(vec2(slide, -10.0 * (1.0 - visible)))),
            );
            if visible < 1.0 {
                page.disable();
            }
            page.set_opacity(visible * (1.0 - rest * 0.8));
            self.page(&mut page);
            let foot = Rect::from_min_max(
                pos2(body.left(), area.bottom() - 74.0),
                pos2(body.right(), area.bottom() - 12.0),
            );
            let mut foot = ui.new_child(egui::UiBuilder::new().max_rect(foot));
            if visible < 1.0 {
                foot.disable();
                foot.set_opacity(visible);
            }
            self.buttons(&mut foot);
        });
        if before.1 != self.settings {
            self.apply(ctx);
            ctx.request_repaint();
        }
    }
}
