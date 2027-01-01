//! The window that downloads a video from a link and adds it to the project.
use crate::lang::{say, tr};
use crate::{
    controls, dialog,
    library::paint_svg,
    visual::*,
    ytdlp::{self, Info, Kind, News, Order, Stage, Task},
};
use eframe::egui::{
    self, Align2, Color32, Context, FontId, Rect, RichText, Sense, TextureHandle, Ui, pos2, vec2,
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const WIDTH: f32 = 440.0;
const PICTURE: egui::Vec2 = vec2(160.0, 90.0);
/// Wait this long after the last letter before a link is looked up.
const PAUSE: Duration = Duration::from_millis(500);
const LOG_LINES: usize = 250;

#[derive(Default)]
enum Known {
    #[default]
    Nothing,
    Looking,
    Video(Info),
    Failed(String),
}

#[derive(Default)]
pub struct Downloader {
    pub open: bool,
    link: String,
    /// When to look the link up.
    due: Option<Instant>,
    known: Known,
    picture: Option<TextureHandle>,
    lookup: Option<Task>,
    kind: Kind,
    /// 0 is the best there is.
    height: u32,
    cookies: String,
    folder: String,
    work: Option<Task>,
    part: f32,
    status: Option<(String, Color32)>,
    log: Vec<String>,
    show_log: bool,
    /// The file that is on its way into the project.
    added: Option<PathBuf>,
    focus: bool,
}

/// Where the folder is remembered. Tests never touch the real one.
fn folder_file() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(motion_preferences()?.with_file_name("download-folder"))
}

fn usual_folder() -> String {
    let saved = folder_file().and_then(|file| std::fs::read_to_string(file).ok());
    saved
        .map(|folder| folder.trim().to_owned())
        .filter(|folder| !folder.is_empty())
        .or_else(|| {
            let folder = videos()?.join("CHARONOS Downloads");
            Some(folder.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// The user's folder for videos, wherever it was moved to.
#[cfg(windows)]
fn videos() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath},
    };
    let mut text = std::ptr::null_mut();
    // SAFETY: Windows gives a text that ends with a zero, which is copied and then freed.
    unsafe {
        let result = SHGetKnownFolderPath(&FOLDERID_Videos, 0, std::ptr::null_mut(), &mut text);
        let folder = (result >= 0 && !text.is_null()).then(|| {
            let length = (0..).take_while(|&at| *text.add(at) != 0).count();
            std::ffi::OsString::from_wide(std::slice::from_raw_parts(text, length)).into()
        });
        CoTaskMemFree(text.cast());
        folder
    }
}

#[cfg(not(windows))]
fn videos() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Videos"))
}

impl Downloader {
    pub fn show_dialog(&mut self) {
        self.open = true;
        self.focus = true;
        if self.folder.is_empty() {
            self.folder = usual_folder();
        }
    }

    pub fn is_busy(&self) -> bool {
        self.work.is_some()
    }

    /// The window was asked to close in the middle of a download.
    pub fn refuse_to_close(&mut self) {
        let text = tr("다운로드 중입니다. 먼저 취소하거나 끝날 때까지 기다리세요.");
        self.status = Some((text.into(), ROSE));
    }

    fn cookies(&self) -> Option<PathBuf> {
        let cookies = self.cookies.trim();
        (!cookies.is_empty()).then(|| cookies.into())
    }

    fn link_changed(&mut self) {
        self.lookup = None;
        self.picture = None;
        self.height = 0;
        self.known = Known::Nothing;
        self.due = None;
        if ytdlp::is_link(&self.link) {
            self.known = Known::Looking;
            self.due = Some(Instant::now() + PAUSE);
        }
    }

