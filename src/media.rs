use crate::lang::tr;
use crate::{
    package::Segment,
    project::{self, EXTENSION},
};
use eframe::egui::{Color32, ColorImage, Context};
use filmcraft_codecs::Mp4Source;
use filmcraft_color::{Transfer, normalize_c, normalize_y};
use filmcraft_frame::{Chroma, PixelData, VideoFrame};
use filmcraft_isobmff::{ByteSource, TrackKind};
use filmcraft_media::{ByteReader, FrameRequest, MediaSource, reader::FileReader};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick};
use rayon::prelude::*;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
};

use filmcraft_media::{AUDIO_EXTENSIONS, SharedSource, VIDEO_EXTENSIONS};

pub fn video_extensions() -> &'static [&'static str] {
    VIDEO_EXTENSIONS
}

#[derive(Clone)]
pub struct Input {
    pub path: PathBuf,
    pub segment: Option<Segment>,
}

impl From<PathBuf> for Input {
    fn from(path: PathBuf) -> Self {
        Self {
            path,
            segment: None,
        }
    }
}

pub(crate) fn supported_media(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            VIDEO_EXTENSIONS
                .iter()
                .chain(AUDIO_EXTENSIONS)
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

#[derive(Clone)]
pub enum FrameTimes {
    Indexed(Arc<[Tick]>),
    Regular(FrameRate),
}

impl FrameTimes {
    /// Whether these are the times of the same clip.
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Indexed(a), Self::Indexed(b)) => Arc::ptr_eq(a, b),
            (Self::Regular(a), Self::Regular(b)) => a == b,
            _ => false,
        }
    }

    pub fn time(&self, frame: u32) -> Tick {
        match self {
            Self::Indexed(times) => times[frame as usize],
            Self::Regular(rate) => rate.tick_of(i64::from(frame)),
        }
    }
}

#[derive(Clone)]
pub struct Clip {
    pub name: String,
    pub path: PathBuf,
    pub source: SharedSource,
    pub exact_frames: bool,
    pub rate: FrameRate,
    pub last_frame: u32,
    pub duration: Tick,
    pub frame_times: FrameTimes,
}

impl Clip {
    /// Width and height of the video itself, before it is scaled down for the screen.
    pub fn size(&self) -> Option<(u32, u32)> {
        let video = self.source.info().video.as_ref()?;
        (video.width > 0 && video.height > 0).then_some((video.width, video.height))
    }

    pub fn describe(&self) -> project::Media {
        let (width, height) = self.size().unwrap_or_default();
        project::Media {
            path: self.path.clone(),
            width,
            height,
            fps: self.rate.as_f64(),
            frames: self.last_frame + 1,
            sound: self.has_audio(),
        }
    }

    #[cfg(test)]
    pub fn open(path: PathBuf) -> Result<Self, String> {
        Self::open_input(path.into())
    }

    fn open_input(input: Input) -> Result<Self, String> {
        let Input { path, segment } = input;
        let name = file_name(&path);
        let file: Arc<dyn ByteReader> = match segment {
            Some(segment) => Arc::new(segment),
            None => Arc::new(FileReader::open(&path).map_err(|error| error.to_string())?),
        };
        let mut signature = [0; 12];
        let mp4 =
            file.read_at(0, &mut signature).is_ok() && filmcraft_codecs::mp4::sniff(&signature);
        let (source, indexed): (SharedSource, Option<Vec<Tick>>) = if mp4 {
            let source =
                Mp4Source::open_reader(&name, file.clone()).map_err(|error| error.to_string())?;
            let indexed = source
                .video_track()
                .map(|track| index_frames(&*file, track, source.info().duration.max(Tick(1))))
                .transpose()?;
            (Arc::new(source), indexed)
        } else {
            let source = open_streaming(&name, file)?;
            (source, None)
        };
        let info = source.info();
        if !info.has_video() && !info.has_audio() {
            return Err(tr("재생할 수 있는 영상 또는 오디오 트랙이 없습니다.").into());
        }
        let duration = info.duration.max(Tick(1));
        let rate = info
            .video
            .as_ref()
            .map_or(FrameRate::from_f64(24.0), |video| video.frame_rate.sane());
        let exact_frames = indexed.is_some();
        let (frame_times, last) = match indexed {
            Some(times) => {
                let last = times.len().saturating_sub(1) as u64;
                (FrameTimes::Indexed(times.into()), last)
            }
            None => (
                FrameTimes::Regular(rate),
                rate.frame_at(duration - Tick(1)).max(0) as u64,
            ),
        };
        let last_frame = u32::try_from(last)
            .ok()
            .filter(|&frame| frame < u32::MAX)
            .ok_or(tr("미디어의 프레임 번호가 지원 범위를 초과합니다."))?;
        Ok(Self {
            source,
            exact_frames,
            name,
            path,
            rate,
            last_frame,
            duration,
            frame_times,
        })
    }

