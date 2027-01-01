//! Project files (`.frvm`) of the C++ version. The opened document is kept as it was read and only
//! the annotations that were edited are replaced, so everything else in it survives a save.

use crate::lang::{say, tr};
use crate::{
    annotation::Annotation,
    media,
    package::{self, Segment},
};
use filmcraft_media::{ByteReader, reader::FileReader};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fs,
    hash::{BuildHasher, Hasher, RandomState},
    io::Write,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

pub const EXTENSION: &str = "frvm";
const VERSION: u64 = 8;
const MAX_BYTES: u64 = 256 << 20;
const MAX_FRAME: u32 = 1_000_000;
const UNDO_STEPS: usize = 200;
const DEFAULT_LAYER: &str = "layer_default";

type Drawings = Vec<Annotation>;

/// What the file has to know about a video.
pub struct Media {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub frames: u32,
    pub sound: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct FrameNote {
    pub title: String,
    pub text: String,
}

/// A remark at a place of a picture, written in Markdown.
#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub id: String,
    pub frame: u32,
    /// Relative to the picture, like the drawings.
    pub at: [f32; 2],
    pub text: String,
}

impl Comment {
    fn read(value: &Value) -> Option<Self> {
        let frame = u32::try_from(value["frame"].as_u64()?).ok()?;
        let text = value["text"].as_str()?.to_owned();
        (frame <= MAX_FRAME && !text.trim().is_empty()).then_some(Self {
            id: value["id"].as_str().map_or_else(|| new_id("c"), Into::into),
            frame,
            at: read_board_position(&value["at"])?,
            text,
        })
    }

    fn to_json(&self) -> Value {
        json!({"id": self.id, "frame": self.frame, "at": self.at, "text": self.text})
    }
}

/// One step to undo: the keys it changed, and the frame to show for it.
struct Edit {
    frame: u32,
    changes: Vec<Change>,
}

struct Change {
    frame: u32,
    before: Option<Drawings>,
    after: Option<Drawings>,
}

pub type Keys = BTreeMap<u32, Drawings>;

#[derive(Default)]
struct Source {
    /// Position in the document; none until the video is saved for the first time.
    index: Option<usize>,
    path: Option<PathBuf>,
    segment: Option<Segment>,
    file_name: String,
    display_name: String,
    name_edited: bool,
    folder: String,
    folder_edited: bool,
    board_position: Option<[f32; 2]>,
    board_edited: bool,
    board_hidden: bool,
    /// First and last frame to play, unless it is all of the video.
    range: Option<(u32, u32)>,
    /// Where the playhead was left.
    playhead: u32,
    view_edited: bool,
    /// A key shows until the next one, like in the C++ version; an empty one shows nothing.
    keys: Keys,
    /// In the order of their frames.
    comments: Vec<Comment>,
    comments_edited: bool,
    notes: BTreeMap<u32, FrameNote>,
    note_edits: BTreeSet<u32>,
    bookmarks: BTreeSet<u32>,
    bookmark_edits: BTreeMap<u32, Option<Drawings>>,
    edited: bool,
    undo: VecDeque<Edit>,
    redo: Vec<Edit>,
}

struct Layer {
    id: String,
    visible: bool,
    locked: bool,
    opacity: f32,
}

pub struct Project {
    document: Value,
    pub path: Option<PathBuf>,
    sources: Vec<Source>,
    known: HashMap<PathBuf, usize>,
    folders: Vec<String>,
    folders_edited: bool,
    layers: Vec<Layer>,
    active_layer: String,
    pub dirty: bool,
    pub packed: bool,
}

pub fn new_id(prefix: &str) -> String {
    let random = RandomState::new().build_hasher().finish();
    format!("{prefix}{:012x}", random & 0xffff_ffff_ffff)
}

impl Default for Project {
    fn default() -> Self {
        let layer = json!({
            "id": DEFAULT_LAYER, "name": "Layer 1", "visible": true, "locked": false, "opacity": 1.0
        });
        let document = json!({
            "format": "FrameReview",
            "version": VERSION,
            "app": concat!("CHARONOS Rust ", env!("CARGO_PKG_VERSION")),
            "folders": [],
            "currentSession": 0,
            "sessions": [{
                "id": new_id("session_"),
                "name": "Session 1",
                "sources": [],
                "timeline": {"name": "Session 1", "sources": [], "clips": []},
                "layers": [layer],
                "activeLayer": DEFAULT_LAYER,
            }],
        });
        Self::from_document(document, None, &[]).expect("a valid empty project")
    }
}

impl Project {
    pub fn load(path: &Path) -> Result<Self, String> {
        let (bytes, segments) =
            package::read(path, MAX_BYTES).map_err(|error| error.to_string())?;
        let document = serde_json::from_slice(&bytes)
            .map_err(|error| say("프로젝트 파일 형식이 올바르지 않습니다: {}", &[&error]))?;
        Self::from_document(document, Some(path.into()), &segments)
    }

