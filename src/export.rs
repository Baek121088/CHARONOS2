//! Write frames of a video, its sound or both to a file of one of many kinds.
use crate::lang::tr;
use crate::{audio, media::Clip, playblast_render::Render, project::new_id};
use craft_audio::{BitDepth, EncodeFormat, EncodeOptions, FileEncoder, RateControl, aac};
use craft_video::{av1, dnx, h264, hevc, prores};
use eframe::egui::{self, Context};
use filmcraft_isobmff as mp4;
use filmcraft_media::cancel::with_cancel;
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread::Scope,
    time::{Duration, Instant},
};

pub const AUDIO_RATE: u32 = 48_000;
pub const VIDEO_SCALE: u32 = 90_000;
const CANCELLED: &str = "내보내기를 취소했습니다.";
type Writer = mp4::Mp4Writer<BufWriter<File>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Image,
    Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    H264,
    Hevc,
    Av1,
    ProRes,
    Dnx,
    Gif,
    Png,
    Jpeg,
    Tiff,
    WebP,
    Wav,
    Flac,
    Mp3,
    M4a,
}

/// The three steps from a small file to a good one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Small,
    Standard,
    High,
}

impl Quality {
    fn of<T: Copy>(self, steps: [T; 3]) -> T {
        steps[self as usize]
    }
}

impl Format {
    pub const ALL: [Self; 14] = [
        Self::H264,
        Self::Hevc,
        Self::Av1,
        Self::ProRes,
        Self::Dnx,
        Self::Gif,
        Self::Png,
        Self::Jpeg,
        Self::Tiff,
        Self::WebP,
        Self::Wav,
        Self::Flac,
        Self::Mp3,
        Self::M4a,
    ];

    pub fn kind(self) -> Kind {
        match self {
            Self::H264 | Self::Hevc | Self::Av1 | Self::ProRes | Self::Dnx | Self::Gif => {
                Kind::Video
            }
            Self::Png | Self::Jpeg | Self::Tiff | Self::WebP => Kind::Image,
            Self::Wav | Self::Flac | Self::Mp3 | Self::M4a => Kind::Sound,
        }
    }

    /// Its name, and what it is good for.
    pub fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::H264 => ("MP4 · H.264", tr("어디서나 재생")),
            Self::Hevc => ("MP4 · H.265", tr("작은 파일 · 느림")),
            Self::Av1 => ("MP4 · AV1", tr("더 작은 파일 · 느림")),
            Self::ProRes => ("MOV · ProRes", tr("편집용 고화질")),
            Self::Dnx => ("MOV · DNxHR", tr("Avid 편집용")),
            Self::Gif => ("GIF", tr("소리 없는 움짤")),
            Self::Png => ("PNG", tr("손실 없음")),
            Self::Jpeg => ("JPG", tr("작은 파일")),
            Self::Tiff => ("TIFF", tr("인쇄·합성용")),
            Self::WebP => ("WebP", tr("손실 없이 작게")),
            Self::Wav => ("WAV", tr("압축하지 않음")),
            Self::Flac => ("FLAC", tr("손실 없는 압축")),
            Self::Mp3 => ("MP3", tr("어디서나 재생")),
            Self::M4a => ("M4A · AAC", tr("작고 좋은 음질")),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::H264 | Self::Hevc | Self::Av1 => "mp4",
            Self::ProRes | Self::Dnx => "mov",
            Self::Gif => "gif",
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Tiff => "tif",
            Self::WebP => "webp",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
        }
    }

    /// Its name in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
            Self::ProRes => "prores",
            Self::Dnx => "dnxhr",
            _ => self.extension(),
        }
    }

    pub fn has_sound(self) -> bool {
        self.kind() != Kind::Image && self != Self::Gif
    }

    /// The steps of [`Quality`] in its own terms. Formats that lose nothing have none.
    pub fn qualities(self) -> Option<[&'static str; 3]> {
        Some(match self {
            Self::H264 | Self::Hevc | Self::Av1 | Self::Jpeg => {
                [tr("작은 파일"), tr("표준"), tr("높음")]
            }
            Self::ProRes => ["LT", "422", "422 HQ"],
            Self::Dnx => ["LB", "SQ", "HQ"],
            Self::Mp3 | Self::M4a => ["128 kbps", "192 kbps", "320 kbps"],
            Self::Wav => [tr("16비트"), tr("24비트"), tr("32비트")],
            Self::Flac | Self::Gif | Self::Png | Self::Tiff | Self::WebP => return None,
        })
    }

    /// The longest side it can have.
    pub fn longest_side(self) -> u32 {
        match self {
            Self::H264 => 4096,
            Self::Hevc | Self::Av1 | Self::ProRes | Self::Dnx => 8192,
            _ => 16384,
        }
    }

    /// The largest picture, by its side and its pixels, that common players still show.
    pub fn room(self) -> (u32, u64) {
        let area = match self {
            Self::H264 => 4096 * 2304,
            Self::Hevc | Self::Av1 | Self::ProRes | Self::Dnx => 8192 * 4352,
            _ => 8192 * 8192,
        };
        (self.longest_side(), area)
    }

    /// Frames that one worker compresses. The first of them stands alone.
    fn group(self) -> usize {
        match self {
            Self::Hevc | Self::Av1 => 15,
            _ => 1,
        }
    }
}

