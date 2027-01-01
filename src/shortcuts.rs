//! The keys of every command, which can be changed in the settings.
use crate::lang::tr;
use eframe::egui::{Context, Event, Id, Key, Modifiers};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Open,
    Save,
    SaveAs,
    Export,
    Settings,
    Play,
    Back,
    Forward,
    SkipBack,
    SkipForward,
    First,
    Last,
    Repeat,
    Mute,
    Undo,
    Redo,
    Delete,
    PreviousDrawing,
    NextDrawing,
    Drawings,
    Onion,
    /// One of the annotation tools, in their order.
    Tool(usize),
    Bookmark,
    PreviousBookmark,
    NextBookmark,
    Note,
    Comment,
    Fit,
    Viewer,
    Full,
    Pin,
    Brighter,
    Fainter,
    Red,
    Green,
    Blue,
    Luma,
}

struct Entry {
    command: Command,
    /// Its name in the file.
    id: &'static str,
    name: &'static str,
    keys: &'static str,
    /// Works too, unless another command has it.
    also: &'static str,
}

const fn entry(
    command: Command,
    id: &'static str,
    name: &'static str,
    keys: &'static str,
) -> Entry {
    Entry {
        command,
        id,
        name,
        keys,
        also: "",
    }
}

const COUNT: usize = 44;
const ENTRIES: [Entry; COUNT] = [
    entry(Command::Open, "open", "동영상 불러오기", "Ctrl+O"),
    entry(Command::Save, "save", "프로젝트 저장", "Ctrl+S"),
    entry(
        Command::SaveAs,
        "save-as",
        "다른 이름으로 저장",
        "Ctrl+Shift+S",
    ),
    entry(Command::Export, "export", "내보내기", "Ctrl+E"),
    entry(Command::Settings, "settings", "설정", "Ctrl+Comma"),
    entry(Command::Play, "play", "재생 / 일시정지", "Space"),
    entry(Command::Back, "back", "이전 프레임", "Left"),
    entry(Command::Forward, "forward", "다음 프레임", "Right"),
    entry(
        Command::SkipBack,
        "skip-back",
        "여러 프레임 뒤로",
        "Shift+Left",
    ),
    entry(
        Command::SkipForward,
        "skip-forward",
        "여러 프레임 앞으로",
        "Shift+Right",
    ),
    entry(Command::First, "first", "처음으로", "Home"),
    entry(Command::Last, "last", "끝으로", "End"),
    entry(Command::Repeat, "repeat", "구간 반복", "Shift+R"),
    entry(Command::Mute, "mute", "음소거", "M"),
    entry(Command::Undo, "undo", "주석 실행 취소", "Ctrl+Z"),
    Entry {
        also: "Ctrl+Shift+Z",
        ..entry(Command::Redo, "redo", "주석 다시 실행", "Ctrl+Y")
    },
    Entry {
        also: "Backspace",
        ..entry(Command::Delete, "delete", "주석 삭제", "Delete")
    },
    // These keys show < and > too, for which Shift is held.
    Entry {
        also: "Shift+Comma",
        ..entry(
            Command::PreviousDrawing,
            "previous-drawing",
            "이전 주석",
            "Comma",
        )
    },
    Entry {
        also: "Shift+Period",
        ..entry(Command::NextDrawing, "next-drawing", "다음 주석", "Period")
    },
    entry(Command::Drawings, "drawings", "주석 표시", "H"),
    entry(Command::Onion, "onion", "어니언 스케치", "Shift+O"),
    entry(Command::Tool(0), "tool-select", "선택 도구", "V"),
    entry(Command::Tool(1), "tool-pencil", "연필 도구", "P"),
    entry(Command::Tool(2), "tool-eraser", "지우개 도구", "E"),
    entry(Command::Tool(3), "tool-text", "텍스트 도구", "T"),
    entry(Command::Tool(4), "tool-arrow", "화살표 도구", "A"),
    entry(Command::Tool(5), "tool-line", "직선 도구", "L"),
    entry(Command::Tool(6), "tool-rectangle", "사각형 도구", "R"),
    entry(Command::Tool(7), "tool-circle", "원 도구", "C"),
    entry(Command::Bookmark, "bookmark", "북마크 추가 / 삭제", "K"),
    entry(
        Command::PreviousBookmark,
        "previous-bookmark",
        "이전 북마크",
        "Alt+Comma",
    ),
    entry(
        Command::NextBookmark,
        "next-bookmark",
        "다음 북마크",
        "Alt+Period",
    ),
    entry(Command::Note, "note", "현재 프레임 메모", "N"),
    entry(Command::Comment, "comment", "댓글 달기", "Shift+N"),
    entry(Command::Fit, "fit", "화면 맞추기", "F"),
    entry(Command::Viewer, "viewer", "뷰어 모드", "Shift+F"),
    entry(Command::Full, "full", "전체화면", "F11"),
    entry(Command::Pin, "pin", "맨 위에 고정", ""),
    entry(Command::Brighter, "opacity-up", "영상 더 진하게", "Up"),
    entry(Command::Fainter, "opacity-down", "영상 더 흐리게", "Down"),
    entry(Command::Red, "channel-red", "R 채널 보기", "Alt+R"),
    entry(Command::Green, "channel-green", "G 채널 보기", "Alt+G"),
    entry(Command::Blue, "channel-blue", "B 채널 보기", "Alt+B"),
    entry(Command::Luma, "channel-luma", "휘도 보기", "Alt+Y"),
];