    fn from_document(
        document: Value,
        path: Option<PathBuf>,
        segments: &[Segment],
    ) -> Result<Self, String> {
        if document["version"].as_u64().unwrap_or(0) > VERSION {
            return Err(tr("이 프로젝트는 더 새로운 CHARONOS 버전에서 만들어졌습니다.").into());
        }
        let Some(place) = session_pointer(&document) else {
            return Err(tr("CHARONOS 프로젝트가 아니거나 너무 오래된 형식입니다.").into());
        };
        let session = document.pointer(&place).unwrap_or(&Value::Null);
        let folder = path.as_deref().and_then(project_folder);
        let mut files = None;
        let mut sources = Vec::new();
        for (index, source) in session["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let media = &source["media"];
            let video = media["type"] == "video";
            let of = |key: &str| media[key].as_str().unwrap_or_default();
            let embedded = media["embedded"].as_u64().map(|index| index as usize);
            let segment = embedded.and_then(|index| segments.get(index)).cloned();
            let file_name = if video {
                let saved = base_name(if of("path").is_empty() {
                    of("relativePath")
                } else {
                    of("path")
                });
                if saved.is_empty() {
                    base_name(of("fileName"))
                } else {
                    saved
                }
            } else {
                ""
            };
            let found = if segment.is_some() {
                let filename = Path::new(file_name);
                let safe = matches!(filename.components().next(), Some(Component::Normal(_)))
                    && filename.components().count() == 1
                    && media::supported_media(filename);
                let filename = if safe {
                    filename
                } else {
                    Path::new("video.mp4")
                };
                path.as_ref().map(|path| {
                    path.with_extension("frvm.media")
                        .join(index.to_string())
                        .join(filename)
                })
            } else if embedded.is_none() {
                folder.as_deref().filter(|_| video).and_then(|folder| {
                    find_media(folder, of("path"), of("relativePath"), &mut files)
                })
            } else {
                None
            };
            sources.push(Source {
                index: Some(index),
                file_name: file_name.into(),
                display_name: source["charonosDisplayName"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                path: found,
                segment,
                folder: source["folder"].as_str().unwrap_or_default().into(),
                keys: read_keys(&source["annotations"]),
                comments: {
                    let list = source["charonosComments"].as_array().into_iter().flatten();
                    let mut list: Vec<_> = list.filter_map(Comment::read).collect();
                    list.sort_by_key(|comment| comment.frame);
                    list
                },
                notes: read_notes(&source["notes"], &source["noteTitles"]),
                bookmarks: read_bookmarks(&source["keyframes"]),
                range: read_range(&source["charonosRange"]),
                playhead: source["charonosPlayhead"].as_u64().unwrap_or(0) as u32,
                board_hidden: source["charonosBoardHidden"].as_bool().unwrap_or(false),
                board_position: read_board_position(&source["charonosBoardPosition"]),
                ..Default::default()
            });
        }
        let layers: Vec<_> = session["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|layer| Layer {
                id: layer["id"].as_str().unwrap_or_default().into(),
                visible: layer["visible"].as_bool().unwrap_or(true),
                locked: layer["locked"].as_bool().unwrap_or(false),
                opacity: layer["opacity"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32,
            })
            .collect();
        let active = session["activeLayer"].as_str().unwrap_or_default();
        let active_layer = layers
            .iter()
            .find(|layer| layer.id == active)
            .or(layers.first())
            .map_or(DEFAULT_LAYER, |layer| &layer.id)
            .to_owned();
        let mut folders = Vec::new();
        let saved_folders = session["folders"]
            .as_array()
            .or_else(|| document["folders"].as_array());
        for name in saved_folders
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(sources.iter().map(|source| source.folder.as_str()))
        {
            if !name.is_empty() && !folders.iter().any(|folder| folder == name) {
                folders.push(name.to_owned());
            }
        }
        Ok(Self {
            document,
            path,
            sources,
            known: HashMap::new(),
            folders,
            folders_edited: false,
            layers,
            active_layer,
            dirty: false,
            packed: !segments.is_empty(),
        })
    }

    pub fn name(&self) -> Option<String> {
        let name = self.path.as_ref()?.file_stem()?;
        Some(name.to_string_lossy().into_owned())
    }

    /// Videos of the project that were found, in order.
    pub fn inputs(&self) -> Vec<media::Input> {
        self.sources
            .iter()
            .filter_map(|source| {
                Some(media::Input {
                    path: source.path.clone()?,
                    segment: source.segment.clone(),
                })
            })
            .collect()
    }

    #[cfg(test)]
    pub fn videos(&self) -> Vec<PathBuf> {
        self.inputs().into_iter().map(|input| input.path).collect()
    }

    pub fn missing(&self) -> Vec<&str> {
        let missing = self.sources.iter().filter(|source| source.path.is_none());
        let named = missing.filter(|source| !source.file_name.is_empty());
        named.map(|source| source.file_name.as_str()).collect()
    }

    /// Sources this version can't show, such as image sequences.
    pub fn unsupported(&self) -> usize {
        let named = |source: &&Source| source.file_name.is_empty() && source.index.is_some();
        self.sources.iter().filter(named).count()
    }

    /// The source of an open video. A missing one with the same file name is taken over.
    fn source(&mut self, video: &Path) -> &mut Source {
        if let Some(&index) = self.known.get(video) {
            return &mut self.sources[index];
        }
        let same = plain(video);
        let name = base_name(&same.to_string_lossy()).to_lowercase();
        let index = self
            .sources
            .iter()
            .position(|source| source.path.as_ref() == Some(&same))
            .or_else(|| {
                let mut matches = self.sources.iter().enumerate().filter(|(_, source)| {
                    source.path.is_none()
                        && !name.is_empty()
                        && source.file_name.to_lowercase() == name
                });
                let index = matches.next()?.0;
                matches.next().is_none().then_some(index)
            })
            .unwrap_or_else(|| {
                self.sources.push(Source::default());
                self.sources.len() - 1
            });
        self.known.insert(video.into(), index);
        let source = &mut self.sources[index];
        source.file_name = base_name(&same.to_string_lossy()).into();
        source.path = Some(same);
        source
    }

    fn known(&self, video: &Path) -> Option<&Source> {
        self.known.get(video).map(|&index| &self.sources[index])
    }

    /// Connect an imported video with its annotations.
    pub fn connect(&mut self, video: &Path) {
        self.source(video);
    }

    /// Connect a video that finished loading. True if the project didn't have it yet.
    pub fn attach_import(&mut self, video: &Path) -> bool {
        if self.known(video).is_some() {
            return false;
        }
        let resolved = plain(video);
        let linked = self.sources.iter().any(|source| {
            source.index.is_some() && source.path.as_deref() == Some(resolved.as_path())
        });
        self.connect(video);
        self.dirty |= !linked;
        !linked
    }

    pub fn folders(&self) -> &[String] {
        &self.folders
    }

    pub fn display_name<'a>(&'a self, clip: &'a media::Clip) -> &'a str {
        self.known(&clip.path)
            .map(|source| source.display_name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(&clip.name)
    }

    pub fn rename_video(&mut self, path: &Path, name: &str) {
        let source = self.source(path);
        let name = name.trim();
        if source.display_name != name {
            source.display_name = name.into();
            source.name_edited = true;
            self.dirty = true;
        }
    }

    pub fn folder_of(&self, video: &Path) -> &str {
        self.known(video).map_or("", |source| &source.folder)
    }

    pub fn move_video(&mut self, video: &Path, folder: &str) {
        if !folder.is_empty() && !self.folders.iter().any(|name| name == folder) {
            return;
        }
        let source = self.source(video);
        if source.folder != folder {
            source.folder = folder.to_owned();
            source.folder_edited = true;
            self.dirty = true;
        }
    }

    /// The first free name for a folder that was not given one.
    pub fn new_folder_name(&self) -> String {
        let taken = |name: &String| {
            let mut folders = self.folders.iter();
            folders.any(|folder| folder.to_lowercase() == *name)
        };
        let mut names = (1..).map(|number| format!("new folder{number}"));
        names.find(|name| !taken(name)).unwrap_or_default()
    }

    pub fn edit_folder(&mut self, old: Option<&str>, name: &str) -> Result<(), &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err(tr("폴더 이름을 입력하세요."));
        }
        if self.folders.iter().any(|folder| {
            Some(folder.as_str()) != old && folder.to_lowercase() == name.to_lowercase()
        }) {
            return Err(tr("이미 같은 이름의 폴더가 있습니다."));
        }
        match old {
            Some(old) if old != name => {
                let folder = self
                    .folders
                    .iter_mut()
                    .find(|folder| folder.as_str() == old)
                    .ok_or(tr("폴더를 찾을 수 없습니다."))?;
                *folder = name.to_owned();
                self.move_folder_members(old, name);
            }
            Some(_) => return Ok(()),
            None => self.folders.push(name.to_owned()),
        }
        self.folders_edited = true;
        self.dirty = true;
        Ok(())
    }

    pub fn remove_folder(&mut self, name: &str) {
        self.folders.retain(|folder| folder != name);
        self.move_folder_members(name, "");
        self.folders_edited = true;
        self.dirty = true;
    }

    fn move_folder_members(&mut self, old: &str, name: &str) {
        for source in self
            .sources
            .iter_mut()
            .filter(|source| source.folder == old)
        {
            source.folder = name.to_owned();
            source.folder_edited = true;
        }
    }

    pub fn board_hidden(&self, video: &Path) -> bool {
        self.known(video).is_some_and(|s| s.board_hidden)
    }
    pub fn hide_card(&mut self, video: &Path, hide: bool) {
        let source = self.source(video);
        if source.board_hidden != hide {
            source.board_hidden = hide;
            source.board_edited = true;
            self.dirty = true;
        }
    }

