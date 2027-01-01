//! Decodes the frames of the open clips on worker threads, ahead of when they are needed.
//!
//! Every compared source has a view of its own, so one that is slow to decode skips pictures
//! while the others keep moving.

use crate::{
    analysis::{self, Mode},
    media::{decode_original, decode_preview_at_size},
};
use eframe::egui::{ColorImage, Context};
use filmcraft_media::{FrameRequest, SharedSource};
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

/// Bytes of finished pictures to keep for all sources together: about 45 at 1920x1080.
const PICTURE_BYTES: usize = 384 << 20;
/// Most pictures kept ahead and behind, for a single source and for each of several.
const SINGLE_PICTURES: usize = 160;
const SHARED_PICTURES: usize = 24;
/// Original frames up to this size fit into the decoder's own cache by the dozen; 4K ones don't.
const SMALL_PIXELS: u32 = 2048 * 1152;
/// Going this many frames away counts as stepping, not as a jump.
const STEP_FRAMES: u32 = 3;
/// How long the playhead rests before frames on the other side of it are prepared.
const REST: Duration = Duration::from_millis(250);
/// After this long without work the decoders and their frames are given back: with an open video,
/// whose next frames then take longer, and without one.
const RELEASE: Duration = Duration::from_secs(60);
const RELEASE_CLOSED: Duration = Duration::from_secs(5);
/// While one source is decoded, the decoding library takes the decoders and frames of others that
/// rested for half a second, and getting them back starts over at a key frame. So sources in view
/// are used this often while there is work.
const TOUCH: Duration = Duration::from_millis(200);
/// Most sources decoded at the same time.
const WORKERS: usize = 6;

pub type Picture = Arc<ColorImage>;

/// What the frame numbers of a view refer to.
pub struct Reel {
    pub sources: Vec<(SharedSource, Tick)>,
    pub times: crate::media::FrameTimes,
    pub analysis: Mode,
    pub max_side: u32,
}

/// Where the playhead is and where it can go next.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Want {
    pub frame: u32,
    pub range: (u32, u32),
    pub playing: bool,
    pub repeat: bool,
}

/// The pictures of one source.
struct View {
    /// Tells a view from an earlier one in its place.
    id: u64,
    reel: Arc<Reel>,
    slot: usize,
    want: Want,
    moved: Instant,
    backward: bool,
    ready: BTreeMap<u32, Picture>,
    /// Pictures of another size, shown while playing until there are new ones.
    old: BTreeMap<u32, Picture>,
    failed: BTreeMap<u32, String>,
    /// The decoders can keep a whole block of original frames, so any order is quick.
    small: bool,
    /// How many pictures fit into the memory limit, and that limit.
    capacity: u32,
    bytes: usize,
    most: usize,
    /// The last frame decoded for playing. Earlier ones that are missing were skipped.
    passed: Option<u32>,
    /// How long a picture takes, in seconds.
    cost: f64,
    /// The work in progress, and when and for which time the decoder was last used.
    current: Option<(u32, Arc<AtomicBool>)>,
    used: Option<(Instant, Tick)>,
    /// Frames being prepared next to a resting playhead, in decoding order.
    block: Option<(u32, u32)>,
}

impl View {
    fn new(id: u64, reel: Arc<Reel>, slot: usize, want: Want) -> Self {
        let video = reel.sources.get(slot);
        let video = video.and_then(|(source, _)| source.info().video.as_ref());
        Self {
            id,
            small: video
                .is_some_and(|video| video.width.saturating_mul(video.height) <= SMALL_PIXELS),
            reel,
            slot,
            want,
            moved: Instant::now(),
            backward: false,
            ready: BTreeMap::new(),
            old: BTreeMap::new(),
            failed: BTreeMap::new(),
            capacity: 8,
            bytes: PICTURE_BYTES,
            most: SINGLE_PICTURES,
            block: None,
            passed: None,
            cost: 0.0,
            current: None,
            used: None,
        }
    }