/// Names of the groups with the number of commands in each.
pub const GROUPS: [(&str, usize); 5] = [
    ("파일", 5),
    ("재생", 9),
    ("주석", 15),
    ("북마크와 피드백", 5),
    ("화면", 10),
];

impl Command {
    pub fn all() -> impl Iterator<Item = Self> {
        ENTRIES.iter().map(|entry| entry.command)
    }

    fn index(self) -> usize {
        ENTRIES
            .iter()
            .position(|entry| entry.command == self)
            .unwrap_or(0)
    }

    pub fn id(self) -> &'static str {
        ENTRIES[self.index()].id
    }
    pub fn name(self) -> &'static str {
        tr(ENTRIES[self.index()].name)
    }

    /// Works on the first screen and next to a text field too.
    pub fn is_general(self) -> bool {
        matches!(
            self,
            Self::Open | Self::Save | Self::SaveAs | Self::Export | Self::Settings
        )
    }

    /// Goes on while the key is held.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Self::Back
                | Self::Forward
                | Self::SkipBack
                | Self::SkipForward
                | Self::Undo
                | Self::Redo
                | Self::PreviousDrawing
                | Self::NextDrawing
                | Self::Delete
                | Self::Brighter
                | Self::Fainter
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    pub key: Key,
    ctrl: bool,
    shift: bool,
    alt: bool,
}

impl Keys {
    pub fn new(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            ctrl: modifiers.ctrl || modifiers.command,
            shift: modifiers.shift,
            alt: modifiers.alt,
        }
    }

    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('+').rev();
        let key = Key::from_name(parts.next()?)?;
        let mut keys = Self::new(key, Modifiers::NONE);
        for part in parts {
            match part {
                "Ctrl" => keys.ctrl = true,
                "Shift" => keys.shift = true,
                "Alt" => keys.alt = true,
                _ => return None,
            }
        }
        Some(keys)
    }

    fn write(self, key: &str) -> String {
        let mut text = String::new();
        for (on, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if on {
                text.push_str(name);
            }
        }
        text + key
    }

    /// As people read it.
    pub fn text(self) -> String {
        let name = match self.key {
            Key::ArrowLeft => "←",
            Key::ArrowRight => "→",
            Key::ArrowUp => "↑",
            Key::ArrowDown => "↓",
            Key::Comma => ",",
            Key::Period => ".",
            key => key.symbol_or_name(),
        };
        self.write(name)
    }

    /// Without these a letter would be missing while something is typed.
    fn is_safe_in_text(self) -> bool {
        let plain = Key::F1..=Key::F35;
        self.ctrl || self.alt || plain.contains(&self.key)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shortcuts([Option<Keys>; COUNT]);

impl Default for Shortcuts {
    fn default() -> Self {
        Self(std::array::from_fn(|index| {
            Keys::parse(ENTRIES[index].keys)
        }))
    }
}

impl Shortcuts {
    pub fn keys(&self, command: Command) -> Option<Keys> {
        self.0[command.index()]
    }

    pub fn is_default(&self, command: Command) -> bool {
        self.keys(command) == Keys::parse(ENTRIES[command.index()].keys)
    }

    /// Give a command other keys, or none. Returns the command that had them before.
    pub fn assign(&mut self, command: Command, keys: Option<Keys>) -> Option<Command> {
        let before = keys.and_then(|keys| {
            let at = self.0.iter().position(|known| *known == Some(keys))?;
            self.0[at] = None;
            Some(ENTRIES[at].command)
        });
        self.0[command.index()] = keys;
        before.filter(|before| *before != command)
    }

    /// The original keys of one command.
    pub fn restore(&mut self, command: Command) -> Option<Command> {
        self.assign(command, Keys::parse(ENTRIES[command.index()].keys))
    }

    fn find(&self, keys: Keys) -> Option<Command> {
        let at = self
            .0
            .iter()
            .position(|known| *known == Some(keys))
            .or_else(|| {
                let mut entries = ENTRIES.iter();
                entries.position(|entry| Keys::parse(entry.also) == Some(keys))
            })?;
        Some(ENTRIES[at].command)
    }

    /// Take the pressed keys that belong to a wanted command out of the input.
    pub fn take(&self, ctx: &Context, general: bool) -> Vec<Command> {
        let typing = ctx.wants_keyboard_input();
        let mut pressed = Vec::new();
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                let keys = Keys::new(*key, *modifiers);
                let Some(command) = self.find(keys) else {
                    return true;
                };
                if command.is_general() != general || typing && !keys.is_safe_in_text() {
                    return true;
                }
                if !*repeat || command.repeats() {
                    pressed.push(command);
                }
                false
            });
        });
        pressed
    }

    pub fn read(value: &Value) -> Self {
        let mut shortcuts = Self::default();
        for (index, entry) in ENTRIES.iter().enumerate() {
            if let Some(text) = value.get(entry.id).and_then(Value::as_str) {
                let keys = Keys::parse(text);
                if text.is_empty() || keys.is_some() {
                    shortcuts.0[index] = keys;
                }
            }
        }
        // New commands of a later version don't take keys that were given away.
        for (index, entry) in ENTRIES.iter().enumerate() {
            let chosen = value.get(entry.id).is_some();
            let keys = shortcuts.0[index];
            let taken = |other: usize| {
                let earlier = value.get(ENTRIES[other].id).is_some();
                other != index
                    && shortcuts.0[other] == keys
                    && (!chosen || earlier && other < index)
            };
            if keys.is_some() && (0..COUNT).any(taken) {
                shortcuts.0[index] = None;
            }
        }
        shortcuts
    }

    /// Only what differs from the original keys.
    pub fn write(&self) -> Value {
        let mut map = Map::new();
        for (entry, keys) in ENTRIES.iter().zip(&self.0) {
            if !self.is_default(entry.command) {
                let text = keys.map_or(String::new(), |keys| keys.write(keys.key.name()));
                map.insert(entry.id.into(), Value::String(text));
            }
        }
        Value::Object(map)
    }

    /// Make the keys known to menus and tooltips.
    pub fn publish(&self, ctx: &Context) {
        ctx.data_mut(|data| data.insert_temp(Id::new("shortcuts"), self.clone()));
    }
}