    pub fn board_position(&self, video: &Path) -> Option<[f32; 2]> {
        self.known(video)?.board_position
    }

    pub fn move_board_card(&mut self, video: &Path, position: [f32; 2]) {
        let source = self.source(video);
        if source.board_position != Some(position) {
            source.board_position = Some(position);
            source.board_edited = true;
            self.dirty = true;
        }
    }

    /// The part to play, where it isn't the whole video, and the frame that was left.
    pub fn view(&self, video: &Path) -> (Option<(u32, u32)>, u32) {
        self.known(video)
            .map_or((None, 0), |source| (source.range, source.playhead))
    }

    pub fn set_range(&mut self, video: &Path, range: Option<(u32, u32)>) {
        let source = self.source(video);
        if source.range != range {
            source.range = range;
            source.view_edited = true;
            self.dirty = true;
        }
    }

    /// Only kept when something else gets saved: looking around changes no project.
    pub fn set_playhead(&mut self, video: &Path, frame: u32) {
        let source = self.source(video);
        if source.playhead != frame {
            source.playhead = frame;
            source.view_edited = true;
        }
    }

    pub fn notes(&self, video: &Path) -> Option<&BTreeMap<u32, FrameNote>> {
        self.known(video).map(|source| &source.notes)
    }

    pub fn set_note(&mut self, video: &Path, frame: u32, note: Option<FrameNote>) {
        let source = self.source(video);
        if source.notes.get(&frame) == note.as_ref() {
            return;
        }
        if let Some(note) = note {
            source.notes.insert(frame, note);
        } else {
            source.notes.remove(&frame);
        }
        source.note_edits.insert(frame);
        self.dirty = true;
    }

    pub fn comments(&self, video: &Path) -> &[Comment] {
        self.known(video).map_or(&[], |source| &source.comments)
    }

    /// Add a comment, or replace the one with the same id.
    pub fn set_comment(&mut self, video: &Path, comment: Comment) {
        let source = self.source(video);
        let comments = &mut source.comments;
        if let Some(old) = comments.iter_mut().find(|old| old.id == comment.id) {
            if *old == comment {
                return;
            }
            *old = comment;
        } else {
            comments.push(comment);
        }
        comments.sort_by_key(|comment| comment.frame);
        source.comments_edited = true;
        self.dirty = true;
    }

    pub fn remove_comment(&mut self, video: &Path, id: &str) {
        let source = self.source(video);
        source.comments.retain(|comment| comment.id != id);
        source.comments_edited = true;
        self.dirty = true;
    }

    /// Frames with anything written about them.
    pub fn remarks(&self, video: &Path) -> BTreeSet<u32> {
        let notes = self.notes(video).into_iter().flatten().map(|note| *note.0);
        let comments = self.comments(video).iter().map(|comment| comment.frame);
        notes.chain(comments).collect()
    }

    pub fn bookmarks(&self, video: &Path) -> Option<&BTreeSet<u32>> {
        self.known(video).map(|source| &source.bookmarks)
    }

    pub fn toggle_bookmark(&mut self, video: &Path, frame: u32) {
        let source = self.source(video);
        let snapshot = if source.bookmarks.remove(&frame) {
            None
        } else {
            source.bookmarks.insert(frame);
            Some(
                source
                    .keys
                    .range(..=frame)
                    .next_back()
                    .map(|(_, drawings)| drawings.clone())
                    .unwrap_or_default(),
            )
        };
        source.bookmark_edits.insert(frame, snapshot);
        self.dirty = true;
    }

    /// Everything shown on a frame: the last key at or before it.
    pub fn shown(&self, video: &Path, frame: u32) -> &[Annotation] {
        self.known(video)
            .and_then(|source| source.keys.range(..=frame).next_back())
            .map_or(&[], |(_, drawings)| drawings)
    }

    /// Frames where drawings start.
    /// Drawings of the keys before and after the shown one, the nearest first.
    pub fn neighbours(
        &self,
        video: &Path,
        frame: u32,
        limits: [usize; 2],
    ) -> [Vec<&[Annotation]>; 2] {
        let Some(keys) = self.known(video).map(|source| &source.keys) else {
            return Default::default();
        };
        let shown = keys.range(..=frame).next_back().map_or(0, |(&key, _)| key);
        let drawn = |(_, drawings): (_, &'_ Drawings)| !drawings.is_empty();
        let before = keys.range(..shown).rev().filter(|&key| drawn(key));
        let after = keys
            .range((std::ops::Bound::Excluded(frame), std::ops::Bound::Unbounded))
            .filter(|&key| drawn(key));
        [
            before
                .take(limits[0])
                .map(|(_, drawings)| drawings.as_slice())
                .collect(),
            after
                .take(limits[1])
                .map(|(_, drawings)| drawings.as_slice())
                .collect(),
        ]
    }

    pub fn marks(&self, video: &Path) -> Vec<u32> {
        let keys = self
            .known(video)
            .into_iter()
            .flat_map(|source| &source.keys);
        keys.filter(|(_, drawings)| !drawings.is_empty())
            .map(|(&frame, _)| frame)
            .collect()
    }

    pub fn review_drawings(
        &self,
        video: &Path,
        start: u32,
        end: u32,
    ) -> BTreeMap<u32, Vec<(Annotation, f32)>> {
        let snapshot = |drawings: &[Annotation]| {
            drawings
                .iter()
                .filter_map(|drawing| {
                    let alpha = self.layer_opacity(drawing);
                    (alpha > 0.0).then(|| (drawing.clone(), alpha))
                })
                .collect()
        };
        let mut frames = BTreeMap::from([(start, snapshot(self.shown(video, start)))]);
        if let Some(source) = self.known(video) {
            for (&frame, drawings) in source.keys.range(start..=end) {
                frames.insert(frame, snapshot(drawings));
            }
        }
        frames
    }

    pub fn key(&self, video: &Path, frame: u32) -> Option<Drawings> {
        self.known(video)?.keys.get(&frame).cloned()
    }

    /// Replace what a frame shows without making an undo step yet.
    pub fn set(&mut self, video: &Path, frame: u32, drawings: Option<Drawings>) {
        let source = self.source(video);
        match drawings {
            Some(drawings) => source.keys.insert(frame, drawings),
            None => source.keys.remove(&frame),
        };
    }

    pub fn keys(&self, video: &Path) -> Keys {
        self.known(video)
            .map_or_else(Keys::new, |source| source.keys.clone())
    }

    /// Show the `original` keys with those of one range moved or stretched to another one.
    pub fn retime(&mut self, video: &Path, original: &Keys, from: (u32, u32), to: (u32, u32)) {
        self.source(video).keys = retimed(original, from, to);
    }

    /// Make one step to undo of everything since the `original` keys.
    pub fn commit_keys(&mut self, video: &Path, frame: u32, original: &Keys) -> bool {
        let source = self.source(video);
        let frames: BTreeSet<_> = original.keys().chain(source.keys.keys()).collect();
        let changes: Vec<_> = frames
            .into_iter()
            .filter(|frame| original.get(frame) != source.keys.get(frame))
            .map(|&frame| Change {
                frame,
                before: original.get(&frame).cloned(),
                after: source.keys.get(&frame).cloned(),
            })
            .collect();
        self.remember(video, Edit { frame, changes })
    }

    /// Finish an edit that started from `before`. Returns whether anything changed.
    pub fn commit(&mut self, video: &Path, frame: u32, before: Option<Drawings>) -> bool {
        let after = self.key(video, frame);
        let changes = if before == after {
            Vec::new()
        } else {
            vec![Change {
                frame,
                before,
                after,
            }]
        };
        self.remember(video, Edit { frame, changes })
    }

    fn remember(&mut self, video: &Path, edit: Edit) -> bool {
        if edit.changes.is_empty() {
            return false;
        }
        let source = self.source(video);
        source.redo.clear();
        source.undo.push_back(edit);
        if source.undo.len() > UNDO_STEPS {
            source.undo.pop_front();
        }
        source.edited = true;
        self.dirty = true;
        true
    }

    /// Take back or repeat the last edit of a video. Returns the frame it was on.
    pub fn undo(&mut self, video: &Path, redo: bool) -> Option<u32> {
        let source = self.source(video);
        let edit = if redo {
            source.redo.pop()?
        } else {
            source.undo.pop_back()?
        };
        let frame = edit.frame;
        for change in &edit.changes {
            match if redo { &change.after } else { &change.before } {
                Some(drawings) => source.keys.insert(change.frame, drawings.clone()),
                None => source.keys.remove(&change.frame),
            };
        }
        if redo {
            source.undo.push_back(edit);
        } else {
            source.redo.push(edit);
        }
        source.edited = true;
        self.dirty = true;
        Some(frame)
    }

    pub fn layer_opacity(&self, annotation: &Annotation) -> f32 {
        let layer = self.layers.iter().find(|l| l.id == annotation.layer());
        layer.map_or(1.0, |l| if l.visible { l.opacity } else { 0.0 })
    }

    pub fn is_locked(&self, annotation: &Annotation) -> bool {
        let layer = self.layers.iter().find(|l| l.id == annotation.layer());
        annotation.locked || layer.is_some_and(|l| l.locked || !l.visible)
    }

    /// The layer new drawings go to, or why there is none.
    pub fn drawing_layer(&self) -> Result<&str, &'static str> {
        match self.layers.iter().find(|l| l.id == self.active_layer) {
            Some(layer) if layer.locked => Err(tr("현재 레이어가 잠겨 있습니다")),
            Some(layer) if !layer.visible => Err(tr("현재 레이어가 숨겨져 있습니다")),
            _ => Ok(&self.active_layer),
        }
    }

