//! The first screen: open something, start fresh, or pick a recent project.
use crate::lang::{say, tr};
use crate::{
    library::{self, Icon, View},
    media,
    project::Project,
    visual::*,
};
use eframe::egui::{
    self, Align2, Color32, ColorImage, Context, FontId, Painter, Pos2, Rect, Response, Sense,
    TextureHandle, Ui, pos2, vec2,
};
use serde_json::{Value, json};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: usize = 24;
const SIDE: f32 = 264.0;
const CARD: f32 = 240.0;
const GAP: f32 = 18.0;

pub enum Choice {
    Open,
    New,
    Download,
    Project(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
struct Recent {
    path: PathBuf,
    /// Seconds since 1970.
    opened: u64,
    videos: usize,
}

/// Where the list is kept. Tests never touch the real one.
pub fn recent_file() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(motion_preferences()?.with_file_name("recent-projects.json"))
}

/// The project that was used last.
pub fn latest(file: &Path) -> Option<PathBuf> {
    let list = read(file).into_iter();
    let newest = list.max_by_key(|recent| recent.opened)?;
    newest.path.is_file().then_some(newest.path)
}

fn read(file: &Path) -> Vec<Recent> {
    let list = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let entry = |item: &Value| {
        Some(Recent {
            path: item["path"].as_str()?.into(),
            opened: item["opened"].as_u64()?,
            videos: item["videos"].as_u64()? as usize,
        })
    };
    let list = list.as_ref().and_then(Value::as_array);
    list.into_iter().flatten().filter_map(entry).collect()
}

fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0, |time| time.as_secs())
}

/// Put a project at the front of the list.
pub fn remember(file: &Path, project: &Path, videos: usize) -> std::io::Result<()> {
    let path = std::path::absolute(project)?;
    let mut list = read(file);
    list.retain(|recent| !same(&recent.path, &path));
    list.insert(
        0,
        Recent {
            path,
            opened: now(),
            videos,
        },
    );
    for old in list.drain(LIMIT.min(list.len())..) {
        let _ = std::fs::remove_file(picture_file(file, &old.path));
    }
    let list: Vec<_> = list
        .iter()
        .map(|recent| {
            json!({
                "path": recent.path.to_string_lossy(),
                "opened": recent.opened,
                "videos": recent.videos,
            })
        })
        .collect();
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temp = file.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temp, serde_json::to_vec_pretty(&list)?)?;
    std::fs::rename(temp, file)
}

fn picture_file(file: &Path, project: &Path) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    project.to_string_lossy().to_lowercase().hash(&mut hasher);
    let name = format!("{:016x}.png", hasher.finish());
    file.with_file_name("recent-pictures").join(name)
}

fn saved_picture(file: &Path) -> Option<ColorImage> {
    let image = image::open(file).ok()?.into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
}

/// Take a picture out of the first video that can be read, and keep it for next time.
fn new_picture(project: &Path, file: &Path) -> Option<ColorImage> {
    let inputs = Project::load(project).ok()?.inputs();
    let image = inputs
        .into_iter()
        .take(4)
        .find_map(|input| media::cover(input).ok())?;
    let pixels: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
    let temp = file.with_extension(format!("{}.png", std::process::id()));
    let (width, height) = (image.width() as u32, image.height() as u32);
    let _ = std::fs::create_dir_all(file.parent()?);
    if image::save_buffer(&temp, &pixels, width, height, image::ColorType::Rgba8).is_ok() {
        let _ = std::fs::rename(temp, file);
    }
    Some(image)
}

fn is_stale(project: &Path, picture: &Path) -> bool {
    let time = |path: &Path| path.metadata().and_then(|data| data.modified()).ok();
    time(picture).is_none_or(|made| time(project).is_some_and(|saved| saved > made))
}

enum News {
    Missing(usize),
    Picture(usize, ColorImage),
}