    fn cancel(&self) {
        if let Some((_, cancel)) = &self.current {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Whether this view shows what the given source of a new reel would, perhaps in another size.
    fn matches(&self, reel: &Reel, slot: usize) -> bool {
        let mode = |reel: &Reel, slot: usize| (slot == 0).then_some(reel.analysis);
        Arc::ptr_eq(&self.reel.sources[self.slot].0, &reel.sources[slot].0)
            && self.reel.times.same(&reel.times)
            && mode(&self.reel, self.slot).unwrap_or_default()
                == mode(reel, slot).unwrap_or_default()
    }

    /// The same source in another size. The decoder goes on where it is.
    fn resized(self, id: u64, reel: Arc<Reel>, slot: usize) -> Self {
        self.cancel();
        let mut old = self.old;
        old.extend(self.ready);
        Self {
            old,
            moved: self.moved,
            backward: self.backward,
            // How far ahead it was, or it would go back to fill in what is between.
            capacity: self.capacity,
            passed: self.passed,
            cost: self.cost,
            used: self.used,
            ..Self::new(id, reel, slot, self.want)
        }
    }

    fn time(&self, frame: u32) -> Tick {
        let (_, duration) = self.reel.sources[self.slot];
        let time = self.reel.times.time(frame);
        time.min((duration - Tick(1)).max(Tick::ZERO))
    }

    /// Frames that were left out on purpose while playing: going back for them would start the
    /// decoder over at a key frame.
    fn is_skipped(&self, frame: u32) -> bool {
        let Some(passed) = self.passed.filter(|_| self.want.playing) else {
            return false;
        };
        // The first frames of a repeating range are ready already and don't count as ahead.
        let (start, end) = self.want.range;
        let most = (self.share() * 2).min(end.saturating_sub(start) / 2);
        let here = self.want.frame;
        let (Some(passed), Some(frame)) = (self.until(here, passed), self.until(here, frame))
        else {
            return false;
        };
        passed <= most && frame < passed
    }

    /// How many frames later the second one is played, also after starting over.
    fn until(&self, from: u32, to: u32) -> Option<u32> {
        let (start, end) = self.want.range;
        if to >= from {
            Some(to - from)
        } else if self.want.repeat && to >= start && from <= end {
            Some(end - from + 1 + to - start)
        } else {
            None
        }
    }

    fn after(&self, frame: u32) -> Option<u32> {
        let (start, end) = self.want.range;
        if frame < end {
            Some(frame + 1)
        } else {
            self.want.repeat.then_some(start)
        }
    }

    /// The frame to show next by a decoder that is late: the one the playhead will have reached
    /// when it is done.
    fn caught_up(&self) -> u32 {
        let here = self.want.frame;
        let (_, end) = self.want.range;
        if here >= end {
            return here;
        }
        let times = &self.reel.times;
        let length = crate::media::seconds(times.time(here + 1) - times.time(here));
        let lead = (self.cost / length.max(0.001)) as u32;
        (here + lead.min(self.share())).min(end)
    }

    /// Pictures that are ready in a row from the playhead on.
    fn ahead(&self) -> u32 {
        std::iter::successors(Some(self.want.frame), |&frame| self.after(frame))
            .take(self.share() as usize)
            .take_while(|&frame| self.has(frame) || self.is_skipped(frame))
            .count() as u32
    }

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
        if !self.has(here) && !self.is_skipped(here) {
            if self.want.playing {
                return Some(self.caught_up());
            }
            if self.small || !(self.backward || self.in_block(here)) {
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
        let mut frame = self.want.frame;
        let mut ahead = 0;
        while ahead < self.share() {
            frame = self.after(frame)?;
            if frame == self.want.frame {
                return None;
            }
            if !self.has(frame) && !self.is_skipped(frame) {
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
            // For several sources at once that takes their decoders back to a key frame for
            // nothing if playing goes on from here.
            (true, false) if rested && self.most == SINGLE_PICTURES => Some(before),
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

    fn insert(&mut self, frame: u32, image: Picture) {
        let bytes = image.pixels.len() * 4;
        self.capacity = (self.bytes / bytes.max(1)).clamp(1, self.most) as u32;
        self.ready.insert(frame, image);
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
    /// Counts views, to recognise work for an earlier one.
    opened: u64,
    views: Vec<View>,
    /// How many sources may be decoded at the same time.
    workers: usize,
    /// Decoders are being kept open, which has to be done before others start to work.
    touching: bool,
    /// When the last work ended, while the decoders hold something that can be given back.
    warm: Option<Instant>,
    closed: bool,
}

enum Job {
    Decode {
        id: u64,
        reel: Arc<Reel>,
        slot: usize,
        frame: u32,
        late: bool,
        cancel: Arc<AtomicBool>,
    },
    Touch(Vec<(SharedSource, Tick)>),
}

impl State {
    fn close(&mut self) {
        self.views.iter().for_each(View::cancel);
        self.views.clear();
    }

    /// How long until the decoders are given back, if nobody works until then.
    fn until_release(&self) -> Option<Duration> {
        let busy = self.touching || self.views.iter().any(|view| view.current.is_some());
        let release = if self.views.is_empty() {
            RELEASE_CLOSED
        } else {
            RELEASE
        };
        let worked = self.warm.filter(|_| !busy)?;
        Some(release.saturating_sub(worked.elapsed()))
    }

    /// The most urgent work: the source with the fewest pictures ahead. Otherwise how long to
    /// wait until there may be some.
    fn next(&mut self) -> Result<Job, Option<Duration>> {
        if self.touching {
            return Err(None);
        }
        let mut rest = None;
        let mut best: Option<(bool, u32, Option<Instant>, usize, u32)> = None;
        let mut busy = 0;
        for (index, view) in self.views.iter_mut().enumerate() {
            if view.current.is_some() {
                busy += 1;
                continue;
            }
            let rested = view.moved.elapsed() >= REST;
            let Some(frame) = view.next(rested) else {
                if !rested {
                    rest = Some(REST);
                }
                continue;
            };
            let here = view.has(view.want.frame);
            let used = view.used.map(|(used, _)| used);
            let urgency = (here, view.ahead(), used, index, frame);
            if best.is_none_or(|best| urgency < best) {
                best = Some(urgency);
            }
        }
        if self.views.len() > 1 && (busy > 0 || best.is_some()) {
            let now = Instant::now();
            let resting = self.views.iter_mut().filter(|view| view.current.is_none());
            let old: Vec<_> = resting
                .filter_map(|view| {
                    let (used, time) = view.used.as_mut()?;
                    (now - *used >= TOUCH).then(|| {
                        *used = now;
                        (view.reel.sources[view.slot].0.clone(), *time)
                    })
                })
                .collect();
            if !old.is_empty() {
                self.touching = true;
                return Ok(Job::Touch(old));
            }
            if busy > 0 {
                rest = Some(TOUCH / 4);
            }
        }
        // One thread stays free to keep the other decoders open.
        let Some((_, _, _, index, frame)) = best.filter(|_| busy < self.workers) else {
            return Err(rest);
        };
        let view = &mut self.views[index];
        let cancel = Arc::new(AtomicBool::new(false));
        view.current = Some((frame, cancel.clone()));
        self.warm = Some(Instant::now());
        Ok(Job::Decode {
            id: view.id,
            reel: view.reel.clone(),
            slot: view.slot,
            frame,
            late: view.want.playing && !view.has(view.want.frame),
            cancel,
        })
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
        let cores = thread::available_parallelism().map_or(4, usize::from);
        let workers = (cores / 2).clamp(2, WORKERS);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                workers,
                ..State::default()
            }),
            changed: Condvar::new(),
        });
        for _ in 0..=workers {
            let (worker, ctx) = (shared.clone(), ctx.clone());
            thread::spawn(move || work(&worker, &ctx));
        }
        Self(shared)
    }

    /// Prepare the pictures of these sources. Those that were open already keep theirs.
    pub fn open(&self, reel: Reel, want: Want) {
        let mut guard = self.0.lock();
        let state = &mut *guard;
        let reel = Arc::new(reel);
        let count = reel.sources.len().max(1);
        let mut old = std::mem::take(&mut state.views);
        for slot in 0..reel.sources.len() {
            let mut view = match old.iter().position(|view| view.matches(&reel, slot)) {
                Some(index) => {
                    let mut view = old.swap_remove(index);
                    if view.reel.max_side != reel.max_side {
                        state.opened += 1;
                        view = view.resized(state.opened, reel.clone(), slot);
                    }
                    view
                }
                None => {
                    state.opened += 1;
                    View::new(state.opened, reel.clone(), slot, want)
                }
            };
            view.bytes = PICTURE_BYTES / count;
            view.most = match count {
                1 => SINGLE_PICTURES,
                _ => SHARED_PICTURES,
            };
            state.views.push(view);
        }
        old.iter().for_each(View::cancel);
        drop(guard);
        self.0.changed.notify_all();
        self.want(want);
    }

    pub fn close(&self) {
        self.0.lock().close();
        // The workers start to count the time without work.
        self.0.changed.notify_all();
    }

    pub fn want(&self, want: Want) {
        let mut state = self.0.lock();
        let mut changed = false;
        for view in &mut state.views {
            if view.want == want {
                continue;
            }
            changed = true;
            let old = std::mem::replace(&mut view.want, want);
            if old.frame != want.frame {
                view.moved = Instant::now();
                view.backward = want.frame < old.frame && old.frame - want.frame <= STEP_FRAMES;
            }
            // Holding an arrow key must keep showing pictures, so only a jump gives up on a frame
            // that is nearly done. The decoder keeps its place, so this loses no work.
            let decoding = view.current.as_ref().map(|(frame, _)| *frame);
            let jumped = !want.playing
                && !view.has(want.frame)
                && (view.small || !view.in_block(want.frame))
                && decoding.is_some_and(|frame| frame.abs_diff(want.frame) > STEP_FRAMES);
            // After a jump nothing was left out on purpose.
            let on = view.until(old.frame, want.frame);
            if !old.playing || on.is_none_or(|on| on > view.share()) {
                view.passed = None;
            }
            if jumped || (want.playing && !old.playing) {
                view.cancel();
            }
        }
        if changed {
            self.0.changed.notify_all();
        }
    }

    /// A picture of the size before for the playhead while playing, if there is no new one yet.
    pub fn old_picture(&self, slot: usize) -> Option<(u32, Picture)> {
        let mut state = self.0.lock();
        let view = state.views.get_mut(slot)?;
        let played = view.want.range.0..=view.want.frame;
        if !view.want.playing || view.ready.range(played.clone()).next().is_some() {
            view.old.clear();
        }
        let (&frame, picture) = view.old.range(played).next_back()?;
        let picture = picture.clone();
        view.old = view.old.split_off(&frame);
        Some((frame, picture))
    }

    /// The best picture of a source for the playhead, unless `shown` is as good.
    pub fn picture(&self, slot: usize, shown: Option<u32>) -> Option<(u32, Picture)> {
        let state = self.0.lock();
        let view = state.views.get(slot)?;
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
        let mut views = state.views.iter();
        views.find_map(|view| view.failed.get(&view.want.frame).cloned())
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.closed = true;
        state.close();
        self.0.changed.notify_all();
    }
}

fn work(shared: &Shared, ctx: &Context) {
    let mut state = shared.lock();
    loop {
        if state.closed {
            return;
        }
        let job = match state.next() {
            Ok(job) => job,
            Err(rest) => {
                let left = state.until_release();
                if rest.is_none() && left == Some(Duration::ZERO) {
                    state.warm = None;
                    drop(state);
                    filmcraft_codecs::release_idle();
                    filmcraft_frame::pool::trim_planes();
                    state = shared.lock();
                    continue;
                }
                let Some(time) = rest.or(left) else {
                    let waited = shared.changed.wait(state);
                    state = waited.unwrap_or_else(|error| error.into_inner());
                    continue;
                };
                let waited = shared.changed.wait_timeout(state, time);
                state = waited.unwrap_or_else(|error| error.into_inner()).0;
                continue;
            }
        };
        // Others may have work too.
        shared.changed.notify_one();
        drop(state);
        let (id, reel, slot, frame, late, cancel) = match job {
            Job::Touch(sources) => {
                // Cancelled beforehand, so it is only noted that the decoder is in use.
                let cancelled = Arc::new(AtomicBool::new(true));
                filmcraft_media::cancel::with_cancel(&cancelled, || {
                    for (source, time) in sources {
                        let _ = source.video_frame(FrameRequest::full(time));
                    }
                });
                state = shared.lock();
                state.touching = false;
                shared.changed.notify_all();
                continue;
            }
            Job::Decode {
                id,
                reel,
                slot,
                frame,
                late,
                cancel,
            } => (id, reel, slot, frame, late, cancel),
        };

        let texture_limit = ctx.input(|input| input.max_texture_side.max(1)) as u32;
        let start = Instant::now();
        let image = decode(&reel, slot, frame, late, &cancel, texture_limit);
        drop(reel);

        state = shared.lock();
        state.warm = Some(Instant::now());
        let Some(view) = state.views.iter_mut().find(|view| view.id == id) else {
            continue;
        };
        view.current = None;
        view.used = Some((Instant::now(), view.time(frame)));
        let waiting = !view.has(view.want.frame);
        match image {
            Ok(image) => {
                let cost = start.elapsed().as_secs_f64();
                view.cost += (cost - view.cost) * 0.3;
                view.passed = view.want.playing.then_some(frame);
                view.insert(frame, image);
            }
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
    slot: usize,
    frame: u32,
    late: bool,
    cancel: &Arc<AtomicBool>,
    texture_limit: u32,
) -> Result<Picture, String> {
    let time = reel.times.time(frame);
    let previous = frame.checked_sub(1).map(|index| reel.times.time(index));
    let margin = (late && !reel.analysis.uses_previous()).then_some(Tick::ZERO);
    let max_side = reel.max_side.min(texture_limit);
    let (source, duration) = &reel.sources[slot];
    filmcraft_media::cancel::with_cancel(cancel, || {
        filmcraft_media::cancel::with_catch_up(margin, || {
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
            max_side: media::PreviewQuality::default().max_side(),
        };
        let frame = 37;
        let current = decode_original(&*clip.source, clip.time(frame)).unwrap();
        let previous = decode_original(&*clip.source, clip.time(frame - 1)).unwrap();
        assert_ne!(current, previous);
        let expected = Mode::Difference.render(current, Some(&previous));
        let output = decode(
            &reel,
            0,
            frame,
            false,
            &Arc::new(AtomicBool::new(false)),
            1920,
        )
        .unwrap();
        assert_eq!(output.as_ref(), &expected);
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
            max_side: u32::MAX,
        };
        let cancel = Arc::default();
        assert_eq!(
            decode(&reel, 0, 1, false, &cancel, 256).unwrap().size,
            [128, 72]
        );
        assert_eq!(
            decode(&reel, 0, 1, false, &cancel, 64).unwrap().size,
            [64, 36]
        );
        assert_eq!(clip.size(), Some((128, 72)));
    }

    fn view(frame: u32, range: (u32, u32), playing: bool) -> View {
        let reel = Reel {
            sources: Vec::new(),
            times: crate::media::FrameTimes::Regular(filmcraft_time::FrameRate::from_f64(24.0)),
            analysis: Mode::Original,
            max_side: media::PreviewQuality::default().max_side(),
        };
        let want = Want {
            frame,
            range,
            playing,
            repeat: true,
        };
        View {
            bytes: 512 << 20,
            capacity: 60,
            ..View::new(1, Arc::new(reel), 0, want)
        }
    }

    /// Decode everything the view asks for. Each picture is as large as a 1920x1080 one.
    fn fill(view: &mut View) -> Vec<u32> {
        let image = Arc::new(ColorImage::new([1920, 1080], eframe::egui::Color32::BLACK));
        let mut order = Vec::new();
        while let Some(frame) = view.next(true) {
            order.push(frame);
            assert!(order.len() < 1000, "never settles");
            view.insert(frame, image.clone());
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
    fn a_slow_decoder_does_not_go_back_when_the_range_repeats() {
        let mut view = view(0, (0, 200), true);
        let image = Arc::new(ColorImage::new([192, 108], eframe::egui::Color32::BLACK));
        for frame in 0..view.share() {
            view.insert(frame, image.clone());
        }
        view.want.frame = 190;
        // Ready up to the end and past the first frames, except for some that were left out.
        for frame in [190, 191, 195, 200, 40] {
            view.insert(frame, image.clone());
        }
        view.passed = Some(40);
        for frame in [192, 194, 199] {
            view.want.frame = frame;
            assert!(
                view.next(false)
                    .is_none_or(|next| (41..190).contains(&next))
            );
        }
        // The next time around they are decoded.
        view.want.frame = 100;
        assert_eq!(view.next(false), Some(100));
    }

    #[test]
    fn decoders_are_given_back_only_after_a_rest() {
        let mut state = State::default();
        assert_eq!(state.until_release(), None);
        let Some(long_ago) = Instant::now().checked_sub(RELEASE_CLOSED) else {
            return;
        };
        state.warm = Some(long_ago);
        assert_eq!(state.until_release(), Some(Duration::ZERO));
        // Someone has worked since, or is working.
        state.warm = Some(Instant::now());
        assert!(state.until_release() > Some(RELEASE_CLOSED / 2));
        state.warm = Some(long_ago);
        state.touching = true;
        assert_eq!(state.until_release(), None);
    }

    #[test]
    fn another_size_goes_on_where_the_decoder_is() {
        let mut view = view(50, (0, 400), true);
        let image = Arc::new(ColorImage::new([192, 108], eframe::egui::Color32::BLACK));
        for frame in 50..=70 {
            view.insert(frame, image.clone());
        }
        view.passed = Some(70);
        let reel = view.reel.clone();
        let mut view = view.resized(2, reel, 0);
        assert!(view.ready.is_empty() && view.old.len() == 21);
        assert_eq!(view.next(false), Some(70));
    }

    #[test]
    fn a_slow_decoder_skips_ahead_and_never_goes_back() {
        let mut view = view(0, (0, 400), true);
        view.want.repeat = false;
        let image = Arc::new(ColorImage::new([192, 108], eframe::egui::Color32::BLACK));
        let (mut last, mut count) = (None, 0);
        // Every picture takes as long as five frames.
        view.cost = 5.0 / 24.0;
        while view.want.frame < 380 {
            let frame = view.next(false).expect("always behind");
            assert!(
                last.is_none_or(|last| frame > last),
                "{frame} after {last:?}"
            );
            view.want.frame += 5;
            view.passed = Some(frame);
            view.insert(frame, image.clone());
            assert!(view.want.frame.abs_diff(frame) <= 5);
            (last, count) = (Some(frame), count + 1);
        }
        assert!(count >= 76);
        // Fast again, it fills up without the frames it left out.
        view.cost = 0.0;
        while let Some(frame) = view.next(false) {
            assert!(Some(frame) > last);
            view.passed = Some(frame);
            view.insert(frame, image.clone());
            last = Some(frame);
        }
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
            max_side: media::PreviewQuality::default().max_side(),
        };
        let count = clip.last_frame + 1;
        let check = |frame: u32, late: bool| {
            let image = decode(&reel, 0, frame, late, &Arc::default(), 1920).expect("picture");
            assert_eq!(drawn_number(&image), frame % 256, "late: {late}");
        };
        (0..count).step_by(5).for_each(|frame| check(frame, true));
        let skipped = (0..count).rev().filter(|frame| frame % 5 != 0);
        skipped.step_by(3).for_each(|frame| check(frame, false));
        (0..count).step_by(7).for_each(|frame| check(frame, true));
        println!("{count} frames, {:?}", filmcraft_codecs::hw::hw_stats());
    }
}
