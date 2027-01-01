//! User-configurable shortcuts. Only existing commands can run.
use crate::{
    dialog::{self, Kind},
    lang::tr,
    library,
    shortcuts::Command,
    visual::*,
};
use eframe::egui::{self, Color32, Context, Rect, Sense, TextureHandle, Ui, vec2};
use serde_json::{Value, json};

macro_rules! icons {
    ($($name:literal),*) => { &[$(($name,include_str!(concat!("../assets/deck/",$name,".svg")))),*] };
}
const ICONS: &[(&str, &str)] = icons!(
    "play",
    "pause",
    "step-back",
    "step-forward",
    "repeat",
    "bookmark",
    "pencil",
    "brush",
    "circle",
    "square",
    "maximize",
    "eye",
    "camera",
    "video",
    "film",
    "clapperboard",
    "volume-2",
    "volume-x",
    "settings",
    "sliders-horizontal",
    "undo-2",
    "redo-2",
    "save",
    "folder-open",
    "download",
    "upload",
    "file-plus-corner",
    "pin",
    "mouse-pointer-2",
    "eraser",
    "type",
    "move-up-right",
    "sparkles",
    "star",
    "heart",
    "palette",
    "timer",
    "clock-3",
    "zoom-in",
    "scan",
    "grid-2x2",
    "layers",
    "copy",
    "trash-2",
    "message-square-text",
    "tag",
    "image",
    "music",
    "headphones",
    "laptop",
    "monitor",
    "sun",
    "moon",
    "bolt",
    "flame",
    "rocket",
    "coffee",
    "cat",
    "gamepad-2",
    "crosshair",
    "rotate-ccw",
    "crop",
    "contrast",
    "fit"
);

#[derive(Clone, Debug, PartialEq)]
struct Tile {
    command: Command,
    icon: usize,
    image: Option<String>,
    color: [u8; 3],
}
#[derive(Clone, Debug, PartialEq)]
pub struct Deck {
    height: Option<u32>,
    visible: bool,
    tiles: Vec<Tile>,
}
pub struct Editor {
    index: usize,
    tile: Tile,
    failed: bool,
    search: Option<String>,
}

impl Default for Deck {
    fn default() -> Self {
        use Command::*;
        Self {
            height: None,
            visible: true,
            tiles: [
                (Bookmark, 5, [123, 91, 59]),
                (Onion, 41, [95, 80, 132]),
                (Fit, ICONS.len() - 1, [58, 98, 118]),
                (Mute, 17, [67, 103, 92]),
                (Save, 22, [72, 85, 108]),
            ]
            .into_iter()
            .map(|(command, icon, color)| Tile {
                command,
                icon,
                color,
                image: None,
            })
            .collect(),
        }
    }
}

fn random_color() -> [u8; 3] {
    use std::hash::{BuildHasher, RandomState};
    let n = RandomState::new().hash_one(0u8);
    egui::ecolor::Hsva::new((n % 360) as f32 / 360., 0.46, 0.54, 1.).to_srgba_unmultiplied()[..3]
        .try_into()
        .unwrap()
}

fn custom(ctx: &Context, file: &str) -> Option<TextureHandle> {
    let id = egui::Id::new(("deck image", file));
    if let Some(texture) = ctx.data(|d| d.get_temp::<Option<TextureHandle>>(id)) {
        return texture;
    }
    let texture = (|| {
        let mut reader = image::ImageReader::open(file).ok()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(128 << 20);
        reader.limits(limits);
        let img = reader.decode().ok()?.thumbnail(96, 96).to_rgba8();
        Some(ctx.load_texture(
            "deck image",
            egui::ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                img.as_raw(),
            ),
            Default::default(),
        ))
    })();
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

