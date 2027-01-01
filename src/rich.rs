//! Text that is kept as Markdown but always shown as it will look. Marks such as the stars around
//! bold words turn into the look itself while they are typed.
use crate::{lang::tr, visual::*};
use eframe::egui::{
    self, Color32, FontId, Id, Response, Sense, Stroke, TextFormat, Ui,
    text::{CCursor, CCursorRange, LayoutJob},
    vec2,
};

/// In front of the lines of a list and of a quotation.
const BULLET: &str = "• ";
const QUOTE: &str = "▎ ";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    /// From 1, the largest, to 3. All letters of a line have the same.
    heading: u8,
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Bold,
    Italic,
    Strike,
    Code,
}

impl Mark {
    const ALL: [(Self, &str); 5] = [
        (Self::Bold, "**"),
        (Self::Strike, "~~"),
        (Self::Italic, "*"),
        (Self::Italic, "_"),
        (Self::Code, "`"),
    ];

    fn of(self, style: &mut Style) -> &mut bool {
        match self {
            Self::Bold => &mut style.bold,
            Self::Italic => &mut style.italic,
            Self::Strike => &mut style.strike,
            Self::Code => &mut style.code,
        }
    }
}

/// Plain letters, each with its look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rich {
    letters: Vec<char>,
    looks: Vec<Style>,
}

/// Where a mark ends that begins at `from`, if it is one.
fn closing(line: &[char], from: usize, mark: &[char], kind: Mark) -> Option<usize> {
    let size = mark.len();
    let begins = |at: usize| line[at..].starts_with(mark);
    let first = *line.get(from + size)?;
    if first.is_whitespace() {
        return None;
    }
    let wordy = |at: Option<usize>| {
        at.and_then(|at| line.get(at))
            .is_some_and(|letter| letter.is_alphanumeric())
    };
    if mark == ['_'] && wordy(from.checked_sub(1)) {
        return None;
    }
    let mut at = from + size;
    while at < line.len() {
        if line[at] == '\\' && kind != Mark::Code {
            at += 2;
            continue;
        }
        // A star of a pair belongs to bold letters.
        if mark == ['*'] && line[at..].starts_with(&['*', '*']) {
            at += 2;
            continue;
        }
        if begins(at)
            && at > from + size
            && !line[at - 1].is_whitespace()
            && !(mark == ['_'] && wordy(Some(at + 1)))
        {
            return Some(at);
        }
        at += 1;
    }
    None
}

impl Rich {
    pub fn parse(markdown: &str) -> Self {
        let mut rich = Self::default();
        for (index, line) in markdown.lines().enumerate() {
            if index > 0 {
                rich.push('\n', Style::default());
            }
            let mut line = line.trim_end();
            let mut look = Style::default();
            let level = line.bytes().take_while(|&byte| byte == b'#').count();
            if let (1..=6, Some(rest)) = (level, line[level..].strip_prefix(' ')) {
                look.heading = level.min(3) as u8;
                line = rest.trim_start();
            } else {
                for (marks, sign) in [(&["- ", "* ", "+ "][..], BULLET), (&["> "][..], QUOTE)] {
                    if let Some(rest) = marks.iter().find_map(|mark| line.strip_prefix(mark)) {
                        sign.chars().for_each(|letter| rich.push(letter, look));
                        line = rest;
                        break;
                    }
                }
            }
            rich.parse_line(&line.chars().collect::<Vec<_>>(), look);
        }
        rich
    }

