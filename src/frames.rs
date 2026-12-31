//! Decodes the frames of the open clip on a worker thread, ahead of when they are needed.

use crate::{
    analysis::{self, Mode},
    media::{PreviewQuality, decode_original, decode_preview_at_size},
};
use eframe::egui::{ColorImage, Context};
use filmcraft_media::SharedSource;
use filmcraft_time::Tick;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Bytes of finished pictures to keep: about 60 at 1920x1080.
const PICTURE_BYTES: usize = 512 << 20;
/// Original frames up to this size fit into the decoder's own cache by the dozen; 4K ones don't.
const SMALL_PIXELS: u32 = 2048 * 1152;
/// Going this many frames away counts as stepping, not as a jump.
const STEP_FRAMES: u32 = 3;
/// How long the playhead rests before frames on the other side of it are prepared.
const REST: Duration = Duration::from_millis(250);

/// The pictures of one frame, one per compared source.
pub type Picture = Arc<Vec<Arc<ColorImage>>>;

/// What the frame numbers of a view refer to.
pub struct Reel {
    pub sources: Vec<(SharedSource, Tick)>,
    pub times: crate::media::FrameTimes,
    pub analysis: Mode,
    pub quality: PreviewQuality,
}

/// Where the playhead is and where it can go next.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Want {
    pub frame: u32,
    pub range: (u32, u32),
    pub playing: bool,
    pub repeat: bool,
}

struct View {
    reel: Arc<Reel>,
    want: Want,
    moved: Instant,
    backward: bool,
    ready: BTreeMap<u32, Picture>,
    failed: BTreeMap<u32, String>,
    /// The decoders can keep a whole block of original frames, so any order is quick.
    small: bool,
    /// How many pictures fit into the memory limit.
    capacity: u32,
    /// Frames being prepared next to a resting playhead, in decoding order.
    block: Option<(u32, u32)>,
}

impl View {
    fn has(&self, frame: u32) -> bool {
        self.ready.contains_key(&frame) || self.failed.contains_key(&frame)
    }

    /// While a range repeats, its first frames stay ready so that going back to them needs no wait.
    fn is_head(&self, frame: u32) -> bool {
        let (start, _) = self.want.range;
        self.want.repeat && (start..start + self.share()).contains(&frame)
    }

    fn share(&self) -> u32 {
        (self.capacity * 45 / 100).max(1)
    }

    fn beside(&self) -> (u32, u32) {
        (self.capacity * 60 / 100, self.capacity * 25 / 100)
    }

    fn in_block(&self, frame: u32) -> bool {
        self.block
            .is_some_and(|(low, high)| (low..=high).contains(&frame))
    }

    /// The next frame to decode: the shown one first, except when stepping back.
    fn next(&mut self, rested: bool) -> Option<u32> {
        let here = self.want.frame;
        if !self.has(here) {
            if self.want.playing || self.small || !(self.backward || self.in_block(here)) {
                return Some(here);
            }
            // The frames before this one are next, and decoding passes them on the way here.
            if !self.in_block(here) {
                let low = here.saturating_sub(self.beside().0);
                self.block = Some((low.max(self.want.range.0), here));
            }
        }
        if self.want.playing {
            self.block = None;
            self.next_playing()
        } else {
            self.next_beside(rested)
        }
    }

    fn next_playing(&self) -> Option<u32> {
        let (start, end) = self.want.range;
        let mut frame = self.want.frame;
        let mut ahead = 0;
        while ahead < self.share() {
            frame = match frame + 1 {
                next if next <= end => next,
                _ if self.want.repeat => start,
                _ => return None,
            };
            if frame == self.want.frame {
                return None;
            }
            if !self.has(frame) {
                return Some(frame);
            }
            ahead += u32::from(!self.is_head(frame));
        }
        None
    }

    /// Fill whole blocks in ascending order: decoding backwards would start over at a key frame
    /// for every single frame.
    fn next_beside(&mut self, rested: bool) -> Option<u32> {
        let (start, end) = self.want.range;
        let here = self.want.frame;
        let (behind, ahead) = self.beside();
        if let Some((low, high)) = self.block {
            let near = low.saturating_sub(behind) <= here && here <= high + ahead;
            if let Some(frame) = (low..=high).find(|&frame| near && !self.has(frame)) {
                return Some(frame);
            }
            self.block = None;
        }
        let before = (
            here.saturating_sub(behind).max(start),
            here.saturating_sub(1),
        );
        let after = (here + 1, (here + ahead).min(end));
        let low = |(from, to): (u32, u32), count: usize| {
            // Refill when half of it is used up, not after every step.
            from <= to && count < (to - from).div_ceil(2).max(1) as usize
        };
        let left = (before.0..here).rev().take_while(|&f| self.has(f)).count();
        let right = (after.0..=after.1).take_while(|&f| self.has(f)).count();
        let needs_before = here > start && low(before, left);
        let needs_after = low(after, right);
        self.block = match (needs_before, needs_after) {
            (true, _) if self.backward => Some(before),
            (_, true) => Some(after),
            (true, false) if rested => Some(before),
            _ => None,
        };
        let (from, to) = self.block?;
        (from..=to).find(|&frame| !self.has(frame))
    }