/// A plate whose color deepens a little towards the bottom.
fn plate(painter: &egui::Painter, r: Rect, color: Color32) {
    const RADIUS: f32 = 8.0;
    let hsva = egui::ecolor::Hsva::from(color);
    let tone = |hue: f32, value: f32| {
        let tone = egui::ecolor::Hsva {
            h: (hsva.h + hue).rem_euclid(1.0),
            v: (hsva.v * value).clamp(0.0, 1.0),
            ..hsva
        };
        egui::Rgba::from(tone)
    };
    let (light, deep) = (tone(-0.01, 1.08), tone(0.015, 0.84));
    let mix = |p: egui::Pos2| {
        let part = ((p.y - r.top()) / r.height()).clamp(0.0, 1.0);
        Color32::from(light * (1.0 - part) + deep * part)
    };
    let edge = |inset: f32| -> Vec<egui::Pos2> {
        let (room, radius) = (r.shrink(inset), RADIUS - inset);
        let corners = [
            (room.right_bottom() - vec2(radius, radius), 0.0),
            (room.left_bottom() + vec2(radius, -radius), 0.25),
            (room.left_top() + vec2(radius, radius), 0.5),
            (room.right_top() + vec2(-radius, radius), 0.75),
        ];
        let arc = |(center, turn): (egui::Pos2, f32)| {
            (0..=6).map(move |step| {
                let angle = (turn + step as f32 / 24.0) * std::f32::consts::TAU;
                center + radius * egui::Vec2::angled(angle)
            })
        };
        corners.into_iter().flat_map(arc).collect()
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.center(), mix(r.center()));
    // The last ring fades out, which smooths the edge.
    let soft = 0.5 / painter.pixels_per_point();
    let (inner, outer) = (edge(soft), edge(-soft));
    let count = inner.len() as u32;
    for &p in &inner {
        mesh.colored_vertex(p, mix(p));
    }
    for &p in &outer {
        mesh.colored_vertex(p, Color32::TRANSPARENT);
    }
    for i in 0..count {
        let j = (i + 1) % count;
        mesh.add_triangle(0, 1 + i, 1 + j);
        mesh.add_triangle(1 + i, 1 + count + i, 1 + j);
        mesh.add_triangle(1 + j, 1 + count + i, 1 + count + j);
    }
    painter.add(mesh);
}

impl Tile {
    fn paint(&self, ui: &Ui, r: Rect) {
        let bg = Color32::from_rgb(self.color[0], self.color[1], self.color[2]);
        plate(ui.painter(), r, bg);
        let ink = if u32::from(bg.r()) * 299 + u32::from(bg.g()) * 587 + u32::from(bg.b()) * 114
            > 155000
        {
            VIEWER
        } else {
            STRONG
        };
        if let Some(texture) = self.image.as_ref().and_then(|f| custom(ui.ctx(), f)) {
            let size = texture.size_vec2();
            let rect =
                Rect::from_center_size(r.center(), size * ((r.width() - 6.) / size.max_elem()));
            egui::Image::from_texture(&texture)
                .corner_radius(4)
                .paint_at(ui, rect);
        } else {
            library::paint_svg(
                ui.ctx(),
                ui.painter(),
                r.center(),
                ICONS[self.icon].1,
                r.width() * 0.57,
                ink,
            );
        }
    }
}