/// Look at the files away from the screen: a drive may be slow, a video may be large.
fn look(file: PathBuf, list: Vec<Recent>, send: mpsc::Sender<News>, ctx: Context) {
    let tell = |news| {
        let heard = send.send(news).is_ok();
        ctx.request_repaint();
        heard
    };
    let mut stale = Vec::new();
    for (index, recent) in list.iter().enumerate() {
        let picture = picture_file(&file, &recent.path);
        let news = if !recent.path.is_file() {
            Some(News::Missing(index))
        } else {
            if is_stale(&recent.path, &picture) {
                stale.push(index);
            }
            saved_picture(&picture).map(|image| News::Picture(index, image))
        };
        if news.is_some_and(|news| !tell(news)) {
            return;
        }
    }
    for index in stale {
        let path = &list[index].path;
        if let Some(image) = new_picture(path, &picture_file(&file, path))
            && !tell(News::Picture(index, image))
        {
            return;
        }
    }
}

struct Card {
    recent: Recent,
    picture: Option<TextureHandle>,
    missing: bool,
}

pub struct Home {
    cards: Vec<Card>,
    news: Option<mpsc::Receiver<News>>,
    view: View,
}

impl Home {
    pub fn new(file: Option<PathBuf>, ctx: &Context) -> Self {
        let list = file.as_deref().map(read).unwrap_or_default();
        let news = file.filter(|_| !list.is_empty()).map(|file| {
            let (send, news) = mpsc::channel();
            let (list, ctx) = (list.clone(), ctx.clone());
            std::thread::spawn(move || look(file, list, send, ctx));
            news
        });
        let card = |recent| Card {
            recent,
            picture: None,
            missing: false,
        };
        Self {
            cards: list.into_iter().map(card).collect(),
            news,
            view: View::Grid,
        }
    }

    /// Pictures are still on their way.
    pub fn is_busy(&self) -> bool {
        self.news.is_some()
    }