    /// How far off the next use of a picture is.
    fn distance(&self, frame: u32) -> u32 {
        const UNUSED: u32 = 1 << 30;
        let (start, end) = self.want.range;
        let here = self.want.frame;
        if self.want.playing {
            if !(start..=end).contains(&frame) {
                UNUSED + frame.abs_diff(here)
            } else if self.is_head(frame) {
                0
            } else if frame >= here {
                frame - here
            } else if self.want.repeat {
                frame - start + end - here
            } else {
                UNUSED + here - frame
            }
        } else if frame > here {
            let (behind, ahead) = self.beside();
            (frame - here) * behind / ahead.max(1)
        } else {
            here - frame
        }
    }

    fn insert(&mut self, frame: u32, images: Vec<Arc<ColorImage>>) {
        let bytes: usize = images.iter().map(|image| image.pixels.len() * 4).sum();
        self.capacity = (PICTURE_BYTES / bytes.max(1)).clamp(1, 160) as u32;
        self.ready.insert(frame, Arc::new(images));
        while self.ready.len() > self.capacity as usize {
            let farthest = self.ready.keys().copied().max_by_key(|&f| self.distance(f));
            let Some(victim) = farthest else { break };
            self.ready.remove(&victim);
            if victim == frame {
                self.block = None;
            }
        }
    }
}

#[derive(Default)]
struct State {
    /// Counts opened views, to recognise work for an earlier one.
    opened: u64,
    view: Option<View>,
    current: Option<(u32, Arc<AtomicBool>)>,
    closed: bool,
}