pub struct Export {
    pub clip: Clip,
    pub first: u32,
    pub last: u32,
    pub render: Render,
    pub format: Format,
    pub quality: Quality,
    pub sound: bool,
    /// Pictures per second at most, for GIF.
    pub rate: u8,
}

impl Export {
    /// Several pictures go into a folder of their own.
    pub fn makes_folder(&self) -> bool {
        self.format.kind() == Kind::Image && self.last > self.first
    }

    /// The frames that are written, each with the frame after it.
    fn frames(&self) -> Vec<(u32, u32)> {
        let all = self.first..=self.last;
        let shown: Vec<_> = if self.format == Format::Gif {
            let begin = self.clip.time(self.first);
            let slot = |frame| units(self.clip.time(frame) - begin, u32::from(self.rate.max(1)));
            all.filter(|&frame| frame == self.first || slot(frame) != slot(frame - 1))
                .collect()
        } else {
            all.collect()
        };
        let next = shown.iter().skip(1).copied().chain([self.last + 1]);
        shown.iter().copied().zip(next).collect()
    }

    /// When a frame begins, from the first one on. The one after the last is the end.
    fn time(&self, frame: u32) -> Tick {
        let time = if frame > self.last {
            self.clip.time_after(self.last)
        } else {
            self.clip.time(frame)
        };
        time - self.clip.time(self.first)
    }
}

pub fn units(time: Tick, scale: u32) -> i64 {
    let ticks = i128::from(TICKS_PER_SECOND);
    ((i128::from(time.0) * i128::from(scale) + ticks / 2) / ticks) as i64
}

fn error(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn check(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    Ok(())
}

/// Nothing appears at the path until everything is written, and what is there stays until then.
pub fn export(
    spec: Export,
    path: &Path,
    cancel: &Arc<AtomicBool>,
    progress: &AtomicU32,
    ctx: &Context,
) -> Result<(), String> {
    check(cancel)?;
    let folder = spec.makes_folder();
    if folder && path.exists() {
        return Err(tr("같은 이름의 폴더가 이미 있습니다. 다른 이름을 지정하세요.").into());
    }
    let scratch = path.with_file_name(format!(".charonos-{}.tmp", new_id("export")));
    let news = News {
        progress,
        ctx,
        told: Instant::now(),
    };
    let written = (|| {
        if folder {
            fs::create_dir(&scratch).map_err(error)?;
            return write_pictures(spec, Files::Folder(&scratch), cancel, news);
        }
        let file = File::options()
            .write(true)
            .read(true)
            .create_new(true)
            .open(&scratch)
            .map_err(error)?;
        match spec.format.kind() {
            Kind::Sound => write_sound(&spec, file, cancel, news),
            Kind::Image => write_pictures(spec, Files::One(file), cancel, news),
            Kind::Video if spec.format == Format::Gif => write_gif(spec, file, cancel, news),
            Kind::Video => write_movie(spec, file, cancel, news),
        }
    })()
    .and_then(|()| check(cancel))
    .and_then(|()| fs::rename(&scratch, path).map_err(error));
    if written.is_err() {
        let _ = if folder {
            fs::remove_dir_all(&scratch)
        } else {
            fs::remove_file(&scratch)
        };
        check(cancel)?;
    }
    written
}

struct News<'a> {
    progress: &'a AtomicU32,
    ctx: &'a Context,
    told: Instant,
}

impl News<'_> {
    fn tell(&mut self, done: u32) {
        self.progress.store(done, Ordering::Relaxed);
        if self.told.elapsed() >= Duration::from_millis(50) {
            self.ctx.request_repaint_of(egui::ViewportId::ROOT);
            self.told = Instant::now();
        }
    }
}

/// A picture as red, green, blue and opacity.
type Pixels = Vec<u8>;