    fn parse_line(&mut self, line: &[char], mut look: Style) {
        let mut open: Vec<(Mark, usize)> = Vec::new();
        let mut at = 0;
        'letters: while at < line.len() {
            if let Some(index) = open.iter().position(|(_, end)| *end == at) {
                let (kind, _) = open.remove(index);
                *kind.of(&mut look) = false;
                at += if matches!(kind, Mark::Bold | Mark::Strike) {
                    2
                } else {
                    1
                };
                continue;
            }
            if look.code {
                self.push(line[at], look);
                at += 1;
                continue;
            }
            if line[at] == '\\'
                && let Some(next) = line.get(at + 1)
                && next.is_ascii_punctuation()
            {
                self.push(*next, look);
                at += 2;
                continue;
            }
            for (kind, mark) in Mark::ALL {
                let mark: Vec<_> = mark.chars().collect();
                if line[at..].starts_with(&mark)
                    && !*kind.of(&mut look)
                    && let Some(end) = closing(line, at, &mark, kind)
                {
                    open.push((kind, end));
                    *kind.of(&mut look) = true;
                    at += mark.len();
                    continue 'letters;
                }
            }
            self.push(line[at], look);
            at += 1;
        }
    }

    fn push(&mut self, letter: char, look: Style) {
        self.letters.push(letter);
        self.looks.push(look);
    }

    pub fn text(&self) -> String {
        self.letters.iter().collect()
    }

    pub fn is_blank(&self) -> bool {
        self.letters.iter().all(|letter| {
            letter.is_whitespace() || BULLET.contains(*letter) || QUOTE.contains(*letter)
        })
    }

    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let mut from = 0;
        for line in self.letters.split(|letter| *letter == '\n') {
            if from > 0 {
                out.push('\n');
            }
            let looks = &self.looks[from..from + line.len()];
            from += line.len() + 1;
            self.write_line(line, looks, &mut out);
        }
        out.trim_end().to_owned()
    }

    fn write_line(&self, mut line: &[char], mut looks: &[Style], out: &mut String) {
        let level = looks.iter().map(|look| look.heading).max().unwrap_or(0);
        if level > 0 {
            out.push_str(&"#".repeat(usize::from(level)));
            out.push(' ');
        } else {
            let sign = [(BULLET, "- "), (QUOTE, "> ")]
                .into_iter()
                .find(|(sign, _)| line.iter().take(2).copied().eq(sign.chars()));
            if let Some((_, mark)) = sign {
                out.push_str(mark);
                (line, looks) = (&line[2..], &looks[2..]);
            } else {
                let text: String = line.iter().collect();
                let level = text.len() - text.trim_start_matches('#').len();
                if (level > 0 && text[level..].starts_with(' '))
                    || ["- ", "+ ", "> "].iter().any(|mark| text.starts_with(mark))
                {
                    out.push('\\');
                }
            }
        }
        // Marks have to touch the letters, so blanks at the ends of a part have no look.
        let mut looks = looks.to_vec();
        for (kind, _) in Mark::ALL {
            let mut blank = 0;
            for at in 0..=looks.len() {
                let on = at < looks.len() && *kind.of(&mut looks[at]);
                if on && !line[at].is_whitespace() {
                    blank = 0;
                    continue;
                }
                let begins = on && (at == 0 || !*kind.of(&mut looks[at - 1]));
                if begins {
                    *kind.of(&mut looks[at]) = false;
                } else if on {
                    blank += 1;
                } else {
                    for look in &mut looks[at - blank..at] {
                        *kind.of(look) = false;
                    }
                    blank = 0;
                }
            }
        }
        let order = [
            (Mark::Bold, "**"),
            (Mark::Italic, "*"),
            (Mark::Strike, "~~"),
        ];
        let mut now = Style::default();
        for at in 0..=line.len() {
            let mut next = looks.get(at).copied().unwrap_or_default();
            let changed = order
                .iter()
                .any(|(kind, _)| *kind.of(&mut next) != *kind.of(&mut now));
            if now.code && (changed || !next.code) {
                out.push('`');
                now.code = false;
            }
            for (kind, mark) in order {
                if *kind.of(&mut next) != *kind.of(&mut now) {
                    out.push_str(mark);
                }
            }
            if next.code && !now.code {
                out.push('`');
            }
            now = next;
            let Some(&letter) = line.get(at) else { break };
            if !next.code && matches!(letter, '*' | '`' | '\\' | '~' | '_') {
                out.push('\\');
            }
            if !(next.code && letter == '`') {
                out.push(letter);
            }
        }
    }

    pub fn job(&self, size: f32, ink: Color32, width: f32) -> LayoutJob {
        layout(&self.letters, &self.looks, size, ink, width)
    }

    fn line_start(&self, at: usize) -> usize {
        let before = self.letters[..at].iter().rposition(|l| *l == '\n');
        before.map_or(0, |at| at + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        let after = self.letters[at..].iter().position(|l| *l == '\n');
        after.map_or(self.letters.len(), |more| at + more)
    }

    fn replace(&mut self, range: std::ops::Range<usize>, new: &[char], look: Style) {
        self.letters.splice(range.clone(), new.iter().copied());
        self.looks
            .splice(range, std::iter::repeat_n(look, new.len()));
    }

    /// The look of what is typed at a place.
    fn look_at(&self, at: usize) -> Style {
        let before = at.checked_sub(1).filter(|&at| self.letters[at] != '\n');
        let near = before.or((at < self.letters.len() && self.letters[at] != '\n').then_some(at));
        near.map_or(Style::default(), |at| self.looks[at])
    }
}

