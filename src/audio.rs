use crate::lang::{say, tr};
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use filmcraft_frame::AudioBuffer;
use filmcraft_media::SharedSource;
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

type Packet = Vec<[f32; 2]>;

/// The part of a clip to play, in seconds of presentation time.
pub struct Span {
    pub from: f64,
    pub range: Range<f64>,
    pub repeat: bool,
    pub speed: f64,
    pub gain: f32,
}

pub struct AudioPlayback {
    _stream: Stream,
    delivered: Arc<AtomicU64>,
    failed: Arc<AtomicBool>,
    rate: u32,
    gain: Arc<AtomicU32>,
}

impl AudioPlayback {
    pub fn start(source: SharedSource, span: &Span) -> Result<Self, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or(tr("오디오 출력 장치가 없습니다."))?;
        let supported = device
            .default_output_config()
            .map_err(|error| error.to_string())?;
        let config = supported.config();
        let rate = config.sample_rate;
        let decode_rate = (f64::from(rate) / span.speed).round().max(1.0) as u32;
        let (sender, receiver) = mpsc::sync_channel(4);
        let delivered = Arc::new(AtomicU64::new(0));
        let failed = Arc::new(AtomicBool::new(false));
        let gain = Arc::new(AtomicU32::new(span.gain.to_bits()));
        let stream = match supported.sample_format() {
            SampleFormat::F32 => output::<f32>(
                &device,
                &config,
                receiver,
                delivered.clone(),
                failed.clone(),
                gain.clone(),
            ),
            SampleFormat::I16 => output::<i16>(
                &device,
                &config,
                receiver,
                delivered.clone(),
                failed.clone(),
                gain.clone(),
            ),
            SampleFormat::U16 => output::<u16>(
                &device,
                &config,
                receiver,
                delivered.clone(),
                failed.clone(),
                gain.clone(),
            ),
            other => {
                return Err(say(
                    "지원하지 않는 출력 형식: {}",
                    &[&format!("{:?}", other)],
                ));
            }
        }
        .map_err(|error| error.to_string())?;

        let sample = |seconds: f64| (seconds * f64::from(decode_rate)).round() as i64;
        let range = sample(span.range.start)..sample(span.range.end);
        let (first, repeat) = (sample(span.from), span.repeat);
        let decode_failed = failed.clone();
        thread::spawn(move || {
            // A few short PCM packets keep resampling and decoding outside the device callback.
            let frames = i64::from((rate / 25).max(1));
            for window in windows(first, range, repeat, frames) {
                let length = (window.end - window.start) as usize;
                let Ok(buffer) = source.audio(window.start, length, decode_rate) else {
                    decode_failed.store(true, Ordering::Relaxed);
                    break;
                };
                if sender.send(stereo(&buffer)).is_err() {
                    break;
                }
            }
        });
        stream.play().map_err(|error| error.to_string())?;
        Ok(Self {
            _stream: stream,
            delivered,
            failed,
            rate,
            gain,
        })
    }

    pub fn set_gain(&self, gain: f32) {
        self.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub fn elapsed(&self) -> Option<f64> {
        (!self.failed.load(Ordering::Relaxed))
            .then(|| self.delivered.load(Ordering::Relaxed) as f64 / f64::from(self.rate))
    }
}

/// Consecutive sample windows from `first` to the end of `range`, wrapping when it repeats.
fn windows(
    first: i64,
    range: Range<i64>,
    repeat: bool,
    frames: i64,
) -> impl Iterator<Item = Range<i64>> {
    let mut position = first;
    std::iter::from_fn(move || {
        if position >= range.end {
            if !repeat || range.is_empty() {
                return None;
            }
            position = range.start;
        }
        let window = position..(position + frames).min(range.end);
        position = window.end;
        Some(window)
    })
}