    /// Hear how the work goes on. Gives a file that has arrived.
    pub fn poll(&mut self, ctx: &Context) -> Option<PathBuf> {
        if let Some(due) = self.due {
            let now = Instant::now();
            if now < due {
                ctx.request_repaint_after(due - now);
            } else {
                self.due = None;
                let link = self.link.trim().to_owned();
                self.lookup = Some(ytdlp::look_up(link, self.cookies(), ctx));
            }
        }
        while let Some(news) = self.lookup.as_ref().and_then(Task::next) {
            match news {
                News::Info(Ok(info)) => self.known = Known::Video(info),
                News::Info(Err(error)) => self.known = Known::Failed(error),
                News::Picture(image) => {
                    let options = egui::TextureOptions::LINEAR;
                    self.picture = Some(ctx.load_texture("download picture", image, options));
                }
                _ => {}
            }
        }
        while let Some(news) = self.work.as_ref().and_then(Task::next) {
            match news {
                News::Stage(Stage::Loading(part, text)) => {
                    self.part = part;
                    self.status = Some((text, TEXT));
                }
                News::Stage(Stage::Joining) => {
                    self.part = 0.99;
                    self.status = Some((tr("영상과 소리를 합치는 중…").into(), TEXT));
                }
                News::Log(line) => {
                    if self.log.len() == LOG_LINES {
                        self.log.remove(0);
                    }
                    self.log.push(line);
                }
                News::Done(result) => {
                    self.work = None;
                    match result {
                        Ok(file) => {
                            self.part = 1.0;
                            self.status = Some((tr("프로젝트에 추가하는 중…").into(), TEXT));
                            self.added = Some(file.clone());
                            return Some(file);
                        }
                        Err(error) => self.status = Some((format!("{error}."), ROSE)),
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The file whose import is awaited.
    pub fn awaited(&self) -> Option<&Path> {
        self.added.as_deref()
    }

    pub fn imported(&mut self, error: Option<&str>) {
        let Some(file) = self.added.take() else {
            return;
        };
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        self.status = Some(match error {
            None => (say("추가했습니다: {}", &[&name]), accent()),
            Some(error) => (
                say("받았지만 프로젝트에 추가하지 못했습니다. {}", &[&error]),
                ROSE,
            ),
        });
    }

    fn start(&mut self, ctx: &Context) {
        let folder = PathBuf::from(self.folder.trim());
        if !folder.is_absolute() {
            self.status = Some((tr("저장할 폴더를 선택하세요.").into(), ROSE));
            return;
        }
        if let Some(file) = folder_file() {
            let _ = write_file(&file, self.folder.trim().as_bytes());
        }
        self.log.clear();
        self.part = 0.0;
        self.status = Some((tr("준비하는 중…").into(), TEXT));
        let order = Order {
            link: self.link.trim().into(),
            kind: self.kind,
            height: self.height,
            cookies: self.cookies(),
            folder,
        };
        self.work = Some(ytdlp::download(order, ctx));
    }

    fn cancel(&mut self) {
        self.work = None;
        let text = tr("취소했습니다. 다시 다운로드하면 이어서 받습니다.");
        self.status = Some((text.into(), MUTED));
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        let modal = dialog::show(ctx, "video downloader", WIDTH, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            dialog::title(ui, tr("동영상 다운로드"));
            ui.add_space(4.0);
            if self.is_busy() {
                self.card(ui);
                ui.add_space(18.0);
                return self.working(ui);
            }
            self.link_field(ui);
            if matches!(self.known, Known::Nothing) {
                ui.add_space(11.0);
                let text = if self.link.trim().is_empty() {
                    tr("링크를 넣으면 영상을 받아 프로젝트에 추가합니다.")
                } else {
                    tr("https://로 시작하는 영상 링크를 넣어 주세요.")
                };
                dialog::text(ui, text, MUTED);
            } else {
                ui.add_space(12.0);
                self.card(ui);
                ui.add_space(8.0);
                self.options(ui);
            }
            self.outcome(ui);
            self.actions(ui)
        });
        if modal.inner || modal.should_close() && !self.is_busy() {
            self.open = false;
        }
    }

    fn link_field(&mut self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        fill(ui.painter(), rect, 7, SELECTED);
        let icon = include_str!("../assets/link.svg");
        let at = rect.left_center() + vec2(20.0, 0.0);
        paint_svg(ui.ctx(), ui.painter(), at, icon, 20.0, MUTED);

        let empty = self.link.is_empty();
        let name = if empty {
            tr("붙여넣기")
        } else {
            tr("지우기")
        };
        let button = Rect::from_min_max(pos2(rect.right() - 72.0, rect.top()), rect.max);
        let clicked = quiet_button(ui, button, name, Align2::CENTER_CENTER).clicked();

        let field =
            Rect::from_min_max(rect.min + vec2(40.0, 11.5), pos2(button.left(), rect.max.y));
        let edit = egui::TextEdit::singleline(&mut self.link)
            .id_salt("video link")
            .frame(false)
            .margin(egui::Margin::ZERO)
            .desired_width(field.width())
            .font(FontId::proportional(13.5))
            .hint_text(RichText::new(tr("YouTube, bilibili 등의 영상 링크")).color(MUTED))
            .char_limit(4096);
        let builder = egui::UiBuilder::new().max_rect(field);
        let response = ui.new_child(builder).add(edit);
        let edge = if response.has_focus() {
            accent().gamma_multiply(0.75)
        } else {
            BORDER
        };
        outline(ui.painter(), rect, 7, edge);
        if clicked && empty {
            response.request_focus();
            let paste = egui::ViewportCommand::RequestPaste;
            ui.ctx().send_viewport_cmd(paste);
        } else if clicked {
            self.link.clear();
            self.status = None;
            response.request_focus();
        }
        if std::mem::take(&mut self.focus) {
            response.request_focus();
        }
        let again = response.lost_focus()
            && ui.input(|input| input.key_pressed(egui::Key::Enter))
            && matches!(self.known, Known::Failed(_));
        if response.changed() || again || clicked && !empty {
            self.link_changed();
        }
    }

    /// The video as it will arrive: its picture, its name, and what it is like.
    fn card(&mut self, ui: &mut Ui) {
        let size = vec2(ui.available_width(), PICTURE.y);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let frame = Rect::from_min_size(rect.min, PICTURE);
        let painter = ui.painter().clone();
        fill(&painter, frame, 6, SELECTED);
        if let Some(picture) = &self.picture {
            let size = picture.size_vec2();
            // Fill the frame, and leave out what sticks out.
            let scale = (frame.width() / size.x).max(frame.height() / size.y);
            let part = frame.size() / (size * scale);
            let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
            egui::Image::from_texture((picture.id(), frame.size()))
                .uv(uv)
                .corner_radius(6)
                .paint_at(ui, frame);
        } else if matches!(self.known, Known::Looking) {
            egui::Spinner::new()
                .size(20.0)
                .color(MUTED)
                .paint_at(ui, Rect::from_center_size(frame.center(), vec2(20.0, 20.0)));
        } else {
            let icon = include_str!("../assets/link.svg");
            paint_svg(ui.ctx(), &painter, frame.center(), icon, 22.0, MUTED);
        }

        let (title, by, details, ink) = match &self.known {
            Known::Video(info) => (&*info.title, &*info.by, &*info.details, MUTED),
            Known::Failed(error) => (tr("영상 정보를 불러올 수 없음"), "", error.as_str(), ROSE),
            Known::Looking => (tr("영상을 확인하는 중…"), "", "", MUTED),
            Known::Nothing => ("", "", "", MUTED),
        };
        if let Known::Video(info) = &self.known
            && !info.length.is_empty()
        {
            let font = FontId::proportional(11.0);
            let text = painter.layout_no_wrap(info.length.clone(), font, STRONG);
            let size = text.size() + vec2(10.0, 4.0);
            let plate = Rect::from_min_size(frame.max - size - vec2(5.0, 5.0), size);
            fill(&painter, plate, 4, Color32::from_black_alpha(190));
            painter.galley(plate.min + vec2(5.0, 2.0), text, STRONG);
        }
        let left = frame.right() + 14.0;
        let paragraph = |text: &str, size: f32, color: Color32, rows: usize| {
            let mut job = egui::text::LayoutJob::simple(
                text.to_owned(),
                FontId::proportional(size),
                color,
                rect.right() - left,
            );
            job.wrap.max_rows = rows;
            painter.layout_job(job)
        };
        let rows = if by.is_empty() { 1 } else { 2 };
        let texts = [
            paragraph(title, 14.0, STRONG, rows),
            paragraph(by, 12.0, MUTED, 1),
            paragraph(details, 12.0, ink, if by.is_empty() { 3 } else { 1 }),
        ];
        let shown = texts.iter().filter(|text| !text.text().is_empty());
        let height: f32 = shown.clone().map(|text| text.size().y + 5.0).sum::<f32>() - 5.0;
        let mut y = rect.center().y - height / 2.0;
        for text in shown {
            painter.galley(pos2(left, y), text.clone(), STRONG);
            y += text.size().y + 5.0;
        }
    }

    fn options(&mut self, ui: &mut Ui) {
        option(ui, tr("형식"), |ui| {
            let kinds = [
                (Kind::Both, tr("영상+소리")),
                (Kind::Video, tr("영상만")),
                (Kind::Audio, tr("소리만")),
            ];
            controls::segments(ui, &mut self.kind, &kinds);
        });
        if self.kind != Kind::Audio {
            rule(ui);
            option(ui, tr("화질"), |ui| self.quality(ui));
        }
        rule(ui);
        let folder = PathBuf::from(self.folder.trim());
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        let name = name.to_string_lossy().into_owned();
        if option(ui, tr("저장 위치"), |ui| value(ui, &name, Mark::Folder))
            .on_hover_text(&self.folder)
            .clicked()
        {
            let picker = crate::media::file_dialog().set_title(tr("영상을 저장할 폴더"));
            if let Some(folder) = picker.set_directory(folder).pick_folder() {
                self.folder = folder.to_string_lossy().into_owned();
            }
        }
        rule(ui);
        let cookies = self.cookies();
        let name = cookies.as_deref().and_then(Path::file_name);
        let name = name.map(|name| name.to_string_lossy().into_owned());
        let hint = tr(
            "로그인해야 볼 수 있는 영상에만 필요합니다. 브라우저에서 내보낸 cookies.txt를 고르세요.",
        );
        let mark = if name.is_some() {
            Mark::Remove
        } else {
            Mark::None
        };
        if option(ui, tr("로그인 쿠키"), |ui| {
            value(ui, name.as_deref().unwrap_or(tr("사용 안 함")), mark)
        })
        .on_hover_text(hint)
        .clicked()
        {
            if name.is_some() {
                self.cookies.clear();
                self.link_changed();
            } else if let Some(file) = crate::media::file_dialog()
                .set_title(tr("쿠키 파일"))
                .add_filter(tr("쿠키"), &["txt"])
                .add_filter(tr("모든 파일"), &["*"])
                .pick_file()
            {
                self.cookies = file.to_string_lossy().into_owned();
                self.link_changed();
            }
        }
    }

    fn quality(&mut self, ui: &mut Ui) {
        let heights = match &self.known {
            Known::Video(info) => &info.heights[..],
            _ => &[],
        };
        let name = |height: u32| match height {
            0 => tr("자동 (최고 화질)").into(),
            height => format!("{height}p"),
        };
        if heights.is_empty() {
            let font = FontId::proportional(13.0);
            let status = if matches!(self.known, Known::Looking) {
                tr("해상도 확인 중…")
            } else {
                tr("자동 (해상도 정보 없음)")
            };
            let text = RichText::new(status).font(font).color(MUTED);
            ui.label(text);
            return;
        }
        let id = ui.id().with("quality");
        let response = value(ui, &name(self.height), Mark::More);
        if response.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(id));
        }
        ui.scope(|ui| {
            dialog::popup(ui);
            ui.spacing_mut().menu_margin = egui::Margin::same(6);
            let side = if ui.ctx().screen_rect().bottom() - response.rect.bottom() >= 210.0 {
                egui::AboveOrBelow::Below
            } else {
                egui::AboveOrBelow::Above
            };
            let close = egui::PopupCloseBehavior::CloseOnClickOutside;
            egui::popup_above_or_below_widget(ui, id, &response, side, close, |ui| {
                ui.set_width(response.rect.width() - 14.0);
                egui::ScrollArea::vertical()
                    .max_height(192.0)
                    .show(ui, |ui| {
                        for height in [0].into_iter().chain(heights.iter().copied()) {
                            let (rect, row) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 27.0),
                                Sense::click(),
                            );
                            let on = height == self.height;
                            row.widget_info(|| {
                                let kind = egui::WidgetType::SelectableLabel;
                                egui::WidgetInfo::selected(kind, true, on, name(height))
                            });
                            if on || row.hovered() || row.has_focus() {
                                fill(
                                    ui.painter(),
                                    rect,
                                    5,
                                    if on { accent_fill() } else { SELECTED },
                                );
                            }
                            let at = rect.left_center() + vec2(10.0, 0.0);
                            label(ui.painter(), at, name(height), 12.5, TEXT);
                            if on {
                                ui.painter().circle_filled(
                                    rect.right_center() - vec2(11.0, 0.0),
                                    2.5,
                                    accent(),
                                );
                            }
                            if row.clicked() {
                                self.height = height;
                                ui.memory_mut(|memory| memory.close_popup());
                            }
                        }
                    });
            });
        });
    }