    pub fn time(&self, frame: u32) -> Tick {
        self.frame_times.time(frame.min(self.last_frame))
    }

    pub fn time_after(&self, frame: u32) -> Tick {
        if frame < self.last_frame {
            self.time(frame + 1)
        } else {
            self.duration
        }
    }

    pub fn frame_at(&self, time: Tick) -> u32 {
        let frame = match &self.frame_times {
            FrameTimes::Indexed(times) => times
                .partition_point(|&stamp| stamp <= time)
                .saturating_sub(1) as u32,
            FrameTimes::Regular(rate) => {
                rate.frame_at(time).clamp(0, i64::from(self.last_frame)) as u32
            }
        };
        frame.min(self.last_frame)
    }

    pub fn has_audio(&self) -> bool {
        self.source.info().has_audio()
    }
}

fn open_streaming(name: &str, file: filmcraft_media::SharedReader) -> Result<SharedSource, String> {
    use filmcraft_media::{
        reader::{HEAD_LEN, read_range},
        wav,
    };
    let head = read_range(&*file, 0, HEAD_LEN).map_err(|error| error.to_string())?;
    if let Some(source) = filmcraft_codecs::reader_openers()
        .into_iter()
        .find_map(|open| open(name, &head, &file))
    {
        return source.map_err(|error| error.to_string());
    }
    if wav::sniff(&head) {
        return wav::WavSource::open(name, file)
            .map(|source| Arc::new(source) as SharedSource)
            .map_err(|error| error.to_string());
    }
    crate::streaming_audio::StreamingAudio::open(name, file)
        .map(|source| Arc::new(source) as SharedSource)
        .map_err(|error| error.to_string())
}

pub fn seconds(time: Tick) -> f64 {
    time.0 as f64 / TICKS_PER_SECOND as f64
}

pub fn ticks(seconds: f64) -> Tick {
    Tick((seconds * TICKS_PER_SECOND as f64) as i64)
}

pub(crate) struct ContainerReader<'a>(pub &'a dyn ByteReader);

impl ByteSource for ContainerReader<'_> {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        self.0.read_at(offset, buffer)
    }
}

