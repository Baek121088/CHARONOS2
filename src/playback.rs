use crate::lang::{say, tr};
use crate::{
    analysis::Mode,
    audio::{AudioPlayback, Span},
    frames::{Frames, Reel, Want},
    media::{self, Clip, ImportEvent},
    timeline::Timeline,
};
use eframe::egui::{ColorImage, Context, ImageData, TextureHandle, TextureOptions};
use filmcraft_time::Tick;
use std::{collections::VecDeque, path::PathBuf, sync::mpsc, thread};

type Thumbnail = (usize, Option<ColorImage>);
const THUMBNAIL_LIMIT: usize = 48;
/// Full-size frames the decoders keep; finished pictures are kept in `Frames`. This is the least
/// the library takes, and up to 96 MB for each video in use.
const DECODER_BYTES: usize = 256 << 20;

/// Possible speeds in percent.
const SPEEDS: std::ops::RangeInclusive<f64> = 5.0..=1000.0;
/// Outside of these, sound is only a noise and is left out.
const AUDIBLE: std::ops::RangeInclusive<f64> = 0.25..=4.0;
const AUDIO_STALL_SECONDS: f64 = 3.0;

struct Clock {
    /// The range, repeat and range-dragging state this clock was started with.
    settings: ((u32, u32), bool, bool, u16),
    origin: Tick,
    started: f64,
    elapsed: f64,
    progressed: f64,
    audio: Option<AudioPlayback>,
}

/// What the screen shows of a video.
pub struct Tile {
    source: usize,
    texture: TextureHandle,
    frame: u32,
    /// From an earlier view, until there is a picture of the new one.
    stale: bool,
}

pub struct Movies {
    pub clips: Vec<Clip>,
    pub pictures: Vec<Tile>,
    pub error: Option<String>,
    pub video_error: Option<String>,
    pub audio_warning: Option<String>,
    pub pending: usize,
    frames: Frames,
    imports: mpsc::Receiver<ImportEvent>,
    import_sender: mpsc::Sender<ImportEvent>,
    thumbnails: VecDeque<(usize, Option<TextureHandle>)>,
    thumbnail_sender: mpsc::Sender<Thumbnail>,
    thumbnail_results: mpsc::Receiver<Thumbnail>,
    thumbnail_pending: bool,
    preview_sources: Vec<usize>,
    pub analysis: Mode,
    quality: media::PreviewQuality,
    active_limit: u32,
    pub speed: u16,
    pub muted: bool,
    pub volume: u8,
    clock: Option<Clock>,
}

impl Movies {
    pub fn new(ctx: Context) -> Self {
        filmcraft_codecs::set_frame_budget(DECODER_BYTES);
        media::use_hardware_decoding();
        let (import_sender, imports) = mpsc::channel();
        let (thumbnail_sender, thumbnail_results) = mpsc::channel();
        Self {
            clips: Vec::new(),
            pictures: Vec::new(),
            error: None,
            video_error: None,
            audio_warning: None,
            pending: 0,
            frames: Frames::new(ctx),
            imports,
            import_sender,
            thumbnails: VecDeque::new(),
            thumbnail_sender,
            thumbnail_results,
            thumbnail_pending: false,
            preview_sources: Vec::new(),
            analysis: Mode::Original,
            quality: media::PreviewQuality::default(),
            active_limit: 0,
            speed: 100,
            muted: false,
            volume: 100,
            clock: None,
        }
    }

    pub fn import(&mut self, paths: Vec<PathBuf>, ctx: &Context) {
        self.import_inputs(paths.into_iter().map(media::Input::from).collect(), ctx);
    }

    pub fn import_inputs(&mut self, paths: Vec<media::Input>, ctx: &Context) {
        let paths: Vec<_> = paths
            .into_iter()
            .filter(|path| !self.clips.iter().any(|clip| clip.path == path.path))
            .collect();
        if !paths.is_empty() {
            self.error = None;
            self.pending += paths.len();
            media::import(paths, ctx.clone(), self.import_sender.clone());
        }
    }