/// Mix the decoded channels (WAV order: L R C LFE, then surrounds) down to stereo.
pub(crate) fn stereo(buffer: &AudioBuffer) -> Packet {
    const SIDE: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let channels = &buffer.channels;
    let gains: &[[f32; 2]] = match channels.len() {
        0 => return Vec::new(),
        1 => &[[1.0, 1.0]],
        2 => &[[1.0, 0.0], [0.0, 1.0]],
        3 => &[[1.0, 0.0], [0.0, 1.0], [SIDE, SIDE]],
        4 => &[[1.0, 0.0], [0.0, 1.0], [SIDE, SIDE], [0.5, 0.5]],
        5 => &[
            [1.0, 0.0],
            [0.0, 1.0],
            [SIDE, SIDE],
            [SIDE, 0.0],
            [0.0, SIDE],
        ],
        _ => &[
            [1.0, 0.0],
            [0.0, 1.0],
            [SIDE, SIDE],
            [0.0, 0.0],
            [SIDE, 0.0],
            [0.0, SIDE],
            [SIDE, 0.0],
            [0.0, SIDE],
        ],
    };
    let total: f32 = gains.iter().take(channels.len()).map(|gain| gain[0]).sum();
    (0..channels[0].len())
        .map(|index| {
            let mut mixed = [0.0; 2];
            for (channel, gain) in channels.iter().zip(gains) {
                let sample = channel.get(index).copied().unwrap_or(0.0);
                mixed[0] += sample * gain[0];
                mixed[1] += sample * gain[1];
            }
            mixed.map(|sample| sample / total)
        })
        .collect()
}