/// The present keys of a command for a menu, or nothing.
pub fn hint(ctx: &Context, command: Command) -> String {
    let known = ctx.data(|data| data.get_temp::<Shortcuts>(Id::new("shortcuts")));
    let keys = known.unwrap_or_default().keys(command);
    keys.map_or(String::new(), Keys::text)
}

/// A name for a tooltip with the keys behind it.
pub fn with_hint(ctx: &Context, name: &str, command: Command) -> String {
    match hint(ctx, command) {
        keys if keys.is_empty() => name.into(),
        keys => format!("{name} ({keys})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_readable_keys_that_no_other_one_has() {
        let shortcuts = Shortcuts::default();
        assert_eq!(GROUPS.iter().map(|group| group.1).sum::<usize>(), COUNT);
        for (index, entry) in ENTRIES.iter().enumerate() {
            assert_eq!(entry.command.index(), index);
            let keys = shortcuts.0[index];
            assert_eq!(keys.is_none(), entry.keys.is_empty(), "{}", entry.name);
            assert!(entry.also.is_empty() || Keys::parse(entry.also).is_some());
            let same = shortcuts.0.iter().filter(|other| **other == keys).count();
            assert_eq!(same, 1, "{}", entry.name);
        }
        let keys = shortcuts.keys(Command::SkipBack).unwrap();
        assert_eq!(keys.text(), "Shift+←");
        assert_eq!(Shortcuts::read(&shortcuts.write()), shortcuts);
    }

    #[test]
    fn keys_move_to_the_command_that_gets_them_and_are_remembered() {
        let mut shortcuts = Shortcuts::default();
        let fit = shortcuts.keys(Command::Fit);
        assert_eq!(shortcuts.assign(Command::Pin, fit), Some(Command::Fit));
        assert_eq!(shortcuts.assign(Command::Pin, fit), None);
        assert_eq!(shortcuts.find(fit.unwrap()), Some(Command::Pin));
        let read = Shortcuts::read(&shortcuts.write());
        assert_eq!(read, shortcuts);
        assert_eq!(shortcuts.restore(Command::Fit), Some(Command::Pin));
        assert_eq!(shortcuts, Shortcuts::default());

        // The second keys work until another command gets them.
        let also = Keys::parse("Backspace").unwrap();
        assert_eq!(shortcuts.find(also), Some(Command::Delete));
        shortcuts.assign(Command::Pin, Some(also));
        assert_eq!(shortcuts.find(also), Some(Command::Pin));
        // Nothing useful in the file changes nothing.
        let broken = serde_json::json!({"fit": "Ctrl+Nonsense", "play": 3, "pin": "K"});
        let read = Shortcuts::read(&broken);
        assert_eq!(read.keys(Command::Fit), fit);
        assert_eq!(read.keys(Command::Pin), Keys::parse("K"));
        assert_eq!(read.keys(Command::Bookmark), None);
    }
}