    /// Write the project. `videos` are the open ones; new ones are added to the document.
    #[cfg(test)]
    pub fn save(&mut self, path: &Path, videos: &[Media]) -> Result<(), String> {
        self.save_media(path, videos, false)
    }

    pub fn save_media(&mut self, path: &Path, videos: &[Media], pack: bool) -> Result<(), String> {
        let pack = pack || self.packed;
        let folder = project_folder(path).ok_or(tr("저장할 폴더를 찾을 수 없습니다."))?;
        let mut document = self.document.clone();
        let place = session_pointer(&document).ok_or(tr("프로젝트에 세션이 없습니다."))?;
        if self.folders_edited {
            let folders = json!(self.folders);
            document["folders"] = folders.clone();
            if let Some(session) = document.pointer_mut(&place).filter(|_| !place.is_empty()) {
                session["folders"] = folders;
            }
        }
        let timeline = if place.is_empty() {
            "/timelines/0".into()
        } else {
            format!("{place}/timeline")
        };
        let old_folder = self.path.as_deref().and_then(project_folder);
        if let Some(old_folder) = old_folder.filter(|old| *old != folder) {
            move_relative_paths(&mut document, &old_folder, &folder);
        }
        let mut added = Vec::new();
        let mut readers: Vec<Arc<dyn ByteReader>> = Vec::new();
        let mut packed_sources = Vec::new();
        if pack
            && (!self.missing().is_empty()
                || videos.is_empty()
                || videos.len() < self.inputs().len())
        {
            return Err(tr("패키지에 넣을 모든 동영상을 먼저 불러오세요.").into());
        }
        for video in videos {
            let index = {
                self.connect(&video.path);
                self.known[&video.path]
            };
            let source = &self.sources[index];
            let file = source.path.clone().unwrap_or_else(|| video.path.clone());
            let stored_name = source.file_name.clone();
            let mut media = json!({
                "type": "video",
                "path": slashes(&file),
                "relativePath": relative(&folder, &file),
                "width": video.width,
                "height": video.height,
                "fileName": stored_name,
            });
            if pack {
                let input: Arc<dyn ByteReader> = if let Some(segment) = &source.segment {
                    Arc::new(segment.clone())
                } else {
                    Arc::new(
                        FileReader::open(&file)
                            .map_err(|error| format!("{stored_name}: {error}"))?,
                    )
                };
                media["embedded"] = json!(readers.len());
                media["path"] = json!("");
                media["relativePath"] = json!("");
                readers.push(input);
                packed_sources.push(index);
            }
            let list = document
                .pointer_mut(&place)
                .map(|session| &mut session["sources"]);
            let list = list
                .and_then(Value::as_array_mut)
                .ok_or(tr("소스 목록이 없습니다."))?;
            if let Some(saved) = source.index {
                if let Some(old) = list[saved]["media"].as_object_mut() {
                    for key in ["path", "relativePath"] {
                        old.insert(key.into(), media[key].clone());
                    }
                    if pack {
                        old.insert("embedded".into(), media["embedded"].clone());
                        old.insert("fileName".into(), media["fileName"].clone());
                    }
                }
                continue;
            }
            let id = new_id("s");
            list.push(json!({
                "id": id,
                "folder": source.folder,
                "media": media,
                "fps": video.fps,
                "frameCount": video.frames,
                "annotations": {},
                "keyframes": {},
            }));
            added.push((index, list.len() - 1));
            if let Some(timeline) = document
                .pointer_mut(&timeline)
                .and_then(Value::as_object_mut)
            {
                add_to_timeline(timeline, &id, video.sound);
            }
        }
        let position = |index: usize, source: &Source| {
            let new = added.iter().find(|(known, _)| *known == index);
            source.index.or(new.map(|(_, position)| *position))
        };
        for (index, source) in self.sources.iter().enumerate() {
            if !source.edited
                && !source.name_edited
                && !source.folder_edited
                && !source.board_edited
                && !source.comments_edited
                && !source.view_edited
                && source.note_edits.is_empty()
                && source.bookmark_edits.is_empty()
            {
                continue;
            }
            let Some(position) = position(index, source) else {
                continue;
            };
            let Some(session) = document.pointer_mut(&place) else {
                continue;
            };
            let entry = &mut session["sources"][position];
            if source.name_edited {
                entry["charonosDisplayName"] = json!(source.display_name);
            }
            if source.folder_edited {
                entry["folder"] = json!(source.folder);
            }
            if source.board_edited {
                entry["charonosBoardPosition"] = json!(source.board_position);
                entry["charonosBoardHidden"] = json!(source.board_hidden);
            }
            if source.view_edited {
                entry["charonosRange"] = json!(source.range);
                entry["charonosPlayhead"] = json!(source.playhead);
            }
            if source.comments_edited {
                let list = source.comments.iter().map(Comment::to_json).collect();
                entry["charonosComments"] = Value::Array(list);
            }
            for &frame in &source.note_edits {
                let note = source.notes.get(&frame);
                let title = note.filter(|note| !note.title.trim().is_empty());
                patch_frame(entry, "notes", frame, note.map(|note| json!(note.text)));
                patch_frame(
                    entry,
                    "noteTitles",
                    frame,
                    title.map(|note| json!(note.title)),
                );
            }
            for (&frame, snapshot) in &source.bookmark_edits {
                let value = snapshot.as_ref().map(|drawings| {
                    Value::Array(drawings.iter().map(Annotation::to_json).collect())
                });
                patch_frame(entry, "keyframes", frame, value);
            }
            if source.edited {
                let keys = source.keys.iter().map(|(frame, drawings)| {
                    let drawings = drawings.iter().map(Annotation::to_json).collect();
                    (frame.to_string(), Value::Array(drawings))
                });
                entry["annotations"] = Value::Object(keys.collect());
            }
        }

        let mut bytes = serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        replace_file(path, |file| {
            if pack {
                package::write(file, &bytes, &readers)
            } else {
                file.write_all(&bytes)
            }
        })
        .map_err(|error| error.to_string())?;
        if pack && let Ok((_, segments)) = package::read(path, MAX_BYTES) {
            for (index, segment) in packed_sources.into_iter().zip(segments) {
                self.sources[index].segment = Some(segment);
            }
        }
        self.document = document;
        for (index, position) in added {
            self.sources[index].index = Some(position);
        }
        self.folders_edited = false;
        for source in &mut self.sources {
            source.name_edited = false;
            source.folder_edited = false;
            source.board_edited = false;
            source.comments_edited = false;
            source.view_edited = false;
            source.note_edits.clear();
            source.bookmark_edits.clear();
            source.edited = false;
        }
        self.path = Some(path.into());
        self.packed = pack;
        self.dirty = false;
        Ok(())
    }
}