impl Deck {
    pub fn read(value: &Value) -> Self {
        let Some(items) = value["tiles"].as_array() else {
            return Self::default();
        };
        let tiles = items
            .iter()
            .take(64)
            .filter_map(|v| {
                let command = Command::all().find(|c| v["action"] == c.id())?;
                let mut icon = ICONS.iter().position(|(n, _)| v["icon"] == *n).unwrap_or(0);
                if command == Command::Fit && icon == 39 && value["version"].is_null() {
                    icon = ICONS.len() - 1;
                }
                Some(Tile {
                    command,
                    icon,
                    image: v["image"].as_str().map(String::from),
                    color: serde_json::from_value(v["color"].clone())
                        .unwrap_or_else(|_| random_color()),
                })
            })
            .collect();
        Self {
            height: value["height"].as_u64().map(|n| n.clamp(76, 4000) as u32),
            visible: value["visible"].as_bool().unwrap_or(true),
            tiles,
        }
    }
    pub fn write(&self) -> Value {
        let tiles: Vec<_> = self
            .tiles
            .iter()
            .map(|tile| {
                json!({
                    "action": tile.command.id(),
                    "icon": ICONS[tile.icon].0,
                    "image": tile.image,
                    "color": tile.color
                })
            })
            .collect();
        json!({"height":self.height,"visible":self.visible,"tiles":tiles,"version":2})
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        editor: &mut Option<Editor>,
        nested: bool,
        floating: bool,
    ) -> (f32, Option<Command>) {
        if (nested && area.height() < 146.) || area.height() < 25. || area.width() < 80. {
            return (0., None);
        }
        let columns = (((area.width() - 14.) / 40.).floor() as usize).max(1);
        let rows = (self.tiles.len() + 1).min(64).div_ceil(columns);
        let height = if !nested {
            area.height()
        } else if self.visible {
            self.height
                .map_or(rows.min(4) as f32 * 40. + 32., |h| h as f32)
                .min(area.height() - 105.)
        } else {
            28.
        };
        let deck = area.with_min_y(area.bottom() - height);
        let header = deck.with_max_y(deck.top() + 28.);
        if nested && self.visible {
            let edge = Rect::from_min_max(
                deck.left_top() - vec2(0., 3.),
                deck.right_top() + vec2(0., 4.),
            );
            let grab = ui
                .interact(edge, ui.id().with("deck height"), Sense::click_and_drag())
                .on_hover_cursor(egui::CursorIcon::ResizeVertical);
            if grab.double_clicked() {
                self.height = None;
            } else if grab.dragged()
                && let Some(p) = grab.interact_pointer_pos()
            {
                self.height = Some(
                    (deck.bottom() - p.y)
                        .clamp(76., (area.height() - 105.).max(76.))
                        .round() as u32,
                );
            }
            if grab.hovered() || grab.dragged() {
                fill(ui.painter(), edge.shrink2(vec2(1., 2.)), 1, accent());
            }
        }
        if !floating {
            let toggle = ui.interact(
                header.with_min_y(header.top() + 5.),
                ui.id().with("deck"),
                Sense::click(),
            );
            if nested && toggle.clicked() {
                self.visible = !self.visible;
            }
            line(ui.painter(), deck.left_top(), deck.right_top(), BORDER);
            label(
                ui.painter(),
                header.left_center() + vec2(10., 0.),
                tr("빠른 실행"),
                11.5,
                TEXT,
            );
            if nested {
                let c = header.right_center() - vec2(17., 0.);
                let sign = if self.visible { 1. } else { -1. };
                let ink = if toggle.hovered() { accent() } else { MUTED };
                for dx in [-4., 4.] {
                    line(
                        ui.painter(),
                        c + vec2(dx, -2. * sign),
                        c + vec2(0., 2. * sign),
                        ink,
                    );
                }
            }
        }
        if nested && (height <= 28. || !self.visible) {
            return (height, None);
        }
        let body = deck
            .with_min_y(if floating {
                deck.top() + 4.
            } else {
                header.bottom()
            })
            .with_max_y(deck.bottom() - 3.);
        let mut strip = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .id_salt("deck grid")
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        strip.set_clip_rect(body.intersect(ui.clip_rect()));
        let mut run = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut strip, |ui| {
                let (grid, _) = ui.allocate_exact_size(
                    vec2(ui.available_width(), rows as f32 * 40.),
                    Sense::hover(),
                );
                let pitch = (grid.width() - 14.) / columns as f32;
                let cell = |index: usize| {
                    let center = grid.min
                        + vec2(
                            7. + (index % columns) as f32 * pitch + pitch / 2.,
                            (index / columns) as f32 * 40. + 20.,
                        );
                    Rect::from_center_size(center, vec2(34., 34.))
                };
                for (index, tile) in self.tiles.iter().enumerate() {
                    let r = cell(index);
                    let response = ui.interact(r, ui.id().with(index), Sense::click());
                    tile.paint(ui, r);
                    if response.hovered() {
                        outline(ui.painter(), r, 8, accent());
                    }
                    if response.clicked() {
                        run = Some(tile.command);
                    }
                    if response.secondary_clicked() {
                        *editor = Some(Editor {
                            index,
                            tile: tile.clone(),
                            failed: false,
                            search: None,
                        });
                    }
                    response.on_hover_text(format!(
                        "{}\n{}",
                        tile.command.name(),
                        tr("우클릭으로 편집")
                    ));
                }
                if self.tiles.len() < 64 {
                    let r = cell(self.tiles.len());
                    let add = ui.interact(r, ui.id().with("add tile"), Sense::click());
                    let ink = if add.hovered() { accent() } else { MUTED };
                    outline(ui.painter(), r, 7, BORDER);
                    for d in [vec2(5., 0.), vec2(0., 5.)] {
                        line(ui.painter(), r.center() - d, r.center() + d, ink);
                    }
                    if add.on_hover_text(tr("버튼 추가")).clicked() {
                        *editor = Some(Editor {
                            index: self.tiles.len(),
                            tile: Tile {
                                command: Command::Play,
                                icon: 0,
                                image: None,
                                color: random_color(),
                            },
                            failed: false,
                            search: None,
                        });
                    }
                }
            });
        (height, run)
    }
}