    /// How the last download ended.
    fn outcome(&mut self, ui: &mut Ui) {
        let Some((text, ink)) = &self.status else {
            return;
        };
        ui.add_space(12.0);
        ui.label(RichText::new(text).size(12.5).color(*ink));
        if *ink == ROSE {
            self.record(ui);
        }
    }

    /// What yt-dlp said, for somebody who wants to know what went wrong.
    fn record(&mut self, ui: &mut Ui) {
        if self.log.is_empty() {
            return;
        }
        ui.add_space(5.0);
        let (rect, _) = ui.allocate_exact_size(vec2(62.0, 20.0), Sense::hover());
        let name = if self.show_log {
            tr("기록 닫기")
        } else {
            tr("기록 보기")
        };
        if quiet_button(ui, rect, name, Align2::LEFT_CENTER).clicked() {
            self.show_log = !self.show_log;
        }
        if !self.show_log {
            return;
        }
        ui.add_space(5.0);
        let frame = egui::Frame::new().fill(SELECTED).corner_radius(6);
        frame.inner_margin(9).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("download log")
                .max_height(72.0)
                .auto_shrink([false, true])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.log {
                        ui.label(RichText::new(line).size(11.0).color(MUTED));
                    }
                });
        });
    }

    fn actions(&mut self, ui: &mut Ui) -> bool {
        dialog::buttons(ui, |ui| {
            let ready = ytdlp::is_link(&self.link) && !matches!(self.known, Known::Looking);
            let start = |ui: &mut Ui| {
                dialog::button(ui, tr("다운로드"), 92.0, dialog::Kind::Primary).clicked()
            };
            if ui.add_enabled_ui(ready, start).inner {
                self.start(ui.ctx());
            }
            dialog::button(ui, tr("닫기"), 62.0, dialog::Kind::Plain).clicked()
        })
    }

    /// Only what matters while the video is on its way.
    fn working(&mut self, ui: &mut Ui) -> bool {
        let part = self.part.clamp(0.0, 1.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        let painter = ui.painter();
        if let Some((text, ink)) = &self.status {
            label(painter, row.left_center(), text, 12.5, *ink);
        }
        painter.text(
            row.right_center(),
            Align2::RIGHT_CENTER,
            format!("{:.0}%", part * 100.0),
            FontId::proportional(12.5),
            STRONG,
        );
        ui.add_space(8.0);
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
        // The news come in steps, the bar moves on in between.
        let id = ui.id().with("progress");
        let time = ui.style().animation_time * 2.0;
        let shown = ui.ctx().animate_value_with_time(id, part, time);
        controls::track(ui.painter(), bar, shown);
        let cancel =
            |ui: &mut Ui| dialog::button(ui, tr("취소"), 62.0, dialog::Kind::Plain).clicked();
        if dialog::buttons(ui, cancel) {
            self.cancel();
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    None,
    Folder,
    More,
    Remove,
}

/// A name on the left, and what is chosen for it on the right.
fn option<R>(ui: &mut Ui, name: &str, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    label(ui.painter(), row.left_center(), name, 13.0, MUTED);
    let room = Rect::from_min_max(pos2(row.left() + 100.0, row.top()), row.max);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    let builder = egui::UiBuilder::new().id_salt(name).max_rect(room);
    ui.scope_builder(builder.layout(layout), contents).inner
}

fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    line(
        ui.painter(),
        rect.left_center(),
        rect.right_center(),
        SELECTED,
    );
}

/// A chosen value that can be clicked to choose another one.
fn value(ui: &mut Ui, text: &str, mark: Mark) -> egui::Response {
    let ink = if mark == Mark::None { MUTED } else { TEXT };
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(13.0), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(ui.available_width() - 44.0);
    let galley = ui.painter().layout_job(job);
    let room = if mark == Mark::None { 0.0 } else { 23.0 };
    let width = galley.size().x + room + 20.0;
    let size = vec2(
        if mark == Mark::More {
            width.max(154.0)
        } else {
            width
        },
        28.0,
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), text));
    let painter = ui.painter();
    let lit = response.hovered() || response.has_focus();
    if lit || mark != Mark::None {
        fill(painter, rect, 6, SELECTED);
    }
    if mark == Mark::More && lit {
        outline(painter, rect, 6, accent());
    }
    let at = pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0);
    painter.galley(at, galley, ink);
    let at = pos2(rect.right() - 16.0, rect.center().y);
    let stroke = egui::Stroke::new(1.4_f32, MUTED);
    match mark {
        Mark::None => {}
        Mark::Folder => {
            let icon = include_str!("../assets/folder.svg");
            paint_svg(ui.ctx(), painter, at, icon, 14.0, MUTED);
        }
        Mark::More => {
            let points = [(-4.0, -2.0), (0.0, 2.0), (4.0, -2.0)];
            let points = points.map(|(x, y)| at + vec2(x, y)).to_vec();
            painter.add(egui::Shape::line(points, stroke));
        }
        Mark::Remove => {
            for y in [-3.5, 3.5] {
                painter.line_segment([at - vec2(3.5, y), at + vec2(3.5, y)], stroke);
            }
        }
    }
    response
}

/// A button without a plate, for something small on the side.
fn quiet_button(ui: &mut Ui, rect: Rect, name: &str, align: Align2) -> egui::Response {
    let response = ui.interact(rect, ui.id().with(("quiet", name)), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name));
    let lit = response.hovered() || response.has_focus();
    let ink = if lit { STRONG } else { accent() };
    let at = align.pos_in_rect(&rect);
    let font = FontId::proportional(12.5);
    ui.painter().text(at, align, name, font, ink);
    response
}

#[cfg(test)]
impl Downloader {
    pub fn pretend(&mut self, link: &str, info: Result<serde_json::Value, String>) {
        self.link = link.into();
        self.known = match info {
            Ok(video) => Known::Video(ytdlp::read_info(&video).unwrap()),
            Err(error) => Known::Failed(error),
        };
    }

    pub fn pretend_work(&mut self, work: Task) {
        self.work = Some(work);
    }

    pub fn state(&self) -> (Kind, u32, &str) {
        let status = self.status.as_ref().map_or("", |(text, _)| text);
        (self.kind, self.height, status)
    }
}
