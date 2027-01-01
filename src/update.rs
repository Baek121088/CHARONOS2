//! Looks for new releases, and replaces the program with one when asked to.
use crate::lang::{say, tr};
use crate::{
    controls, dialog, net,
    visual::*,
    ytdlp::{self, TOOL},
};
use eframe::egui::{self, Color32, Context, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub const NAME: &str = "CHARONOS";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Where releases are published, each with a file from `is_ours`.
const REPOSITORY: &str = "Baek121088/CHARONOS2";
const PAUSE: Duration = Duration::from_secs(60 * 60);
const MAX_DOWNLOAD: usize = 512 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    size: usize,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Idle,
    Checking,
    Latest,
    Available(Release),
    Installing(Release),
    /// The new program is in place and only has to be started.
    Ready(Release),
    /// With the release if installing it failed.
    Failed(Option<Release>, String),
}

enum News {
    Checked(Result<Option<Release>, String>),
    Installed(Result<(), String>),
    Tool(Result<Option<(String, bool)>, String>),
}

/// How the downloader next to this program is doing.
#[derive(Default)]
enum Tool {
    #[default]
    Unknown,
    Checking,
    Known(String),
}

pub struct Updater {
    state: State,
    /// Nobody asked for the check that is running, so a failure is not worth telling.
    quiet: bool,
    popup: bool,
    automatic: bool,
    next: Instant,
    arrived: Arc<AtomicUsize>,
    send: mpsc::Sender<News>,
    news: mpsc::Receiver<News>,
    program: Option<PathBuf>,
    tool: Tool,
}

