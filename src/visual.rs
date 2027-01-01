use crate::annotation::TextStyle;
use crate::lang::{self, Language};
use eframe::egui::{self, Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, vec2};

pub const WINDOW: Color32 = Color32::from_rgb(31, 30, 29);
pub const PANEL: Color32 = Color32::from_rgb(38, 38, 36);
pub const RAISED: Color32 = Color32::from_rgb(48, 48, 46);
pub const SELECTED: Color32 = Color32::from_rgb(64, 63, 60);
pub const BORDER: Color32 = Color32::from_rgb(58, 57, 54);
pub const VIEWER: Color32 = Color32::from_rgb(18, 18, 17);
pub const TEXT: Color32 = Color32::from_rgb(229, 227, 219);
pub const STRONG: Color32 = Color32::from_rgb(250, 249, 245);
pub const MUTED: Color32 = Color32::from_rgb(163, 160, 151);
// The classic colours come from Charonos 1.2.9's Pal::accent and accentSoft.
pub const ACCENTS: [Color32; 8] = [
    Color32::from_rgb(162, 185, 172),
    Color32::from_rgb(124, 185, 245),
    Color32::from_rgb(176, 158, 235),
    Color32::from_rgb(237, 148, 169),
    Color32::from_rgb(238, 189, 109),
    Color32::from_rgb(98, 208, 205),
    Color32::from_rgb(206, 208, 213),
    Color32::from_rgb(217, 119, 87),
];
thread_local! {
    static CLASSIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ACCENT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
pub fn set_classic(enabled: bool) {
    CLASSIC.set(enabled);
}
fn radius(r: u8) -> u8 {
    if CLASSIC.get() { r.min(3) } else { r }
}
pub fn accent() -> Color32 {
    ACCENTS[ACCENT.get()]
}
pub fn accent_fill() -> Color32 {
    if ACCENT.get() == 0 {
        Color32::from_rgb(60, 73, 66)
    } else {
        PANEL.lerp_to_gamma(accent(), 60. / 255.)
    }
}
pub fn chosen_fill() -> Color32 {
    if ACCENT.get() == 0 {
        Color32::from_rgb(84, 107, 95)
    } else {
        PANEL.lerp_to_gamma(accent(), 0.45)
    }
}
pub fn apply_accent(ctx: &egui::Context, index: u8) {
    ACCENT.set(usize::from(index).min(ACCENTS.len() - 1));
    ctx.style_mut(|style| {
        let v = &mut style.visuals;
        v.selection.bg_fill = chosen_fill();
        v.selection.stroke.color = accent();
        v.widgets.active.bg_stroke.color = accent();
        for item in [
            &mut v.widgets.active,
            &mut v.widgets.open,
            &mut v.widgets.hovered,
        ] {
            item.bg_fill = accent_fill();
            item.weak_bg_fill = accent_fill();
        }
    });
}
pub const SAND: Color32 = Color32::from_rgb(201, 179, 138);
pub const ROSE: Color32 = Color32::from_rgb(231, 108, 112);
pub(crate) const MOTION_TIME: f32 = 0.13;

pub fn motion_preferences() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("Charonos").join("interface-motion"))
}

pub fn load_animations(file: Option<&std::path::Path>) -> bool {
    file.and_then(|path| std::fs::read_to_string(path).ok())
        .is_none_or(|value| value.trim() != "off")
}

pub fn save_animations(file: Option<&std::path::Path>, enabled: bool) -> std::io::Result<()> {
    let file = file.ok_or_else(|| std::io::Error::other("preferences directory unavailable"))?;
    write_file(file, if enabled { b"on" } else { b"off" })
}

/// Replace a small settings file as a whole.
pub fn write_file(file: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let temp = file.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temp, contents)?;
    std::fs::rename(temp, file)
}

pub fn set_animations(ctx: &egui::Context, enabled: bool) {
    ctx.style_mut(|style| style.animation_time = if enabled { MOTION_TIME } else { 0.0 });
    ctx.request_repaint();
}

pub fn reveal(ctx: &egui::Context, id: egui::Id, visible: bool) -> f32 {
    ctx.animate_bool_with_easing(id, visible, egui::emath::easing::quadratic_out)
}

pub const STROKE_FEATHER_PX: f32 = 1.25;