    pub fn collect_imports(&mut self) -> bool {
        let was_empty = self.clips.is_empty();
        // Yield to painting between batches, even when many imports finish at once.
        for event in self.imports.try_iter().take(8) {
            self.pending = self.pending.saturating_sub(1);
            match event {
                ImportEvent {
                    result: Ok(clip), ..
                } if !self.clips.iter().any(|known| known.path == clip.path) => {
                    self.clips.push(clip)
                }
                ImportEvent { result: Ok(_), .. } => {}
                ImportEvent {
                    name,
                    result: Err(error),
                } => self.error = Some(format!("{name}: {error}")),
            }
        }
        was_empty && !self.clips.is_empty()
    }

    /// Remove every clip. Results of imports that are still running are dropped.
    pub fn clear(&mut self) {
        self.change_view();
        (self.import_sender, self.imports) = mpsc::channel();
        (self.thumbnail_sender, self.thumbnail_results) = mpsc::channel();
        self.thumbnails.clear();
        self.thumbnail_pending = false;
        self.clips.clear();
        self.pending = 0;
        self.clock = None;
        self.error = None;
        self.audio_warning = None;
    }

    /// The frame whose picture is on the screen.
    pub fn shown(&self) -> Option<u32> {
        self.shown_at(0)
    }

    fn shown_at(&self, slot: usize) -> Option<u32> {
        let source = *self.preview_sources.get(slot)?;
        self.tile(source).map(|tile| tile.frame)
    }

    #[cfg(test)]
    pub fn all_show(&self, frame: u32) -> bool {
        let mut slots = 0..self.preview_sources.len();
        !slots.is_empty() && slots.all(|slot| self.shown_at(slot) == Some(frame))
    }

    fn tile(&self, source: usize) -> Option<&Tile> {
        self.pictures.iter().find(|tile| tile.source == source)
    }

    pub fn picture(&self, source: usize) -> Option<&TextureHandle> {
        self.tile(source).map(|tile| &tile.texture)
    }

    pub fn change_view(&mut self) {
        self.frames.close();
        self.preview_sources.clear();
        self.pictures.clear();
        self.video_error = None;
    }

    pub fn set_analysis(&mut self, mode: Mode) {
        if self.analysis != mode {
            self.analysis = mode;
            self.change_view();
        }
    }

    pub fn quality(&self) -> media::PreviewQuality {
        self.quality
    }

    pub fn set_quality(&mut self, quality: media::PreviewQuality) {
        self.quality = quality;
    }

    /// A speed in the words of the user: "1.35", "1,35", "1.35x" or "135%".
    pub fn read_speed(text: &str) -> Option<u16> {
        let text = text.trim().replace(',', ".");
        let (text, unit) = match text.strip_suffix('%') {
            Some(text) => (text, 1.0),
            None => (text.trim_end_matches(['x', 'X', '×']), 100.0),
        };
        let percent = (text.trim().parse::<f64>().ok()? * unit).round();
        SPEEDS.contains(&percent).then_some(percent as u16)
    }

    pub fn speed_name(&self) -> String {
        self.speed_factor().to_string()
    }

    pub fn speed_factor(&self) -> f64 {
        f64::from(self.speed) / 100.0
    }

    pub fn thumbnail(&self, index: usize) -> Option<&TextureHandle> {
        self.thumbnails
            .iter()
            .find(|(source, _)| *source == index)
            .and_then(|(_, texture)| texture.as_ref())
    }