impl Updater {
    pub fn new(automatic: bool) -> Self {
        let (send, news) = mpsc::channel();
        let program = std::env::current_exe().ok();
        if automatic && let Some(old) = program.as_deref().map(old_program) {
            // The program this one replaced may still be closing.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                let _ = std::fs::remove_file(old);
            });
        }
        Self {
            state: State::Idle,
            quiet: true,
            popup: false,
            automatic,
            next: Instant::now() + Duration::from_secs(2),
            arrived: Arc::default(),
            send,
            news,
            program,
            tool: Tool::Unknown,
        }
    }

    pub fn set_automatic(&mut self, on: bool) {
        self.automatic = on && !cfg!(test);
    }

    fn is_busy(&self) -> bool {
        matches!(
            self.state,
            State::Checking | State::Installing(_) | State::Ready(_)
        )
    }

    pub fn check(&mut self, quiet: bool, ctx: &Context) {
        if self.is_busy() {
            self.quiet &= quiet;
            return;
        }
        self.update_tool(ctx);
        self.quiet = quiet;
        self.next = Instant::now() + PAUSE;
        if !quiet || !matches!(self.state, State::Available(_)) {
            self.state = State::Checking;
        }
        let (send, ctx) = (self.send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(News::Checked(latest()));
            ctx.request_repaint();
        });
    }

    /// The downloader is replaced without asking: old versions stop working after a while.
    fn update_tool(&mut self, ctx: &Context) {
        let Some(program) = self.program.clone() else {
            return;
        };
        if matches!(self.tool, Tool::Checking) || !program.with_file_name(TOOL).is_file() {
            return;
        }
        self.tool = Tool::Checking;
        let (send, ctx) = (self.send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(News::Tool(ytdlp::update(&program)));
            ctx.request_repaint();
        });
    }

    fn install(&mut self, release: Release, ctx: &Context) {
        let Some(program) = self.program.clone() else {
            return;
        };
        self.arrived.store(0, Ordering::Relaxed);
        self.state = State::Installing(release.clone());
        self.popup = true;
        let (send, ctx, arrived) = (self.send.clone(), ctx.clone(), self.arrived.clone());
        std::thread::spawn(move || {
            let result = net::get(&release.url, release.size.min(MAX_DOWNLOAD), |size| {
                arrived.store(size, Ordering::Relaxed);
            })
            .and_then(|package| replace(&program, &package, &release.sha256));
            let _ = send.send(News::Installed(result));
            ctx.request_repaint();
        });
    }

    /// Hear from the background. True when a new program waits to be started.
    pub fn poll(&mut self, ctx: &Context) -> bool {
        let mut ready = false;
        while let Ok(news) = self.news.try_recv() {
            let installing = matches!(self.state, State::Installing(_) | State::Ready(_));
            match news {
                // The button was faster than a check in the background.
                News::Checked(_) if installing => {}
                News::Checked(Ok(Some(release))) => {
                    self.popup |= self.quiet && later() != Some(release.version.clone());
                    self.state = State::Available(release);
                }
                News::Checked(Ok(None)) => {
                    self.popup = false;
                    self.state = State::Latest;
                }
                News::Checked(Err(error)) if !self.quiet => {
                    self.state = State::Failed(None, error);
                }
                News::Checked(Err(_)) => {
                    if self.state == State::Checking {
                        self.state = State::Idle;
                    }
                }
                News::Tool(result) => {
                    self.tool = match result {
                        Ok(None) => Tool::Unknown,
                        Ok(Some((version, new))) => {
                            let state = if new {
                                tr("업데이트했습니다")
                            } else {
                                tr("최신 버전")
                            };
                            Tool::Known(say("영상 다운로더 yt-dlp {}  ·  {}", &[&version, &state]))
                        }
                        Err(error) => {
                            Tool::Known(say("yt-dlp를 업데이트하지 못했습니다. {}.", &[&error]))
                        }
                    };
                }
                News::Installed(result) => {
                    let State::Installing(release) = self.state.clone() else {
                        continue;
                    };
                    self.state = match result {
                        Ok(()) => State::Ready(release),
                        Err(error) => State::Failed(Some(release), error),
                    };
                    self.popup = true;
                    ready = matches!(self.state, State::Ready(_));
                }
            }
        }
        if self.automatic {
            if Instant::now() >= self.next {
                self.check(true, ctx);
            }
            let wait = self.next.saturating_duration_since(Instant::now());
            ctx.request_repaint_after(wait.max(Duration::from_secs(1)));
        }
        ready
    }

    pub fn start_new(&self, project: Option<&Path>) -> std::io::Result<()> {
        if let (State::Ready(_), Some(program)) = (&self.state, &self.program) {
            std::process::Command::new(program).args(project).spawn()?;
        }
        Ok(())
    }

    fn release(&self) -> Option<&Release> {
        match &self.state {
            State::Available(release) | State::Installing(release) | State::Ready(release) => {
                Some(release)
            }
            State::Failed(release, _) => release.as_ref(),
            _ => None,
        }
    }

    /// A small button left of the window buttons, there only while there is something new.
    /// True when the new version should be started.
    pub fn show(&mut self, ui: &mut Ui, bar: Rect) -> bool {
        if self.release().is_none() {
            return false;
        }
        let rect = Rect::from_center_size(
            pos2(bar.right() - 132.0 - 83.0, bar.center().y),
            vec2(28.0, 26.0),
        );
        let button = ui
            .interact(rect, ui.id().with("update"), Sense::click())
            .on_hover_text(tr("새 업데이트"));
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("새 업데이트"))
        });
        let painter = ui.painter();
        if button.hovered() || button.has_focus() || self.popup {
            fill(painter, rect, 6, RAISED);
        }
        let center = rect.center();
        let ink = Stroke::new(1.6_f32, accent());
        let at = |x: f32, y: f32| center + vec2(x, y);
        painter.line_segment([at(0.0, -6.5), at(0.0, 2.5)], ink);
        for points in [
            vec![at(-3.6, -1.0), at(0.0, 2.7), at(3.6, -1.0)],
            vec![at(-6.0, 3.0), at(-6.0, 6.5), at(6.0, 6.5), at(6.0, 3.0)],
        ] {
            painter.add(egui::Shape::line(points, ink));
        }
        painter.circle(at(7.5, -7.0), 3.2, ROSE, Stroke::new(1.4_f32, WINDOW));
        if button.clicked() {
            self.popup = !self.popup;
        }
        self.popup && self.popup(ui.ctx(), pos2(rect.right() + 12.0, bar.bottom() + 6.0))
    }

    fn popup(&mut self, ctx: &Context, corner: egui::Pos2) -> bool {
        const WIDTH: f32 = 252.0;
        let Some(release) = self.release().cloned() else {
            return false;
        };
        let mut start = false;
        let frame = egui::Frame::new()
            .fill(RAISED)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(9)
            .inner_margin(egui::Margin::same(15))
            .shadow(egui::epaint::Shadow {
                offset: [0, 6],
                blur: 16,
                spread: 0,
                color: Color32::from_black_alpha(130),
            });
        egui::Area::new(egui::Id::new("update popup"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(corner)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let title = match self.state {
                        State::Installing(_) => tr("업데이트 설치 중"),
                        State::Ready(_) => tr("업데이트를 설치했습니다"),
                        State::Failed(..) => tr("업데이트하지 못했습니다"),
                        _ => tr("새 업데이트가 있습니다"),
                    };
                    ui.label(RichText::new(title).font(heavy(14.0)).color(STRONG));
                    let size = release.size as f32 / 1_048_576.0;
                    let detail = match &self.state {
                        State::Failed(_, error) => error.clone(),
                        State::Ready(_) => say("다시 시작하면 v{}이 열립니다", &[&release.version]),
                        _ => format!("{NAME} v{} · {size:.1} MB", release.version),
                    };
                    ui.label(RichText::new(detail).size(12.0).color(MUTED));
                    ui.add_space(8.0);
                    if matches!(self.state, State::Installing(_)) {
                        let arrived = self.arrived.load(Ordering::Relaxed) as f32;
                        progress(ui, arrived / release.size.max(1) as f32);
                        ctx.request_repaint_after(Duration::from_millis(60));
                        return;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (name, width) = match self.state {
                            State::Ready(_) => (tr("다시 시작"), 92.0),
                            State::Failed(..) => (tr("다시 시도"), 92.0),
                            _ => (tr("설치"), 78.0),
                        };
                        if dialog::button(ui, name, width, dialog::Kind::Primary).clicked() {
                            if matches!(self.state, State::Ready(_)) {
                                start = true;
                            } else {
                                self.install(release.clone(), ctx);
                            }
                        }
                        if dialog::button(ui, tr("나중에"), 72.0, dialog::Kind::Plain).clicked()
                        {
                            self.popup = false;
                            remember_later(&release.version);
                        }
                        if matches!(self.state, State::Failed(..))
                            && ui.link(RichText::new(tr("직접 받기")).size(12.0)).clicked()
                        {
                            let page = format!("https://github.com/{REPOSITORY}/releases");
                            ctx.open_url(egui::OpenUrl::new_tab(page));
                        }
                    });
                });
            });
        start
    }

    /// Returns whether it stays open.
    pub fn about(&mut self, ctx: &Context, icon: &egui::TextureHandle) -> bool {
        let modal = dialog::show(ctx, "about", 320.0, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 15.0;
                let (rect, _) = ui.allocate_exact_size(vec2(54.0, 54.0), Sense::hover());
                egui::Image::from_texture((icon.id(), rect.size()))
                    .corner_radius(15)
                    .paint_at(ui, rect);
                ui.vertical(|ui| {
                    ui.add_space(5.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(RichText::new(NAME).font(heavy(20.0)).color(STRONG));
                    let version = format!("v{VERSION}");
                    ui.label(RichText::new(version).size(13.5).color(MUTED));
                });
            });
            ui.add_space(14.0);
            let (text, color) = match &self.state {
                State::Idle => (
                    tr("새 버전이 나오면 창 위쪽에서 알려 드립니다.").into(),
                    MUTED,
                ),
                State::Checking => (tr("업데이트를 확인하는 중…").into(), MUTED),
                State::Latest => (tr("최신 버전입니다.").into(), accent()),
                State::Available(new) => (say("새 버전 v{}이 있습니다.", &[&new.version]), TEXT),
                State::Installing(new) => (say("v{}을 설치하는 중…", &[&new.version]), TEXT),
                State::Ready(new) => {
                    let text = say(
                        "v{}을 설치했습니다. 다시 시작하면 열립니다.",
                        &[&new.version],
                    );
                    (text, accent())
                }
                State::Failed(_, error) => (format!("{error}."), ROSE),
            };
            dialog::text(ui, text, color);
            let tool = match &self.tool {
                Tool::Unknown => "",
                Tool::Checking => tr("영상 다운로더 yt-dlp를 확인하는 중…"),
                Tool::Known(text) => text,
            };
            if !tool.is_empty() {
                ui.add_space(3.0);
                ui.label(RichText::new(tool).size(12.0).color(MUTED));
            }
            dialog::buttons(ui, |ui| {
                let kind = dialog::Kind::Primary;
                if let State::Available(release) = self.state.clone() {
                    if dialog::button(ui, tr("설치"), 78.0, kind).clicked() {
                        self.install(release, ctx);
                        return true;
                    }
                } else {
                    let asked = ui
                        .add_enabled_ui(!self.is_busy(), |ui| {
                            dialog::button(ui, tr("업데이트 확인"), 112.0, kind).clicked()
                        })
                        .inner;
                    if asked {
                        self.check(false, ctx);
                    }
                }
                dialog::button(ui, tr("닫기"), 62.0, dialog::Kind::Plain).clicked()
            })
        });
        !(modal.inner || modal.should_close())
    }
}

