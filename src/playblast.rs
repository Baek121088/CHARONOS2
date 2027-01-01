//! The windows that make a review video quickly, or a file of any other kind.

use crate::lang::{say, tr};
use crate::{
    analysis::Mode,
    controls, dialog,
    export::{Export, Format, Kind, Quality, export},
    media::{self, Clip},
    playblast_render::{self, Notes, Placed, Reach, Render},
    project::Project,
    settings::Settings,
    visual::*,
};
use eframe::egui::{self, Color32, Context, Sense, Ui, pos2, vec2};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Range {
    Timeline,
    Selected,
    Custom,
    /// Only the picture that is shown.
    Frame,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolution {
    Small,
    Hd,
    FullHd,
    Source,
}

impl Resolution {
    const OPTIONS: [(Self, &'static str); 4] = [
        (Self::Small, "540p"),
        (Self::Hd, "720p"),
        (Self::FullHd, "1080p"),
        (Self::Source, "원본"),
    ];

    #[cfg(test)]
    fn size(self, source: (u32, u32), upscale: bool) -> [u32; 2] {
        self.size_within(source, upscale, 4096)
    }

    /// The size of the result, which is at most `most` long. The upscaler may make it up to
    /// twice as large as the video.
    fn size_within(self, source: (u32, u32), upscale: bool, most: u32) -> [u32; 2] {
        let limit = if upscale && self != Self::Source {
            2.0
        } else {
            1.0
        };
        let [long, short] = match self {
            Self::Small => [960, 540],
            Self::Hd => [1280, 720],
            Self::FullHd => [1920, 1080],
            Self::Source => [most, most],
        };
        let scale = (f64::from(long) / f64::from(source.0.max(source.1)))
            .min(f64::from(short) / f64::from(source.0.min(source.1)))
            .min(limit);
        [source.0, source.1].map(|side| ((f64::from(side) * scale).round() as u32 & !1).max(2))
    }
}

struct Options {
    /// The window with all formats, not the quick review video.
    full: bool,
    clip: Clip,
    timeline: (u32, u32),
    selected: Option<(u32, u32)>,
    shown: u32,
    range: Range,
    custom: (u32, u32),
    format: Format,
    resolution: Resolution,
    /// A GIF gets large quickly, so it has a size of its own.
    gif_resolution: Resolution,
    rate: u8,
    quality: Quality,
    upscale: bool,
    drawings: bool,
    /// Make the picture larger where drawings reach beyond the video.
    outside: bool,
    /// Everything drawn on the video, and how far it reaches.
    notes: Notes,
    reach: Reach,
    frame_number: bool,
    sound: bool,
    error: Option<String>,
}

impl Options {
    fn bounds(&self) -> (u32, u32) {
        match self.range() {
            Range::Timeline => self.timeline,
            Range::Selected => self.selected.unwrap_or(self.timeline),
            Range::Custom => self.custom,
            Range::Frame => (self.shown, self.shown),
        }
    }

    /// A single frame only makes sense as a picture.
    fn range(&self) -> Range {
        if self.range == Range::Frame && self.format.kind() != Kind::Image {
            return Range::Timeline;
        }
        self.range
    }

    fn resolution(&mut self) -> &mut Resolution {
        if self.format == Format::Gif {
            &mut self.gif_resolution
        } else {
            &mut self.resolution
        }
    }

    fn size(&self) -> [u32; 2] {
        let resolution = if self.format == Format::Gif {
            self.gif_resolution
        } else {
            self.resolution
        };
        let source = self.clip.size().unwrap_or((2, 2));
        resolution.size_within(source, self.upscale, self.format.longest_side())
    }

    /// The place of the video on the result. With `outside` there is room for all drawings.
    fn placed(&mut self, outside: bool) -> Placed {
        let (video, range) = (self.size(), self.bounds());
        if !outside || self.format.kind() == Kind::Sound || range.0 > range.1 {
            return Placed::alone(video);
        }
        let (w, h) = self.clip.size().unwrap_or((2, 2));
        let room = self.format.room();
        self.reach.place(&self.notes, [w, h], video, range, room)
    }

    fn result(&mut self) -> Placed {
        self.placed(self.drawings && self.outside)
    }

    fn name(&self) -> &'static str {
        name(self.full)
    }

    fn many_pictures(&self) -> bool {
        let (first, last) = self.bounds();
        self.format.kind() == Kind::Image && first != last
    }

    /// The choices for the next time.
    fn write(&self) -> Value {
        json!({
            "format": self.format.id(),
            "resolution": self.resolution as u8,
            "gif_resolution": self.gif_resolution as u8,
            "rate": self.rate,
            "quality": self.quality as u8,
            "upscale": self.upscale,
            "drawings": self.drawings,
            "outside": self.outside,
            "frame_number": self.frame_number,
            "sound": self.sound,
        })
    }

    fn read(&mut self, value: &Value) {
        let place = |name: &str| value[name].as_u64().and_then(|at| usize::try_from(at).ok());
        let resolution = |name: &str| {
            let choice = Resolution::OPTIONS.get(place(name)?)?;
            Some(choice.0)
        };
        let format = Format::ALL
            .into_iter()
            .find(|format| value["format"].as_str() == Some(format.id()));
        self.format = format.unwrap_or(self.format);
        self.resolution = resolution("resolution").unwrap_or(self.resolution);
        self.gif_resolution = resolution("gif_resolution").unwrap_or(self.gif_resolution);
        if let Some(rate) = place("rate").filter(|rate| GIF_RATES.contains(&(*rate as u8))) {
            self.rate = rate as u8;
        }
        if let Some(quality) = place("quality").and_then(|at| QUALITIES.get(at)) {
            self.quality = *quality;
        }
        for (name, on) in [
            ("upscale", &mut self.upscale),
            ("drawings", &mut self.drawings),
            ("outside", &mut self.outside),
            ("frame_number", &mut self.frame_number),
            ("sound", &mut self.sound),
        ] {
            *on = value[name].as_bool().unwrap_or(*on);
        }
    }
}

const GIF_RATES: [u8; 3] = [10, 15, 25];
const QUALITIES: [Quality; 3] = [Quality::Small, Quality::Standard, Quality::High];

fn name(full: bool) -> &'static str {
    if full {
        tr("내보내기")
    } else {
        tr("플레이블라스트")
    }
}