    pub fn request_thumbnail(&mut self, index: usize, ctx: &Context) {
        if self.thumbnail_pending || self.thumbnails.iter().any(|(source, _)| *source == index) {
            return;
        }
        self.thumbnail_pending = true;
        let source = self.clips[index].source.clone();
        let sender = self.thumbnail_sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            if sender
                .send((index, media::thumbnail(&*source).ok()))
                .is_ok()
            {
                ctx.request_repaint();
            }
        });
    }

    pub fn collect_thumbnail(&mut self, ctx: &Context) {
        if let Ok((index, image)) = self.thumbnail_results.try_recv() {
            self.thumbnail_pending = false;
            let texture = image.map(|image| {
                ctx.load_texture(format!("thumbnail-{index}"), image, TextureOptions::LINEAR)
            });
            if self.thumbnails.len() == THUMBNAIL_LIMIT {
                self.thumbnails.pop_front();
            }
            self.thumbnails.push_back((index, texture));
        }
    }

    pub fn open_clip(&mut self, index: usize, timeline: &mut Timeline) {
        let clip = &self.clips[index];
        timeline.load(clip.last_frame, clip.rate.as_f64());
        self.clock = None;
        self.audio_warning = None;
        self.change_view();
    }

    /// Tell the decoder where the playhead is, so that it prepares the frames around it.
    #[cfg(test)]
    pub fn request_picture(&mut self, indices: &[usize], timeline: &Timeline) {
        self.request_preview(indices, timeline, u32::MAX);
    }

    pub fn request_preview(&mut self, indices: &[usize], timeline: &Timeline, display_limit: u32) {
        let limit = self.quality.max_side().min(display_limit);
        let want = Want {
            frame: timeline.frame,
            range: timeline.bounds(),
            playing: timeline.playing,
            repeat: timeline.repeat,
        };
        let same_sources = self.preview_sources == indices;
        if same_sources && self.active_limit == limit {
            self.frames.want(want);
            return;
        }
        if self.preview_sources.first() != indices.first() {
            self.change_view();
        }
        let resized = self.active_limit != limit;
        self.preview_sources.clear();
        self.preview_sources.extend_from_slice(indices);
        self.active_limit = limit;
        self.pictures.retain_mut(|tile| {
            // Only a new size makes the picture on the screen out of date.
            tile.stale |= resized;
            indices.contains(&tile.source)
        });
        let sources = indices
            .iter()
            .map(|&index| {
                let clip = &self.clips[index];
                (clip.source.clone(), clip.duration)
            })
            .collect();
        let times = self.clips[indices[0]].frame_times.clone();
        self.frames.open(
            Reel {
                sources,
                times,
                analysis: self.analysis,
                max_side: limit,
            },
            want,
        );
    }

    /// Show the best finished pictures for the playhead. Returns whether there is a new one.
    pub fn update_pictures(&mut self, ctx: &Context) -> bool {
        self.video_error = self.frames.error();
        let mut new = false;
        for (slot, &source) in self.preview_sources.iter().enumerate() {
            let mut tiles = self.pictures.iter_mut();
            let tile = tiles.find(|tile| tile.source == source);
            let shown = tile.as_ref().filter(|tile| !tile.stale);
            let shown = shown.map(|tile| tile.frame);
            let old = tile.as_ref().filter(|tile| tile.stale);
            let old = old.map(|tile| tile.frame);
            let mut stale = false;
            let mut picture = self.frames.picture(slot, shown);
            if let (None, Some(before)) = (&picture, old) {
                stale = true;
                picture = self.frames.old_picture(slot);
                picture = picture.filter(|(frame, _)| *frame != before);
            }
            let Some((frame, image)) = picture else {
                continue;
            };
            new = true;
            let image = ImageData::Color(image);
            if let Some(tile) = tile {
                tile.texture.set(image, TextureOptions::LINEAR);
                tile.frame = frame;
                tile.stale = stale;
            } else {
                let name = format!("video-{source}");
                self.pictures.push(Tile {
                    source,
                    texture: ctx.load_texture(name, image, TextureOptions::LINEAR),
                    frame,
                    stale: false,
                });
            }
        }
        new
    }

    /// Move the playhead to the media time that is being heard (or, without sound, has elapsed).
    pub fn advance(&mut self, index: usize, timeline: &mut Timeline, now: f64) {
        let settings = (
            timeline.bounds(),
            timeline.repeat,
            timeline.adjusting,
            self.speed,
        );
        let speed = self.speed_factor();
        let gain = if self.muted {
            0.0
        } else {
            f32::from(self.volume) / 100.0
        };
        if !timeline.playing
            || self
                .clock
                .as_ref()
                .is_some_and(|clock| clock.settings != settings)
        {
            self.clock = None;
        }
        if !timeline.playing || (self.clock.is_none() && self.pictures.is_empty()) {
            return;
        }

        let clip = &self.clips[index];
        let (start, end) = timeline.bounds();
        let (begin, finish) = (clip.time(start), clip.time_after(end));
        let clock = self.clock.get_or_insert_with(|| {
            let origin = clip.time(timeline.frame);
            let mut audio = None;
            // Dragging the range would restart the sound on every frame, so it waits for the release.
            if clip.has_audio() && !timeline.adjusting && AUDIBLE.contains(&speed) {
                let span = Span {
                    from: media::seconds(origin),
                    range: media::seconds(begin)..media::seconds(finish),
                    repeat: timeline.repeat,
                    speed,
                    gain,
                };
                match AudioPlayback::start(clip.source.clone(), &span) {
                    Ok(output) => {
                        self.audio_warning = None;
                        audio = Some(output);
                    }
                    Err(error) => self.audio_warning = Some(say("오디오: {}", &[&error])),
                }
            }
            Clock {
                settings,
                origin,
                started: now,
                elapsed: 0.0,
                progressed: now,
                audio,
            }
        });

        if let Some(audio) = &clock.audio {
            audio.set_gain(gain);
            match audio.elapsed() {
                Some(elapsed) if elapsed > clock.elapsed => {
                    clock.elapsed = elapsed;
                    clock.progressed = now;
                }
                Some(_) if now - clock.progressed < AUDIO_STALL_SECONDS => {}
                // Reopen the output once it has worked: the default device may have changed.
                _ if clock.elapsed > 1.0 => {
                    self.clock = None;
                    return;
                }
                _ => {
                    self.audio_warning =
                        Some(tr("오디오 출력을 계속할 수 없어 영상만 재생합니다.").into());
                    clock.audio = None;
                    clock.started = now - clock.elapsed;
                }
            }
        } else {
            clock.elapsed = now - clock.started;
        }

        let mut time = clock.origin + media::ticks(clock.elapsed * speed);
        if time >= finish {
            if !timeline.repeat || finish <= begin {
                timeline.seek(end);
                self.clock = None;
                return;
            }
            time = Tick(begin.0 + (time.0 - begin.0) % (finish.0 - begin.0));
        }
        timeline.frame = clip.frame_at(time).clamp(start, end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn imported_video_creates_a_grid_thumbnail() {
        let ctx = Context::default();
        let fixture = media::playback_fixture();
        let mut movies = Movies::new(ctx.clone());
        movies.import(vec![fixture.clone()], &ctx);
        let deadline = Instant::now() + Duration::from_secs(4);
        while movies.pending != 0 && Instant::now() < deadline {
            movies.collect_imports();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(movies.pending, 0);
        let index = movies
            .clips
            .iter()
            .position(|clip| clip.path == fixture)
            .expect("video imported");
        movies.request_thumbnail(index, &ctx);
        while movies.thumbnail_pending && Instant::now() < deadline {
            movies.collect_thumbnail(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        let thumbnail = movies
            .thumbnail(index)
            .expect("decoded first-frame thumbnail");
        assert!(thumbnail.size()[0] <= 144);
        assert!(thumbnail.size()[1] > 0);
    }

    fn opened(name: &str) -> (Context, Movies, Timeline) {
        let ctx = Context::default();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        let mut movies = Movies::new(ctx.clone());
        let mut timeline = Timeline::default();
        movies.clips.push(Clip::open(path).expect("fixture"));
        movies.open_clip(0, &mut timeline);
        movies.request_picture(&[0], &timeline);
        let deadline = Instant::now() + Duration::from_secs(4);
        while movies.pictures.is_empty() && Instant::now() < deadline {
            movies.update_pictures(&ctx);
            thread::sleep(Duration::from_millis(2));
        }
        assert!(!movies.pictures.is_empty());
        (ctx, movies, timeline)
    }

    #[test]
    fn four_sources_decode_at_the_primary_playhead() {
        let (ctx, mut movies, timeline) = opened("playback.mp4");
        for name in [
            "numbered-vfr.mp4",
            "numbered-silent.mp4",
            "numbered-29.97-coarse.mp4",
        ] {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name);
            movies
                .clips
                .push(Clip::open(path).expect("indexed fixture"));
        }
        movies.request_picture(&[0, 1, 2, 3], &timeline);
        let deadline = Instant::now() + Duration::from_secs(8);
        while movies.pictures.len() < 4 && Instant::now() < deadline {
            movies.update_pictures(&ctx);
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(movies.pictures.len(), 4, "{:?}", movies.video_error);
        assert_eq!(movies.shown(), Some(timeline.frame));
    }

    #[test]
    fn playback_stays_inside_the_range() {
        let (_ctx, mut movies, mut timeline) = opened("numbered-silent.mp4");
        timeline.repeat = false;
        timeline.set_range(24, 47);
        timeline.seek(24);
        timeline.toggle_play();
        for (now, frame) in [(10.0, 24), (10.5, 36), (10.99, 47)] {
            movies.advance(0, &mut timeline, now);
            assert_eq!((timeline.frame, timeline.playing), (frame, true));
        }
        movies.advance(0, &mut timeline, 11.01);
        assert_eq!((timeline.frame, timeline.playing), (47, false));

        timeline.repeat = true;
        timeline.toggle_play();
        movies.advance(0, &mut timeline, 20.0);
        assert_eq!(timeline.frame, 24);
        movies.advance(0, &mut timeline, 21.5);
        assert_eq!((timeline.frame, timeline.playing), (36, true));
    }

    #[test]
    fn speeds_are_read_the_way_people_write_them() {
        for (text, percent) in [
            ("1.35", Some(135)),
            (" 0,5 ", Some(50)),
            ("2x", Some(200)),
            ("80%", Some(80)),
            ("0.05", Some(5)),
            ("10", Some(1000)),
            ("0", None),
            ("11", None),
            ("-1", None),
            ("빠르게", None),
            ("NaN", None),
        ] {
            assert_eq!(Movies::read_speed(text), percent, "{text}");
        }
    }

    #[test]
    fn speed_changes_take_effect_from_the_current_frame_and_respect_the_loop() {
        let (_ctx, mut movies, mut timeline) = opened("numbered-silent.mp4");
        timeline.set_range(24, 47);
        timeline.seek(24);
        timeline.repeat = true;
        timeline.toggle_play();
        movies.speed = 200;
        movies.advance(0, &mut timeline, 10.0);
        movies.advance(0, &mut timeline, 10.25);
        assert_eq!(timeline.frame, 36);
        movies.speed = 50;
        movies.advance(0, &mut timeline, 10.25);
        assert_eq!(timeline.frame, 36);
        movies.advance(0, &mut timeline, 11.75);
        assert_eq!(timeline.frame, 30);
        assert!(timeline.playing);
    }

    /// Plays through the real device for a few seconds: the picture has to follow the sound card
    /// at normal speed, without jumping back, across a repeat.
    #[test]
    #[ignore = "requires a Windows audio output device"]
    fn sound_drives_the_picture_on_a_real_device() {
        let (_ctx, mut movies, mut timeline) = opened("playback.mp4");
        let last = timeline.last_frame;
        let length = media::seconds(movies.clips[0].duration);
        timeline.repeat = true;
        timeline.toggle_play();
        let start = Instant::now();
        let clock = || start.elapsed().as_secs_f64();
        movies.advance(0, &mut timeline, clock());
        println!("opening the output took {:.0} ms", clock() * 1000.0);
        assert!(movies.audio_warning.is_none(), "{:?}", movies.audio_warning);
        let (mut offsets, mut longest, mut changed, mut shown) = (Vec::new(), 0.0_f64, clock(), 0);
        while clock() < length * 2.0 + 0.5 {
            movies.advance(0, &mut timeline, clock());
            let heard = movies.clock.as_ref().expect("still playing");
            assert!(heard.audio.is_some(), "the sound stopped");
            if clock() > 0.5 {
                offsets.push(clock() - heard.elapsed);
            }
            if timeline.frame != shown {
                shown = timeline.frame;
                longest = longest.max(clock() - changed);
                changed = clock();
            }
            thread::sleep(Duration::from_millis(4));
        }
        let low = offsets.iter().copied().fold(f64::MAX, f64::min);
        let high = offsets.iter().copied().fold(f64::MIN, f64::max);
        println!(
            "{last} frames, sound behind wall clock {low:.3}..{high:.3} s, longest picture {longest:.3} s"
        );
        assert!(high - low < 0.05, "the sound clock wandered");
        assert!(longest < 0.25);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "uses large media fixtures and a Windows audio output device"]
    fn large_sources_play_before_and_after_seeking() {
        let root = PathBuf::from(std::env::var_os("CHARONOS_STREAM_FIXTURES").unwrap());
        for (name, far, back) in [("large.mkv", 21.0, 4.0), ("long.mp3", 801.0, 121.0)] {
            let path = root.join(name);
            assert!(std::fs::metadata(&path).unwrap().len() > 32 << 20);
            let start = Instant::now();
            let path_text = path.to_str().unwrap();
            let (ctx, mut movies, mut timeline) = opened(path_text);
            let mut clock = Instant::now();
            println!(
                "{name}: opened and first picture in {:.0} ms",
                start.elapsed().as_secs_f64() * 1000.0
            );
            for seconds in [0.0, far, back] {
                let target = movies.clips[0].frame_at(media::ticks(seconds));
                timeline.seek(target);
                movies.advance(0, &mut timeline, clock.elapsed().as_secs_f64());
                let start = Instant::now();
                movies.request_picture(&[0], &timeline);
                while movies.shown() != Some(target) && start.elapsed() < Duration::from_secs(5) {
                    movies.update_pictures(&ctx);
                    thread::sleep(Duration::from_millis(2));
                }
                assert_eq!(
                    movies.shown(),
                    Some(target),
                    "{name}: {:?}",
                    movies.video_error
                );
                if name.ends_with(".mkv") {
                    let image = media::decode_preview(
                        &*movies.clips[0].source,
                        movies.clips[0].time(target),
                    )
                    .unwrap();
                    assert_eq!(image.size, [1920, 1080]);
                    assert!(image.pixels.iter().any(|pixel| pixel.r() > 100));
                }
                let sought = start.elapsed();
                timeline.toggle_play();
                clock = Instant::now();
                let mut count = 0;
                while clock.elapsed() < Duration::from_millis(780) {
                    movies.advance(0, &mut timeline, clock.elapsed().as_secs_f64());
                    movies.request_picture(&[0], &timeline);
                    count += usize::from(movies.update_pictures(&ctx));
                    thread::sleep(Duration::from_millis(4));
                }
                let elapsed = movies
                    .clock
                    .as_ref()
                    .and_then(|clock| clock.audio.as_ref())
                    .and_then(AudioPlayback::elapsed);
                assert!(
                    elapsed.is_some_and(|elapsed| elapsed > 0.3),
                    "{name}: {:?}, {elapsed:?}",
                    movies.audio_warning
                );
                assert!(
                    timeline.frame > target + 6,
                    "{name}: {:?} target {target}",
                    timeline.frame
                );
                assert!(count >= 2, "{name}: pictures did not advance");
                println!(
                    "{name} {seconds}s: seek {:.0}ms, output {:.2}s, {count} picture updates",
                    sought.as_secs_f64() * 1000.0,
                    elapsed.unwrap()
                );
            }
        }
    }

    /// Plays every clip of CHARONOS_CLIPS together, as on the board, and prints how each keeps up.
    #[test]
    #[ignore = "measures the clips in the folder named by CHARONOS_CLIPS together"]
    fn board_speed() {
        let folder = PathBuf::from(std::env::var_os("CHARONOS_CLIPS").expect("CHARONOS_CLIPS"));
        let side = std::env::var("CHARONOS_SIDE").map_or(256, |side| side.parse().unwrap());
        let mut paths: Vec<_> = std::fs::read_dir(folder)
            .expect("folder")
            .map(|entry| entry.expect("entry").path())
            .collect();
        paths.sort();
        let (ctx, mut movies, mut timeline) = opened(paths[0].to_str().expect("path"));
        for path in &paths[1..] {
            movies.clips.push(Clip::open(path.clone()).expect("clip"));
        }
        let all: Vec<_> = (0..paths.len()).collect();
        let report = |label: &str| {
            println!(
                "{label}: {} decoders, {} MB of decoded frames",
                filmcraft_codecs::live_decoders(),
                filmcraft_codecs::cached_bytes() >> 20
            );
        };
        for round in [
            "start",
            "after a pause",
            "after a jump",
            "over the end",
            "resized",
        ] {
            timeline.repeat = true;
            let length = movies.clips[0].last_frame + 1;
            if round == "over the end" {
                timeline.seek(length - 80);
            }
            if matches!(round, "after a jump" | "resized") {
                timeline.seek(100);
            }
            let wait = Instant::now();
            while wait.elapsed().as_secs_f64() < 2.5 {
                movies.request_preview(&all, &timeline, side);
                movies.update_pictures(&ctx);
                thread::sleep(Duration::from_millis(4));
            }
            report(round);
            timeline.toggle_play();
            let start = Instant::now();
            let mut seen = vec![(None, 0, 0.0_f64, 0.0_f64, 0); all.len()];
            while start.elapsed().as_secs_f64() < 6.0 {
                let now = start.elapsed().as_secs_f64();
                let zoomed = round == "resized" && (2.0..4.0).contains(&now);
                let side = if zoomed { side * 2 } else { side };
                movies.advance(0, &mut timeline, now);
                movies.update_pictures(&ctx);
                for (slot, seen) in seen.iter_mut().enumerate() {
                    let shown = movies.shown_at(slot);
                    if shown != seen.0 {
                        *seen = (shown, seen.1 + 1, seen.2.max(now - seen.3), now, seen.4);
                    }
                    let behind = timeline.frame.abs_diff(shown.unwrap_or(0));
                    seen.4 = seen.4.max(behind.min(length - behind));
                }
                movies.request_preview(&all, &timeline, side);
                thread::sleep(Duration::from_millis(6));
            }
            for (slot, seen) in seen.iter().enumerate() {
                println!(
                    "{round} {}: {:.1} pictures/s, longest {:.0} ms, {} frames behind at most",
                    media::file_name(&paths[slot]),
                    f64::from(seen.1) / 6.0,
                    seen.2.max(6.0 - seen.3) * 1000.0,
                    seen.4
                );
            }
            report("playing");
            timeline.toggle_play();
            movies.advance(0, &mut timeline, 0.0);
        }
        println!("{:?}", filmcraft_codecs::gop_stats());
        println!("{:?}", filmcraft_codecs::hw::hw_stats());
    }

    /// Prints how playback and stepping back keep up for the clips in CHARONOS_CLIPS.
    #[test]
    #[ignore = "measures the clips in the folder named by CHARONOS_CLIPS"]
    fn playback_speed() {
        let folder = PathBuf::from(std::env::var_os("CHARONOS_CLIPS").expect("CHARONOS_CLIPS"));
        let mut paths: Vec<_> = std::fs::read_dir(folder)
            .expect("folder")
            .map(|entry| entry.expect("entry").path())
            .collect();
        paths.sort();
        for path in paths {
            let name = media::file_name(&path);
            let (ctx, mut movies, mut timeline) = opened(path.to_str().expect("path"));
            timeline.toggle_play();
            let start = Instant::now();
            let (mut shown, mut frames, mut longest, mut last) = (0, 0, 0.0_f64, 0.0);
            while timeline.playing && start.elapsed().as_secs_f64() < 3.0 {
                let now = start.elapsed().as_secs_f64();
                movies.advance(0, &mut timeline, now);
                frames = timeline.frame;
                if movies.update_pictures(&ctx) {
                    shown += 1;
                    longest = longest.max(now - last);
                    last = now;
                }
                movies.request_picture(&[0], &timeline);
                thread::sleep(Duration::from_millis(2));
            }
            // Repeat a range in the middle of the clip.
            timeline.set_range(60, 160);
            timeline.repeat = true;
            timeline.seek(60);
            movies.advance(0, &mut timeline, 0.0);
            timeline.toggle_play();
            let start = Instant::now();
            let (mut frozen, mut last) = (0.0_f64, 0.0);
            while start.elapsed().as_secs_f64() < 6.0 {
                let now = start.elapsed().as_secs_f64();
                movies.advance(0, &mut timeline, now);
                if movies.update_pictures(&ctx) {
                    if last > 1.0 {
                        frozen = frozen.max(now - last);
                    }
                    last = now;
                }
                movies.request_picture(&[0], &timeline);
                thread::sleep(Duration::from_millis(2));
            }
            timeline.playing = false;
            movies.advance(0, &mut timeline, 0.0);
            timeline.set_range(0, timeline.last_frame);
            let from = timeline.last_frame - 10;
            let mut waits = Vec::new();
            for frame in (from - 90..=from).rev() {
                let start = Instant::now();
                timeline.seek(frame);
                movies.request_picture(&[0], &timeline);
                while movies.shown() != Some(frame) {
                    movies.update_pictures(&ctx);
                    thread::sleep(Duration::from_millis(1));
                }
                waits.push(start.elapsed().as_millis());
                thread::sleep(Duration::from_millis(33));
            }
            let jump = waits.remove(0);
            let slow = waits.iter().enumerate().filter(|(_, wait)| **wait > 50);
            println!("slow steps (step, ms): {:?}", slow.collect::<Vec<_>>());
            let slow = waits.iter().filter(|wait| **wait > 50).count();
            println!(
                "{name}: {shown} pictures for {frames} frames, longest {:.0} ms; repeat: longest {:.0} ms; jump {jump} ms, back {} steps: worst {} ms, {slow} over 50 ms",
                longest * 1000.0,
                frozen * 1000.0,
                waits.len(),
                waits.iter().max().expect("steps"),
            );
        }
        println!("{:?}", filmcraft_codecs::hw::hw_stats());
    }
}