pub fn configure(ctx: &egui::Context) {
    ctx.tessellation_options_mut(|o| {
        o.feathering = true;
        o.feathering_size_in_pixels = STROKE_FEATHER_PX;
    });
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = WINDOW;
    visuals.override_text_color = Some(TEXT);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, MUTED.gamma_multiply(0.55));
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, accent());
    visuals.window_fill = RAISED;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.faint_bg_color = PANEL;
    visuals.extreme_bg_color = SELECTED;
    visuals.widgets.inactive.bg_fill = SELECTED;
    visuals.widgets.inactive.weak_bg_fill = RAISED;
    visuals.widgets.active.bg_fill = accent_fill();
    visuals.widgets.active.weak_bg_fill = accent_fill();
    visuals.widgets.hovered.bg_fill = accent_fill();
    visuals.widgets.hovered.weak_bg_fill = accent_fill();
    visuals.widgets.open.bg_fill = accent_fill();
    visuals.widgets.open.weak_bg_fill = accent_fill();
    visuals.selection.bg_fill = chosen_fill();
    visuals.selection.stroke = Stroke::new(1.0_f32, accent());
    ctx.set_visuals(visuals);
    set_fonts(ctx);
}

/// The fonts, in the best order for the language of the interface.
pub fn set_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // Noto Sans KR in two fixed weights, so letters and Hangul look alike on every computer.
    let text = include_bytes!("../assets/fonts/NotoSansKR-Text.ttf");
    let strong = include_bytes!("../assets/fonts/NotoSansKR-Strong.ttf");
    for (name, bytes) in [("Text", &text[..]), ("Strong", &strong[..])] {
        let data = egui::FontData::from_static(bytes);
        fonts.font_data.insert(name.into(), data.into());
    }
    // Its digits all have the same width, so times and frame numbers stand still as well.
    for family in fonts.families.values_mut() {
        family.insert(0, "Text".into());
    }
    let mut bold = fonts.families[&egui::FontFamily::Proportional].clone();
    bold[0] = "Strong".into();
    fonts.families.insert(bold_family(), bold);
    // Windows knows the characters that are missing: Hanja, Chinese and Japanese.
    let system = system_fonts();
    for font in system {
        let mut data = egui::FontData::from_static(font.bytes);
        data.index = font.index;
        fonts.font_data.insert(font.name.into(), data.into());
    }
    let order = font_order();
    let mut system: Vec<_> = system.iter().collect();
    system.sort_by_key(|font| order.iter().position(|part| *part == font.country));
    for (family, names) in &mut fonts.families {
        // The heavier ones come first in titles, and the others stand in for them.
        let heavy = *family == bold_family();
        let (first, then): (Vec<&SystemFont>, Vec<_>) =
            system.iter().partition(|font| font.bold == heavy);
        let then = then.into_iter().filter(|_| heavy);
        names.extend(first.into_iter().chain(then).map(|font| font.name.into()));
    }
    ctx.set_fonts(fonts);
}

/// A font that comes with Windows.
struct SystemFont {
    country: Country,
    name: &'static str,
    bytes: &'static [u8],
    index: u32,
    bold: bool,
}

/// Whose characters a font draws. The same one looks a little different from country to country.
#[derive(Clone, Copy, PartialEq)]
enum Country {
    China,
    Taiwan,
    Japan,
    Korea,
    /// Only characters that no other font has.
    Any,
}

/// The countries whose fonts come first. The font for China knows traditional characters and kana
/// too, so a word doesn't mix two fonts.
fn font_order() -> [Country; 5] {
    use Country::*;
    let system = lang::system_language();
    // Taiwan, Hong Kong and Macau.
    let traditional = matches!(system, 0x0404 | 0x0c04 | 0x1404);
    if lang::current() == Language::Japanese || system & 0x3ff == 0x11 {
        [Japan, China, Korea, Taiwan, Any]
    } else if traditional {
        [Taiwan, China, Korea, Japan, Any]
    } else {
        [China, Korea, Japan, Taiwan, Any]
    }
}