/// Where a video is and what of it is chosen.
pub struct Place<'a> {
    pub clip: &'a Clip,
    pub timeline: (u32, u32),
    pub selected: Option<(u32, u32)>,
    pub shown: u32,
    /// The drawings are visible.
    pub drawings: bool,
    /// Everything drawn on the video.
    pub notes: Notes,
}

#[derive(Default)]
pub struct Playblast {
    options: Option<Options>,
    task: Option<Task>,
    result: Option<Result<PathBuf, String>>,
    /// Which of the two windows was used last.
    full: bool,
}

impl Playblast {
    /// The quick review video, or with `settings` the window with all formats.
    pub fn open(&mut self, place: Place, settings: Option<&Settings>) {
        let Place {
            clip,
            timeline,
            selected,
            shown,
            drawings,
            notes,
        } = place;
        let full = settings.is_some();
        let picture = clip.size().is_some();
        if self.task.is_some() || !picture && !(full && clip.has_audio()) {
            return;
        }
        let clamp = |(a, b): (u32, u32)| (a.min(clip.last_frame), b.min(clip.last_frame));
        let timeline = clamp(timeline);
        self.result = None;
        self.full = full;
        let mut options = Options {
            full,
            clip: clip.clone(),
            timeline,
            selected: selected.map(clamp),
            shown: shown.min(clip.last_frame),
            range: if selected.is_some() {
                Range::Selected
            } else {
                Range::Timeline
            },
            custom: timeline,
            format: Format::H264,
            resolution: if full {
                Resolution::Source
            } else {
                Resolution::Hd
            },
            gif_resolution: Resolution::Small,
            rate: 15,
            quality: Quality::Standard,
            upscale: true,
            drawings,
            outside: false,
            notes,
            reach: Reach::default(),
            frame_number: false,
            sound: true,
            error: None,
        };
        if let Some(settings) = settings.filter(|settings| settings.remember_export) {
            options.read(&settings.last_export);
        }
        if !picture {
            if options.format.kind() != Kind::Sound {
                options.format = Format::Wav;
            }
        } else if !clip.has_audio() && options.format.kind() == Kind::Sound {
            options.format = Format::H264;
        }
        self.options = Some(options);
    }

    pub fn is_open(&self) -> bool {
        self.options.is_some() || self.task.is_some() || self.result.is_some()
    }