pub fn progress(ui: &mut Ui, part: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let bar = Rect::from_center_size(rect.center(), vec2(rect.width() - 44.0, 5.0));
    let bar = bar.translate(vec2(-22.0, 0.0));
    let painter = ui.painter();
    controls::track(painter, bar, part.clamp(0.0, 1.0));
    painter.text(
        rect.right_center(),
        egui::Align2::RIGHT_CENTER,
        format!("{:.0}%", part.clamp(0.0, 1.0) * 100.0),
        FontId::proportional(12.0),
        TEXT,
    );
}

/// The version that was put off, which doesn't open the popup by itself again.
fn later_file() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(motion_preferences()?.with_file_name("update-later"))
}

fn later() -> Option<String> {
    let version = std::fs::read_to_string(later_file()?).ok()?;
    Some(version.trim().to_owned())
}

fn remember_later(version: &str) {
    if let Some(file) = later_file() {
        let _ = write_file(&file, version.as_bytes());
    }
}

fn latest() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=30");
    let reply = net::get(&url, 8 << 20, |_| {})?;
    let list: Value =
        serde_json::from_slice(&reply).map_err(|_| tr("GitHub 응답을 읽을 수 없습니다"))?;
    Ok(newest(&list, VERSION))
}

/// The package this program is published as.
fn is_ours(file: &str) -> bool {
    let file = file.to_lowercase();
    (file.starts_with("charonos2") || file.starts_with("charonos-player"))
        && file.ends_with("windows-x64.zip")
}