/// Make the pictures one after the other, change them on several threads, and take the results
/// in order.
fn produce<T: Send>(
    mut spec: Export,
    group: usize,
    cancel: &Arc<AtomicBool>,
    change: impl Fn(Vec<(u32, Pixels)>) -> Result<Vec<T>, String> + Sync,
    mut take: impl FnMut(&Export, (u32, u32), T) -> Result<(), String>,
) -> Result<(), String> {
    let frames = spec.frames();
    let wanted = frames.clone();
    let [w, h] = spec.render.size;
    // As many as fit into one and a half gigabytes, but no more than there are processors.
    let bytes = (w as usize * h as usize * 4 * group).max(1);
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get());
    let ahead = ((3 << 29) / bytes).clamp(1, threads.clamp(2, 16));
    let (clip, first, last) = (spec.clip.clone(), spec.first, spec.last);
    // The renderer moves to its own thread; the times stay here.
    let blank = Render::new([w, h], Default::default(), false, Default::default(), 100);
    let mut render = std::mem::replace(&mut spec.render, blank);
    debug_assert!(first <= last);
    let (change, stop) = (&change, &AtomicBool::new(false));
    let mut done = 0;
    let result = std::thread::scope(|scope: &Scope<'_, '_>| {
        let (send, groups) = mpsc::sync_channel::<mpsc::Receiver<Result<Vec<T>, String>>>(ahead);
        scope.spawn(move || {
            with_cancel(cancel, || {
                for frames in frames.chunks(group) {
                    let mut pictures = Vec::with_capacity(frames.len());
                    for &(frame, _) in frames {
                        if stop.load(Ordering::Relaxed) || check(cancel).is_err() {
                            return;
                        }
                        pictures.push(render.frame(&clip, frame).map(|pixels| (frame, pixels)));
                    }
                    let (answer, result) = mpsc::channel();
                    if send.send(result).is_err() {
                        return;
                    }
                    scope.spawn(move || {
                        let pictures = pictures.into_iter().collect::<Result<Vec<_>, _>>();
                        let _ = answer.send(pictures.and_then(change));
                    });
                }
            });
        });
        let taken = (|| -> Result<(), String> {
            let mut wanted = wanted.iter();
            for group in groups {
                let results = group
                    .recv()
                    .map_err(|_| tr("인코더가 멈췄습니다.").to_owned())??;
                for (result, &span) in results.into_iter().zip(&mut wanted) {
                    check(cancel)?;
                    take(&spec, span, result)?;
                    done += 1;
                }
            }
            Ok(())
        })();
        stop.store(true, Ordering::Relaxed);
        taken
    });
    result?;
    check(cancel)?;
    if done != wanted.len() {
        return Err(tr("영상을 끝까지 만들지 못했습니다.").into());
    }
    Ok(())
}

fn planes(pixels: &[u8], w: usize, h: usize) -> [Vec<u8>; 3] {
    let (mut y, mut u, mut v) = (Vec::new(), Vec::new(), Vec::new());
    filmcraft_export::rgba_to_yuv420_8(pixels, w, h, &mut y, &mut u, &mut v);
    [y, u, v]
}

/// A picture on its way into the file.
enum Piece {
    /// Still to be compressed, one after the other.
    Planes([Vec<u8>; 3]),
    Packet {
        data: Vec<u8>,
        key: bool,
    },
}

/// Compresses groups of pictures on their own, so several can be made at the same time.
#[derive(Clone)]
enum Codec {
    H264,
    Hevc(hevc::EncoderConfig),
    Av1(av1::EncoderConfig),
    ProRes(prores::Encoder),
    Dnx(dnx::EncoderConfig),
}

impl Codec {
    fn new(spec: &Export) -> Self {
        let [w, h] = spec.render.size;
        let (rate, scale) = (spec.clip.rate.num as u32, spec.clip.rate.den as u32);
        let quality = spec.quality;
        match spec.format {
            Format::Hevc => {
                let mut config = hevc::EncoderConfig::new(w, h, rate, scale);
                config.rate = hevc::RateControl::ConstantQp(quality.of([32, 27, 22]));
                config.keyint = 0;
                config.transfer_characteristics = 13;
                Self::Hevc(config)
            }
            Format::Av1 => {
                let mut config = av1::EncoderConfig::new(w, h, rate, scale);
                config.rate = av1::RateControl::ConstantQ(quality.of([140, 100, 60]));
                config.keyint = Format::Av1.group() as u32;
                config.transfer_characteristics = 13;
                Self::Av1(config)
            }
            Format::ProRes => {
                use prores::Profile::{Hq, Lt, Standard};
                let profile = quality.of([Lt, Standard, Hq]);
                let mut config = prores::EncoderConfig::new(profile, w, h);
                config.encode_alpha = false;
                Self::ProRes(prores::Encoder::with_config(config))
            }
            Format::Dnx => {
                use dnx::Profile::{Hq, Lb, Sq};
                Self::Dnx(dnx::EncoderConfig::new(quality.of([Lb, Sq, Hq]), w, h))
            }
            _ => Self::H264,
        }
    }