    /// Keep the app alive long enough for the worker to clean up its temporary file.
    pub fn cancel_work(&self) -> bool {
        self.task.as_ref().is_some_and(|task| {
            task.cancel.store(true, Ordering::Relaxed);
            true
        })
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        project: &Project,
        clips: &[Clip],
        mode: Mode,
        opacity: u8,
        settings: &mut Settings,
    ) {
        let name = name(self.full);
        if let Some(task) = &self.task {
            match task.result.try_recv() {
                Ok(result) => self.result = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.result = Some(Err(tr("내보내기 작업이 중단되었습니다.").into()))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let progress = task.progress.load(Ordering::Relaxed);
                    dialog::show(ctx, "playblast progress", 360.0, |ui| {
                        dialog::title(ui, say("{} 진행 중", &[&name]));
                        let cancelling = task.cancel.load(Ordering::Relaxed);
                        let message = if cancelling {
                            tr("취소하는 중…").into()
                        } else {
                            say("{} / {} 프레임", &[&progress, &task.total])
                        };
                        let part = progress as f32 / task.total.max(1) as f32;
                        section(ui, |ui| {
                            let percent = format!("{:.0}%", part * 100.0);
                            heading(ui, &message, Some((&percent, accent())));
                            let (bar, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 6.0),
                                egui::Sense::hover(),
                            );
                            controls::track(ui.painter(), bar, part);
                            response.widget_info(|| {
                                let mut info = egui::WidgetInfo::labeled(
                                    egui::WidgetType::ProgressIndicator,
                                    true,
                                    tr("내보내기 진행률"),
                                );
                                info.value = Some(f64::from(part) * 100.0);
                                info
                            });
                        });
                        dialog::buttons(ui, |ui| {
                            if ui
                                .add_enabled_ui(!cancelling, |ui| {
                                    dialog::button(ui, tr("취소"), 70.0, dialog::Kind::Plain)
                                })
                                .inner
                                .clicked()
                            {
                                task.cancel.store(true, Ordering::Relaxed);
                            }
                        });
                    });
                    return;
                }
            }
            self.task = None;
            if settings.open_folder
                && let Some(Ok(path)) = &self.result
            {
                show_in_folder(path);
                self.result = None;
            }
        }

        if let Some(result) = &self.result {
            let modal = dialog::show(ctx, "playblast completed", 360.0, |ui| {
                match result {
                    Ok(path) => {
                        dialog::title(ui, say("{} 완료", &[&name]));
                        section(ui, |ui| {
                            heading(ui, tr("저장 위치"), None);
                            dialog::text(ui, path.to_string_lossy(), TEXT);
                        });
                    }
                    Err(error) => {
                        dialog::title(ui, name);
                        dialog::text(ui, error, ROSE);
                    }
                }
                dialog::buttons(ui, |ui| {
                    let close = dialog::button(ui, tr("닫기"), 68.0, dialog::Kind::Plain).clicked();
                    if let Ok(path) = result {
                        if dialog::button(ui, tr("경로 복사"), 88.0, dialog::Kind::Plain).clicked()
                        {
                            ui.ctx().copy_text(path.to_string_lossy().into_owned());
                        }
                        if dialog::button(ui, tr("폴더 열기"), 88.0, dialog::Kind::Plain).clicked()
                        {
                            show_in_folder(path);
                        }
                    }
                    close
                })
            });
            if modal.inner || modal.should_close() {
                self.result = None;
            }
            return;
        }

        let Some(options) = &mut self.options else {
            return;
        };
        let modal = dialog::show(ctx, "playblast options", OPTIONS_WIDTH, |ui| {
            choices(ui, options)
        });
        match modal.inner {
            Some(true) => {
                let Some(typed) = choose_target(options, settings) else {
                    return;
                };
                let path = if options.many_pictures() {
                    typed.clone()
                } else {
                    with_extension(typed.clone(), options.format.extension())
                };
                if replaces_unasked(&typed, &path) {
                    let name = media::file_name(&path);
                    options.error = Some(say(
                        "{} 파일이 이미 있습니다. 다른 이름을 지정하세요.",
                        &[&name],
                    ));
                    return;
                }
                let destination = fs::canonicalize(&path).ok();
                if clips.iter().any(|clip| {
                    clip.path == path
                        || destination.as_ref().is_some_and(|target| {
                            fs::canonicalize(&clip.path).ok().as_ref() == Some(target)
                        })
                }) {
                    options.error = Some(tr("불러온 영상과 다른 파일 이름을 지정하세요.").into());
                    return;
                }
                if options.many_pictures() && path.exists() {
                    options.error = Some(
                        tr("같은 이름의 폴더가 이미 있습니다. 다른 이름을 지정하세요.").into(),
                    );
                    return;
                }
                if options.full && settings.remember_export {
                    settings.last_export = options.write();
                }
                let (first, last) = options.bounds();
                let notes = if options.drawings {
                    project.review_drawings(&options.clip.path, first, last)
                } else {
                    Default::default()
                };
                let placed = options.result();
                let render = Render::new(placed.video, notes, options.frame_number, mode, opacity)
                    .placed(placed);
                let spec = Export {
                    clip: options.clip.clone(),
                    first,
                    last,
                    render: render.upscaled(options.upscale),
                    format: options.format,
                    quality: options.quality,
                    sound: options.sound,
                    rate: options.rate,
                };
                self.options = None;
                self.task = Some(Task::start(spec, path, ctx.clone()));
            }
            Some(false) => self.options = None,
            None if modal.should_close() => self.options = None,
            _ => {}
        }
    }
}

const OPTIONS_WIDTH: f32 = 404.0;

/// Ask for the name of the file, or of the folder for several pictures.
fn choose_target(options: &Options, settings: &Settings) -> Option<PathBuf> {
    let (format, many) = (options.format, options.many_pictures());
    let stem = options.clip.path.file_stem().unwrap_or_default();
    let stem = stem.to_string_lossy();
    let name = match (options.full, options.range()) {
        (false, _) => format!("{stem}-playblast"),
        (_, Range::Frame) => format!("{stem}_{:04}", options.shown),
        _ => format!("{stem}-export"),
    };
    let extension = format.extension();
    let picker = if many {
        let title = tr("이미지를 담을 새 폴더의 이름");
        media::file_dialog().set_title(title).set_file_name(name)
    } else {
        media::file_dialog()
            .set_title(say("{} 저장", &[&options.name()]))
            .add_filter(format.names().0, &[extension])
            .set_file_name(format!("{name}.{extension}"))
    };
    let folder = settings.folder.as_deref().filter(|_| options.full);
    let folder = folder
        .filter(|folder| folder.is_dir())
        .or_else(|| options.clip.path.parent().filter(|folder| folder.is_dir()));
    let picker = match folder {
        Some(folder) => picker.set_directory(folder),
        None => picker,
    };
    picker.save_file()
}

/// The system only asked about the name that was typed, not about the one with the ending.
fn replaces_unasked(typed: &Path, path: &Path) -> bool {
    typed != path && path.exists()
}

/// The name as it was typed, with the right ending. A dot in the name isn't an ending.
fn with_extension(path: PathBuf, extension: &str) -> PathBuf {
    let ending = path.extension().and_then(|ending| ending.to_str());
    if ending.is_some_and(|ending| ending.eq_ignore_ascii_case(extension)) {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".");
    name.push(extension);
    name.into()
}