/// The three numbers after the last "v": both `v1.2.0` and `charonos2-v1.2.0` work.
fn numbers(tag: &str) -> Option<[u32; 3]> {
    let tag = tag.rsplit(['v', 'V']).next()?;
    let mut parts = tag.split('.').map(|part| part.parse().ok());
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

fn newest(list: &Value, current: &str) -> Option<Release> {
    let current = numbers(current)?;
    let releases = list.as_array()?.iter();
    releases
        .filter(|release| release["draft"] == false && release["prerelease"] == false)
        .filter_map(|release| {
            let tag = release["tag_name"].as_str()?;
            let version = numbers(tag).filter(|version| *version > current)?;
            let home = format!("https://github.com/{REPOSITORY}/releases/download/");
            let file = release["assets"].as_array()?.iter().find(|file| {
                file["name"].as_str().is_some_and(is_ours)
                    && file["browser_download_url"]
                        .as_str()
                        .is_some_and(|url| url.starts_with(&home))
            })?;
            let sha256 = file["digest"].as_str()?.strip_prefix("sha256:")?;
            let [a, b, c] = version;
            let release = Release {
                version: format!("{a}.{b}.{c}"),
                url: file["browser_download_url"].as_str()?.into(),
                size: file["size"].as_u64()? as usize,
                sha256: sha256.to_lowercase(),
            };
            Some((version, release))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, release)| release)
}

fn old_program(program: &Path) -> PathBuf {
    program.with_extension("old")
}

pub fn sha256_of(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Check the package and put the program in it in the place of the running one.
fn replace(program: &Path, package: &[u8], sha256: &str) -> Result<(), String> {
    if sha256_of(package) != sha256 {
        return Err(tr("받은 파일이 게시된 파일과 다릅니다").into());
    }
    let mut files = unzip(package).ok_or(tr("업데이트 파일을 풀 수 없습니다"))?;
    let is_program = |name: &str, data: &[u8]| {
        let name = name.to_lowercase();
        name.ends_with(".exe") && name != TOOL && data.starts_with(b"MZ")
    };
    let index = files
        .iter()
        .position(|(name, data)| is_program(name, data))
        .ok_or(tr("업데이트 파일에 프로그램이 없습니다"))?;
    let (_, data) = files.swap_remove(index);
    let denied = |error: std::io::Error| say("프로그램 폴더에 쓸 수 없습니다: {}", &[&error]);
    let (new, old) = (program.with_extension("new"), old_program(program));
    std::fs::write(&new, data).map_err(denied)?;
    let _ = std::fs::remove_file(&old);
    // A running program can't be overwritten, but it can be renamed.
    let moved = std::fs::rename(program, &old).and_then(|()| {
        std::fs::rename(&new, program).inspect_err(|_| {
            let _ = std::fs::rename(&old, program);
        })
    });
    if let Err(error) = moved {
        let _ = std::fs::remove_file(&new);
        return Err(denied(error));
    }
    const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
    if let Some((_, notices)) = files.iter().find(|(name, _)| name == NOTICES) {
        let _ = std::fs::write(program.with_file_name(NOTICES), notices);
    }
    // The one that is there looks after its own updates, and may be newer than this one.
    let tool = program.with_file_name(TOOL);
    let packed = files.iter().find(|(name, _)| name == TOOL);
    if let Some((_, data)) = packed
        && data.starts_with(b"MZ")
        && !tool.exists()
    {
        let _ = std::fs::write(tool, data);
    }
    Ok(())
}

/// Files of a zip archive by name, without their folders.
pub fn unzip(zip: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let short = |at: usize| {
        let bytes = zip.get(at..at + 2)?.try_into().ok()?;
        Some(usize::from(u16::from_le_bytes(bytes)))
    };
    let long = |at: usize| {
        let bytes = zip.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(bytes) as usize)
    };
    let end = (0..=zip.len().checked_sub(22)?)
        .rev()
        .take(65_558)
        .find(|&at| long(at) == Some(0x0605_4b50))?;
    let mut at = long(end + 16)?;
    let mut files = Vec::new();
    for _ in 0..short(end + 10)? {
        if long(at)? != 0x0201_4b50 {
            return None;
        }
        let (method, packed, size) = (short(at + 10)?, long(at + 20)?, long(at + 24)?);
        let (name, extra, note) = (short(at + 28)?, short(at + 30)?, short(at + 32)?);
        let start = long(at + 42)?;
        let path = String::from_utf8_lossy(zip.get(at + 46..at + 46 + name)?).into_owned();
        at += 46 + name + extra + note;
        if path.ends_with('/') || size > MAX_DOWNLOAD {
            continue;
        }
        let start = start + 30 + short(start + 26)? + short(start + 28)?;
        let data = zip.get(start..start + packed)?;
        let data = match method {
            0 => data.to_vec(),
            8 => {
                let mut whole = Vec::new();
                let unpack = flate2::read::DeflateDecoder::new(data);
                unpack.take(size as u64 + 1).read_to_end(&mut whole).ok()?;
                whole
            }
            _ => return None,
        };
        if data.len() != size {
            return None;
        }
        let name = path.rsplit(['/', '\\']).next()?.to_owned();
        files.push((name, data));
    }
    Some(files)
}

/// The icon of the program, for the box about it.
pub fn icon(ctx: &Context) -> egui::TextureHandle {
    let icon = crate::app::app_icon();
    let size = [icon.width as usize, icon.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    let options = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
    ctx.load_texture("program icon", image, options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn release(tag: &str, file: &str) -> Value {
        let url = format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{file}");
        json!({"tag_name": tag, "draft": false, "prerelease": false, "assets": [
            {"name": file, "size": 5, "digest": "sha256:AB", "browser_download_url": url}
        ]})
    }

    #[test]
    fn only_newer_releases_of_this_program_count() {
        const ZIP: &str = "Charonos2-Windows-x64.zip";
        let other = release("v1.2.9", "CHARONOS-Setup-x64.exe");
        assert_eq!(newest(&json!([other.clone()]), "1.0.0"), None);
        let list = json!([
            other,
            release("v1.0.9", ZIP),
            release("charonos2-v1.0.10", ZIP),
            release("v1.0.0", ZIP),
        ]);
        let new = newest(&list, "1.0.0").unwrap();
        assert_eq!(
            (new.version.as_str(), new.sha256.as_str()),
            ("1.0.10", "ab")
        );
        assert_eq!(newest(&list, "1.0.10"), None);
        assert!(
            newest(
                &json!([release("v2.0.0", "Charonos-Player-Windows-x64.zip")]),
                "1.0.0"
            )
            .is_some()
        );

        let without = |key: &str, value: Value| {
            let mut release = release("v2.0.0", ZIP);
            if release.get(key).is_some() {
                release[key] = value;
            } else {
                release["assets"][0][key] = value;
            }
            newest(&json!([release]), "1.0.0")
        };
        assert_eq!(without("prerelease", json!(true)), None);
        assert_eq!(without("draft", json!(true)), None);
        assert_eq!(without("digest", Value::Null), None);
        assert_eq!(
            without(
                "browser_download_url",
                json!("https://github.com/evil/a.zip")
            ),
            None
        );
        assert_eq!(newest(&json!({"message": "rate limit"}), "1.0.0"), None);
    }

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut body, mut list) = (Vec::new(), Vec::new());
        for (name, data) in files {
            let mut pack = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
            pack.write_all(data).unwrap();
            let packed = pack.finish().unwrap();
            let start = body.len() as u32;
            let mut common = vec![20, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            common.extend((packed.len() as u32).to_le_bytes());
            common.extend((data.len() as u32).to_le_bytes());
            common.extend((name.len() as u16).to_le_bytes());
            common.extend([0, 0]);
            body.extend(0x0403_4b50_u32.to_le_bytes());
            body.extend(&common);
            body.extend(name.as_bytes());
            body.extend(packed);
            list.extend(0x0201_4b50_u32.to_le_bytes());
            list.extend([20, 0]);
            list.extend(&common);
            list.extend([0; 10]);
            list.extend(start.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let start = body.len() as u32;
        let count = (files.len() as u16).to_le_bytes();
        let size = (list.len() as u32).to_le_bytes();
        body.extend(list);
        body.extend(0x0605_4b50_u32.to_le_bytes());
        body.extend([0; 4]);
        body.extend(count);
        body.extend(count);
        body.extend(size);
        body.extend(start.to_le_bytes());
        body.extend([0, 0]);
        body
    }

    #[test]
    fn a_checked_package_replaces_the_program() {
        let folder = std::env::temp_dir().join(crate::project::new_id("charonos-update-"));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("Charonos-Player.exe");
        std::fs::write(&program, "MZ old").unwrap();
        let sum = |data: &[u8]| -> String {
            let digest = Sha256::digest(data);
            digest.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        let good = zip(&[
            ("yt-dlp.exe", b"MZ tool"),
            ("app/Charonos2.exe", b"MZ new"),
            ("THIRD-PARTY-NOTICES.txt", b"text"),
        ]);
        let read = |path: &Path| std::fs::read_to_string(path).unwrap();

        assert!(replace(&program, &good, &sum(b"other")).is_err());
        let empty = zip(&[("readme.txt", b"text")]);
        assert!(replace(&program, &empty, &sum(&empty)).is_err());
        // The downloader alone isn't the program.
        let tool = zip(&[("yt-dlp.exe", b"MZ tool")]);
        assert!(replace(&program, &tool, &sum(&tool)).is_err());
        let cut = &good[..good.len() - 9];
        assert!(replace(&program, cut, &sum(cut)).is_err());
        assert_eq!(read(&program), "MZ old");

        replace(&program, &good, &sum(&good)).unwrap();
        assert_eq!(read(&program), "MZ new");
        assert_eq!(read(&old_program(&program)), "MZ old");
        assert_eq!(read(&folder.join("THIRD-PARTY-NOTICES.txt")), "text");
        // A downloader that is there may have been updated since the package was made.
        let tool = folder.join("yt-dlp.exe");
        assert_eq!(read(&tool), "MZ tool");
        std::fs::write(&tool, "MZ newer").unwrap();
        replace(&program, &good, &sum(&good)).unwrap();
        assert_eq!(read(&tool), "MZ newer");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_running_program_is_replaced_and_the_new_one_starts() {
        let system = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap());
        let folder = std::env::temp_dir().join(crate::project::new_id("charonos-running-"));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("Charonos-Player.exe");
        std::fs::copy(system.join("System32/ping.exe"), &program).unwrap();
        let quiet = std::process::Stdio::null;
        let mut running = std::process::Command::new(&program)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(quiet())
            .spawn()
            .unwrap();
        let new = std::fs::read(system.join("System32/where.exe")).unwrap();
        let package = zip(&[("Charonos-Player.exe", &new)]);
        let digest = Sha256::digest(&package);
        let sum: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let replaced = replace(&program, &package, &sum);
        let alive = running.try_wait().unwrap().is_none();
        running.kill().unwrap();
        running.wait().unwrap();
        replaced.unwrap();
        assert!(alive);
        assert_eq!(std::fs::read(&program).unwrap(), new);
        let mut started = std::process::Command::new(&program);
        assert!(started.arg("/?").stdout(quiet()).status().is_ok());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn news_from_the_background_reach_the_right_state() {
        let ctx = Context::default();
        let mut updater = Updater::new(false);
        let release = Release {
            version: "1.0.1".into(),
            url: String::new(),
            size: 1,
            sha256: String::new(),
        };
        let found = || News::Checked(Ok(Some(release.clone())));
        updater
            .send
            .send(News::Checked(Err("offline".into())))
            .unwrap();
        assert!(!updater.poll(&ctx));
        assert_eq!(updater.state, State::Idle, "nobody asked");
        updater.send.send(found()).unwrap();
        updater.poll(&ctx);
        assert!(updater.popup && updater.state == State::Available(release.clone()));

        updater.state = State::Installing(release.clone());
        updater.send.send(found()).unwrap();
        updater.poll(&ctx);
        assert_eq!(updater.state, State::Installing(release.clone()));
        updater.send.send(News::Installed(Ok(()))).unwrap();
        assert!(updater.poll(&ctx));
        assert_eq!(updater.state, State::Ready(release));
    }

    /// Asks the real server, but changes nothing there.
    #[test]
    #[ignore = "needs the internet"]
    fn the_real_server_answers() {
        println!("{:?}", latest());
        // A small file of the older program, which is public.
        let url = "https://github.com/Baek121088/CHARONOS/releases/download/v1.2.9/SHA256SUMS.txt";
        let sums = net::get(url, 1 << 20, |_| {}).unwrap();
        assert!(sums.len() > 64, "a redirected download");
    }
}