/// The fonts for the characters that the program doesn't bring along. They are opened once and
/// shared, and only the parts of the files that are used get into the memory.
fn system_fonts() -> &'static [SystemFont] {
    use Country::*;
    const FILES: [(&str, u32, Country, bool); 10] = [
        ("msyh.ttc", 1, China, false),
        ("msyhbd.ttc", 1, China, true),
        ("msjh.ttc", 1, Taiwan, false),
        ("msjhbd.ttc", 1, Taiwan, true),
        ("YuGothM.ttc", 1, Japan, false),
        ("YuGothB.ttc", 1, Japan, true),
        ("msgothic.ttc", 1, Japan, false),
        ("malgun.ttf", 0, Korea, false),
        ("malgunbd.ttf", 0, Korea, true),
        ("simsunb.ttf", 0, Any, false),
    ];
    static FONTS: std::sync::OnceLock<Vec<SystemFont>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let Some(windows) = std::env::var_os("WINDIR") else {
            return Vec::new();
        };
        let folder = std::path::PathBuf::from(windows).join("Fonts");
        let open = |&(name, index, country, bold): &(&'static str, u32, Country, bool)| {
            let file = std::fs::File::open(folder.join(name)).ok()?;
            // SAFETY: Windows doesn't let anyone change a file that is mapped.
            let bytes = unsafe { memmap2::Mmap::map(&file) }.ok()?;
            let bytes: &'static [u8] = Box::leak(Box::new(bytes));
            readable(bytes, index).then_some(SystemFont {
                country,
                name,
                bytes,
                index,
                bold,
            })
        };
        FILES.iter().filter_map(open).collect()
    })
}

/// A font that can't be read would end the program later.
fn readable(bytes: &[u8], index: u32) -> bool {
    ab_glyph::FontRef::try_from_slice_and_index(bytes, index).is_ok()
}

/// The heavier letters of titles.
pub fn heavy(size: f32) -> FontId {
    FontId::new(size, bold_family())
}

fn bold_family() -> egui::FontFamily {
    egui::FontFamily::Name("Annotation Bold".into())
}

pub fn annotation_format(
    ui: &egui::Context,
    mut font: FontId,
    color: Color32,
    style: TextStyle,
) -> egui::TextFormat {
    let bold = bold_family();
    if style.bold && ui.fonts(|fonts| fonts.families().contains(&bold)) {
        font.family = bold;
    }
    let mut format = egui::TextFormat::simple(font, color);
    format.italics = style.italic;
    format
}

pub fn inset(rect: Rect, offset: (f32, f32), size: (f32, f32)) -> Rect {
    Rect::from_min_size(rect.min + vec2(offset.0, offset.1), vec2(size.0, size.1))
}

pub fn fill(painter: &Painter, rect: Rect, rounding: u8, color: Color32) {
    painter.rect_filled(rect, radius(rounding), color);
}

pub fn outline(painter: &Painter, rect: Rect, rounding: u8, color: Color32) {
    painter.rect_stroke(
        rect,
        radius(rounding),
        Stroke::new(1.0_f32, color),
        StrokeKind::Inside,
    );
}

pub fn line(painter: &Painter, from: Pos2, to: Pos2, color: Color32) {
    painter.line_segment([from, to], Stroke::new(1.0_f32, color));
}

pub fn label(painter: &Painter, at: Pos2, value: impl ToString, size: f32, color: Color32) {
    painter.text(
        at,
        Align2::LEFT_CENTER,
        value,
        FontId::proportional(size),
        color,
    );
}

pub fn mono(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    value: impl ToString,
    size: f32,
    color: Color32,
) {
    painter.text(at, align, value, FontId::monospace(size), color);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn korean_chinese_japanese_and_english_have_letters() {
        let ctx = egui::Context::default();
        configure(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let text = "English 한국어 뷁 漢字 简体中文 这个视频 繁體中文 這個影片 ㄅㄆㄇ \
                    日本語 ひらがな カタカナ ｶﾀｶﾅ 動画の編集 々〆ヶー 働峠 、。「」『』！？：～・";
        let families = [
            egui::FontFamily::Proportional,
            egui::FontFamily::Monospace,
            bold_family(),
        ];
        let text = lang::every_text().fold(text.to_owned(), |all, text| all + text);
        for family in families {
            let font = FontId::new(14.0, family);
            for letter in text.chars().filter(|letter| !letter.is_whitespace()) {
                let known = ctx.fonts(|fonts| fonts.has_glyph(&font, letter));
                assert!(known, "{letter} in {:?}", font.family);
            }
        }
    }

    #[test]
    fn a_broken_font_is_left_out() {
        assert!(!readable(b"not a font", 0));
        assert!(!readable(&[], 0));
        let text = include_bytes!("../assets/fonts/NotoSansKR-Text.ttf");
        assert!(readable(text, 0));
        assert!(!readable(&text[..100], 0));
    }
}