fn show_in_folder(path: &Path) {
    #[cfg(windows)]
    if !cfg!(test) {
        use std::os::windows::process::CommandExt;
        let argument = format!("/select,\"{}\"", path.display());
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(argument)
            .spawn();
    }
    #[cfg(not(windows))]
    let _ = path;
}

fn section<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(0, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            contents(ui)
        })
        .inner
}

fn heading(ui: &mut Ui, name: &str, detail: Option<(&str, Color32)>) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(name).font(heavy(14.0)).color(STRONG));
        if let Some((detail, color)) = detail {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(detail).size(12.5).color(color));
            });
        }
    });
}

fn caption(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(12.0).color(MUTED));
}

fn range_choices(ui: &mut Ui, options: &mut Options) {
    let mut choices = vec![(Range::Timeline, tr("재생 구간"))];
    if options.selected.is_some() {
        choices.push((Range::Selected, tr("선택 구간")));
    }
    choices.push((Range::Custom, tr("직접 지정")));
    if options.format.kind() == Kind::Image {
        choices.push((Range::Frame, tr("현재 프레임")));
    }
    let width = ui.available_width();
    let mut range = options.range();
    controls::segments_over(ui, "range", width, &mut range, &choices);
    if range != options.range() {
        options.range = range;
    }
}

/// The kinds of files, and below them the formats of the chosen kind.
fn format_choices(ui: &mut Ui, options: &mut Options) {
    let mut kinds = Vec::new();
    if options.clip.size().is_some() {
        kinds.extend([(Kind::Video, tr("영상")), (Kind::Image, tr("이미지"))]);
    }
    if options.clip.has_audio() {
        kinds.push((Kind::Sound, tr("오디오")));
    }
    let before = options.format.kind();
    let mut kind = before;
    let width = ui.available_width();
    controls::segments_over(ui, "kind", width, &mut kind, &kinds);
    let formats: Vec<_> = Format::ALL
        .into_iter()
        .filter(|format| format.kind() == kind)
        .collect();
    if kind != before {
        options.format = formats[0];
    }
    const GAP: f32 = 7.0;
    let columns = if formats.len() > 4 { 3 } else { 2 };
    let size = vec2(
        (width - GAP * (columns as f32 - 1.0)) / columns as f32,
        46.0,
    );
    let rows = formats.len().div_ceil(columns) as f32;
    let height = rows * (size.y + GAP) - GAP;
    let (room, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    for (index, format) in formats.into_iter().enumerate() {
        let (column, row) = ((index % columns) as f32, (index / columns) as f32);
        let at = room.min + vec2(column * (size.x + GAP), row * (size.y + GAP));
        let card = egui::Rect::from_min_size(at, size);
        let id = ui.id().with(("format", format.id()));
        let response = ui.interact(card, id, Sense::click());
        let on = options.format == format;
        let (title, use_for) = format.names();
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, title)
        });
        let lit = response.hovered() || response.has_focus();
        let part = reveal(ui.ctx(), id, on);
        let painter = ui.painter();
        fill(painter, card, 6, SELECTED);
        fill(painter, card, 6, chosen_fill().gamma_multiply(part));
        let edge = if on {
            accent()
        } else if lit {
            MUTED
        } else {
            SELECTED
        };
        outline(painter, card, 6, edge);
        let left = card.left() + 11.0;
        let ink = if on || lit { STRONG } else { TEXT };
        label(painter, pos2(left, card.top() + 15.0), title, 12.5, ink);
        let ink = if on { TEXT } else { MUTED };
        let size = controls::fitting(ui, use_for, 11.0, card.width() - 16.0);
        label(painter, pos2(left, card.top() + 32.0), use_for, size, ink);
        if response.clicked() {
            options.format = format;
        }
    }
}

fn frame_field(ui: &mut Ui, label: &str, frame: u32, edit: Option<&mut u32>, last: u32) {
    let width = (ui.available_width() - 18.0).max(1.0);
    egui::Frame::new()
        .fill(SELECTED)
        .inner_margin(egui::Margin::symmetric(9, 4))
        .corner_radius(4)
        .show(ui, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(label).size(12.5).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(edit) = edit {
                        ui.add(
                            egui::DragValue::new(edit)
                                .range(0..=last)
                                .speed(1.0)
                                .update_while_editing(false),
                        )
                        .on_hover_text(tr("클릭해서 프레임 번호 입력"));
                    } else {
                        ui.label(
                            egui::RichText::new(frame.to_string())
                                .monospace()
                                .size(15.0)
                                .color(STRONG),
                        );
                    }
                });
            });
        });
}