/// Where the sources of the current session are.
fn session_pointer(document: &Value) -> Option<String> {
    let sessions = document["sessions"]
        .as_array()
        .filter(|list| !list.is_empty());
    if let Some(sessions) = sessions {
        let current = document["currentSession"].as_u64().unwrap_or(0) as usize;
        let current = if current < sessions.len() { current } else { 0 };
        return sessions[current]["sources"]
            .is_array()
            .then(|| format!("/sessions/{current}"));
    }
    document["sources"].is_array().then(String::new)
}

/// Keys of a range at their place in another one. No two of them fall together, and they replace
/// what they land on.
fn retimed(original: &Keys, from: (u32, u32), to: (u32, u32)) -> Keys {
    let length = f64::from(from.1.saturating_sub(from.0)).max(1.0);
    let scale = f64::from(to.1.saturating_sub(to.0)) / length;
    let picked: Vec<_> = original.range(from.0..=from.1).collect();
    let mut frames: Vec<u32> = Vec::new();
    for (frame, _) in &picked {
        let at = to.0 + (f64::from(**frame - from.0) * scale).round() as u32;
        frames.push(frames.last().map_or(at, |last| at.max(last + 1)));
    }
    let mut limit = to.1;
    for frame in frames.iter_mut().rev() {
        *frame = (*frame).min(limit);
        limit = frame.saturating_sub(1).max(to.0);
    }
    let mut keys = original.clone();
    keys.retain(|frame, _| !(from.0..=from.1).contains(frame));
    for (at, (_, drawings)) in frames.into_iter().zip(picked) {
        keys.insert(at, drawings.clone());
    }
    keys
}

fn read_range(value: &Value) -> Option<(u32, u32)> {
    let frame = |index: usize| u32::try_from(value[index].as_u64()?).ok();
    let (start, end) = (frame(0)?, frame(1)?);
    (start <= end && end <= MAX_FRAME).then_some((start, end))
}

fn read_board_position(value: &Value) -> Option<[f32; 2]> {
    let coords = [value[0].as_f64()? as f32, value[1].as_f64()? as f32];
    coords.iter().all(|part| part.is_finite()).then_some(coords)
}

fn read_notes(notes: &Value, titles: &Value) -> BTreeMap<u32, FrameNote> {
    notes
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let frame = key.parse::<u32>().ok()?;
            let text = value.as_str()?.to_owned();
            if frame > MAX_FRAME || text.trim().is_empty() {
                return None;
            }
            let title = titles[key].as_str().unwrap_or_default().to_owned();
            Some((frame, FrameNote { title, text }))
        })
        .collect()
}

fn read_bookmarks(value: &Value) -> BTreeSet<u32> {
    if value.is_array() {
        return BTreeSet::from([0]);
    }
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, _)| key.parse::<u32>().ok())
        .filter(|&frame| frame <= MAX_FRAME)
        .collect()
}

fn patch_frame(entry: &mut Value, field: &str, frame: u32, value: Option<Value>) {
    let key = frame.to_string();
    if field == "keyframes" && entry[field].is_array() {
        let legacy = std::mem::take(&mut entry[field]);
        entry[field] = json!({"0": legacy});
    }
    if let Some(values) = entry[field].as_object_mut() {
        values.retain(|key, _| key.parse::<u32>() != Ok(frame));
    }
    if let Some(value) = value {
        if !entry[field].is_object() {
            entry[field] = json!({});
        }
        entry[field][key] = value;
    }
}

fn read_keys(value: &Value) -> BTreeMap<u32, Drawings> {
    let list = |value: &Value| -> Drawings {
        let list = value.as_array().into_iter().flatten();
        list.filter_map(Annotation::parse).collect()
    };
    if value.is_array() {
        return BTreeMap::from([(0, list(value))]);
    }
    let keys = value.as_object().into_iter().flatten();
    keys.filter_map(|(frame, value)| Some((frame.parse().ok()?, list(value))))
        .filter(|(frame, _)| *frame <= MAX_FRAME)
        .collect()
}

/// Without a start the C++ version places a clip behind the others.
fn add_to_timeline(timeline: &mut Map<String, Value>, source: &str, sound: bool) {
    let clip = |uid: &str, link: Option<&str>| {
        let mut clip = json!({"uid": uid, "source": source, "in": 0, "out": -1, "track": 0});
        if let Some(link) = link {
            clip["link"] = json!(link);
        }
        clip
    };
    let (picture, tone) = (new_id("c"), new_id("c"));
    let mut add = |key: &str, value: Value| {
        if let Some(list) = timeline.get_mut(key).and_then(Value::as_array_mut) {
            list.push(value);
            return true;
        }
        false
    };
    // Without a list of sound clips the C++ version makes them itself when it opens the file.
    let linked = sound && add("audioClips", clip(&tone, Some(&picture)));
    add("clips", clip(&picture, linked.then_some(tone.as_str())));
    add("sources", json!(source));
}