    fn entry(&self, w: u16, h: u16) -> Result<mp4::SampleEntry, String> {
        let mut entry = match self {
            Self::H264 => return Err(tr("H.264에는 인코더가 필요합니다.").into()),
            Self::Hevc(config) => {
                let encoder = hevc::Encoder::new(config.clone()).map_err(error)?;
                let [vps, sps, pps] = encoder.parameter_sets();
                let config = mp4::HevcConfig::from_parameter_sets(&vps, &sps, &pps, 4);
                mp4::SampleEntry::hevc(config.map_err(error)?, w, h)
            }
            Self::Av1(config) => {
                let encoder = av1::Encoder::new(config.clone()).map_err(error)?;
                let config = mp4::Av1Config::parse(&encoder.av1c()).map_err(error)?;
                mp4::SampleEntry::av1(config, w, h)
            }
            Self::ProRes(encoder) => {
                let name = mp4::FourCc(encoder.config().profile.fourcc());
                mp4::SampleEntry::prores(name, w, h)
            }
            Self::Dnx(_) => mp4::SampleEntry::dnx(mp4::FourCc(*b"AVdh"), w, h),
        };
        let movie = matches!(self, Self::ProRes(_) | Self::Dnx(_));
        if let Some(video) = &mut entry.video {
            video.color = Some(if movie {
                mp4::ColorInfo::Nclc {
                    primaries: 1,
                    transfer: 1,
                    matrix: 1,
                }
            } else {
                WEB_COLORS
            });
        }
        Ok(entry)
    }

    fn encode(&self, pictures: Vec<(u32, Pixels)>, [w, h]: [u32; 2]) -> Result<Vec<Piece>, String> {
        let (width, height) = (w as usize, h as usize);
        let wide = |pixels: Pixels| {
            planes(&pixels, width, height)
                .map(|plane| plane.into_iter().map(u16::from).collect::<Vec<_>>())
        };
        let pictures = pictures.into_iter().map(|(_, pixels)| pixels);
        let packet = |data, key| Piece::Packet { data, key };
        match self {
            Self::H264 => Ok(pictures
                .map(|pixels| Piece::Planes(planes(&pixels, width, height)))
                .collect()),
            Self::Hevc(config) => {
                let mut encoder = hevc::Encoder::new(config.clone()).map_err(error)?;
                pictures
                    .map(|pixels| {
                        let [y, u, v] = &wide(pixels);
                        let (y_stride, uv_stride) = (width, width / 2);
                        let frame = hevc::Frame {
                            y,
                            u,
                            v,
                            y_stride,
                            uv_stride,
                        };
                        let made = encoder.encode(&frame).map_err(error)?;
                        Ok(packet(made.data, made.keyframe))
                    })
                    .collect()
            }
            Self::Av1(config) => {
                let mut encoder = av1::Encoder::new(config.clone()).map_err(error)?;
                pictures
                    .map(|pixels| {
                        let [y, u, v] = &wide(pixels);
                        let (y_stride, uv_stride) = (width, width / 2);
                        let frame = av1::Frame {
                            y,
                            u,
                            v,
                            y_stride,
                            uv_stride,
                        };
                        let made = encoder.encode(&frame).map_err(error)?;
                        Ok(packet(made.data, made.keyframe))
                    })
                    .collect()
            }
            Self::ProRes(encoder) => pictures
                .map(|pixels| {
                    let chroma = prores::ChromaFormat::Yuv422;
                    let mut frame = prores::Frame::new(w, h, chroma, 10, false).map_err(error)?;
                    let (y, cb, cr) = (&mut frame.y, &mut frame.cb, &mut frame.cr);
                    filmcraft_export::rgba_to_yuv422_10(&pixels, width, height, y, cb, cr);
                    let data = encoder.clone().encode(&frame).map_err(error)?;
                    Ok(packet(data, true))
                })
                .collect(),
            Self::Dnx(config) => {
                let mut encoder = dnx::Encoder::with_config(config.clone()).map_err(error)?;
                pictures
                    .map(|pixels| {
                        let chroma = dnx::ChromaFormat::Yuv422;
                        let mut frame = dnx::Frame::new(w, h, chroma, 10, false);
                        let (y, cb, cr) = (&mut frame.y, &mut frame.cb, &mut frame.cr);
                        filmcraft_export::rgba_to_yuv422_10(&pixels, width, height, y, cb, cr);
                        let data = encoder.encode(&frame).map_err(error)?;
                        Ok(packet(data, true))
                    })
                    .collect()
            }
        }
    }
}

const WEB_COLORS: mp4::ColorInfo = mp4::ColorInfo::Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 1,
    full_range: false,
};

fn h264_encoder(spec: &Export) -> Result<h264::Encoder, String> {
    let [width, height] = spec.render.size;
    let rate = spec.clip.rate;
    let mut config = h264::EncoderConfig::new(width, height, rate.num as u32, rate.den as u32);
    config.format = h264::PacketFormat::LengthPrefixed;
    config.aud = false;
    config.bframes = 0;
    config.preset = h264::Preset::Speed;
    config.rate = h264::RateControl::Crf(spec.quality.of([29.0, 23.0, 18.0]));
    config.threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    config.writer = "Charonos".into();
    h264::Encoder::new(config).map_err(error)
}