impl State {
    fn cancel(&self) {
        if let Some((_, cancel)) = &self.current {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

pub struct Frames(Arc<Shared>);

impl Frames {
    pub fn new(ctx: Context) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let worker = shared.clone();
        thread::spawn(move || work(&worker, &ctx));
        Self(shared)
    }

    pub fn open(&self, reel: Reel, want: Want) {
        let small = reel.sources.iter().all(|(source, _)| {
            let video = source.info().video.as_ref();
            video.is_some_and(|video| video.width.saturating_mul(video.height) <= SMALL_PIXELS)
        });
        let mut state = self.0.lock();
        state.cancel();
        state.opened += 1;
        state.view = Some(View {
            small,
            reel: Arc::new(reel),
            want,
            moved: Instant::now(),
            backward: false,
            ready: BTreeMap::new(),
            failed: BTreeMap::new(),
            capacity: 8,
            block: None,
        });
        self.0.changed.notify_one();
    }

    pub fn close(&self) {
        let mut state = self.0.lock();
        state.cancel();
        state.opened += 1;
        state.view = None;
    }

    pub fn want(&self, want: Want) {
        let mut state = self.0.lock();
        let decoding = state.current.as_ref().map(|(frame, _)| *frame);
        let Some(view) = &mut state.view else { return };
        if view.want == want {
            return;
        }
        let old = std::mem::replace(&mut view.want, want);
        if old.frame != want.frame {
            view.moved = Instant::now();
            view.backward = want.frame < old.frame && old.frame - want.frame <= STEP_FRAMES;
        }
        // Holding an arrow key must keep showing pictures, so only a jump gives up on a frame
        // that is nearly done. The decoder keeps its place, so this loses no work.
        let jumped = !want.playing
            && !view.has(want.frame)
            && (view.small || !view.in_block(want.frame))
            && decoding.is_some_and(|frame| frame.abs_diff(want.frame) > STEP_FRAMES);
        if jumped || (want.playing && !old.playing) {
            state.cancel();
        }
        self.0.changed.notify_one();
    }

    /// The best picture for the playhead, unless `shown` is as good.
    pub fn picture(&self, shown: Option<u32>) -> Option<(u32, Picture)> {
        let state = self.0.lock();
        let view = state.view.as_ref()?;
        let here = view.want.frame;
        let best = if view.ready.contains_key(&here) {
            here
        } else if view.want.playing {
            let (&frame, _) = view.ready.range(view.want.range.0..=here).next_back()?;
            if shown.is_some_and(|shown| (frame..=here).contains(&shown)) {
                return None;
            }
            frame
        } else {
            let near = view.ready.range(here.saturating_sub(30)..=here + 30);
            let frame = near.map(|(&f, _)| f).min_by_key(|f| f.abs_diff(here))?;
            if shown.is_some_and(|shown| shown.abs_diff(here) <= frame.abs_diff(here)) {
                return None;
            }
            frame
        };
        (shown != Some(best)).then(|| (best, view.ready[&best].clone()))
    }

    /// Why the frame at the playhead can't be shown.
    pub fn error(&self) -> Option<String> {
        let state = self.0.lock();
        let view = state.view.as_ref()?;
        view.failed.get(&view.want.frame).cloned()
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.closed = true;
        state.cancel();
        self.0.changed.notify_one();
    }
}

fn work(shared: &Shared, ctx: &Context) {
    let mut state = shared.lock();
    loop {
        if state.closed {
            return;
        }
        let mut resting = None;
        let next = state.view.as_mut().and_then(|view| {
            let rested = view.moved.elapsed() >= REST;
            let frame = view.next(rested);
            if frame.is_none() && !rested {
                resting = Some(REST);
            }
            let late = view.want.playing && frame == Some(view.want.frame);
            frame.map(|frame| (frame, view.reel.clone(), late))
        });
        let Some((frame, reel, late)) = next else {
            let unwrap = |error: std::sync::PoisonError<_>| error.into_inner();
            state = match resting {
                Some(time) => {
                    let waited = shared.changed.wait_timeout(state, time);
                    waited.unwrap_or_else(|error| error.into_inner()).0
                }
                None => shared.changed.wait(state).unwrap_or_else(unwrap),
            };
            continue;
        };
        let opened = state.opened;
        let cancel = Arc::new(AtomicBool::new(false));
        state.current = Some((frame, cancel.clone()));
        drop(state);

        let texture_limit = ctx.input(|input| input.max_texture_side.max(1)) as u32;
        let images = decode(&reel, frame, late, &cancel, texture_limit);

        state = shared.lock();
        state.current = None;
        if state.opened != opened {
            continue;
        }
        let Some(view) = &mut state.view else {
            continue;
        };
        let waiting = !view.has(view.want.frame);
        match images {
            Ok(images) => view.insert(frame, images),
            Err(_) if cancel.load(Ordering::Relaxed) => continue,
            Err(error) => {
                view.failed.insert(frame, error);
            }
        }
        if waiting {
            ctx.request_repaint();
        }
    }
}

fn decode(
    reel: &Reel,
    frame: u32,
    late: bool,
    cancel: &Arc<AtomicBool>,
    texture_limit: u32,
) -> Result<Vec<Arc<ColorImage>>, String> {
    let time = reel.times.time(frame);
    let previous = frame.checked_sub(1).map(|index| reel.times.time(index));
    let margin = (late && !reel.analysis.uses_previous()).then_some(Tick::ZERO);
    let max_side = reel.quality.max_side().min(texture_limit);
    filmcraft_media::cancel::with_cancel(cancel, || {
        filmcraft_media::cancel::with_catch_up(margin, || {
            reel.sources
                .iter()
                .enumerate()
                .map(|(slot, (source, duration))| {
                    let time = time.min((*duration - Tick(1)).max(Tick::ZERO));
                    if slot != 0 || reel.analysis == Mode::Original || !source.info().has_video() {
                        return decode_preview_at_size(&**source, time, max_side).map(Arc::new);
                    }
                    let before = previous
                        .filter(|_| reel.analysis.uses_previous())
                        .map(|time| decode_original(&**source, time))
                        .transpose()?;
                    let current = decode_original(&**source, time)?;
                    Ok(Arc::new(analysis::preview(
                        reel.analysis.render(current, before.as_ref()),
                        max_side as usize,
                    )))
                })
                .collect()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{self, Clip, drawn_number};

    #[test]
    fn temporal_analysis_uses_the_previous_indexed_vfr_picture() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/numbered-vfr.mp4");
        let clip = Clip::open(file).unwrap();
        let reel = Reel {
            sources: vec![(clip.source.clone(), clip.duration)],
            times: clip.frame_times.clone(),
            analysis: Mode::Difference,
            quality: PreviewQuality::default(),
        };
        let frame = 37;
        let current = decode_original(&*clip.source, clip.time(frame)).unwrap();
        let previous = decode_original(&*clip.source, clip.time(frame - 1)).unwrap();
        assert_ne!(current, previous);
        let expected = Mode::Difference.render(current, Some(&previous));
        let output = decode(&reel, frame, false, &Arc::new(AtomicBool::new(false)), 1920).unwrap();
        assert_eq!(output[0].as_ref(), &expected);
    }

    #[test]
    fn the_preview_keeps_the_source_geometry_and_respects_the_texture_limit() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/numbered-silent.mp4");
        let clip = Clip::open(file).unwrap();
        let reel = Reel {
            sources: vec![(clip.source.clone(), clip.duration)],
            times: clip.frame_times.clone(),
            analysis: Mode::Original,
            quality: PreviewQuality::Original,
        };
        let cancel = Arc::default();
        assert_eq!(
            decode(&reel, 1, false, &cancel, 256).unwrap()[0].size,
            [128, 72]
        );
        assert_eq!(
            decode(&reel, 1, false, &cancel, 64).unwrap()[0].size,
            [64, 36]
        );
        assert_eq!(clip.size(), Some((128, 72)));
    }

    fn view(frame: u32, range: (u32, u32), playing: bool) -> View {
        View {
            reel: Arc::new(Reel {
                sources: Vec::new(),
                times: crate::media::FrameTimes::Regular(filmcraft_time::FrameRate::from_f64(24.0)),
                analysis: Mode::Original,
                quality: PreviewQuality::default(),
            }),
            want: Want {
                frame,
                range,
                playing,
                repeat: true,
            },
            moved: Instant::now(),
            backward: false,
            small: false,
            ready: BTreeMap::new(),
            failed: BTreeMap::new(),
            capacity: 60,
            block: None,
        }
    }

    /// Decode everything the view asks for. Each picture is as large as a 1920x1080 one.
    fn fill(view: &mut View) -> Vec<u32> {
        let image = Arc::new(ColorImage::new([1920, 1080], eframe::egui::Color32::BLACK));
        let mut order = Vec::new();
        while let Some(frame) = view.next(true) {
            order.push(frame);
            assert!(order.len() < 1000, "never settles");
            view.insert(frame, vec![image.clone()]);
        }
        order
    }

    #[test]
    fn a_repeating_range_is_ready_across_the_wrap() {
        let mut view = view(10, (10, 200), true);
        let (mut decoded, mut wrapped) = (0, 0);
        for step in 0..191 * 3 {
            view.want.frame = 10 + step % 191;
            if step > 0 {
                assert!(view.has(view.want.frame), "{} is late", view.want.frame);
            }
            let order = fill(&mut view);
            assert!(order.iter().all(|frame| (10..=200).contains(frame)));
            decoded += order.len();
            wrapped += usize::from(step >= 191 && order.contains(&10));
        }
        assert!(decoded > 191);
        assert_eq!(wrapped, 0, "the first frames stay ready");
        assert!(view.ready.len() <= view.capacity as usize);
    }

    #[test]
    fn a_short_range_is_decoded_once() {
        let mut view = view(100, (100, 140), true);
        let mut decoded = 0;
        for step in 0..41 * 4 {
            view.want.frame = 100 + step % 41;
            decoded += fill(&mut view).len();
        }
        assert_eq!(decoded, 41);
    }

    #[test]
    fn stepping_back_decodes_blocks_in_order() {
        let mut view = view(150, (20, 200), false);
        fill(&mut view);
        view.backward = true;
        let mut runs = 0;
        for frame in (20..150).rev() {
            view.want.frame = frame;
            assert!(view.has(frame), "{frame} is late");
            let order = fill(&mut view);
            assert!(order.is_sorted());
            runs += usize::from(!order.is_empty());
        }
        assert!(runs < 12, "{runs} restarts of the decoder");
        assert!(view.ready.keys().all(|frame| *frame >= 20));
    }

    /// Pictures decoded in a hurry are kept, so they must belong to their frame number too.
    #[test]
    #[ignore = "checks the numbered clip named by CHARONOS_CLIP"]
    fn pictures_decoded_late_belong_to_their_frame() {
        if std::env::var_os("CHARONOS_SOFTWARE").is_none() {
            media::use_hardware_decoding();
        }
        let path = std::env::var_os("CHARONOS_CLIP").expect("CHARONOS_CLIP");
        let clip = Clip::open(path.into()).expect("numbered clip");
        let reel = Reel {
            sources: vec![(clip.source.clone(), clip.duration)],
            times: clip.frame_times.clone(),
            analysis: Mode::Original,
            quality: PreviewQuality::default(),
        };
        let count = clip.last_frame + 1;
        let check = |frame: u32, late: bool| {
            let images = decode(&reel, frame, late, &Arc::default(), 1920).expect("picture");
            assert_eq!(drawn_number(&images[0]), frame % 256, "late: {late}");
        };
        (0..count).step_by(5).for_each(|frame| check(frame, true));
        let skipped = (0..count).rev().filter(|frame| frame % 5 != 0);
        skipped.step_by(3).for_each(|frame| check(frame, false));
        (0..count).step_by(7).for_each(|frame| check(frame, true));
        println!("{count} frames, {:?}", filmcraft_codecs::hw::hw_stats());
    }
}