fn choices(ui: &mut Ui, options: &mut Options) -> Option<bool> {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(options.name())
                .font(heavy(20.0))
                .color(STRONG),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let format = options.format.names().0;
            ui.label(egui::RichText::new(format).size(12.5).color(accent()));
        });
    });
    ui.add(
        egui::Label::new(
            egui::RichText::new(&options.clip.name)
                .size(12.5)
                .color(MUTED),
        )
        .truncate(),
    )
    .on_hover_text(&options.clip.name);
    ui.add_space(10.0);
    // The buttons stay in sight in a low window.
    let room = ui.ctx().screen_rect().height() - 190.0;
    egui::ScrollArea::vertical()
        .max_height(room.max(200.0))
        // Otherwise the window grows to its size bit by bit.
        .min_scrolled_height(room.max(200.0))
        // It nearly always fits; the wheel reaches the rest in a very low window.
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| sections(ui, options));

    let (first, last) = options.bounds();
    if first > last {
        dialog::text(
            ui,
            tr("시작 프레임은 끝 프레임보다 앞에 있어야 합니다."),
            ROSE,
        );
    }
    if let Some(error) = &options.error {
        dialog::text(ui, error, ROSE);
    }
    dialog::buttons(ui, |ui| {
        if ui
            .add_enabled_ui(first <= last, |ui| {
                dialog::button(ui, tr("내보내기…"), 100.0, dialog::Kind::Primary)
            })
            .inner
            .clicked()
        {
            Some(true)
        } else if dialog::button(ui, tr("닫기"), 66.0, dialog::Kind::Plain).clicked() {
            Some(false)
        } else {
            None
        }
    })
}

fn sections(ui: &mut Ui, options: &mut Options) {
    if options.full {
        section(ui, |ui| {
            heading(ui, tr("형식"), None);
            format_choices(ui, options);
        });
        ui.add_space(5.0);
    }
    section(ui, |ui| {
        let (first, last) = options.bounds();
        let count = if first <= last {
            say("{}프레임", &[&(u64::from(last) - u64::from(first) + 1)])
        } else {
            tr("범위를 확인하세요").into()
        };
        heading(
            ui,
            tr("프레임 범위"),
            Some((&count, if first <= last { accent() } else { ROSE })),
        );
        range_choices(ui, options);
        let (first, last) = options.bounds();
        let maximum = options.clip.last_frame;
        let custom = options.range() == Range::Custom;
        ui.columns(2, |columns| {
            frame_field(
                &mut columns[0],
                tr("시작"),
                first,
                custom.then_some(&mut options.custom.0),
                maximum,
            );
            frame_field(
                &mut columns[1],
                tr("끝"),
                last,
                custom.then_some(&mut options.custom.1),
                maximum,
            );
        });
    });
    ui.add_space(5.0);
    let format = options.format;
    let kind = format.kind();
    if kind != Kind::Sound || format.qualities().is_some() {
        section(ui, |ui| output(ui, options));
        ui.add_space(5.0);
    }
    if kind == Kind::Sound {
        return;
    }
    section(ui, |ui| {
        heading(ui, tr("포함 항목"), None);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            controls::checkbox(ui, &mut options.drawings, tr("주석"));
            controls::checkbox(ui, &mut options.frame_number, tr("프레임 번호"));
            if options.clip.has_audio() && format.has_sound() {
                controls::checkbox(ui, &mut options.sound, tr("오디오"));
            }
        });
        let there = options.drawings && options.placed(true).is_larger();
        ui.add_enabled_ui(there, |ui| {
            // It says what will happen, and keeps the choice for a video where it matters.
            let mut on = options.outside && there;
            if controls::checkbox(ui, &mut on, tr("영상 밖으로 나간 주석도 포함")).changed()
            {
                options.outside = on;
            }
        });
        let about = if !options.drawings {
            tr("주석을 포함할 때 고를 수 있습니다.")
        } else if !there {
            tr("이 범위에는 영상 밖으로 나간 주석이 없습니다.")
        } else if options.outside {
            tr("주석이 모두 들어가도록 화면을 넓힙니다.")
        } else {
            tr("영상 밖으로 나간 부분은 잘립니다.")
        };
        caption(ui, about);
    });
}

fn output(ui: &mut Ui, options: &mut Options) {
    let format = options.format;
    let width = ui.available_width();
    if format.kind() == Kind::Sound {
        heading(ui, tr("음질"), Some((tr("48 kHz · 스테레오"), accent())));
    } else {
        let [w, h] = options.result().whole;
        heading(
            ui,
            tr("출력 설정"),
            Some((&format!("{w} × {h} px"), accent())),
        );
        caption(ui, tr("해상도"));
        let resolutions = &Resolution::OPTIONS;
        controls::segments_over(ui, "size", width, options.resolution(), resolutions);
    }
    if format == Format::Gif {
        caption(ui, tr("초당 프레임"));
        let rates = [(10, "10"), (15, "15"), (25, "25")];
        controls::segments_over(ui, "rate", width, &mut options.rate, &rates);
    }
    if let Some(names) = format.qualities() {
        match format {
            Format::ProRes | Format::Dnx => caption(ui, tr("프로파일")),
            _ if format.kind() == Kind::Sound => {}
            _ => caption(ui, tr("압축 품질")),
        }
        let steps: Vec<_> = QUALITIES.into_iter().zip(names).collect();
        controls::segments_over(ui, "quality", width, &mut options.quality, &steps);
    }
    if format.kind() == Kind::Sound {
        return;
    }
    controls::switch(ui, &mut options.upscale, tr("업스케일러 (FSR 1)"));
    let source = options.clip.size().unwrap_or((2, 2));
    let source = [source.0, source.1];
    let size = options.result().video;
    let effect = if !options.upscale {
        tr("크기를 일반 방식으로 맞춥니다.")
    } else if size == source {
        tr("원본 크기 그대로라서 쓰지 않습니다.")
    } else if size[0] > source[0] {
        tr("작은 영상을 선명하게 키웁니다. 최대 2배까지 커집니다.")
    } else if playblast_render::enlarges(source, size) {
        tr("작게 처리한 뒤 선명하게 키워서 더 빨리 내보냅니다.")
    } else {
        tr("이 크기는 바로 줄이는 편이 더 빨라서 쓰지 않습니다.")
    };
    caption(ui, effect);
    if options.many_pictures() {
        caption(ui, tr("새 폴더에 프레임마다 이미지 한 장씩 저장합니다."));
    }
}