fn write_movie(
    spec: Export,
    file: File,
    cancel: &Arc<AtomicBool>,
    mut news: News,
) -> Result<(), String> {
    let size = spec.render.size;
    let [width, height] = size.map(|side| side as u16);
    let movie = matches!(spec.format, Format::ProRes | Format::Dnx);
    let codec = Codec::new(&spec);
    let mut serial = None;
    let entry = if spec.format == Format::H264 {
        let encoder = h264_encoder(&spec)?;
        let avc = mp4::AvcConfig::parse(&encoder.avcc()).map_err(error)?;
        let mut entry = mp4::SampleEntry::avc(avc, width, height);
        if let Some(video) = &mut entry.video {
            video.color = Some(WEB_COLORS);
        }
        serial = Some(encoder);
        entry
    } else {
        codec.entry(width, height)?
    };
    let brand = if movie {
        mp4::Brand::Mov
    } else {
        mp4::Brand::Mp4
    };
    let mut mux = mp4::WriterOptions::new(brand);
    mux.movie_timescale = AUDIO_RATE;
    let mut writer = mp4::Mp4Writer::new(BufWriter::new(file), mux).map_err(error)?;
    let video = writer
        .add_track(mp4::TrackConfig::new(entry, VIDEO_SCALE))
        .map_err(error)?;
    let mut sound = if spec.sound && spec.clip.has_audio() {
        Some(Sound::new(&mut writer, Reader::new(&spec), movie)?)
    } else {
        None
    };
    let mut done = 0;
    produce(
        spec,
        if serial.is_some() {
            1
        } else {
            codec_group(&codec)
        },
        cancel,
        |pictures| codec.encode(pictures, size),
        |spec, (frame, next), piece| {
            let pts = units(spec.time(frame), VIDEO_SCALE);
            let end = spec.time(next);
            let duration = units(end, VIDEO_SCALE) - pts;
            let (data, key) = match (piece, &mut serial) {
                (Piece::Packet { data, key }, _) => (data, key),
                (Piece::Planes([y, u, v]), Some(encoder)) => {
                    let picture = h264::YuvFrame {
                        y: &y,
                        u: &u,
                        v: &v,
                        y_stride: size[0] as usize,
                        uv_stride: size[0] as usize / 2,
                    };
                    let output = encoder.try_encode(&picture, pts).map_err(error)?;
                    let [packet] = <[_; 1]>::try_from(output)
                        .map_err(|_| tr("영상 인코더가 프레임을 반환하지 않았습니다."))?;
                    (packet.data, packet.keyframe)
                }
                (Piece::Planes(_), None) => return Err(tr("영상 인코더가 없습니다.").into()),
            };
            let sample = mp4::WriteSample {
                data: &data,
                duration: duration.clamp(1, i64::from(u32::MAX)) as u32,
                composition_offset: 0,
                is_sync: key,
            };
            writer.write_sample(video, sample).map_err(error)?;
            if let Some(sound) = &mut sound {
                sound.write_until(&mut writer, units(end, AUDIO_RATE), cancel)?;
            }
            done += 1;
            news.tell(done);
            Ok(())
        },
    )?;
    if let Some(sound) = sound {
        sound.finish(&mut writer, cancel)?;
    }
    let mut file = writer.finish().map_err(error)?;
    file.flush().map_err(error)?;
    file.get_ref().sync_all().map_err(error)
}

fn codec_group(codec: &Codec) -> usize {
    match codec {
        Codec::Hevc(_) => Format::Hevc.group(),
        Codec::Av1(_) => Format::Av1.group(),
        _ => 1,
    }
}

/// Reads the sound that belongs to the frames.
struct Reader {
    clip: Clip,
    start: i64,
    cursor: i64,
    total: i64,
}

impl Reader {
    fn new(spec: &Export) -> Self {
        Self {
            clip: spec.clip.clone(),
            start: units(spec.clip.time(spec.first), AUDIO_RATE),
            cursor: 0,
            total: units(spec.time(spec.last + 1), AUDIO_RATE).max(1),
        }
    }

    /// The next samples of the left and the right side.
    fn next(&mut self, most: i64) -> Result<[Vec<f32>; 2], String> {
        let frames = (self.total - self.cursor).min(most).max(0) as usize;
        let at = self.start + self.cursor;
        let audio = self.clip.source.audio(at, frames, AUDIO_RATE);
        let mut sides = audio::stereo(&audio.map_err(error)?);
        // A sound that ends before the picture goes on in silence.
        sides.resize(frames, [0.0; 2]);
        self.cursor += frames as i64;
        let (left, right) = sides.into_iter().map(|[l, r]| (l, r)).unzip();
        Ok([left, right])
    }
}

/// The sound track of a movie.
struct Sound {
    reader: Reader,
    track: usize,
    /// Movies for editing keep the samples as they are.
    encoder: Option<aac::Encoder>,
}