/// Keep relative paths pointing at the same files when the project goes to another folder. Those
/// that lead nowhere stay as they are.
fn move_relative_paths(document: &mut Value, from: &Path, to: &Path) {
    let moved = |value: &mut Value| {
        let old = value.as_str().filter(|path| !path.is_empty());
        let file = old.map(|path| from.join(path)).filter(|file| file.exists());
        if let Some(file) = file {
            *value = json!(relative(to, &plain(&file)));
        }
    };
    let fix = |sources: &mut Value| {
        for source in sources.as_array_mut().into_iter().flatten() {
            let Some(media) = source.get_mut("media").and_then(Value::as_object_mut) else {
                continue;
            };
            if let Some(path) = media.get_mut("relativePath") {
                moved(path);
            }
            let frames = media.get_mut("relativeFrames");
            let frames = frames.and_then(Value::as_array_mut);
            frames.into_iter().flatten().for_each(moved);
        }
    };
    if let Some(sources) = document.get_mut("sources") {
        fix(sources);
    }
    let sessions = document.get_mut("sessions").and_then(Value::as_array_mut);
    for session in sessions.into_iter().flatten() {
        if let Some(sources) = session.get_mut("sources") {
            fix(sources);
        }
    }
}

/// Write next to the file and swap, so that a failure never leaves half a project.
fn replace_file(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", new_id("")));
    let temporary = path.with_file_name(name);
    let written = fs::File::create_new(&temporary)
        .and_then(|mut file| write(&mut file).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// The real path, without the `\\?\` that Windows puts in front of it.
fn plain(path: &Path) -> PathBuf {
    let Ok(real) = path.canonicalize() else {
        return path.into();
    };
    let text = real.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.starts_with(r"UNC\") => format!(r"\{}", &rest[3..]).into(),
        Some(rest) => rest.into(),
        None => real,
    }
}

fn project_folder(project: &Path) -> Option<PathBuf> {
    let folder = project.parent()?;
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    folder.is_dir().then(|| plain(folder))
}

fn relative(folder: &Path, path: &Path) -> String {
    let from: Vec<_> = folder.components().collect();
    let to: Vec<_> = path.components().collect();
    let same = |(a, b): &(&Component, &Component)| {
        let a = a.as_os_str().to_string_lossy();
        let b = b.as_os_str().to_string_lossy();
        if cfg!(windows) {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        }
    };
    let common = from.iter().zip(&to).take_while(same).count();
    if common == 0 {
        return slashes(path);
    }
    let up = std::iter::repeat_n("..".to_owned(), from.len() - common);
    let down = to[common..]
        .iter()
        .map(|part| part.as_os_str().to_string_lossy().into_owned());
    up.chain(down).collect::<Vec<_>>().join("/")
}

/// Try the recorded relative and local absolute paths verbatim before searching by name.
fn find_media(
    folder: &Path,
    absolute: &str,
    relative: &str,
    files: &mut Option<HashMap<String, Option<PathBuf>>>,
) -> Option<PathBuf> {
    let network = |path: &str| {
        let path = path.replace('/', "\\");
        let plain_disk = path
            .strip_prefix(r"\\?\")
            .is_some_and(|rest| rest.as_bytes().get(1) == Some(&b':'));
        path.starts_with(r"\\") && !plain_disk
    };
    let allowed = |path: PathBuf| {
        if network(&path.to_string_lossy()) || !media::supported_media(&path) {
            return None;
        }
        let path = plain(&path);
        (!network(&path.to_string_lossy()) && path.is_file()).then_some(path)
    };
    let relative_path = Path::new(relative);
    let absolute_path = Path::new(absolute);
    (!relative.is_empty() && relative_path.is_relative())
        .then(|| folder.join(relative_path))
        .and_then(allowed)
        .or_else(|| {
            absolute_path
                .is_absolute()
                .then(|| absolute_path.to_owned())
                .and_then(allowed)
        })
        .or_else(|| {
            let name = base_name(if relative.is_empty() {
                absolute
            } else {
                relative
            });
            let files = files.get_or_insert_with(|| list_files(folder));
            allowed(files.get(&name.to_lowercase())?.clone()?)
        })
}

/// Files in the folder and two levels below it, nearest first.
fn list_files(folder: &Path) -> HashMap<String, Option<PathBuf>> {
    let mut files = HashMap::new();
    let mut queue = VecDeque::from([(folder.to_owned(), 0)]);
    let mut visited = 0;
    while let Some((folder, depth)) = queue.pop_front().filter(|_| visited < 400) {
        visited += 1;
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_file() && files.len() < 262_144 {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                files
                    .entry(name)
                    .and_modify(|path| *path = None)
                    .or_insert(Some(entry.path()));
            } else if kind.is_dir() && depth < 2 {
                queue.push_back((entry.path(), depth + 1));
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::Shape;
    use eframe::egui::{Color32, pos2};

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(new_id(&format!("charonos-{name}-")));
        fs::create_dir_all(folder.join("clips")).expect("temporary folder");
        fs::write(folder.join("clips/a.mp4"), b"").expect("video");
        folder
    }

    fn dot() -> Annotation {
        let shape = Shape::Stroke(vec![pos2(0.1, 1.0 / 3.0)]);
        Annotation::new(new_id("n"), "top", &shape, Color32::RED, 3.0, 1.0)
    }

    fn video(path: PathBuf) -> Media {
        Media {
            path,
            width: 128,
            height: 72,
            fps: 24.0,
            frames: 48,
            sound: true,
        }
    }

    /// Two sessions with everything this version doesn't know.
    fn rich(folder: &Path) -> Value {
        let rect = json!({"id": "r", "type": "rect", "x": 0.1, "y": 0.1, "w": 0.123456789012345,
            "h": 0.2, "color": "#ff0000", "size": 3, "trackId": "t", "layer": "low"});
        let source = json!({
            "id": "s1", "folder": "Shots", "fps": 24, "frameCount": 48,
            "media": {"type": "video", "path": "D:/elsewhere/a.mp4", "relativePath": "clips/a.mp4",
                "width": 128, "height": 72, "fileName": "Renamed shot"},
            "annotations": {"5": [rect], "15": [], "30": [{"id": "i", "type": "image", "src": "data:,"}]},
            "keyframes": {"3": []}, "notes": {"4": "memo"}, "adjust": {"gain": 1.5},
            "tracks": [{"id": "t", "points": {"1": [0.5, 0.5]}}],
        });
        let canvas = json!({"id": "s2", "media": {"type": "canvas", "canvasColor": "#ffffff"},
            "annotations": {"1": [{"id": "z", "type": "hologram"}]}});
        fs::write(folder.join("clips/a.png"), b"").expect("picture");
        // Paths of another computer; only the relative ones are right.
        let other = json!({"id": "old", "sources": [
            {"id": "q", "media": {"type": "imageSequence", "frames": ["E:/gone/a.png"],
                "relativeFrames": ["clips/a.png"]}},
            {"id": "v", "media": {"type": "video", "path": "E:/gone/a.mp4", "relativePath": "clips/a.mp4"}},
            {"id": "w", "media": {"type": "video", "path": "", "relativePath": "lost/b.mp4"}},
        ], "future": true});
        json!({
            "format": "FrameReview", "version": 8, "app": "CHARONOS 1.2.9", "folders": ["Shots"],
            "currentSession": 1, "extra": [1, {"two": 2}],
            "sessions": [other, {
                "id": "now", "name": "Now", "sources": [source, canvas],
                "timeline": {"clips": [{"uid": "c1", "source": "s1", "start": 0}], "audioClips": [],
                    "sources": ["s1"], "loopIn": 3},
                "layers": [{"id": "top", "visible": true, "opacity": 0.5}, {"id": "low", "locked": true}],
                "activeLayer": "top", "compareCanvases": {"0": {"1": []}},
            }],
        })
    }

    #[test]
    fn virtual_folders_and_video_moves_survive_saving() {
        let dir = folder("virtual-folders");
        let path = dir.join("review.frvm");
        let video = video(dir.join("shot.mp4"));
        fs::write(&video.path, b"video fixture").expect("make a file");
        let mut project = Project::default();
        project.edit_folder(None, "Review").expect("create folder");
        project
            .edit_folder(None, "Empty")
            .expect("create empty folder");
        assert!(project.edit_folder(None, "review").is_err());
        project.move_video(&video.path, "Review");
        project.rename_video(&video.path, "동작 #2");
        project
            .save(&path, std::slice::from_ref(&video))
            .expect("save");
        let mut project = Project::load(&path).expect("load");
        project.connect(&video.path);
        assert_eq!(project.known(&video.path).unwrap().display_name, "동작 #2");
        assert_eq!(project.folders(), &["Review", "Empty"]);
        assert_eq!(project.folder_of(&video.path), "Review");
        project
            .edit_folder(Some("Review"), "Approved")
            .expect("rename");
        project
            .save(&path, std::slice::from_ref(&video))
            .expect("save rename");
        let mut project = Project::load(&path).expect("reload rename");
        project.connect(&video.path);
        assert_eq!(project.folder_of(&video.path), "Approved");
        project.remove_folder("Approved");
        project
            .save(&path, std::slice::from_ref(&video))
            .expect("save removal");
        let mut project = Project::load(&path).expect("reload removal");
        project.connect(&video.path);
        assert_eq!(project.folders(), &["Empty"]);
        assert_eq!(project.folder_of(&video.path), "");
        assert_eq!(
            fs::read(&video.path).expect("unchanged media"),
            b"video fixture"
        );
        assert!(!dir.join("Empty").exists());
    }

    #[test]
    fn saving_changes_only_what_was_edited() {
        let folder = folder("rich");
        let file = folder.join("rich.frvm");
        let mut expected = rich(&folder);
        fs::write(&file, expected.to_string()).expect("project");
        let mut project = Project::load(&file).expect("project");
        assert_eq!(project.unsupported(), 1);
        assert!(project.missing().is_empty());
        let path = project.videos().remove(0);
        assert_eq!(path, plain(&folder).join("clips").join("a.mp4"));

        project.connect(&path);
        assert_eq!(project.marks(&path), [5, 30]);
        assert_eq!(project.shown(&path, 4).len(), 0);
        assert_eq!(project.shown(&path, 14).len(), 1);
        assert_eq!(project.shown(&path, 29).len(), 0);
        assert!(project.is_locked(&project.shown(&path, 5)[0]));

        // Opened and saved without an edit: only the place of the video is brought up to date.
        expected["sessions"][1]["sources"][0]["media"]["path"] = json!(slashes(&path));
        project.save(&file, &[video(path.clone())]).expect("saved");
        let read = |file: &Path| -> Value {
            serde_json::from_slice(&fs::read(file).expect("file")).expect("JSON")
        };
        assert_eq!(read(&file), expected);

        let new = dot();
        let before = project.key(&path, 20);
        project.set(&path, 20, Some(vec![new.clone()]));
        assert!(project.commit(&path, 20, before));
        assert!(project.dirty);
        project.save(&file, &[video(path.clone())]).expect("saved");
        expected["sessions"][1]["sources"][0]["annotations"]["20"] = json!([new.to_json()]);
        assert_eq!(read(&file), expected);
        assert!(!project.dirty);

        // In another folder every path still leads to the same file, where there is one.
        fs::create_dir_all(folder.join("deep/er")).expect("folder");
        let copy = folder.join("deep/er/copy.frvm");
        project.save(&copy, &[video(path.clone())]).expect("saved");
        let old = &read(&copy)["sessions"][0]["sources"];
        assert_eq!(old[0]["media"]["relativeFrames"][0], "../../clips/a.png");
        assert_eq!(old[0]["media"]["frames"][0], "E:/gone/a.png");
        assert_eq!(old[1]["media"]["relativePath"], "../../clips/a.mp4");
        assert_eq!(old[2]["media"]["relativePath"], "lost/b.mp4");
        project.save(&file, &[video(path.clone())]).expect("saved");
        assert_eq!(read(&file), expected);

        // A new video goes behind the others, with its sound.
        fs::write(folder.join("b.mp4"), b"").expect("video");
        let more = [video(path), video(folder.join("b.mp4"))];
        project.save(&file, &more).expect("saved");
        let session = &read(&file)["sessions"][1];
        assert_eq!(session["sources"][2]["media"]["relativePath"], "b.mp4");
        let clip = &session["timeline"]["clips"][1];
        let sound = &session["timeline"]["audioClips"][0];
        assert_eq!(clip["source"], session["sources"][2]["id"]);
        assert_eq!(
            (&clip["link"], &sound["link"]),
            (&sound["uid"], &clip["uid"])
        );
        project.save(&file, &more).expect("saved");
        assert_eq!(
            read(&file)["sessions"][1]["sources"]
                .as_array()
                .map(Vec::len),
            Some(3)
        );
        fs::remove_dir_all(folder).expect("clean up");
    }

    #[test]
    fn local_video_outside_the_project_retains_its_annotations() {
        let folder = folder("outside");
        let project_folder = folder.join("project");
        fs::create_dir_all(&project_folder).expect("folder");
        let inside = folder.join("clips/a.mp4");
        let mut project = Project::default();
        project.connect(&inside);
        project.set(&inside, 2, Some(vec![dot()]));
        assert!(project.commit(&inside, 2, None));
        let file = project_folder.join("p.frvm");
        project
            .save(&file, &[video(inside.clone())])
            .expect("saved");

        let mut again = Project::load(&file).expect("project");
        assert_eq!(again.videos(), [plain(&inside)]);
        assert!(again.missing().is_empty());
        again.connect(&inside);
        assert_eq!(again.marks(&inside), [2]);
        fs::remove_dir_all(folder).expect("clean up");
    }

    #[test]
    fn changing_review_marks_preserves_unrelated_legacy_data() {
        let folder = folder("review-marks");
        let clip = folder.join("clips/a.mp4");
        let file = folder.join("review.frvm");
        let document = rich(&folder);
        fs::write(&file, serde_json::to_vec(&document).unwrap()).unwrap();
        let mut project = Project::load(&file).unwrap();
        project.connect(&clip);
        assert_eq!(project.notes(&clip).unwrap()[&4].text, "memo");
        assert!(project.bookmarks(&clip).unwrap().contains(&3));
        project.set_note(
            &clip,
            9,
            Some(FrameNote {
                title: "착지".into(),
                text: "발 위치".into(),
            }),
        );
        project.toggle_bookmark(&clip, 9);
        project.save(&file, &[video(clip.clone())]).unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let entry = &saved["sessions"][1]["sources"][0];
        assert_eq!(
            entry["keyframes"]["3"],
            document["sessions"][1]["sources"][0]["keyframes"]["3"]
        );
        assert_eq!(entry["keyframes"]["9"][0]["id"], "r");
        assert_eq!(entry["notes"]["4"], "memo");
        assert_eq!(entry["notes"]["9"], "발 위치");
        assert_eq!(entry["noteTitles"]["9"], "착지");
        let mut reopened = Project::load(&file).unwrap();
        reopened.connect(&clip);
        reopened.set_note(&clip, 9, None);
        reopened.toggle_bookmark(&clip, 9);
        reopened.save(&file, &[video(clip.clone())]).unwrap();
        let mut again = Project::load(&file).unwrap();
        again.connect(&clip);
        assert_eq!(
            again
                .notes(&clip)
                .unwrap()
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            [4]
        );
        assert_eq!(
            again
                .bookmarks(&clip)
                .unwrap()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            [3]
        );
    }

    #[test]
    fn unicode_paths_reopen_and_packed_videos_survive_relocation() {
        use filmcraft_media::ByteReader;
        let root = folder("unicode-pack");
        let projects = root.join("프로젝트");
        let other = root.join("다른 위치");
        fs::create_dir_all(&projects).expect("project directory");
        fs::create_dir_all(&other).expect("separate folder");
        let filename = "포즈 #100% [café].mp4";
        let first = video(root.join("clips").join(filename));
        let second = video(other.join(filename));
        let data = [
            b"first clip bytes".as_slice(),
            b"second clip bytes".as_slice(),
        ];
        fs::write(&first.path, data[0]).expect("first clip");
        fs::write(&second.path, data[1]).expect("second clip");
        let mut project = Project::default();
        project.move_board_card(&first.path, [145.0, -70.0]);
        project.hide_card(&first.path, true);
        project.set(&second.path, 8, Some(vec![dot()]));
        assert!(project.commit(&second.path, 8, None));
        let file = projects.join("검토.frvm");
        let videos = [first, second];
        project.save(&file, &videos).expect("linked save");
        let mut linked = Project::load(&file).expect("linked load");
        let found = linked.videos();
        assert_eq!(
            found,
            videos
                .iter()
                .map(|video| plain(&video.path))
                .collect::<Vec<_>>()
        );
        linked.connect(&found[0]);
        assert_eq!(linked.board_position(&found[0]), Some([145.0, -70.0]));
        assert!(linked.board_hidden(&found[0]));
        linked.connect(&found[1]);
        assert_eq!(linked.marks(&found[1]), [8]);

        let package = projects.join("패키지.frvm");
        linked.save_media(&package, &videos, true).expect("pack");
        let moved = other.join("복사한 프로젝트.frvm");
        fs::rename(package, &moved).expect("relocate package");
        for video in &videos {
            fs::remove_file(&video.path).expect("remove original fixture");
        }
        let mut packed = Project::load(&moved).expect("open package");
        assert!(packed.packed);
        let inputs = packed.inputs();
        assert_eq!(inputs.len(), 2);
        assert_ne!(inputs[0].path, inputs[1].path);
        for (input, expected) in inputs.iter().zip(data) {
            assert_eq!(input.path.file_name().unwrap(), filename);
            let segment = input.segment.as_ref().expect("embedded clip");
            let mut bytes = vec![0; segment.len() as usize];
            segment.read_at(0, &mut bytes).expect("read package clip");
            assert_eq!(bytes, expected);
            assert!(segment.read_at(segment.len(), &mut [0]).is_err());
        }
        packed.connect(&inputs[1].path);
        assert_eq!(packed.marks(&inputs[1].path), [8]);
        let descriptions: Vec<_> = inputs.into_iter().map(|input| video(input.path)).collect();
        packed
            .save_media(&moved, &descriptions, false)
            .expect("save over the package");
        assert_eq!(
            Project::load(&moved)
                .expect("reopen repacked file")
                .inputs()
                .len(),
            2
        );
    }

    #[test]
    fn a_range_of_keys_moves_and_stretches_as_one_step() {
        let video = Path::new("clip.mp4");
        let mut project = Project::default();
        for frame in [10, 12, 15, 40] {
            project.set(video, frame, Some(vec![dot()]));
        }
        let original = project.keys(video);
        let frames = |project: &Project| project.marks(video);
        project.retime(video, &original, (10, 15), (30, 35));
        assert_eq!(frames(&project), [30, 32, 35, 40]);
        // On the way it may pass over others without taking them along.
        project.retime(video, &original, (10, 15), (35, 40));
        assert_eq!(frames(&project), [35, 37, 40]);
        project.retime(video, &original, (10, 15), (20, 25));
        assert_eq!(frames(&project), [20, 22, 25, 40]);
        assert!(project.commit_keys(video, 20, &original));
        assert_eq!(project.undo(video, false), Some(20));
        assert_eq!(frames(&project), [10, 12, 15, 40]);
        project.undo(video, true);
        assert_eq!(frames(&project), [20, 22, 25, 40]);
        // Stretched and squeezed; none gets lost.
        project.retime(video, &original, (10, 15), (10, 20));
        assert_eq!(frames(&project), [10, 14, 20, 40]);
        project.retime(video, &original, (10, 15), (10, 12));
        assert_eq!(frames(&project), [10, 11, 12, 40]);
    }

    #[test]
    fn comments_keep_their_place_and_text() {
        let folder = folder("comments");
        let video = self::video(folder.join("clip.mp4"));
        let file = folder.join("review.frvm");
        let mut project = Project::default();
        let comment = |id: &str, frame| Comment {
            id: id.into(),
            frame,
            at: [0.25, 0.5],
            text: "**중요** 여기".into(),
        };
        project.set_comment(&video.path, comment("b", 9));
        project.set_comment(&video.path, comment("a", 3));
        std::fs::write(&video.path, b"x").unwrap();
        project.save(&file, std::slice::from_ref(&video)).unwrap();
        let mut again = Project::load(&file).unwrap();
        again.connect(&video.path);
        assert_eq!(
            again.comments(&video.path),
            [comment("a", 3), comment("b", 9)]
        );
        again.remove_comment(&video.path, "a");
        again.save(&file, &[video]).unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("\"a\""));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn undo_goes_back_step_by_step() {
        let path = Path::new("a.mp4");
        let mut project = Project::default();
        for frame in [3, 7] {
            project.set(path, frame, Some(vec![dot()]));
            assert!(project.commit(path, frame, None));
        }
        assert_eq!(project.undo(path, false), Some(7));
        assert_eq!(project.marks(path), [3]);
        assert_eq!(project.shown(path, 9).len(), 1);
        assert_eq!(project.undo(path, true), Some(7));
        assert_eq!(project.marks(path), [3, 7]);
        assert_eq!(project.undo(path, true), None);
    }

    #[test]
    fn damaged_projects_are_refused_without_a_crash() {
        for text in [
            "[]",
            "{}",
            r#"{"version": 9, "sources": []}"#,
            r#"{"version": 8, "sessions": [5]}"#,
        ] {
            let document = serde_json::from_str(text).expect("JSON");
            assert!(
                Project::from_document(document, None, &[]).is_err(),
                "{text}"
            );
        }
        let odd = json!({"version": 8, "sources": [5, {"media": 3}, {"annotations": {"-1": [], "x": 1, "2": [7]}}]});
        let folder = folder("odd");
        let mut project = Project::from_document(odd, None, &[]).expect("readable");
        project
            .save(
                &folder.join("odd.frvm"),
                &[video(folder.join("clips/a.mp4"))],
            )
            .expect("saved");
        fs::remove_dir_all(folder).expect("clean up");
    }
}