// Use Unicode characters, not UTF-8 bytes, for errors in Korean syllables.
fn normalized(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(64)
        .collect()
}
fn distance(a: &str, b: &str) -> usize {
    let mut costs: Vec<_> = (0..=b.chars().count()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diag = costs[0];
        costs[0] = i + 1;
        for (j, y) in b.chars().enumerate() {
            let above = costs[j + 1];
            costs[j + 1] = (diag + usize::from(x != y)).min(1 + above.min(costs[j]));
            diag = above;
        }
    }
    *costs.last().unwrap()
}
fn results(text: &str) -> Vec<Command> {
    let q = normalized(text);
    if q.is_empty() {
        return Command::all().collect();
    }
    let n = q.chars().count();
    let mut found = Vec::new();
    for c in Command::all() {
        let aliases = match c {
            Command::Play => "재생 멈춤 정지 틀기 pause",
            Command::Repeat => "루프 반복재생 loop",
            Command::Open => "파일열기 영상추가 불러오기 import",
            Command::Save => "저장 save",
            Command::Mute => "소리끄기 오디오 음소거",
            Command::Fit => "화면맞춤 맞추기 줌초기화 fit",
            Command::Full => "풀스크린 전체화면 fullscreen",
            Command::Onion => "어니언스킨 잔상 onion",
            Command::Tool(1) => "펜 브러시 그리기 brush pen",
            Command::Tool(6) => "네모 사각형 직사각형",
            Command::Tool(7) => "동그라미 타원",
            Command::Tool(3) => "글자 문자 텍스트",
            Command::Note => "노트 메모 피드백 note memo feedback",
            Command::Comment => "댓글 피드백 코멘트 comment feedback",
            Command::Bookmark => "마커 북마크 표시",
            Command::Undo => "되돌리기 취소",
            Command::Redo => "다시실행",
            Command::Red => "빨강 적색 채널 red channel",
            Command::Green => "초록 녹색 채널 green channel",
            Command::Blue => "파랑 청색 채널 blue channel",
            Command::Luma => "밝기 명도 흑백 채널 luma luminance",
            Command::Settings => "환경설정 옵션 설정",
            _ => "",
        };
        let score = [c.name(), c.id()]
            .into_iter()
            .chain(c.name().split_whitespace())
            .chain(aliases.split_whitespace())
            .map(normalized)
            .filter(|word| !word.is_empty())
            .filter_map(|word| {
                if word == q {
                    Some(0)
                } else if word.starts_with(&q) {
                    Some(1)
                } else if word.contains(&q) {
                    Some(2)
                } else if n >= 2 && word.chars().count().abs_diff(n) <= 2 {
                    let d = distance(&q, &word);
                    (d <= if n >= 5 { 2 } else { 1 }).then_some(3 + d)
                } else {
                    None
                }
            })
            .min();
        if let Some(s) = score {
            found.push((s, c));
        }
    }
    found.sort_by_key(|r| r.0);
    found.into_iter().map(|r| r.1).collect()
}