impl Sound {
    fn new(writer: &mut Writer, reader: Reader, plain: bool) -> Result<Self, String> {
        if plain {
            let entry = mp4::SampleEntry::pcm(mp4::PcmConfig {
                bits: 16,
                float: false,
                big_endian: false,
                signed: true,
                channels: 2,
                sample_rate: f64::from(AUDIO_RATE),
            });
            let track = writer.add_track(mp4::TrackConfig::new(entry, AUDIO_RATE));
            return Ok(Self {
                reader,
                track: track.map_err(error)?,
                encoder: None,
            });
        }
        let config = aac::EncoderConfig::cbr(AUDIO_RATE, 2, 160_000);
        let encoder = aac::Encoder::new(config).map_err(error)?;
        let entry = mp4::SampleEntry::aac(encoder.audio_specific_config(), 2, AUDIO_RATE);
        let mut config = mp4::TrackConfig::new(entry, AUDIO_RATE);
        config.roll_distance = Some(-1);
        config.edits.push(mp4::Edit {
            segment_duration: reader.total as u64,
            media_time: i64::from(encoder.priming_samples()),
            media_rate: 65536,
        });
        Ok(Self {
            reader,
            track: writer.add_track(config).map_err(error)?,
            encoder: Some(encoder),
        })
    }