    fn listen(&mut self, ctx: &Context) {
        while let Some(news) = &self.news {
            match news.try_recv() {
                Ok(News::Missing(index)) => self.cards[index].missing = true,
                Ok(News::Picture(index, image)) => {
                    let name = format!("recent-{index}");
                    let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
                    self.cards[index].picture = Some(texture);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => self.news = None,
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, area: Rect, error: Option<&str>) -> Option<Choice> {
        self.listen(ui.ctx());
        let mut choice = None;
        let painter = ui.painter().clone();
        let side = Rect::from_min_size(area.min, vec2(SIDE, area.height()));
        fill(&painter, side, 0, PANEL);
        line(&painter, side.right_top(), side.right_bottom(), BORDER);
        let heading = area.top() + 39.0;
        label(
            &painter,
            pos2(side.left() + 24.0, heading),
            tr("시작하기"),
            20.0,
            STRONG,
        );
        for (index, (name, icon)) in [
            (tr("열기"), include_str!("../assets/folder.svg")),
            (
                tr("새 프로젝트"),
                include_str!("../assets/deck/file-plus-corner.svg"),
            ),
            (
                tr("동영상 다운로드"),
                include_str!("../assets/download.svg"),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = inset(
                side,
                (22.0, 69.0 + index as f32 * 53.0),
                (SIDE - 44.0, 44.0),
            );
            if start_button(ui, rect, name, icon).clicked() {
                choice = Some(match index {
                    0 => Choice::Open,
                    1 => Choice::New,
                    _ => Choice::Download,
                });
            }
        }
        let notes = Rect::from_min_max(
            pos2(side.left() + 24.0, side.top() + 242.0),
            pos2(side.right() - 24.0, side.bottom() - 20.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(notes), |ui| {
            let small = |text: &str, color| egui::RichText::new(text).size(12.0).color(color);
            ui.label(small(
                tr("영상이나 프로젝트 파일을 창에 끌어다 놓아도 됩니다."),
                MUTED,
            ));
            if let Some(error) = error {
                ui.add_space(12.0);
                ui.label(small(error, ROSE));
            }
        });

        let right = Rect::from_min_max(pos2(side.right() + 28.0, area.top()), area.max);
        label(
            &painter,
            pos2(right.left(), heading),
            tr("최근 프로젝트"),
            20.0,
            STRONG,
        );
        for (index, (view, icon, label)) in [
            (View::List, Icon::List, tr("최근 프로젝트 목록으로 보기")),
            (View::Grid, Icon::Grid, tr("최근 프로젝트 그리드로 보기")),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = Rect::from_min_size(
                pos2(right.right() - 89.0 + index as f32 * 33.0, heading - 14.0),
                vec2(28.0, 28.0),
            );
            if library::icon_button(ui, rect, icon, label, self.view == view).clicked() {
                self.view = view;
            }
        }
        let body = Rect::from_min_max(pos2(right.left(), area.top() + 69.0), right.max);
        let cards: Vec<_> = self.cards.iter().filter(|card| !card.missing).collect();
        if cards.is_empty() {
            let middle = body.center() - vec2(14.0, 34.0);
            let icon = include_str!("../assets/folder.svg");
            library::paint_svg(ui.ctx(), &painter, middle, icon, 38.0, MUTED);
            for (text, y, size, color) in [
                (tr("아직 최근 프로젝트가 없습니다"), 41.0, 15.0, TEXT),
                (
                    tr("프로젝트를 저장하거나 열면 여기에 나타납니다."),
                    65.0,
                    12.0,
                    MUTED,
                ),
            ] {
                let font = FontId::proportional(size);
                painter.text(
                    middle + vec2(0.0, y),
                    Align2::CENTER_CENTER,
                    text,
                    font,
                    color,
                );
            }
            return choice;
        }
        let time = now();
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            ui.set_clip_rect(body.expand2(vec2(8.0, 0.0)).intersect(area));
            egui::ScrollArea::vertical()
                .id_salt(match self.view {
                    View::Grid => "recent grid",
                    View::List => "recent list",
                })
                .auto_shrink(false)
                .show(ui, |ui| {
                    let room = body.width() - 28.0;
                    if self.view == View::List {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        for card in &cards {
                            if card.row(ui, room, time).clicked() {
                                choice = Some(Choice::Project(card.recent.path.clone()));
                            }
                        }
                        return;
                    }
                    let columns = ((room + GAP) / (CARD + GAP)).floor().max(1.0);
                    let width = (room + GAP) / columns - GAP;
                    let size = vec2(width, width * 9.0 / 16.0 + 52.0);
                    ui.spacing_mut().item_spacing = vec2(GAP, GAP);
                    for row in cards.chunks(columns as usize) {
                        ui.horizontal(|ui| {
                            for card in row {
                                if card.show(ui, size, time).clicked() {
                                    choice = Some(Choice::Project(card.recent.path.clone()));
                                }
                            }
                        });
                    }
                    ui.add_space(8.0);
                });
        });
        choice
    }
}

fn start_button(ui: &mut Ui, rect: Rect, name: &str, icon: &'static str) -> Response {
    let response = ui.interact(rect, ui.id().with(("start", name)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let lit = response.hovered() || response.has_focus();
    let painter = ui.painter();
    fill(painter, rect, 7, if lit { SELECTED } else { RAISED });
    outline(painter, rect, 7, if lit { accent() } else { BORDER });
    let left = rect.left_center();
    library::paint_svg(
        ui.ctx(),
        painter,
        left + vec2(24.0, 0.0),
        icon,
        18.0,
        accent(),
    );
    label(painter, left + vec2(45.0, 0.0), name, 14.0, STRONG);
    response
}

impl Card {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        let path = &self.recent.path;
        path.file_stem()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
    }

    fn detail(&self, now: u64) -> String {
        let time = ago(now.saturating_sub(self.recent.opened));
        self.recent.path.parent().map_or(time.clone(), |folder| {
            format!("{time} · {}", media::file_name(folder))
        })
    }

    fn thumbnail(&self, ui: &Ui, frame: Rect, radius: u8) {
        let painter = ui.painter();
        fill(painter, frame, radius, SELECTED);
        if let Some(picture) = &self.picture {
            let (image, size) = (picture.size_vec2(), frame.size());
            let scale = (size.x / image.x).min(size.y / image.y);
            egui::Image::from_texture((picture.id(), image))
                .corner_radius(radius)
                .paint_at(ui, Rect::from_center_size(frame.center(), image * scale));
        } else {
            let icon = include_str!("../assets/folder.svg");
            library::paint_svg(
                ui.ctx(),
                painter,
                frame.center(),
                icon,
                (frame.height() * 0.52).min(34.0),
                MUTED,
            );
        }
    }

    fn row(&self, ui: &mut Ui, width: f32, now: u64) -> Response {
        let (rect, response) = ui.allocate_exact_size(vec2(width, 56.0), Sense::click());
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let name = self.name();
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.as_ref())
        });
        let painter = ui.painter();
        let lit = response.hovered() || response.has_focus();
        fill(painter, rect, 6, if lit { RAISED } else { PANEL });
        outline(painter, rect, 6, if lit { accent() } else { BORDER });
        let frame = inset(rect, (8.0, 8.0), (72.0, 40.0));
        self.thumbnail(ui, frame, 4);
        let x = frame.right() + 13.0;
        let center = rect.center().y;
        let count = say("영상 {}개", &[&self.recent.videos]);
        let count = painter.layout_no_wrap(count, FontId::proportional(12.0), MUTED);
        let right = rect.right() - 14.0;
        let available = right - x - count.size().x - 16.0;
        one_line(
            painter,
            pos2(x, center - 9.0),
            &name,
            14.0,
            STRONG,
            available,
        );
        one_line(
            painter,
            pos2(x, center + 10.0),
            &self.detail(now),
            12.0,
            MUTED,
            available,
        );
        painter.galley(
            pos2(right - count.size().x, center - count.size().y / 2.0),
            count,
            MUTED,
        );
        response.on_hover_text(self.recent.path.to_string_lossy())
    }

    fn show(&self, ui: &mut Ui, size: egui::Vec2, now: u64) -> Response {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let path = &self.recent.path;
        let name = self.name();
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.as_ref())
        });
        let lit = response.hovered() || response.has_focus();
        let painter = ui.painter();
        if lit {
            fill(painter, rect.expand(7.0), 11, RAISED);
        }
        let frame = Rect::from_min_size(rect.min, vec2(size.x, size.x * 9.0 / 16.0));
        self.thumbnail(ui, frame, 8);
        outline(painter, frame, 8, if lit { accent() } else { BORDER });
        if self.recent.videos > 0 {
            let badge = say("영상 {}개", &[&self.recent.videos]);
            let badge = painter.layout_no_wrap(badge, FontId::proportional(11.0), STRONG);
            let plate = badge.size() + vec2(11.0, 5.0);
            let plate = Rect::from_min_size(frame.max - plate - vec2(7.0, 7.0), plate);
            fill(painter, plate, 4, Color32::from_black_alpha(190));
            painter.galley(plate.center() - badge.size() / 2.0, badge, STRONG);
        }
        let note = self.detail(now);
        let below = frame.left_bottom();
        one_line(
            painter,
            below + vec2(1.0, 18.0),
            &name,
            14.0,
            STRONG,
            size.x,
        );
        one_line(painter, below + vec2(1.0, 38.0), &note, 12.0, MUTED, size.x);
        response.on_hover_text(path.to_string_lossy())
    }
}