struct Task {
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
    total: u32,
    result: mpsc::Receiver<Result<PathBuf, String>>,
}

impl Task {
    fn start(spec: Export, path: PathBuf, ctx: Context) -> Self {
        let (send, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicU32::new(0));
        let total = spec.last.saturating_sub(spec.first).saturating_add(1);
        let stopped = cancel.clone();
        let advanced = progress.clone();
        std::thread::spawn(move || {
            let done = filmcraft_media::cancel::with_cancel(&stopped, || {
                export(spec, &path, &stopped, &advanced, &ctx)
            });
            let _ = send.send(done.map(|()| path));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
        Self {
            cancel,
            progress,
            total,
            result,
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        annotation::{Annotation, Shape},
        export::{AUDIO_RATE, VIDEO_SCALE, units},
        project::new_id,
    };

    #[test]
    fn playblast_outputs_the_requested_frames_with_drawings_and_sound() {
        let clip = Clip::open(media::playback_fixture()).unwrap();
        let first = 4;
        let last = 10;
        let folder = std::env::temp_dir().join(new_id("charonos-playblast-"));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("리뷰 #1.mp4");
        let mut project = Project::default();
        let shape = Annotation::new(
            "review".into(),
            "",
            &Shape::Rect(pos2(0.2, 0.2), vec2(0.6, 0.6)),
            ROSE,
            4.0,
            1.0,
        );
        project.set(&clip.path, 1, Some(vec![shape]));
        project.set(&clip.path, first + 2, Some(Vec::new()));
        let size = Resolution::Hd.size(clip.size().unwrap(), false);
        let notes = project.review_drawings(&clip.path, first, last);
        assert_eq!(notes[&first].len(), 1);
        assert!(notes[&(first + 2)].is_empty());
        let mut render = Render::new(size, notes, true, Mode::Original, 100);
        let pixels = render.frame(&clip, first).unwrap();
        let mut clean = Render::new(size, Default::default(), true, Mode::Original, 100);
        let baseline = clean.frame(&clip, first).unwrap();
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(baseline.as_chunks::<4>().0.iter())
                .any(|(a, b)| a != b)
        );
        assert_eq!(
            render.frame(&clip, first + 2).unwrap(),
            clean.frame(&clip, first + 2).unwrap()
        );
        let spec = Export {
            clip,
            first,
            last,
            render,
            format: Format::H264,
            rate: 15,
            quality: Quality::Standard,
            sound: true,
        };
        let progress = AtomicU32::new(0);
        export(spec, &path, &Arc::default(), &progress, &Context::default()).unwrap();
        assert_eq!(progress.load(Ordering::Relaxed), last - first + 1);
        let saved = Clip::open(path).unwrap();
        assert_eq!(saved.size(), Some((size[0], size[1])));
        assert_eq!(saved.last_frame + 1, last - first + 1);
        assert!(saved.has_audio());
        media::decode_original(&*saved.source, saved.time(saved.last_frame)).unwrap();
        let audio = saved.source.audio(0, 6000, AUDIO_RATE).unwrap();
        assert!(
            audio
                .channels
                .iter()
                .flatten()
                .any(|sample| sample.abs() > 0.01)
        );
        drop(saved);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_upscaler_is_used_only_where_it_saves_work_or_enlarges() {
        let size = |source, on| Resolution::FullHd.size(source, on);
        assert_eq!(size((1280, 720), false), [1280, 720]);
        assert_eq!(size((1280, 720), true), [1920, 1080]);
        assert_eq!(size((640, 360), true), [1280, 720]);
        assert_eq!(Resolution::Source.size((640, 360), true), [640, 360]);
        let full = [1920, 1080];
        for (source, on, step, enlarges) in [
            // Reduced to the result directly.
            ([3840, 2160], true, 2, false),
            // Made at half the size, or at most a little smaller than the video.
            ([2560, 1440], true, 2, true),
            ([2560, 1440], false, 1, true),
            ([1920, 1080], true, 1, false),
            ([1280, 720], true, 1, true),
        ] {
            assert_eq!(playblast_render::reduction(source, full, on), step);
            assert_eq!(playblast_render::enlarges(source, full), enlarges);
        }
    }

    #[test]
    fn an_upscaled_playblast_keeps_its_size_and_frames() {
        let clip = Clip::open(media::playback_fixture()).unwrap();
        let folder = std::env::temp_dir().join(new_id("charonos-playblast-fsr-"));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("large.mp4");
        let size = Resolution::FullHd.size(clip.size().unwrap(), true);
        assert_eq!(size[0], clip.size().unwrap().0 * 2);
        let notes = Default::default();
        let spec = Export {
            first: 3,
            last: 20,
            render: Render::new(size, notes, false, Mode::Original, 100).upscaled(true),
            clip,
            format: Format::H264,
            rate: 15,
            quality: Quality::Standard,
            sound: false,
        };
        let (go, progress) = (Arc::default(), AtomicU32::new(0));
        export(spec, &path, &go, &progress, &Context::default()).unwrap();
        let saved = Clip::open(path).unwrap();
        assert_eq!(saved.size(), Some((size[0], size[1])));
        assert_eq!(saved.last_frame, 17);
        drop(saved);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_cancelled_playblast_preserves_the_existing_destination() {
        let clip = Clip::open(media::playback_fixture()).unwrap();
        let folder = std::env::temp_dir().join(new_id("charonos-playblast-cancel-"));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("review.mp4");
        fs::write(&path, b"previous export").unwrap();
        let spec = Export {
            first: 0,
            last: 6,
            render: Render::new(
                Resolution::Hd.size(clip.size().unwrap(), false),
                Default::default(),
                false,
                Mode::Original,
                100,
            ),
            clip,
            format: Format::H264,
            rate: 15,
            quality: Quality::Standard,
            sound: false,
        };
        let stopped = Arc::new(AtomicBool::new(true));
        assert!(
            export(
                spec,
                &path,
                &stopped,
                &AtomicU32::new(0),
                &Context::default()
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"previous export");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn playblast_preserves_the_spacing_between_variable_rate_frames() {
        let clip = Clip::open(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/numbered-vfr.mp4"),
        )
        .unwrap();
        let (first, last) = (7, 23);
        let start = clip.time(first);
        let wanted: Vec<_> = (first..=last)
            .map(|frame| units(clip.time(frame) - start, VIDEO_SCALE))
            .collect();
        assert!(wanted.windows(3).any(|w| w[1] - w[0] != w[2] - w[1]));
        let folder = std::env::temp_dir().join(new_id("charonos-playblast-vfr-"));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("timed.mp4");
        let spec = Export {
            first,
            last,
            format: Format::H264,
            rate: 15,
            quality: Quality::Small,
            sound: false,
            render: Render::new(
                Resolution::Small.size(clip.size().unwrap(), false),
                Default::default(),
                false,
                Mode::Original,
                100,
            ),
            clip,
        };
        export(
            spec,
            &path,
            &Arc::default(),
            &AtomicU32::new(0),
            &Context::default(),
        )
        .unwrap();
        let result = Clip::open(path).unwrap();
        let actual: Vec<_> = (0..=result.last_frame)
            .map(|frame| units(result.time(frame), VIDEO_SCALE))
            .collect();
        assert_eq!(actual, wanted);
        drop(result);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn texts_of_four_languages_are_drawn_and_saved() {
        let clip = Clip::open(media::playback_fixture()).unwrap();
        let (w, h) = clip.size().unwrap();
        let note = |text: &str| {
            let shape = Shape::Text {
                at: pos2(0.1, 0.1),
                text: text.into(),
                size: 60.0,
            };
            Annotation::new("a".into(), "", &shape, ROSE, 4.0, 1.0)
        };
        let picture = |text: &str| {
            let notes = Notes::from([(0, vec![(note(text), 1.0)])]);
            let mut render = Render::new([w, h], notes, true, Mode::Original, 100);
            render.frame(&clip, 0).unwrap()
        };
        // Letters without a picture would all look like the same box.
        let empty = picture("");
        for pair in [
            ["简", "频"],
            ["漢", "動"],
            ["あ", "ヌ"],
            ["한", "뷁"],
            ["A", "g"],
        ] {
            let [one, other] = pair.map(picture);
            assert!(one != other && one != empty && other != empty, "{pair:?}");
        }

        let folder = std::env::temp_dir().join(new_id("charonos 简体 日本語 한글-"));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("プロジェクト 视频.frvm");
        let movie = folder.join("映像 视频 영상.mp4");
        fs::copy(media::playback_fixture(), &movie).unwrap();
        let video = crate::project::Media {
            path: movie,
            width: w,
            height: h,
            fps: clip.rate.as_f64(),
            frames: 10,
            sound: false,
        };
        let text = "한국어 简体中文 日本語カナ English";
        let mut project = crate::project::Project::default();
        project.set(&video.path, 0, Some(vec![note(text)]));
        assert!(project.commit(&video.path, 0, None));
        project.save(&file, std::slice::from_ref(&video)).unwrap();
        let mut again = crate::project::Project::load(&file).unwrap();
        let found = again.videos().remove(0);
        again.connect(&found);
        let drawings = again.review_drawings(&found, 0, 0);
        let kept = drawings
            .values()
            .flatten()
            .any(|(note, _)| matches!(&note.shape, Shape::Text { text: kept, .. } if kept == text));
        assert!(kept);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn drawings_beyond_the_video_get_room_when_asked_for() {
        let clip = Clip::open(media::playback_fixture()).unwrap();
        let (w, h) = clip.size().unwrap();
        let media = [w, h];
        let shape = |id: &str, shape: Shape, width| {
            Annotation::new(id.into(), "", &shape, ROSE, width, 1.0)
        };
        let inside = shape("a", Shape::Rect(pos2(0.2, 0.2), vec2(0.4, 0.4)), 4.0);
        let left = shape("b", Shape::Rect(pos2(-0.25, 0.3), vec2(0.4, 0.3)), 6.0);
        let below = shape("c", Shape::Line(pos2(0.5, 0.8), pos2(0.6, 1.4)), 6.0);
        let far = shape("d", Shape::Line(pos2(0.5, 0.8), pos2(60.0, 0.9)), 6.0);
        let notes = Notes::from([
            (0, vec![(inside.clone(), 1.0)]),
            (4, vec![(left, 1.0)]),
            (8, vec![(below, 1.0)]),
            (12, vec![(inside, 1.0)]),
            (20, vec![(far, 1.0)]),
        ]);
        let room = Format::H264.room();
        let mut reach = Reach::default();
        let mut place = |range| reach.place(&notes, media, media, range, room);
        assert_eq!(place((0, 3)), Placed::alone(media));
        assert_eq!(place((12, 19)), Placed::alone(media));
        // A drawing that began before the range still shows.
        let one = place((6, 7));
        assert!(one.whole[0] > w + w / 5 && one.whole[1] == h, "{one:?}");
        let both = place((0, 15));
        assert!(both.whole[1] > h + h / 4 && both.whole[0] == one.whole[0]);
        assert!(both.video == media && both.whole.iter().all(|side| side % 2 == 0));
        // One far away makes everything smaller instead of a picture that nothing can show.
        let small = place((0, 30));
        assert!(small.whole[0] <= room.0 && small.video[0] < w && small.is_larger());

        let render = |placed: Option<Placed>| {
            let new = Render::new(media, notes.clone(), true, Mode::Original, 100);
            match placed {
                Some(placed) => new.placed(placed),
                None => new,
            }
        };
        let plain = render(None).frame(&clip, 5).unwrap();
        // Without anything beyond, the picture is the same as without the choice.
        let same = render(Some(Placed::alone(media))).frame(&clip, 5).unwrap();
        assert!(plain == same);
        let large = render(Some(both)).frame(&clip, 5).unwrap();
        let [width, height] = both.whole.map(|side| side as usize);
        assert_eq!(large.len(), width * height * 4);
        // The drawing ends before the edge, and is there in the new room at the left.
        let pixel = |x: usize, y: usize| &large[(y * width + x) * 4..][..3];
        let ground = &VIEWER.to_array()[..3];
        for y in 0..height {
            assert_eq!(pixel(0, y), ground);
            assert_eq!(pixel(width - 1, height - 1), ground);
        }
        let new = width - w as usize;
        assert!((0..height).any(|y| (1..new).any(|x| pixel(x, y) != ground)));

        let folder = std::env::temp_dir().join(new_id("charonos-outside-"));
        fs::create_dir_all(&folder).unwrap();
        for format in [Format::H264, Format::Hevc, Format::Gif, Format::Png] {
            let path = folder.join(format!("{}.{}", format.id(), format.extension()));
            let spec = Export {
                clip: clip.clone(),
                first: 4,
                last: 4,
                render: render(Some(both)),
                format,
                rate: 15,
                quality: Quality::Standard,
                sound: false,
            };
            let progress = AtomicU32::new(0);
            export(spec, &path, &Arc::default(), &progress, &Context::default()).unwrap();
            let size = if matches!(format, Format::Gif | Format::Png) {
                let image = image::ImageReader::open(&path).unwrap();
                image.with_guessed_format().unwrap().into_dimensions().ok()
            } else {
                Clip::open(path.clone()).unwrap().size()
            };
            assert_eq!(
                size,
                Some((both.whole[0], both.whole[1])),
                "{}",
                format.id()
            );
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn export_choices_are_remembered_and_names_get_the_right_ending() {
        let clip = Clip::open(media::playback_fixture()).unwrap();
        let place = |clip| Place {
            clip,
            timeline: (2, 9),
            selected: None,
            shown: 5,
            drawings: true,
            notes: Notes::default(),
        };
        let mut window = Playblast::default();
        let mut settings = Settings::default();
        window.open(place(&clip), Some(&settings));
        let options = window.options.as_mut().unwrap();
        assert!(options.format == Format::H264 && options.bounds() == (2, 9));
        options.format = Format::Png;
        options.range = Range::Frame;
        options.quality = Quality::High;
        options.sound = false;
        assert_eq!(options.bounds(), (5, 5));
        assert!(!options.many_pictures());
        settings.last_export = options.write();
        window.open(place(&clip), Some(&settings));
        let options = window.options.as_mut().unwrap();
        assert!(options.format == Format::Png && options.quality == Quality::High);
        assert!(!options.sound && options.many_pictures());
        // The quick video is always the same.
        window.open(place(&clip), None);
        assert!(window.options.as_ref().unwrap().format == Format::H264);

        for (typed, wanted) in [
            ("a/shot.v2", "a/shot.v2.gif"),
            ("a/shot.GIF", "a/shot.GIF"),
            ("a/shot", "a/shot.gif"),
        ] {
            assert_eq!(with_extension(typed.into(), "gif"), PathBuf::from(wanted));
        }
        let there = media::playback_fixture();
        let typed = there.with_extension("");
        assert!(replaces_unasked(
            &typed,
            &with_extension(typed.clone(), "mp4")
        ));
        assert!(!replaces_unasked(
            &there,
            &with_extension(there.clone(), "mp4")
        ));
        assert!(!replaces_unasked(
            &typed,
            &with_extension(typed.clone(), "gif")
        ));
    }
}