    fn write_until(
        &mut self,
        writer: &mut Writer,
        until: i64,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        while self.reader.cursor < until.min(self.reader.total) {
            check(cancel)?;
            let [left, right] = self.reader.next(1024)?;
            if let Some(encoder) = &mut self.encoder {
                let packets = encoder.encode(&[&left, &right]);
                self.write_packets(writer, &packets)?;
                continue;
            }
            let data: Vec<u8> = left
                .iter()
                .zip(&right)
                .flat_map(|(l, r)| [*l, *r])
                .flat_map(|side| ((side.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
                .collect();
            let sample = mp4::WriteSample {
                data: &data,
                duration: left.len() as u32,
                composition_offset: 0,
                is_sync: true,
            };
            writer.write_sample(self.track, sample).map_err(error)?;
        }
        Ok(())
    }

    fn write_packets(&self, writer: &mut Writer, packets: &[Vec<u8>]) -> Result<(), String> {
        for packet in packets {
            let sample = mp4::WriteSample {
                data: packet,
                duration: 1024,
                composition_offset: 0,
                is_sync: true,
            };
            writer.write_sample(self.track, sample).map_err(error)?;
        }
        Ok(())
    }

    fn finish(mut self, writer: &mut Writer, cancel: &AtomicBool) -> Result<(), String> {
        self.write_until(writer, self.reader.total, cancel)?;
        let tail = self.encoder.as_mut().map(aac::Encoder::flush);
        self.write_packets(writer, &tail.unwrap_or_default())
    }
}

/// Only the sound, for which progress still counts in frames.
fn write_sound(
    spec: &Export,
    file: File,
    cancel: &AtomicBool,
    mut news: News,
) -> Result<(), String> {
    if !spec.clip.has_audio() {
        return Err(tr("이 영상에는 소리가 없습니다.").into());
    }
    let format = match spec.format {
        Format::Flac => EncodeFormat::Flac,
        Format::Mp3 => EncodeFormat::Mp3,
        Format::M4a => EncodeFormat::Aac,
        _ => EncodeFormat::Wav,
    };
    let mut options = EncodeOptions::new(format);
    options.bit_depth = match spec.format {
        Format::Wav => spec
            .quality
            .of([BitDepth::Int16, BitDepth::Int24, BitDepth::Float32]),
        _ => BitDepth::Int24,
    };
    if matches!(spec.format, Format::Mp3 | Format::M4a) {
        let rate = spec.quality.of([128_000, 192_000, 320_000]);
        options.rate_control = Some(RateControl::Bitrate(rate));
    }
    let out = BufWriter::new(file);
    let mut encoder = FileEncoder::new(out, &options, AUDIO_RATE, 2).map_err(error)?;
    let mut reader = Reader::new(spec);
    let frames = f64::from(spec.last - spec.first + 1);
    while reader.cursor < reader.total {
        check(cancel)?;
        let block = reader.next(4096)?;
        encoder.write(&block, block[0].len()).map_err(error)?;
        let part = reader.cursor as f64 / reader.total as f64;
        news.tell((part * frames) as u32);
    }
    let mut file = encoder.finish().map_err(error)?;
    file.flush().map_err(error)?;
    file.get_ref().sync_all().map_err(error)
}

fn write_gif(
    spec: Export,
    file: File,
    cancel: &Arc<AtomicBool>,
    mut news: News,
) -> Result<(), String> {
    let [w, h] = spec.render.size.map(|side| side as u16);
    let mut encoder = gif::Encoder::new(BufWriter::new(file), w, h, &[]).map_err(error)?;
    encoder.set_repeat(gif::Repeat::Infinite).map_err(error)?;
    produce(
        spec,
        1,
        cancel,
        |pictures| {
            let pictures = pictures.into_iter();
            Ok(pictures
                .map(|(_, mut pixels)| gif::Frame::from_rgba_speed(w, h, &mut pixels, 10))
                .collect())
        },
        |spec, (frame, next), mut picture| {
            // From the start on, so that rounding doesn't add up.
            let [from, to] = [frame, next].map(|frame| units(spec.time(frame), 100));
            picture.delay = (to - from).clamp(2, i64::from(u16::MAX)) as u16;
            encoder.write_frame(&picture).map_err(error)?;
            news.tell(next.min(spec.last + 1) - spec.first);
            Ok(())
        },
    )?;
    let mut file = encoder.into_inner().map_err(error)?;
    file.flush().map_err(error)?;
    file.get_ref().sync_all().map_err(error)
}

enum Files<'a> {
    One(File),
    Folder(&'a Path),
}

fn picture(
    format: Format,
    quality: Quality,
    pixels: Pixels,
    [w, h]: [u32; 2],
) -> Result<Vec<u8>, String> {
    use filmcraft_export::Format as Still;
    let still = match format {
        Format::WebP => {
            let mut data = Vec::new();
            let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut data);
            let color = image::ExtendedColorType::Rgba8;
            encoder.encode(&pixels, w, h, color).map_err(error)?;
            return Ok(data);
        }
        Format::Jpeg => Still::JpegSequence,
        Format::Tiff => Still::TiffSequence,
        _ => Still::PngSequence,
    };
    let quality = quality.of([75, 88, 96]);
    filmcraft_export::encode_still_with_quality(still, pixels, w, h, false, quality).map_err(error)
}

fn write_pictures(
    spec: Export,
    mut files: Files,
    cancel: &Arc<AtomicBool>,
    mut news: News,
) -> Result<(), String> {
    let (format, quality, size) = (spec.format, spec.quality, spec.render.size);
    let stem = Path::new(&spec.clip.name).file_stem().unwrap_or_default();
    let stem = stem.to_string_lossy().into_owned();
    let digits = spec.last.to_string().len().max(4);
    produce(
        spec,
        1,
        cancel,
        |pictures| {
            let pictures = pictures.into_iter();
            pictures
                .map(|(_, pixels)| picture(format, quality, pixels, size))
                .collect()
        },
        |spec, (frame, _), data| {
            match &mut files {
                Files::One(file) => file.write_all(&data).map_err(error)?,
                Files::Folder(folder) => {
                    let name = format!("{stem}_{frame:0digits$}.{}", format.extension());
                    fs::write(folder.join(name), data).map_err(error)?;
                }
            }
            news.tell(frame - spec.first + 1);
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analysis::Mode, media};

    fn spec(clip: &Clip, format: Format, (first, last): (u32, u32)) -> Export {
        let size = clip.size().map_or([2, 2], |(w, h)| [w & !1, h & !1]);
        Export {
            clip: clip.clone(),
            first,
            last,
            render: Render::new(size, Default::default(), false, Mode::Original, 100),
            format,
            quality: Quality::Standard,
            sound: true,
            rate: 15,
        }
    }

    fn run(spec: Export, path: &Path) -> Result<u32, String> {
        let progress = AtomicU32::new(0);
        export(spec, path, &Arc::default(), &progress, &Context::default())?;
        Ok(progress.load(Ordering::Relaxed))
    }

    /// Frames of different length, and more of them than one worker takes.
    fn variable() -> Clip {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/numbered-vfr.mp4");
        Clip::open(path).unwrap()
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(new_id(&format!("charonos-export-{name}-")));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn every_kind_of_movie_keeps_the_frames_their_times_and_the_sound() {
        let folder = folder("movies");
        let (varied, loud) = (variable(), Clip::open(media::playback_fixture()).unwrap());
        for format in [
            Format::H264,
            Format::Hevc,
            Format::Av1,
            Format::ProRes,
            Format::Dnx,
        ] {
            let (first, last) = (7, 41);
            let path = folder.join(format!("{format:?}.{}", format.extension()));
            let done = run(spec(&varied, format, (first, last)), &path).unwrap();
            assert_eq!(done, last - first + 1, "{format:?}");
            let saved = Clip::open(path).unwrap();
            assert_eq!(saved.last_frame, last - first, "{format:?}");
            let start = varied.time(first);
            for frame in 0..=saved.last_frame {
                let wanted = units(varied.time(first + frame) - start, VIDEO_SCALE);
                let time = units(saved.time(frame), VIDEO_SCALE);
                assert!((time - wanted).abs() <= 1, "{format:?} {frame}");
                // Pictures of a later group are there too, and belong to their frame.
                if frame % 16 == 0 {
                    let of = |clip: &Clip, frame| {
                        media::decode_original(&*clip.source, clip.time(frame)).unwrap()
                    };
                    let (a, b) = (of(&saved, frame), of(&varied, first + frame));
                    let apart = |(a, b): (&egui::Color32, &egui::Color32)| {
                        u64::from(a.r().abs_diff(b.r()).max(a.g().abs_diff(b.g())))
                    };
                    let sum: u64 = a.pixels.iter().zip(&b.pixels).map(apart).sum();
                    let mean = sum as f64 / a.pixels.len() as f64;
                    assert!(mean < 6.0, "{format:?} {frame}: {mean}");
                }
            }

            let path = folder.join(format!("{format:?}-sound.{}", format.extension()));
            run(spec(&loud, format, (4, 12)), &path).unwrap();
            let saved = Clip::open(path).unwrap();
            let audio = saved.source.audio(0, 6000, AUDIO_RATE).unwrap();
            let mut samples = audio.channels.iter().flatten();
            assert!(samples.any(|sample| sample.abs() > 0.01), "{format:?}");
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_gif_plays_as_long_as_the_frames_it_was_made_of() {
        let folder = folder("gif");
        let clip = variable();
        let path = folder.join("short.gif");
        run(spec(&clip, Format::Gif, (3, 60)), &path).unwrap();
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut reader = options.read_info(File::open(&path).unwrap()).unwrap();
        let (mut count, mut length) = (0, 0);
        while let Some(frame) = reader.read_next_frame().unwrap() {
            count += 1;
            length += i64::from(frame.delay);
        }
        let wanted = units(clip.time_after(60) - clip.time(3), 100);
        assert!((length - wanted).abs() <= 1, "{length} {wanted}");
        assert!(count > 5 && count <= wanted * 15 / 100 + 2, "{count}");
        drop(reader);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn pictures_go_into_a_new_folder_and_one_picture_into_a_file() {
        let folder = folder("pictures");
        let clip = variable();
        for format in [Format::Png, Format::Jpeg, Format::Tiff, Format::WebP] {
            let end = format.extension();
            let many = folder.join(end);
            run(spec(&clip, format, (9, 13)), &many).unwrap();
            for frame in 9..=13 {
                let name = format!("numbered-vfr_{frame:04}.{end}");
                assert!(many.join(name).metadata().unwrap().len() > 0);
            }
            assert_eq!(fs::read_dir(&many).unwrap().count(), 5);
            let again = run(spec(&clip, format, (9, 13)), &many);
            assert!(again.is_err(), "nothing is added to a folder");
            let one = folder.join(format!("one.{end}"));
            run(spec(&clip, format, (9, 9)), &one).unwrap();
            if format != Format::Tiff {
                let picture = image::open(&one).unwrap();
                assert_eq!(Some((picture.width(), picture.height())), clip.size());
            }
        }
        // Only the four folders and the four files are left.
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 8);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn sound_alone_has_the_length_of_the_range() {
        let folder = folder("sound");
        let clip = Clip::open(media::playback_fixture()).unwrap();
        let (first, last) = (6, 30);
        let wanted = units(clip.time_after(last) - clip.time(first), AUDIO_RATE);
        for format in [Format::Wav, Format::Flac, Format::Mp3, Format::M4a] {
            let path = folder.join(format!("sound.{}", format.extension()));
            run(spec(&clip, format, (first, last)), &path).unwrap();
            let saved = Clip::open(path).unwrap();
            let length = units(saved.duration, AUDIO_RATE);
            // MP3 is only as exact as its blocks.
            let slack = if format == Format::Mp3 { 3500 } else { 2 };
            assert!(
                (length - wanted).abs() <= slack,
                "{format:?} {length} {wanted}"
            );
            let audio = saved.source.audio(2000, 6000, AUDIO_RATE).unwrap();
            let mut samples = audio.channels.iter().flatten();
            assert!(samples.any(|sample| sample.abs() > 0.01), "{format:?}");
        }
        let silent =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/numbered-silent.mp4");
        let silent = Clip::open(silent).unwrap();
        assert!(run(spec(&silent, Format::Wav, (0, 5)), &folder.join("no.wav")).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 4);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[ignore = "measures every format with the clip named by CHARONOS_CLIP"]
    fn speed_of_every_format() {
        let clip = Clip::open(std::env::var_os("CHARONOS_CLIP").unwrap().into()).unwrap();
        let folder = std::path::PathBuf::from(std::env::var_os("CHARONOS_OUT").unwrap());
        let last = clip.last_frame.min(149);
        for format in Format::ALL {
            let mut path = folder.join(format!("{format:?}.{}", format.extension()));
            if format.kind() == Kind::Image {
                path = folder.join(format!("{format:?}"));
            }
            let begin = Instant::now();
            let done = run(spec(&clip, format, (0, last)), &path);
            let seconds = begin.elapsed().as_secs_f64();
            let speed = f64::from(last + 1) / seconds;
            println!("{format:?}: {done:?} {speed:.1} frames per second");
        }
    }
}