fn output<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &StreamConfig,
    queue: mpsc::Receiver<Packet>,
    delivered: Arc<AtomicU64>,
    failed: Arc<AtomicBool>,
    gain: Arc<AtomicU32>,
) -> Result<Stream, cpal::BuildStreamError> {
    let channels = usize::from(config.channels).max(1);
    let rate = f64::from(config.sample_rate);
    let mut packet = Packet::new().into_iter();
    let mut finished = false;
    let mut written = 0_u64;
    device.build_output_stream(
        config,
        move |output: &mut [T], info| {
            let gain = f32::from_bits(gain.load(Ordering::Relaxed));
            let timestamp = info.timestamp();
            let latency = timestamp
                .playback
                .duration_since(&timestamp.callback)
                .unwrap_or_default();
            let queued = (latency.as_secs_f64() * rate) as u64;
            delivered.fetch_max(written.saturating_sub(queued), Ordering::Relaxed);
            for samples in output.chunks_mut(channels) {
                let next = packet.next().or_else(|| match queue.try_recv() {
                    Ok(samples) => {
                        packet = samples.into_iter();
                        packet.next()
                    }
                    Err(error) => {
                        finished |= error == mpsc::TryRecvError::Disconnected;
                        None
                    }
                });
                // A late packet holds the clock, so its sound is delayed instead of skipped.
                if next.is_some() || finished {
                    written += 1;
                }
                let stereo = next.unwrap_or([0.0; 2]).map(|sample| sample * gain);
                if let [mono] = samples {
                    *mono = T::from_sample((stereo[0] + stereo[1]) * 0.5);
                } else {
                    for (channel, sample) in samples.iter_mut().enumerate() {
                        *sample = T::from_sample(stereo.get(channel).copied().unwrap_or(0.0));
                    }
                }
            }
        },
        move |_| {
            failed.store(true, Ordering::Relaxed);
        },
        Some(Duration::from_secs(1)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::{Frames, Reel, Want};
    use crate::media::Clip;

    #[test]
    fn sound_stays_inside_the_range_and_loops_without_a_gap() {
        let once: Vec<_> = windows(50, 0..100, false, 40).collect();
        assert_eq!(once, [50..90, 90..100]);
        let looped: Vec<_> = windows(90, 80..130, true, 40).take(4).collect();
        assert_eq!(looped, [90..130, 80..120, 120..130, 80..120]);
        assert_eq!(windows(5, 5..5, true, 40).count(), 0);
    }

    #[test]
    fn surround_dialogue_reaches_both_speakers() {
        let mut buffer = AudioBuffer::silence(48_000, 6, 4);
        buffer.channels[2] = vec![0.8; 4];
        let mixed = stereo(&buffer);
        assert!(mixed.iter().all(|[l, r]| *l > 0.2 && l == r));

        for channel in &mut buffer.channels {
            channel.fill(1.0);
        }
        assert!(stereo(&buffer).iter().flatten().all(|v| *v <= 1.0));
    }

    #[test]
    #[ignore = "requires a Windows audio output device"]
    fn windows_device_consumes_decoded_aac() {
        let clip = Clip::open(crate::media::playback_fixture()).expect("AAC fixture");
        for speed in [0.5, 1.0, 2.0] {
            let span = Span {
                from: 0.0,
                range: 0.0..2.0,
                repeat: false,
                speed,
                gain: 0.0,
            };
            let audio = AudioPlayback::start(clip.source.clone(), &span)
                .expect("open the default audio device");
            let timeout = std::time::Instant::now() + Duration::from_secs(2);
            let mut elapsed = 0.0;
            while std::time::Instant::now() < timeout && elapsed < 0.1 {
                thread::sleep(Duration::from_millis(25));
                elapsed = audio.elapsed().expect("audio device remained active");
            }
            assert!(elapsed >= 0.1, "the audio output clock stalled at {speed}×");
        }
    }

    /// Records what Windows really plays (loopback, kept in memory only) while a 440 Hz tone
    /// repeats a one-second range, and looks for gaps and clicks.
    #[test]
    #[ignore = "requires a Windows audio output device and no other sound playing"]
    fn windows_plays_a_repeating_tone_without_gaps_or_clicks() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/numbered-29.97-coarse.mp4");
        listen_to_tone(path, |_| thread::sleep(Duration::from_millis(4_500)));
    }

    /// The same while the pictures of that clip are decoded as fast as they are shown.
    #[test]
    #[ignore = "plays the 60 fps clip with a 440 Hz tone named by CHARONOS_CLIP"]
    fn decoding_video_does_not_disturb_the_sound() {
        crate::media::use_hardware_decoding();
        let path = std::env::var_os("CHARONOS_CLIP").expect("CHARONOS_CLIP");
        listen_to_tone(path.into(), |clip| {
            let frames = Frames::new(eframe::egui::Context::default());
            let want = |frame| Want {
                frame,
                range: (0, clip.last_frame),
                playing: true,
                repeat: true,
            };
            let reel = Reel {
                sources: vec![(clip.source.clone(), clip.duration)],
                times: clip.frame_times.clone(),
                analysis: crate::analysis::Mode::Original,
                max_side: crate::media::PreviewQuality::default().max_side(),
            };
            frames.open(reel, want(0));
            let start = std::time::Instant::now();
            let (mut shown, mut pictures) = (None, 0);
            while start.elapsed() < Duration::from_millis(4_500) {
                let frame = (start.elapsed().as_secs_f64() * 60.0) as u32;
                frames.want(want(frame % (clip.last_frame + 1)));
                if let Some((frame, _)) = frames.picture(0, shown) {
                    shown = Some(frame);
                    pictures += 1;
                }
                thread::sleep(Duration::from_millis(2));
            }
            println!("{pictures} pictures meanwhile");
            assert!(pictures > 200);
        });
    }

    fn listen_to_tone(path: std::path::PathBuf, meanwhile: impl FnOnce(&Clip)) {
        let clip = Clip::open(path).expect("clip with a tone");
        let device = cpal::default_host()
            .default_output_device()
            .expect("output device");
        let config = device.default_output_config().expect("output format");
        assert_eq!(config.sample_format(), SampleFormat::F32);
        let (channels, rate) = (usize::from(config.channels()), config.sample_rate());
        let (sender, recorded) = mpsc::channel::<Vec<f32>>();
        let recorder = device
            .build_input_stream(
                &config.config(),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let _ = sender.send(data.iter().step_by(channels).copied().collect());
                },
                |error| panic!("{error}"),
                None,
            )
            .expect("loopback");
        recorder.play().expect("record");
        let span = Span {
            from: 1.5,
            range: 1.0..2.0,
            repeat: true,
            speed: 1.0,
            gain: 1.0,
        };
        let audio = AudioPlayback::start(clip.source.clone(), &span).expect("play");
        meanwhile(&clip);
        drop(audio);
        drop(recorder);

        let sound: Vec<f32> = recorded.try_iter().flatten().collect();
        let first = sound.iter().position(|v| v.abs() > 0.001).expect("audible");
        // Skip the start and the end, where silence meets the tone.
        let steady = &sound[first + rate as usize / 5..][..rate as usize * 7 / 2];
        let levels: Vec<f32> = steady
            .chunks_exact(rate as usize / 44)
            .map(|part| (part.iter().map(|v| v * v).sum::<f32>() / part.len() as f32).sqrt())
            .collect();
        let quiet = levels.iter().copied().fold(f32::MAX, f32::min);
        let loud = levels.iter().copied().fold(0.0, f32::max);
        // A pure tone satisfies x[n+1] = 2 cos(w) x[n] - x[n-1]; a click or a gap does not.
        let turn = 2.0 * (std::f32::consts::TAU * 440.0 / rate as f32).cos();
        let click = steady
            .windows(3)
            .map(|x| (x[2] - turn * x[1] + x[0]).abs() / loud)
            .fold(0.0, f32::max);
        println!("{rate} Hz, level {quiet:.4}..{loud:.4}, largest discontinuity {click:.4}");
        assert!(quiet > loud * 0.9, "the sound dropped out");
        assert!(click < 0.05, "the sound clicked");
    }
}