fn index_frames(
    reader: &dyn ByteReader,
    video_track: usize,
    duration: Tick,
) -> Result<Vec<Tick>, String> {
    let file =
        filmcraft_isobmff::open(ContainerReader(reader)).map_err(|error| error.to_string())?;
    let video = file
        .tracks
        .get(video_track)
        .filter(|track| track.timescale != 0)
        .ok_or(tr("프레임 시간 정보가 없습니다."))?;
    let scale = i64::from(video.timescale);
    let in_file = |sample: &filmcraft_isobmff::Sample| {
        sample
            .offset
            .checked_add(u64::from(sample.size))
            .is_some_and(|end| end <= reader.len())
    };
    let offset = video.edit_offset;
    let first = video
        .samples
        .iter()
        .map(|sample| sample.pts.saturating_add(offset))
        .min()
        .ok_or(tr("프레임이 없습니다."))?;
    // FilmCraft rebases a positive video start against the first playable audio track time.
    let shift = if first > 0 {
        file.tracks
            .iter()
            .filter(|track| {
                track.kind == TrackKind::Audio
                    && track.timescale > 0
                    && !track.entries.is_empty()
                    && track.samples.iter().any(in_file)
            })
            .fold(Tick::from_rational(first, 1, scale), |earliest, track| {
                earliest.min(Tick::from_rational(
                    track.edit_offset.max(0),
                    1,
                    i64::from(track.timescale),
                ))
            })
            .to_rational_round(1, scale)
    } else {
        0
    };
    let stamp = |sample: &filmcraft_isobmff::Sample| {
        Tick::from_rational(
            sample.pts.saturating_add(offset).saturating_sub(shift),
            1,
            scale,
        )
    };
    let mut times = Vec::with_capacity(video.samples.len());
    let mut has_preroll = false;
    for sample in video.samples.iter().filter(|sample| in_file(sample)) {
        let time = stamp(sample);
        if time < Tick::ZERO {
            has_preroll = true;
        } else if time < duration {
            times.push(time);
        }
    }
    times.sort_unstable();
    times.dedup();
    if let Some(first) = times.first_mut() {
        if *first > Tick::ZERO && has_preroll {
            times.insert(0, Tick::ZERO);
        } else {
            *first = Tick::ZERO;
        }
    } else if has_preroll {
        times.push(Tick::ZERO);
    }
    if times.is_empty() {
        Err(tr("표시할 수 있는 동영상 프레임이 없습니다.").into())
    } else {
        Ok(times)
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// A dialog of the system in front of the active window, also when that stays on top.
pub fn file_dialog() -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    #[cfg(windows)]
    if let Some(owner) = active::window() {
        return dialog.set_parent(&owner);
    }
    dialog
}

#[cfg(windows)]
mod active {
    use raw_window_handle as raw;

    pub struct Active(std::num::NonZeroIsize);

    pub fn window() -> Option<Active> {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetActiveWindow() -> isize;
        }
        // SAFETY: the function has no requirements; it returns zero without a window.
        std::num::NonZeroIsize::new(unsafe { GetActiveWindow() }).map(Active)
    }

    impl raw::HasWindowHandle for Active {
        fn window_handle(&self) -> Result<raw::WindowHandle<'_>, raw::HandleError> {
            let window = raw::Win32WindowHandle::new(self.0);
            // SAFETY: the window belongs to this thread, which waits for the dialog.
            Ok(unsafe { raw::WindowHandle::borrow_raw(raw::RawWindowHandle::Win32(window)) })
        }
    }

    impl raw::HasDisplayHandle for Active {
        fn display_handle(&self) -> Result<raw::DisplayHandle<'_>, raw::HandleError> {
            Ok(raw::DisplayHandle::windows())
        }
    }
}

pub fn choose_files() -> Option<Vec<PathBuf>> {
    file_dialog()
        .set_title(tr("동영상 불러오기"))
        .add_filter(
            tr("영상 및 오디오"),
            &VIDEO_EXTENSIONS
                .iter()
                .chain(AUDIO_EXTENSIONS)
                .copied()
                .collect::<Vec<_>>(),
        )
        .add_filter(tr("동영상"), VIDEO_EXTENSIONS)
        .add_filter(tr("오디오"), AUDIO_EXTENSIONS)
        .add_filter(tr("모든 파일"), &["*"])
        .pick_files()
}

fn project_dialog(title: &str) -> rfd::FileDialog {
    file_dialog()
        .set_title(title)
        .add_filter(tr("CHARONOS 프로젝트"), &[EXTENSION])
}

/// Choose a project or videos.
pub fn choose_anything() -> Option<Vec<PathBuf>> {
    let mut all = vec![EXTENSION];
    all.extend(VIDEO_EXTENSIONS.iter().chain(AUDIO_EXTENSIONS));
    file_dialog()
        .set_title(tr("열기"))
        .add_filter(tr("프로젝트, 영상 및 오디오"), &all)
        .add_filter(tr("CHARONOS 프로젝트"), &[EXTENSION])
        .pick_files()
}

pub fn choose_project() -> Option<PathBuf> {
    project_dialog(tr("프로젝트 열기")).pick_file()
}

pub fn choose_project_target(folder: Option<&Path>, name: &str) -> Option<PathBuf> {
    let mut dialog =
        project_dialog(tr("프로젝트 저장")).set_file_name(format!("{name}.{EXTENSION}"));
    if let Some(folder) = folder {
        dialog = dialog.set_directory(folder);
    }
    let path = dialog.save_file()?;
    if path.extension().is_some() {
        return Some(path);
    }
    Some(path.with_extension(EXTENSION))
}