fn one_line(painter: &Painter, at: Pos2, text: &str, size: f32, color: Color32, width: f32) {
    let font = FontId::proportional(size);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = width - 2.0;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    painter.galley(at - vec2(0.0, galley.size().y / 2.0), galley, color);
}

fn ago(seconds: u64) -> String {
    const UNITS: [(u64, &str); 5] = [
        (365 * 86400, "년"),
        (30 * 86400, "개월"),
        (86400, "일"),
        (3600, "시간"),
        (60, "분"),
    ];
    let unit = UNITS.iter().find(|(length, _)| seconds >= *length);
    unit.map_or(tr("방금 전").into(), |(length, name)| {
        say("{}{} 전", &[&(seconds / length), &tr(name)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_projects_are_ordered_unique_and_limited() {
        let folder = std::env::temp_dir().join(crate::project::new_id("charonos-recent-"));
        let file = folder.join("recent-projects.json");
        for index in 0..30 {
            remember(&file, &folder.join(format!("{index}.frvm")), index).unwrap();
        }
        remember(&file, &folder.join("20.FRVM"), 7).unwrap();
        let list = read(&file);
        assert_eq!(list.len(), LIMIT);
        assert_eq!((list[0].videos, list[1].videos), (7, 29));
        let twenties = list.iter().filter(|r| r.path.file_stem().unwrap() == "20");
        assert_eq!(twenties.count(), 1);
        std::fs::write(&file, "broken").unwrap();
        assert!(read(&file).is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn times_are_told_in_the_largest_unit() {
        assert_eq!(ago(59), "방금 전");
        assert_eq!(ago(60), "1분 전");
        assert_eq!(ago(7200), "2시간 전");
        assert_eq!(ago(3 * 86400), "3일 전");
        assert_eq!(ago(400 * 86400), "1년 전");
    }
}