impl Editor {
    fn command_list(&mut self, ui: &mut Ui) {
        let query = self.search.as_mut().unwrap();
        let field = dialog::field(
            ui,
            egui::TextEdit::singleline(query)
                .hint_text(tr("기능 검색"))
                .desired_width(f32::INFINITY)
                .char_limit(64),
        );
        if field.gained_focus() || !ui.ctx().wants_keyboard_input() {
            field.request_focus();
        }
        let choices = results(query);
        let mut choice = None;
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            choice = choices.first().copied();
        }
        ui.add_space(4.);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("actions")
            .max_height(245.)
            .auto_shrink([false, false]);
        if field.changed() {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            if choices.is_empty() {
                dialog::text(ui, tr("검색 결과가 없습니다."), MUTED);
            }
            for cmd in choices {
                let (row, button) =
                    ui.allocate_exact_size(vec2(ui.available_width() - 6., 29.), Sense::click());
                let active = cmd == self.tile.command;
                if active || button.hovered() {
                    fill(
                        ui.painter(),
                        row,
                        5,
                        if active { accent_fill() } else { SELECTED },
                    );
                }
                if active {
                    fill(
                        ui.painter(),
                        row.shrink2(vec2(0., 6.)).with_max_x(row.left() + 3.),
                        2,
                        accent(),
                    );
                }
                label(
                    ui.painter(),
                    row.left_center() + vec2(12., 0.),
                    cmd.name(),
                    13.,
                    if active { STRONG } else { TEXT },
                );
                let key = crate::shortcuts::hint(ui.ctx(), cmd);
                ui.painter().text(
                    row.right_center() - vec2(9., 0.),
                    egui::Align2::RIGHT_CENTER,
                    key,
                    egui::FontId::proportional(11.5),
                    if active { accent() } else { MUTED },
                );
                if button.clicked() {
                    choice = Some(cmd);
                }
            }
        });
        if let Some(command) = choice {
            self.tile.command = command;
            self.search = None;
        }
    }

    pub fn show(&mut self, ctx: &Context, deck: &mut Deck) -> bool {
        let modal = dialog::show(ctx, "deck editor", 362., |ui| {
            dialog::title(ui, tr("빠른 실행"));
            ui.horizontal(|ui| {
                let (preview, _) = ui.allocate_exact_size(vec2(60., 60.), Sense::hover());
                self.tile.paint(ui, preview);
                ui.add_space(4.);
                ui.vertical(|ui| {
                    let (r, select) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 29.), Sense::click());
                    fill(ui.painter(), r, 5, SELECTED);
                    let open = self.search.is_some();
                    if select.hovered() || open {
                        outline(ui.painter(), r, 5, accent());
                    }
                    label(
                        ui.painter(),
                        r.left_center() + vec2(10., 0.),
                        self.tile.command.name(),
                        13.,
                        STRONG,
                    );
                    let c = r.right_center() - vec2(14., 0.);
                    let d = if open { -1.5 } else { 1.5 };
                    for dx in [-4., 4.] {
                        line(ui.painter(), c + vec2(dx, -d), c + vec2(0., d), TEXT);
                    }
                    if select.clicked() {
                        self.search = if open { None } else { Some(String::new()) };
                    }
                    ui.horizontal(|ui| {
                        ui.set_height(25.);
                        ui.label(tr("배경색"));
                        ui.color_edit_button_srgb(&mut self.tile.color);
                        if ui
                            .add_sized(
                                vec2(62., 23.),
                                egui::Button::new(egui::RichText::new(tr("무작위")).size(12.))
                                    .fill(SELECTED),
                            )
                            .clicked()
                        {
                            self.tile.color = random_color();
                        }
                    });
                });
            });
            ui.add_space(10.);
            ui.separator();
            ui.add_space(6.);
            if self.search.is_some() {
                self.command_list(ui);
                return false;
            }
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(tr("내장 아이콘"))
                        .size(12.)
                        .color(MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized(
                            vec2(88., 24.),
                            egui::Button::new(
                                egui::RichText::new(tr("이미지 선택")).size(12.).color(TEXT),
                            )
                            .fill(SELECTED)
                            .corner_radius(4),
                        )
                        .clicked()
                        && let Some(path) = crate::media::file_dialog()
                            .add_filter("PNG / JPEG / WebP", &["png", "jpg", "jpeg", "webp"])
                            .pick_file()
                    {
                        let file = path.to_string_lossy().into_owned();
                        self.failed = custom(ctx, &file).is_none();
                        if !self.failed {
                            self.tile.image = Some(file);
                        }
                    }
                });
            });
            if self.failed {
                dialog::text(ui, tr("이미지를 열 수 없습니다."), ROSE);
            }
            ui.add_space(6.);
            ui.spacing_mut().item_spacing = vec2(4., 4.);
            egui::Grid::new("deck icons")
                .spacing(vec2(4., 4.))
                .min_col_width(0.)
                .show(ui, |ui| {
                    for (i, (name, svg)) in ICONS.iter().enumerate() {
                        let (r, response) =
                            ui.allocate_exact_size(vec2(41.75, 30.), Sense::click());
                        let active = self.tile.image.is_none() && i == self.tile.icon;
                        if active || response.hovered() {
                            fill(
                                ui.painter(),
                                r,
                                5,
                                if active { accent_fill() } else { SELECTED },
                            );
                        }
                        library::paint_svg(
                            ctx,
                            ui.painter(),
                            r.center(),
                            svg,
                            17.,
                            if active { accent() } else { TEXT },
                        );
                        if response.on_hover_text(*name).clicked() {
                            self.tile.image = None;
                            self.tile.icon = i;
                            self.failed = false;
                        }
                        if i % 8 == 7 {
                            ui.end_row();
                        }
                    }
                });
            dialog::buttons(ui, |ui| {
                if dialog::button(ui, tr("저장"), 82., Kind::Primary).clicked() {
                    if self.index < deck.tiles.len() {
                        deck.tiles[self.index] = self.tile.clone();
                    } else {
                        deck.tiles.push(self.tile.clone());
                    }
                    return true;
                }
                if dialog::button(ui, tr("취소"), 72., Kind::Plain).clicked() {
                    return true;
                }
                if self.index < deck.tiles.len()
                    && dialog::button(ui, tr("삭제"), 70., Kind::Danger).clicked()
                {
                    deck.tiles.remove(self.index);
                    return true;
                }
                false
            })
        });
        modal.inner || modal.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_search_handles_aliases_and_misspellings() {
        assert_eq!(results("루프")[0], Command::Repeat);
        assert_eq!(results("화면 맞츄기")[0], Command::Fit);
        assert_eq!(results("plAy")[0], Command::Play);
        assert!(results("unrelatedxxx").is_empty());
    }
    #[test]
    fn deck_round_trip_and_svg_check() {
        let d = Deck::default();
        assert_eq!(Deck::read(&d.write()), d);
        let ctx = Context::default();
        for (name, svg) in ICONS {
            assert!(
                library::svg_texture(&ctx, name, svg, 17).is_some(),
                "{name}"
            );
        }
    }
}