pub struct ImportEvent {
    pub name: String,
    pub result: Result<Clip, String>,
}

pub fn import(paths: Vec<Input>, ctx: Context, sender: mpsc::Sender<ImportEvent>) {
    thread::spawn(move || {
        for path in paths {
            let name = file_name(&path.path);
            let result = Clip::open_input(path);
            if sender.send(ImportEvent { name, result }).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
}

#[cfg(test)]
fn folder_contents(root: &Path) -> io::Result<Vec<PathBuf>> {
    use std::{collections::HashSet, fs};

    let canonical_root = root.canonicalize()?;
    let mut visited = HashSet::new();
    let mut directories = vec![root.to_path_buf()];
    let mut paths = Vec::new();
    while let Some(directory) = directories.pop() {
        let Ok(canonical) = directory.canonicalize() else {
            continue;
        };
        if !canonical.starts_with(&canonical_root) || !visited.insert(canonical) {
            continue;
        }
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if directory == root => return Err(error),
            Err(_) => {
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                directories.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        VIDEO_EXTENSIONS
                            .iter()
                            .any(|supported| extension.eq_ignore_ascii_case(supported))
                    })
            {
                paths.push(path);
            }
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

/// Decode on the GPU where Windows can; other streams keep the software decoders.
pub fn use_hardware_decoding() {
    #[cfg(windows)]
    {
        filmcraft_codecs::register_video_decoder(filmcraft_platform::media_foundation_factory);
        filmcraft_codecs::hw::set_hw_backend("Media Foundation");
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewQuality {
    Light,
    Medium,
    #[default]
    High,
    Original,
}

impl PreviewQuality {
    pub const OPTIONS: [(Self, &'static str); 4] = [
        (Self::Light, "가벼움 · 최대 960px"),
        (Self::Medium, "중간 · 최대 1280px"),
        (Self::High, "높음 · 최대 1920px"),
        (Self::Original, "원본 해상도"),
    ];

    pub fn max_side(self) -> u32 {
        match self {
            Self::Light => 960,
            Self::Medium => 1280,
            Self::High => 1920,
            Self::Original => u32::MAX,
        }
    }
}

#[cfg(test)]
pub fn decode_preview(source: &dyn MediaSource, time: Tick) -> Result<ColorImage, String> {
    decode_preview_at_size(source, time, PreviewQuality::default().max_side())
}

pub fn decode_preview_at_size(
    source: &dyn MediaSource,
    time: Tick,
    max_side: u32,
) -> Result<ColorImage, String> {
    if !source.info().has_video() {
        return Ok(ColorImage::new([2, 2], Color32::TRANSPARENT));
    }
    decode_scaled(source, time, max_side)
}

pub fn decode_original(source: &dyn MediaSource, time: Tick) -> Result<ColorImage, String> {
    let frame = source
        .video_frame(FrameRequest::full(time))
        .map_err(|error| error.to_string())?;
    Ok(opaque_image(&frame))
}

/// Every `step` pixels of the video as one, which is much less work than all of them. Pictures
/// that can't be averaged come in full size.
pub fn decode_reduced(
    source: &dyn MediaSource,
    time: Tick,
    step: usize,
) -> Result<ColorImage, String> {
    let frame = source
        .video_frame(FrameRequest::full(time))
        .map_err(|error| error.to_string())?;
    let small = (step > 1).then(|| shrink(&frame, step)).flatten();
    Ok(opaque_image(small.as_ref().unwrap_or(&frame)))
}

pub fn thumbnail(source: &dyn MediaSource) -> Result<ColorImage, String> {
    filmcraft_media::cancel::with_background(true, || decode_scaled(source, Tick::ZERO, 144))
}

/// A large picture from shortly after the start of a video, past a black opening.
pub fn cover(input: Input) -> Result<ColorImage, String> {
    filmcraft_media::cancel::with_background(true, || {
        let clip = Clip::open_input(input)?;
        clip.size().ok_or(tr("영상이 없습니다."))?;
        decode_scaled(&*clip.source, clip.time(clip.last_frame / 10), 720)
    })
}

fn decode_scaled(
    source: &dyn MediaSource,
    time: Tick,
    max_size: u32,
) -> Result<ColorImage, String> {
    let frame = source
        .video_frame(FrameRequest::full(time))
        .map_err(|error| error.to_string())?;
    let step = frame.width.max(frame.height).div_ceil(max_size).max(1) as usize;
    if step == 1
        && matches!(
            &frame.data,
            PixelData::Yuv8 { alpha: None, .. } | PixelData::Yuv16 { alpha: None, .. }
        )
    {
        return Ok(opaque_image(&frame));
    }
    if let Some(small) = shrink(&frame, step) {
        return Ok(opaque_image(&small));
    }
    let rgba = frame.to_rgba8();
    let size = [frame.width as usize, frame.height as usize];
    if step == 1 {
        return Ok(ColorImage::from_rgba_unmultiplied(size, &rgba));
    }
    let (w, h) = frame.decimated_size(step);
    let image = image::RgbaImage::from_raw(frame.width, frame.height, rgba)
        .ok_or(tr("디코딩한 프레임의 크기가 올바르지 않습니다."))?;
    let preview = image::imageops::resize(
        &image,
        w as u32,
        h as u32,
        image::imageops::FilterType::Triangle,
    );
    Ok(ColorImage::from_rgba_unmultiplied([w, h], preview.as_raw()))
}

/// Convert opaque video straight to pixels for the screen.
fn opaque_image(frame: &VideoFrame) -> ColorImage {
    let size = [frame.width as usize, frame.height as usize];
    let direct = match (&frame.data, frame.color.transfer) {
        (PixelData::Yuv8 { planes, chroma, .. }, Transfer::Bt709 | Transfer::Srgb) => {
            direct_pixels(frame, planes, chroma.shifts(), 8)
        }
        (
            PixelData::Yuv16 {
                planes,
                chroma,
                bits,
                ..
            },
            Transfer::Bt709 | Transfer::Srgb,
        ) => direct_pixels(frame, planes, chroma.shifts(), *bits),
        _ => None,
    };
    match direct {
        Some(pixels) => ColorImage { size, pixels },
        None => ColorImage::from_rgba_premultiplied(size, &frame.to_rgba8()),
    }
}

fn direct_pixels<T: Copy + Into<u32> + Send + Sync>(
    frame: &VideoFrame,
    planes: &[Arc<Vec<T>>; 3],
    (across, down): (u32, u32),
    bits: u32,
) -> Option<Vec<Color32>> {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let (cw, ch) = (w.div_ceil(1 << across), h.div_ceil(1 << down));
    if planes[0].len() < w * h || planes[1..].iter().any(|p| p.len() < cw * ch) {
        return None;
    }
    let (kr, kb) = frame.color.matrix.kr_kb();
    let kg = 1.0 - kr - kb;
    let codes = 0..1_u32 << bits;
    let range = frame.color.range;
    let luma: Vec<f32> = codes
        .clone()
        .map(|v| normalize_y(v, bits, range) * 255.0 + 0.5)
        .collect();
    let chroma: Vec<f32> = codes.map(|v| normalize_c(v, bits, range) * 255.0).collect();
    let (red, blue) = (2.0 * (1.0 - kr), 2.0 * (1.0 - kb));
    let (green_red, green_blue) = (red * kr / kg, blue * kb / kg);
    let last = luma.len() - 1;
    let code = |value: T| (value.into() as usize).min(last);
    let mut pixels = vec![Color32::TRANSPARENT; w * h];
    pixels.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let line = &planes[0][y * w..][..w];
        let [cb, cr] = [1, 2].map(|plane: usize| &planes[plane][(y >> down) * cw..][..cw]);
        for (x, (pixel, &value)) in row.iter_mut().zip(line).enumerate() {
            let (u, v) = (chroma[code(cb[x >> across])], chroma[code(cr[x >> across])]);
            let value = luma[code(value)];
            *pixel = Color32::from_rgb(
                (value + red * v) as u8,
                (value - green_red * v - green_blue * u) as u8,
                (value + blue * u) as u8,
            );
        }
    });
    Some(pixels)
}

/// Average opaque video down by `step` before any colour conversion, so that only the pixels that
/// are shown get converted. `None` for pictures with alpha or stored as RGB.
fn shrink(frame: &VideoFrame, step: usize) -> Option<VideoFrame> {
    let size = (frame.width as usize, frame.height as usize);
    let (w, h) = frame.decimated_size(step);
    let shrunk = |data| VideoFrame {
        width: w as u32,
        height: h as u32,
        data,
        color: frame.color,
        par: frame.par,
        pts: frame.pts,
    };
    match &frame.data {
        PixelData::Yuv8 {
            planes,
            chroma,
            alpha: None,
        } => Some(shrunk(PixelData::Yuv8 {
            planes: shrink_planes(planes, chroma.shifts(), size, (w, h), step)?,
            chroma: Chroma::C444,
            alpha: None,
        })),
        PixelData::Yuv16 {
            planes,
            chroma,
            bits,
            alpha: None,
        } => Some(shrunk(PixelData::Yuv16 {
            planes: shrink_planes(planes, chroma.shifts(), size, (w, h), step)?,
            chroma: Chroma::C444,
            bits: *bits,
            alpha: None,
        })),
        _ => None,
    }
}

fn shrink_planes<T>(
    planes: &[Arc<Vec<T>>; 3],
    (across, down): (u32, u32),
    (w, h): (usize, usize),
    to: (usize, usize),
    step: usize,
) -> Option<[Arc<Vec<T>>; 3]>
where
    T: Copy + Default + Into<u32> + TryFrom<u32> + Send + Sync,
{
    let chroma = (w.div_ceil(1 << across), h.div_ceil(1 << down));
    if planes[0].len() < w * h || planes[1..].iter().any(|p| p.len() < chroma.0 * chroma.1) {
        return None;
    }
    let small = |plane: &Arc<Vec<T>>, size: (usize, usize), across: u32, down: u32| {
        let (bw, bh) = ((step >> across).max(1), (step >> down).max(1));
        if size == to && (bw, bh) == (1, 1) {
            return plane.clone();
        }
        let count = (bw * bh) as u32;
        let mut out = vec![T::default(); to.0 * to.1];
        out.par_chunks_mut(to.0).enumerate().for_each(|(y, row)| {
            let top = (y * step) >> down;
            for (x, value) in row.iter_mut().enumerate() {
                let left = (x * step) >> across;
                let mut sum = count / 2;
                for line in top..top + bh {
                    let start = line.min(size.1 - 1) * size.0;
                    for column in left..left + bw {
                        sum += plane[start + column.min(size.0 - 1)].into();
                    }
                }
                *value = T::try_from(sum / count).unwrap_or_default();
            }
        });
        Arc::new(out)
    };
    Some([
        small(&planes[0], (w, h), 0, 0),
        small(&planes[1], chroma, across, down),
        small(&planes[2], chroma, across, down),
    ])
}

/// The frame number drawn into the numbered fixtures as eight vertical bars.
#[cfg(test)]
pub(crate) fn drawn_number(picture: &ColorImage) -> u32 {
    let [w, h] = picture.size;
    (0..8)
        .filter(|bar| picture.pixels[h / 2 * w + (2 * bar + 1) * w / 16].r() > 128)
        .map(|bar| 1 << bar)
        .sum()
}

#[cfg(test)]
pub(crate) fn playback_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/playback.mp4")
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_color::{ColorInfo, Matrix, Range};

    #[test]
    fn local_mp4_decodes_video_and_aac_at_requested_times() {
        let clip = Clip::open(playback_fixture()).expect("synthetic H.264 and AAC fixture");
        assert_eq!(clip.rate.as_f64(), 24.0);
        let first = decode_preview(&*clip.source, clip.time(0)).expect("first displayed frame");
        let later = decode_preview(&*clip.source, clip.time(29)).expect("frame after a seek");
        assert_eq!(first.size, [160, 90]);
        assert_ne!(first.pixels, later.pixels);
        let first_again =
            decode_preview(&*clip.source, clip.time(0)).expect("seek back to the beginning");
        assert_eq!(first.pixels, first_again.pixels);

        let sound = clip
            .source
            .audio((seconds(clip.time(24)) * 48_000.0) as i64, 1_920, 48_000)
            .expect("AAC sample window");
        assert_eq!(sound.channels[0].len(), 1_920);
        assert!(sound.channels[0].iter().any(|sample| sample.abs() > 0.02));
    }

    fn number_at(clip: &Clip, time: Tick) -> u32 {
        drawn_number(&decode_preview(&*clip.source, time).expect("decoded frame"))
    }

    /// Every analysed frame must show its own picture, also just before the next one starts.
    fn check_numbered(path: PathBuf, count: Option<u32>) {
        let name = file_name(&path);
        let clip = Clip::open(path).expect("numbered clip");
        if let Some(count) = count {
            assert_eq!(clip.last_frame + 1, count, "{name}: frame count");
        }
        let first = number_at(&clip, clip.time(0));
        for frame in 0..=clip.last_frame {
            let (start, end) = (clip.time(frame), clip.time_after(frame));
            assert_eq!(
                number_at(&clip, start),
                (first + frame) % 256,
                "{name}: {frame}"
            );
            assert!(start < end, "{name}: {frame} has no length");
            assert_eq!(clip.frame_at(start), frame, "{name}: {frame}");
            assert_eq!(clip.frame_at(end - Tick(1)), frame, "{name}: {frame}");
        }
        // Backwards and in jumps, where decoders have to start over.
        let count = clip.last_frame + 1;
        let backwards = (0..count).rev().step_by(3);
        for frame in backwards.chain((0..40).map(|i| i * 89 % count)) {
            let drawn = number_at(&clip, clip.time(frame));
            assert_eq!(drawn, (first + frame) % 256, "{name}: jump to {frame}");
        }
        println!(
            "{name}: {} frames, first is {first}, {:.3} fps",
            clip.last_frame + 1,
            clip.rate.as_f64()
        );
    }

    #[test]
    fn import_analyses_every_frame() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        thread::scope(|scope| {
            for (name, count) in [
                ("numbered-29.97-coarse.mp4", 150),
                ("numbered-vfr.mp4", 257),
                ("numbered-hevc.mov", 125),
            ] {
                let path = fixtures.join(name);
                scope.spawn(move || check_numbered(path, Some(count)));
            }
        });
    }

    #[test]
    #[ignore = "checks the numbered clips in the folder named by CHARONOS_CLIPS"]
    fn numbered_clips_in_a_folder() {
        let folder = PathBuf::from(std::env::var_os("CHARONOS_CLIPS").expect("CHARONOS_CLIPS"));
        use_hardware_decoding();
        let mut failed = false;
        for path in folder_contents(&folder).expect("readable folder") {
            failed |= std::panic::catch_unwind(|| check_numbered(path, None)).is_err();
        }
        println!("{:?}", filmcraft_codecs::hw::hw_stats());
        assert!(!failed);
    }

    /// What a download may bring: every file must show a picture, sound, or both.
    #[test]
    #[ignore = "reads every clip in the folder named by CHARONOS_CLIPS"]
    fn downloaded_kinds_play() {
        let folder = PathBuf::from(std::env::var_os("CHARONOS_CLIPS").expect("CHARONOS_CLIPS"));
        use_hardware_decoding();
        let mut failed = Vec::new();
        for path in folder_contents(&folder).expect("readable folder") {
            let name = file_name(&path);
            let result = (|| {
                let clip = Clip::open(path)?;
                let video = clip.source.info().has_video();
                let mut said = format!("video {video}, sound {}", clip.has_audio());
                if video {
                    let mut seen = false;
                    for frame in [0, clip.last_frame / 2, clip.last_frame] {
                        let image = decode_preview(&*clip.source, clip.time(frame))?;
                        seen |= image.pixels.iter().any(|c| c.r().max(c.g()) > 60);
                    }
                    said += if seen { ", picture" } else { ", BLACK" };
                }
                if clip.has_audio() {
                    let sound = clip.source.audio(24_000, 4_800, 48_000);
                    let sound = sound.map_err(|error| error.to_string())?;
                    let loud = sound.channels[0].iter().any(|s| s.abs() > 0.001);
                    said += if loud { ", heard" } else { ", SILENT" };
                }
                Ok::<_, String>(said)
            })();
            println!("{name}: {result:?}");
            if !result.is_ok_and(|said| !said.contains("BLACK") && !said.contains("SILENT")) {
                failed.push(name);
            }
        }
        assert!(failed.is_empty(), "{failed:?}");
    }

    #[test]
    fn sound_has_no_seams_between_packets() {
        // 44.1 kHz source read at 48 kHz, as the output thread does.
        let clip = Clip::open(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/numbered-29.97-coarse.mp4"),
        )
        .expect("44.1 kHz clip");
        let read = |start, frames| {
            let sound = clip.source.audio(start, frames, 48_000).expect("sound");
            sound.channels[0].clone()
        };
        let whole = read(24_000, 48_000);
        let pieces: Vec<f32> = (0..25)
            .flat_map(|i| read(24_000 + i * 1_920, 1_920))
            .collect();
        let worst = whole
            .iter()
            .zip(&pieces)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(whole.iter().any(|v| v.abs() > 0.05));
        assert!(worst < 0.001, "largest difference at a seam: {worst}");
    }

    /// The fast conversion must give the colours of the decoder library's own one.
    #[test]
    #[ignore = "uses short media samples in CHARONOS_FORMAT_FIXTURES"]
    fn additional_containers_and_audio_decode() {
        let root = PathBuf::from(std::env::var_os("CHARONOS_FORMAT_FIXTURES").unwrap());
        for (name, video) in [
            ("test.webm", true),
            ("test.mkv", true),
            ("test.avi", true),
            ("test.ts", true),
            ("test.mxf", true),
            ("test.wav", false),
            ("test.flac", false),
            ("test.mp3", false),
            ("test.opus", false),
            ("test.m4a", false),
        ] {
            let clip =
                Clip::open(root.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(clip.source.info().has_video(), video, "{name}");
            assert!(clip.has_audio(), "{name}");
            if video {
                let frame = decode_preview(&*clip.source, clip.time(3))
                    .unwrap_or_else(|error| panic!("{name}: {error}"));
                assert!(frame.size[0] >= 64, "{name}");
            }
            let sound = clip
                .source
                .audio(4_800, 1_024, 48_000)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(sound.channels[0].iter().any(|s| s.abs() > 0.01), "{name}");
        }
    }

    #[test]
    fn fast_conversion_keeps_the_colours() {
        let (w, h) = (256_usize, 64_usize);
        for matrix in [Matrix::Bt601, Matrix::Bt709, Matrix::Bt2020Ncl] {
            for range in [Range::Limited, Range::Full] {
                for bits in [8_u32, 10] {
                    let scale = 1_u32 << (bits - 8);
                    let luma = (0..w * h).map(|i| (i % w) as u32 * scale);
                    let blue = (0..w * h / 4).map(|i| (64 + i % 128) as u32 * scale);
                    let red = (0..w * h / 4).map(|i| (64 + i / 128 * 4) as u32 * scale);
                    let chroma = Chroma::C420;
                    let data = if bits == 8 {
                        let plane = |v: Vec<u32>| Arc::new(v.iter().map(|&v| v as u8).collect());
                        PixelData::Yuv8 {
                            planes: [luma.collect(), blue.collect(), red.collect()].map(plane),
                            chroma,
                            alpha: None,
                        }
                    } else {
                        let plane = |v: Vec<u32>| Arc::new(v.iter().map(|&v| v as u16).collect());
                        PixelData::Yuv16 {
                            planes: [luma.collect(), blue.collect(), red.collect()].map(plane),
                            chroma,
                            bits,
                            alpha: None,
                        }
                    };
                    let color = ColorInfo {
                        matrix,
                        range,
                        transfer: Transfer::Bt709,
                        ..Default::default()
                    };
                    let frame = VideoFrame {
                        width: w as u32,
                        height: h as u32,
                        data,
                        color,
                        par: Default::default(),
                        pts: Tick::ZERO,
                    };
                    let reference = frame.to_rgba8();
                    let image = opaque_image(&frame);
                    let far = image
                        .pixels
                        .iter()
                        .zip(reference.as_chunks::<4>().0)
                        .flat_map(|(new, old)| (0..3).map(|c| new.to_array()[c].abs_diff(old[c])))
                        .max();
                    assert!(far <= Some(2), "{matrix:?} {range:?} {bits} bit: {far:?}");
                }
            }
        }
    }
}