/// What changed between two texts: the part of the old one, and how much is new there.
fn change(old: &[char], new: &[char], cursor: usize) -> (std::ops::Range<usize>, usize) {
    let most = old.len().min(new.len());
    let after = new.len().saturating_sub(cursor).min(most);
    let pairs = old.iter().rev().zip(new.iter().rev());
    let after = pairs.take(after).take_while(|(a, b)| a == b).count();
    let pairs = old.iter().zip(new);
    let before = pairs.take(most - after).take_while(|(a, b)| a == b).count();
    (before..old.len() - after, new.len() - after - before)
}

fn layout(letters: &[char], looks: &[Style], size: f32, ink: Color32, width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let mut at = 0;
    let mut quoted = false;
    while at < letters.len() {
        let first = at == 0 || letters[at - 1] == '\n';
        if first {
            quoted = letters[at..].iter().take(2).copied().eq(QUOTE.chars());
        }
        let sign = first && (quoted || letters[at..].iter().take(2).copied().eq(BULLET.chars()));
        let look = looks.get(at).copied().unwrap_or_default();
        let mut end = at + 1;
        while end < letters.len()
            && letters[end - 1] != '\n'
            && looks.get(end).copied().unwrap_or_default() == look
            && !(sign && end == at + 1)
        {
            end += 1;
        }
        let size = size * [1.0, 1.5, 1.27, 1.12][usize::from(look.heading.min(3))];
        let mut font = if look.code {
            FontId::monospace(size * 0.95)
        } else {
            FontId::proportional(size)
        };
        if (look.bold || look.heading > 0) && !look.code {
            font = heavy(size);
        }
        let color = match (sign, quoted, look.bold || look.heading > 0) {
            (true, ..) => accent(),
            (_, true, _) => MUTED,
            (_, _, true) => STRONG,
            _ => ink,
        };
        let mut format = TextFormat::simple(font, color);
        format.italics = look.italic;
        if look.strike {
            format.strikethrough = Stroke::new(1.2_f32, color);
        }
        if look.code {
            format.background = SELECTED;
            format.color = SAND;
        }
        let part: String = letters[at..end].iter().collect();
        job.append(&part, 0.0, format);
        at = end;
    }
    if letters.is_empty() {
        job.append("", 0.0, TextFormat::simple(FontId::proportional(size), ink));
    }
    job
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Mark(Mark),
    Heading,
    Sign(&'static str),
}

/// A field to write in, with the buttons above it.
pub struct Editor {
    pub rich: Rich,
    /// How the next letter at this place looks, where that differs from the one before.
    next: Option<(usize, Style)>,
    composing: bool,
    /// What is new came from the clipboard.
    pasted: bool,
    pub focus: bool,
}

impl Editor {
    pub fn new(markdown: &str) -> Self {
        Self {
            rich: Rich::parse(markdown),
            next: None,
            composing: false,
            pasted: false,
            focus: true,
        }
    }

    /// Follow what was typed, and turn finished marks into looks. Returns the new cursor.
    fn typed(&mut self, text: &str, cursor: usize, composing: bool) -> usize {
        let new: Vec<char> = text.chars().collect();
        let (gone, count) = change(&self.rich.letters, &new, cursor);
        let at = gone.start;
        let look = match self.next {
            // What is being composed gets replaced again and again.
            _ if !gone.is_empty() => self.rich.looks[at],
            Some((place, look)) if place == at => look,
            _ => self.rich.look_at(at),
        };
        let removed = self.rich.letters[gone.clone()].to_vec();
        let added = new[at..at + count].to_vec();
        self.rich.replace(gone, &added, look);
        if composing || (added.is_empty() && removed.is_empty()) {
            return cursor;
        }
        self.next = None;
        let rich = &mut self.rich;
        if added.is_empty() {
            // Half of a sign is none.
            let sign = [BULLET, QUOTE].map(|sign| sign.chars().next());
            if removed == [' ']
                && at > 0
                && rich.line_start(at) + 1 == at
                && sign.contains(&Some(rich.letters[at - 1]))
            {
                rich.replace(at - 1..at, &[], look);
                return at - 1;
            }
            return cursor;
        }
        if std::mem::take(&mut self.pasted) {
            // Perhaps with marks.
            let plain = Rich::parse(&added.iter().collect::<String>());
            let more = plain.letters.len();
            let range = at..at + count;
            rich.letters.splice(range.clone(), plain.letters);
            rich.looks.splice(range, plain.looks);
            return at + more;
        }
        match added.last() {
            Some('\n') => self.new_line(at + count - 1),
            Some(' ') => self.begin_line(cursor),
            Some('*' | '_' | '~' | '`') if !look.code || added == ['`'] => self.close_mark(cursor),
            _ => cursor,
        }
    }

    /// A list goes on in the next line, and ends with an empty one.
    fn new_line(&mut self, at: usize) -> usize {
        let rich = &mut self.rich;
        let plain = Style::default();
        rich.looks[at] = plain;
        let start = rich.line_start(at);
        let line: String = rich.letters[start..at].iter().collect();
        let number = line.split_once(". ").and_then(|(number, rest)| {
            let number: u32 = number.parse().ok()?;
            Some((format!("{number}. "), format!("{}. ", number + 1), rest))
        });
        let signs = [BULLET, QUOTE].into_iter().find_map(|sign| {
            let rest = line.strip_prefix(sign)?;
            Some((sign.to_owned(), sign.to_owned(), rest))
        });
        let mut cursor = at + 1;
        if let Some((sign, next, rest)) = signs.or(number) {
            if rest.trim().is_empty() {
                rich.replace(start..at + 1, &[], plain);
                cursor = start;
            } else {
                let next: Vec<_> = next.chars().collect();
                rich.replace(cursor..cursor, &next, plain);
                cursor += next.len();
            }
            debug_assert!(!sign.is_empty());
        }
        self.next = Some((cursor, plain));
        cursor
    }

    /// The marks that stand in front of a whole line.
    fn begin_line(&mut self, cursor: usize) -> usize {
        let start = self.rich.line_start(cursor);
        let typed: String = self.rich.letters[start..cursor].iter().collect();
        match typed.as_str() {
            "# " | "## " | "### " => {
                self.rich.replace(start..cursor, &[], Style::default());
                let heading = typed.len() as u8 - 1;
                let end = self.rich.line_end(start);
                for look in &mut self.rich.looks[start..end] {
                    look.heading = heading;
                }
                let look = Style {
                    heading,
                    ..Style::default()
                };
                self.next = Some((start, look));
                start
            }
            "- " | "* " | "+ " | "> " => {
                let sign = if typed == "> " { QUOTE } else { BULLET };
                let sign: Vec<_> = sign.chars().collect();
                self.rich.replace(start..cursor, &sign, Style::default());
                self.next = Some((start + 2, Style::default()));
                start + 2
            }
            _ => cursor,
        }
    }

    /// The last letter may finish a pair of marks.
    fn close_mark(&mut self, cursor: usize) -> usize {
        let start = self.rich.line_start(cursor);
        let line = self.rich.letters[start..cursor].to_vec();
        for (kind, mark) in Mark::ALL {
            let mark: Vec<_> = mark.chars().collect();
            let size = mark.len();
            let Some(end) = line
                .len()
                .checked_sub(size)
                .filter(|_| line.ends_with(&mark))
            else {
                continue;
            };
            let single = mark == ['*'];
            let star = |at: Option<usize>| at.and_then(|at| line.get(at)) == Some(&'*');
            if single && star(end.checked_sub(1)) {
                continue;
            }
            let from = (0..end).rev().find(|&from| {
                line[from..].starts_with(&mark)
                    && from + size < end
                    && !(single && (star(from.checked_sub(1)) || star(Some(from + 1))))
                    && closing(&line, from, &mark, kind) == Some(end)
            });
            let Some(from) = from else { continue };
            let (from, end) = (start + from, start + end);
            for look in &mut self.rich.looks[from..end] {
                *kind.of(look) = true;
            }
            let mut after = self.rich.looks[end];
            *kind.of(&mut after) = false;
            self.rich.replace(end..end + size, &[], after);
            self.rich.replace(from..from + size, &[], after);
            let cursor = cursor - 2 * size;
            self.next = Some((cursor, after));
            return cursor;
        }
        cursor
    }

    fn is_on(&self, tool: Tool, range: (usize, usize)) -> bool {
        let (from, to) = range;
        let start = self.rich.line_start(from);
        match tool {
            Tool::Mark(kind) if from < to => self.rich.looks[from..to]
                .iter()
                .zip(&self.rich.letters[from..to])
                .filter(|(_, letter)| !letter.is_whitespace())
                .all(|(look, _)| *kind.of(&mut { *look })),
            Tool::Mark(kind) => *kind.of(&mut self.pending(from)),
            Tool::Heading => self.pending(from).heading > 0,
            Tool::Sign(sign) => self.rich.letters[start..]
                .iter()
                .take(2)
                .copied()
                .eq(sign.chars()),
        }
    }

    fn pending(&self, at: usize) -> Style {
        match self.next {
            Some((place, look)) if place == at => look,
            _ => self.rich.look_at(at),
        }
    }

    /// Use a button or its keys on what is selected. Returns the new selection.
    fn apply(&mut self, tool: Tool, range: (usize, usize)) -> (usize, usize) {
        let (from, to) = range;
        let on = !self.is_on(tool, range);
        match tool {
            Tool::Mark(kind) if from < to => {
                for look in &mut self.rich.looks[from..to] {
                    *kind.of(look) = on;
                }
                range
            }
            Tool::Mark(kind) => {
                let mut look = self.pending(from);
                *kind.of(&mut look) = on;
                self.next = Some((from, look));
                range
            }
            Tool::Heading => {
                let heading = if on { 2 } else { 0 };
                let (start, end) = (self.rich.line_start(from), self.rich.line_end(to));
                for (look, letter) in self.rich.looks[start..end]
                    .iter_mut()
                    .zip(&self.rich.letters[start..end])
                {
                    look.heading = if *letter == '\n' { 0 } else { heading };
                }
                let mut look = self.pending(from);
                look.heading = heading;
                self.next = Some((from, look));
                range
            }
            Tool::Sign(sign) => {
                let mut starts = vec![self.rich.line_start(from)];
                starts.extend(
                    (from..to)
                        .filter(|&at| self.rich.letters[at] == '\n')
                        .map(|at| at + 1),
                );
                let (mut first, mut last) = (from, to);
                for start in starts.into_iter().rev() {
                    let before = self.rich.letters.len();
                    let has = [BULLET, QUOTE].iter().any(|sign| {
                        let line = self.rich.letters[start..].iter().take(2);
                        line.copied().eq(sign.chars())
                    });
                    if has {
                        self.rich.replace(start..start + 2, &[], Style::default());
                    }
                    if on {
                        let sign: Vec<_> = sign.chars().collect();
                        self.rich.replace(start..start, &sign, Style::default());
                    }
                    let now = self.rich.letters.len();
                    let moved = |at: usize| (at + now).saturating_sub(before).max(start);
                    last = moved(last);
                    if start <= from {
                        first = moved(first);
                    }
                }
                self.next = None;
                (first, last)
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, id: Id, hint: &str, height: f32) -> Response {
        let (bold, italic) = ui.input_mut(|input| {
            let mut pressed = |key| input.consume_key(egui::Modifiers::COMMAND, key);
            (pressed(egui::Key::B), pressed(egui::Key::I))
        });
        let mut used = if bold {
            Some(Tool::Mark(Mark::Bold))
        } else {
            italic.then_some(Tool::Mark(Mark::Italic))
        };
        let load = |ui: &Ui| egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let selected = |ui: &Ui, rich: &Rich| {
            let end = rich.letters.len();
            let range = load(ui).cursor.char_range();
            range.map_or((end, end), |range| {
                let (a, b) = (range.primary.index.min(end), range.secondary.index.min(end));
                (a.min(b), a.max(b))
            })
        };
        let range = selected(ui, &self.rich);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (tool, name) in [
                (Tool::Mark(Mark::Bold), tr("굵게")),
                (Tool::Mark(Mark::Italic), tr("기울임")),
                (Tool::Mark(Mark::Strike), tr("취소선")),
                (Tool::Mark(Mark::Code), tr("코드")),
                (Tool::Heading, tr("제목")),
                (Tool::Sign(BULLET), tr("목록")),
                (Tool::Sign(QUOTE), tr("인용")),
            ] {
                if button(ui, tool, self.is_on(tool, range), name).clicked() {
                    used = Some(tool);
                }
            }
        });
        ui.add_space(6.0);
        let mut chosen = None;
        if let Some(tool) = used {
            chosen = Some(self.apply(tool, range));
            self.focus = true;
        }
        let set = |ui: &Ui, (from, to): (usize, usize)| {
            let mut state = load(ui);
            let range = CCursorRange::two(CCursor::new(from), CCursor::new(to));
            state.cursor.set_char_range(Some(range));
            state.store(ui.ctx(), id);
        };
        if let Some(chosen) = chosen {
            set(ui, chosen);
        }
        self.composing = composing(ui, self.composing);
        self.pasted = ui.input(|input| {
            let mut events = input.events.iter();
            events.any(|event| matches!(event, egui::Event::Paste(_)))
        });
        let before = self.rich.clone();
        let mut text = before.text();
        let mut layouter = |ui: &Ui, text: &str, width: f32| {
            let letters: Vec<char> = text.chars().collect();
            let mut looks = before.looks.clone();
            let (gone, count) = change(&before.letters, &letters, letters.len());
            let look = before.look_at(gone.start);
            looks.splice(gone, std::iter::repeat_n(look, count));
            let job = layout(&letters, &looks, SIZE, TEXT, width);
            ui.fonts(|fonts| fonts.layout_job(job))
        };
        let edit = egui::TextEdit::multiline(&mut text)
            .id(id)
            .frame(false)
            .margin(egui::Margin::symmetric(11, 9))
            .desired_width(f32::INFINITY)
            .desired_rows(4)
            .hint_text(egui::RichText::new(hint).size(SIZE).color(MUTED))
            .layouter(&mut layouter);
        let response = egui::Frame::new()
            .fill(SELECTED)
            .corner_radius(5)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(id.with("scroll"))
                    .max_height(height)
                    .show(ui, |ui| ui.add(edit))
                    .inner
            })
            .inner;
        if std::mem::take(&mut self.focus) {
            response.request_focus();
            if load(ui).cursor.char_range().is_none() {
                let end = self.rich.letters.len();
                set(ui, (end, end));
            }
        }
        let cursor = load(ui)
            .cursor
            .char_range()
            .map(|range| range.primary.index);
        if text != before.text() {
            let cursor = cursor.unwrap_or_else(|| text.chars().count());
            let now = self.typed(&text, cursor, self.composing);
            if now != cursor || self.rich.text() != text {
                set(ui, (now, now));
            }
            ui.ctx().request_repaint();
        } else if !self.composing
            && used.is_none()
            && self.next.is_some_and(|(place, _)| Some(place) != cursor)
        {
            self.next = None;
        }
        response
    }
}

