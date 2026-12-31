//! The languages of the interface. Texts are written in Korean in the source and looked up here.

use std::{
    collections::HashMap,
    fmt::Display,
    sync::{
        LazyLock,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Korean,
    English,
    Japanese,
    Chinese,
}

impl Language {
    /// Each one by its own name, as nobody can find theirs otherwise.
    pub const ALL: [(Self, &str); 4] = [
        (Self::Korean, "한국어"),
        (Self::English, "English"),
        (Self::Japanese, "日本語"),
        (Self::Chinese, "简体中文"),
    ];

    pub fn id(self) -> &'static str {
        ["ko", "en", "ja", "zh"][self as usize]
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let mut all = Self::ALL.into_iter().map(|(language, _)| language);
        all.find(|language| language.id() == id)
    }

    /// The one that Windows is shown in, or English.
    pub fn of_system() -> Self {
        match system_language() & 0x3ff {
            0x12 => Self::Korean,
            0x11 => Self::Japanese,
            0x04 => Self::Chinese,
            _ => Self::English,
        }
    }
}

/// The number Windows has for the language that it is shown in.
pub fn system_language() -> u16 {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        unsafe { GetUserDefaultUILanguage() }
    }
    #[cfg(not(windows))]
    0
}

static CURRENT: AtomicU8 = AtomicU8::new(Language::Korean as u8);

pub fn set(language: Language) {
    // Tests run side by side and look for the Korean texts.
    if !cfg!(test) {
        CURRENT.store(language as u8, Ordering::Relaxed);
    }
}

pub fn current() -> Language {
    Language::ALL[usize::from(CURRENT.load(Ordering::Relaxed))].0
}

/// A line for each text: Korean, English, Japanese and Chinese, with tabs between them.
static TEXTS: LazyLock<HashMap<&str, [&str; 3]>> = LazyLock::new(|| {
    let lines = include_str!("../assets/texts.tsv").lines();
    lines
        .filter_map(|line| {
            let mut texts = line.split('\t');
            let korean = texts.next()?;
            Some((korean, [texts.next()?, texts.next()?, texts.next()?]))
        })
        .collect()
});

fn text_in(language: Language, korean: &str) -> Option<&'static str> {
    let place = (language as usize).checked_sub(1)?;
    TEXTS.get(korean).map(|texts| texts[place])
}

/// The text in the chosen language.
pub fn tr(korean: &str) -> &str {
    text_in(current(), korean).unwrap_or(korean)
}

/// The width for something that fits its Korean texts, with more room for longer languages.
pub fn roomy(width: f32) -> f32 {
    if current() == Language::Korean {
        width
    } else {
        (width * 1.22).round()
    }
}

/// The text in the chosen language with values in the places of `{}`, or of `{0}` and `{1}` where
/// a language has another order.
pub fn say(korean: &str, values: &[&dyn Display]) -> String {
    put(tr(korean), values)
}

fn put(text: &str, values: &[&dyn Display]) -> String {
    let mut filled = String::new();
    let mut next = 0;
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        filled.push_str(before);
        let (place, after) = after.split_once('}').unwrap_or((after, ""));
        let at = place.parse().unwrap_or(next);
        next += 1;
        if let Some(value) = values.get(at) {
            filled.push_str(&value.to_string());
        }
        rest = after;
    }
    filled + rest
}

/// Everything the interface can say, for checking the fonts.
#[cfg(test)]
pub fn every_text() -> impl Iterator<Item = &'static str> {
    TEXTS
        .iter()
        .flat_map(|(korean, texts)| [*korean, texts[0], texts[1], texts[2]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_is_there_in_all_languages() {
        let holes = |text: &str| text.matches('{').count();
        for (korean, texts) in TEXTS.iter() {
            for text in texts {
                assert!(!text.trim().is_empty() || *korean == "개", "{korean}");
                assert_eq!(holes(korean), holes(text), "{korean}: {text}");
            }
        }
        let mut seen = 0;
        let files = ["src", "src/setup"].map(|folder| std::fs::read_dir(folder).unwrap());
        for file in files.into_iter().flatten() {
            let Ok(source) = std::fs::read_to_string(file.unwrap().path()) else {
                continue; // a folder
            };
            let source = source.split("mod tests {").next().unwrap();
            for call in ["tr(", "say("] {
                for (at, _) in source.match_indices(call) {
                    // Not the end of a longer name.
                    let before = source[..at].chars().next_back();
                    if before.is_some_and(|letter| letter == '_' || letter.is_alphanumeric()) {
                        continue;
                    }
                    let rest = &source[at + call.len()..];
                    let Some(rest) = rest.trim_start().strip_prefix('"') else {
                        continue;
                    };
                    let text = rest.split('"').next().unwrap();
                    if !text.contains(['\\', '\n']) {
                        assert!(TEXTS.contains_key(text), "not translated: {text}");
                        seen += 1;
                    }
                }
            }
        }
        assert!(seen > 400, "{seen}");
    }

    #[test]
    fn values_go_where_a_language_wants_them() {
        assert_eq!(put("{} / {}", &[&3, &"b"]), "3 / b");
        assert_eq!(put("{1}: {0}%", &[&3, &"b"]), "b: 3%");
        assert_eq!(put("{} left", &[&"{}"]), "{} left");
        let video = text_in(Language::Japanese, "동영상 다운로드");
        assert_eq!(video, Some("動画をダウンロード"));
        assert_eq!(text_in(Language::Korean, "동영상 다운로드"), None);
        assert_eq!(Language::from_id("zh"), Some(Language::Chinese));
    }
}