/// Whether letters are still being put together after this frame, as they are in Korean.
pub fn composing(ui: &Ui, before: bool) -> bool {
    ui.input(|input| {
        let last = input.events.iter().rev().find_map(|event| match event {
            egui::Event::Ime(event) => Some(event),
            _ => None,
        });
        last.map_or(
            before,
            |event| matches!(event, egui::ImeEvent::Preedit(text) if !text.is_empty()),
        )
    })
}

const SIZE: f32 = 13.5;

fn button(ui: &mut Ui, tool: Tool, on: bool, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(27.0, 25.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
    if on || response.hovered() {
        let plate = if on { accent_fill() } else { SELECTED };
        fill(ui.painter(), rect, 5, plate);
    }
    let ink = if on { accent() } else { TEXT };
    let center = rect.center();
    let painter = ui.painter();
    match tool {
        Tool::Sign(sign) => {
            let listed = sign == BULLET;
            for row in [-4.5, 0.0, 4.5] {
                let y = center.y + row;
                let from = egui::pos2(center.x - 2.5, y);
                painter.line_segment([from, from + vec2(9.0, 0.0)], Stroke::new(1.4_f32, ink));
                if listed {
                    painter.circle_filled(egui::pos2(center.x - 6.0, y), 1.3, ink);
                }
            }
            if !listed {
                let at = |y: f32| center + vec2(-6.0, y);
                painter.line_segment([at(-6.0), at(6.0)], Stroke::new(2.0_f32, ink));
            }
        }
        _ => {
            let (sign, mut look) = match tool {
                Tool::Mark(Mark::Italic) => ("I", Style::default()),
                Tool::Mark(Mark::Strike) => ("S", Style::default()),
                Tool::Mark(Mark::Code) => ("<>", Style::default()),
                Tool::Heading => ("H", Style::default()),
                _ => ("B", Style::default()),
            };
            look.bold = !matches!(tool, Tool::Mark(Mark::Italic | Mark::Strike | Mark::Code));
            look.italic = tool == Tool::Mark(Mark::Italic);
            look.strike = tool == Tool::Mark(Mark::Strike);
            let letters: Vec<_> = sign.chars().collect();
            let looks = vec![look; letters.len()];
            let mut job = layout(&letters, &looks, 13.5, ink, f32::INFINITY);
            for section in &mut job.sections {
                section.format.color = ink;
            }
            let text = painter.layout_job(job);
            painter.galley(center - text.size() / 2.0, text, ink);
        }
    }
    response.on_hover_text(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Type one letter after the other, like a keyboard does.
    fn write(editor: &mut Editor, letters: &str) {
        let mut cursor = editor.rich.letters.len();
        for letter in letters.chars() {
            let mut text = editor.rich.letters.clone();
            text.insert(cursor, letter);
            let text: String = text.into_iter().collect();
            cursor = editor.typed(&text, cursor + 1, false);
        }
    }

    #[test]
    fn marks_disappear_as_soon_as_they_are_finished() {
        for (typed, shown, kept) in [
            ("**굵게** 보통", "굵게 보통", "**굵게** 보통"),
            ("a *b* c", "a b c", "a *b* c"),
            ("_이탈_ ~~취소~~", "이탈 취소", "*이탈* ~~취소~~"),
            ("`code` x", "code x", "`code` x"),
            ("# 제목\n본문", "제목\n본문", "# 제목\n본문"),
            ("- 하나\n둘\n\n끝", "• 하나\n• 둘\n끝", "- 하나\n- 둘\n끝"),
            ("1. a\nb", "1. a\n2. b", "1. a\n2. b"),
            ("> 인용", "▎ 인용", "> 인용"),
            ("2 * 3 * 4", "2 * 3 * 4", "2 \\* 3 \\* 4"),
            ("file_name_x", "file_name_x", "file\\_name\\_x"),
        ] {
            let mut editor = Editor::new("");
            write(&mut editor, typed);
            assert_eq!(editor.rich.text(), shown, "{typed}");
            assert_eq!(editor.rich.markdown(), kept, "{typed}");
            assert_eq!(Rich::parse(kept), editor.rich, "{typed}");
        }
    }

    #[test]
    fn markdown_survives_reading_and_writing() {
        for text in [
            "**a*b***c*",
            "***x** y* `z*`",
            "# A **b**\n\n- c\n- *d*\n> e",
            "\\- no list \\*no star\\*",
            "**굵게**바로 *다음*",
            "**열림 a * b ~~ `",
            "",
        ] {
            let once = Rich::parse(text);
            assert_eq!(Rich::parse(&once.markdown()), once, "{text}");
        }
        assert_eq!(Rich::parse("***both***").text(), "both");
        assert_eq!(Rich::parse("**열림").text(), "**열림");
    }

    #[test]
    fn composed_hangul_keeps_the_look_it_began_with() {
        let mut editor = Editor::new("");
        write(&mut editor, "**가**");
        for (text, composing) in [("가ㄴ", true), ("가나", true), ("가나", false)] {
            editor.typed(text, 2, composing);
        }
        assert_eq!(editor.rich.markdown(), "**가**나");
    }

    #[test]
    fn two_keys_in_one_frame_lose_nothing() {
        let mut editor = Editor::new("**x**");
        editor.typed("xa ", 3, false);
        assert_eq!(editor.rich.text(), "xa ");
        editor.typed("xa b\n", 5, false);
        assert_eq!(editor.rich.text(), "xa b\n");
        assert_eq!(editor.rich.markdown(), "**xa b**");
        editor.pasted = true;
        editor.typed("xa b\n*c* d", 10, false);
        assert_eq!(editor.rich.text(), "xa b\nc d");
    }

    #[test]
    fn buttons_change_what_is_selected() {
        let mut editor = Editor::new("one two\nthree");
        editor.apply(Tool::Mark(Mark::Bold), (4, 7));
        assert_eq!(editor.rich.markdown(), "one **two**\nthree");
        assert!(editor.is_on(Tool::Mark(Mark::Bold), (4, 7)));
        editor.apply(Tool::Mark(Mark::Bold), (4, 7));
        assert_eq!(editor.apply(Tool::Sign(BULLET), (4, 10)), (6, 14));
        assert_eq!(editor.rich.markdown(), "- one two\n- three");
        editor.apply(Tool::Sign(BULLET), (6, 14));
        editor.apply(Tool::Heading, (0, 0));
        assert_eq!(editor.rich.markdown(), "## one two\nthree");
    }
}
