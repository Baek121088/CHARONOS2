use crate::lang::{say, tr};
use filmcraft_frame::{AudioBuffer, VideoFrame};
use filmcraft_media::{
    AudioStreamInfo, FrameRequest, MAX_AUDIO_BUFFER_BYTES, MediaError, MediaInfo, MediaKind,
    MediaSource, SharedReader,
};
use filmcraft_time::Tick;
use std::{
    collections::VecDeque,
    io::{self, Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};
use symphonia::core::{
    codecs::audio::{AudioDecoder, AudioDecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::{MediaSource as SymphoniaSource, MediaSourceStream},
    units::{TimeBase, Timestamp},
};

/// Adapts both regular files and the bounded media segments inside a project package.
struct Reader {
    source: SharedReader,
    position: u64,
}

impl Read for Reader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = self
            .source
            .len()
            .saturating_sub(self.position)
            .min(output.len() as u64) as usize;
        if count != 0 {
            self.source.read_at(self.position, &mut output[..count])?;
            self.position += count as u64;
        }
        Ok(count)
    }
}

impl Seek for Reader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(start) => i128::from(start),
            SeekFrom::Current(delta) => i128::from(self.position) + i128::from(delta),
            SeekFrom::End(delta) => i128::from(self.source.len()) + i128::from(delta),
        };
        self.position = u64::try_from(position).map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

impl SymphoniaSource for Reader {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.source.len())
    }
}

#[derive(Clone, Copy)]
struct Clock {
    rate: u32,
    time_base: TimeBase,
    first: Timestamp,
}

impl Clock {
    fn sample(self, timestamp: i64) -> i64 {
        let ticks = i128::from(timestamp) - i128::from(self.first.get());
        let numer = ticks * i128::from(self.time_base.numer.get()) * i128::from(self.rate);
        let denom = i128::from(self.time_base.denom.get());
        ((numer + denom / 2).div_euclid(denom)).clamp(i128::from(i64::MIN), i128::from(i64::MAX))
            as i64
    }

    fn timestamp(self, sample: i64) -> Timestamp {
        let numer = i128::from(sample) * i128::from(self.time_base.denom.get());
        let denom = i128::from(self.rate) * i128::from(self.time_base.numer.get());
        let value = numer.div_euclid(denom) + i128::from(self.first.get());
        Timestamp::new(value.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64)
    }
}

struct Chunk {
    start: i64,
    pcm: Vec<f32>,
}

impl Chunk {
    fn end(&self, channels: usize) -> i64 {
        self.start
            .saturating_add((self.pcm.len() / channels) as i64)
    }
}

struct Decode {
    reader: Box<dyn FormatReader + 'static>,
    decoder: Box<dyn AudioDecoder>,
    recent: VecDeque<Chunk>,
    eof: bool,
}

/// Standalone compressed audio uses a pull decoder instead of retaining the encoded file or its PCM.
pub struct StreamingAudio {
    info: MediaInfo,
    clock: Clock,
    track: u32,
    channels: usize,
    state: Mutex<Decode>,
}

impl StreamingAudio {
    pub fn open(name: &str, source: SharedReader) -> Result<Self, MediaError> {
        let open = || {
            let mut hint = Hint::new();
            if let Some((_, ext)) = name.rsplit_once('.') {
                hint.with_extension(ext);
            }
            let input = MediaSourceStream::new(
                Box::new(Reader {
                    source: source.clone(),
                    position: 0,
                }),
                Default::default(),
            );
            symphonia::default::get_probe()
                .probe(&hint, input, FormatOptions::default(), Default::default())
                .map_err(|error| MediaError::Unsupported(format!("{name}: {error}")))
        };
        let mut reader = open()?;
        let track = reader
            .default_track(TrackType::Audio)
            .cloned()
            .ok_or(MediaError::NoStream("audio"))?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .ok_or(MediaError::NoStream("audio"))?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|error| MediaError::Unsupported(format!("{name}: {error}")))?;
        let params = decoder.codec_params();
        let rate = params
            .sample_rate
            .filter(|rate| *rate > 0)
            .ok_or(MediaError::NoStream("audio sample rate"))?;
        let channels = params
            .channels
            .as_ref()
            .map_or(0, |channels| channels.count());
        if !(1..=32).contains(&channels) {
            return Err(MediaError::Unsupported(say(
                "{}: 오디오 채널 구성을 지원하지 않습니다.",
                &[&name],
            )));
        }
        let time_base = track
            .time_base
            .or_else(|| TimeBase::try_from_recip(rate))
            .ok_or(MediaError::NoStream("audio time base"))?;
        let clock = Clock {
            rate,
            time_base,
            first: track.start_ts,
        };
        let raw_aac = reader.format_info().short_name.eq_ignore_ascii_case("adts");
        // ADTS has no duration index. Read packet headers on the import worker without decoding PCM.
        let samples = if !raw_aac {
            track
                .duration
                .and_then(|duration| {
                    track
                        .start_ts
                        .get()
                        .checked_add(i64::try_from(duration.get()).ok()?)
                })
                .map(|end| clock.sample(end))
                .or(track
                    .num_frames
                    .and_then(|frames| i64::try_from(frames).ok()))
                .filter(|&frames| frames > 0)
        } else {
            None
        };
        let samples = match samples {
            Some(samples) => samples,
            None => {
                let mut end = 0;
                while let Some(packet) = reader.next_packet().map_err(decode_error)? {
                    if packet.track_id == track.id {
                        let next = packet
                            .pts
                            .get()
                            .saturating_add(i64::try_from(packet.dur.get()).unwrap_or(i64::MAX));
                        end = end.max(clock.sample(next));
                    }
                }
                reader = open()?;
                end
            }
        };
        if samples <= 0 {
            return Err(MediaError::NoStream("audio samples"));
        }
        let info = MediaInfo {
            name: name.into(),
            kind: MediaKind::AudioOnly,
            duration: Tick::from_units(samples, i64::from(rate)),
            video: None,
            audio_streams: vec![AudioStreamInfo {
                sample_rate: rate,
                channels: channels as u32,
                codec: decoder.codec_info().short_name.to_uppercase(),
                bits_per_sample: params.bits_per_sample,
            }],
            container: reader.format_info().short_name.into(),
            start_timecode: None,
            drop_frame_timecode: false,
            file_size: Some(source.len()),
        };
        Ok(Self {
            info,
            clock,
            channels,
            track: track.id,
            state: Mutex::new(Decode {
                reader,
                decoder,
                recent: VecDeque::new(),
                eof: false,
            }),
        })
    }

    fn seek(&self, state: &mut Decode, at: i64) -> Result<(), MediaError> {
        // Compressed packets can refer to earlier data, so decode a small lead-in after jumping.
        let preroll = (at - i64::from(self.clock.rate) / 4).max(0);
        state
            .reader
            .seek(
                SeekMode::Accurate,
                SeekTo::Timestamp {
                    ts: self.clock.timestamp(preroll),
                    track_id: self.track,
                },
            )
            .map_err(decode_error)?;
        state.decoder.reset();
        state.recent.clear();
        state.eof = false;
        Ok(())
    }

    fn next(&self, state: &mut Decode) -> Result<(), MediaError> {
        while let Some(packet) = state.reader.next_packet().map_err(decode_error)? {
            if packet.track_id != self.track {
                continue;
            }
            let buffer = match state.decoder.decode(&packet) {
                Ok(buffer) => buffer,
                Err(Error::DecodeError(_)) => continue,
                Err(error) => return Err(decode_error(error)),
            };
            if buffer.spec().channels().count() != self.channels
                || buffer.spec().rate() != self.clock.rate
            {
                return Err(MediaError::Unsupported(
                    tr("재생 도중 오디오 샘플 형식이 바뀌었습니다.").into(),
                ));
            }
            let count = buffer.samples_interleaved();
            if count == 0 {
                continue;
            }
            // The retained PCM is at most two packets, independent of file duration.
            if count > (MAX_AUDIO_BUFFER_BYTES / 4).min(1 << 20) {
                return Err(MediaError::Unsupported(
                    tr("오디오 패킷이 너무 큽니다.").into(),
                ));
            }
            let mut pcm = vec![0.0; count];
            buffer.copy_to_slice_interleaved(&mut pcm);
            if state.recent.len() >= 2 {
                state.recent.pop_front();
            }
            state.recent.push_back(Chunk {
                start: self.clock.sample(packet.pts.get()),
                pcm,
            });
            return Ok(());
        }
        state.eof = true;
        Ok(())
    }
}

fn decode_error(error: Error) -> MediaError {
    MediaError::Decode(error.to_string())
}

impl MediaSource for StreamingAudio {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn video_frame(&self, _: FrameRequest) -> Result<Arc<VideoFrame>, MediaError> {
        Err(MediaError::NoStream("video"))
    }

    fn audio(&self, start: i64, frames: usize, rate: u32) -> Result<AudioBuffer, MediaError> {
        let channel_count = self.channels;
        if rate == 0 || frames > MAX_AUDIO_BUFFER_BYTES / (4 * channel_count) {
            return Err(MediaError::Unsupported(
                tr("오디오 요청 범위를 지원하지 않습니다.").into(),
            ));
        }
        let mut output = AudioBuffer::silence(rate, channel_count, frames);
        if frames == 0 {
            return Ok(output);
        }
        let native = |frame: i64| {
            let numerator = i128::from(frame) * i128::from(self.clock.rate);
            let divisor = i128::from(rate);
            (
                numerator
                    .div_euclid(divisor)
                    .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64,
                numerator.rem_euclid(divisor) as f32 / rate as f32,
            )
        };
        let first = native(start).0;
        let end = native(start.saturating_add(frames as i64 - 1))
            .0
            .saturating_add(2);
        if end <= 0 {
            return Ok(output);
        }
        let begin = first.max(0);
        let native_frames = usize::try_from(end.saturating_sub(begin))
            .map_err(|_| MediaError::Unsupported(tr("오디오 요청 범위").into()))?;
        if native_frames > MAX_AUDIO_BUFFER_BYTES / (4 * channel_count) {
            return Err(MediaError::Unsupported(
                tr("리샘플링 요청 범위가 너무 큽니다.").into(),
            ));
        }
        let mut input = vec![0.0; native_frames * channel_count];
        let mut state = self
            .state
            .lock()
            .map_err(|error| MediaError::Decode(error.to_string()))?;
        let earliest = state.recent.front().map_or(0, |chunk| chunk.start);
        let latest = state
            .recent
            .back()
            .map_or(0, |chunk| chunk.end(channel_count));
        if begin < earliest || begin > latest.saturating_add(i64::from(self.clock.rate) / 2) {
            self.seek(&mut state, begin)?;
        }
        let mut at = begin;
        while at < end {
            if let Some(chunk) = state
                .recent
                .iter()
                .find(|chunk| (chunk.start..chunk.end(channel_count)).contains(&at))
            {
                let until = end.min(chunk.end(channel_count));
                let length = (until - at) as usize * channel_count;
                let dest = (at - begin) as usize * channel_count;
                let src = (at - chunk.start) as usize * channel_count;
                input[dest..dest + length].copy_from_slice(&chunk.pcm[src..src + length]);
                at = until;
            } else if let Some(chunk) = state.recent.iter().find(|chunk| chunk.start > at) {
                at = chunk.start;
            } else if state.eof {
                break;
            } else {
                self.next(&mut state)?;
            }
        }
        drop(state);
        for frame in 0..frames {
            let (sample, fraction) = native(start.saturating_add(frame as i64));
            if sample < begin {
                continue;
            }
            let offset = (sample - begin) as usize;
            if offset >= native_frames.saturating_sub(1) {
                continue;
            }
            let index = offset * channel_count;
            for (channel, output) in output.channels.iter_mut().enumerate() {
                let a = input[index + channel];
                let b = input[index + channel + channel_count];
                output[frame] = a + (b - a) * fraction;
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_media::{ByteReader, reader::FileReader};
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::Instant,
    };

    struct Meter {
        file: FileReader,
        read: AtomicU64,
        largest: AtomicU64,
    }

    impl ByteReader for Meter {
        fn len(&self) -> u64 {
            self.file.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
            self.read.fetch_add(buf.len() as u64, Ordering::Relaxed);
            self.largest.fetch_max(buf.len() as u64, Ordering::Relaxed);
            self.file.read_at(offset, buf)
        }
    }

    #[test]
    #[ignore = "uses the large MP3 in CHARONOS_STREAM_FIXTURES"]
    fn long_mp3_uses_packet_windows_and_seeks_to_the_correct_audio() {
        let root = PathBuf::from(std::env::var_os("CHARONOS_STREAM_FIXTURES").unwrap());
        let reader = Arc::new(Meter {
            file: FileReader::open(&root.join("long.mp3")).unwrap(),
            read: AtomicU64::new(0),
            largest: AtomicU64::new(0),
        });
        assert!(reader.len() > 32 << 20);
        let time = Instant::now();
        let source = StreamingAudio::open("long.mp3", reader.clone()).unwrap();
        let startup = reader.read.load(Ordering::Relaxed);
        println!(
            "MP3 {} bytes, open {:.1} ms, {startup} encoded bytes read",
            reader.len(),
            time.elapsed().as_secs_f64() * 1000.0
        );
        assert!(
            startup < reader.len() / 16,
            "opened by scanning too much of the file"
        );
        assert!((crate::media::seconds(source.info.duration) - 960.0).abs() < 1.0);
        for (seconds, expected) in [(0_i64, 310.0), (800, 790.0), (410, 530.0), (110, 310.0)] {
            let time = Instant::now();
            let result = source.audio(seconds * 48_000, 4_096, 48_000).unwrap();
            let samples = &result.channels[0];
            let crossings = samples
                .windows(2)
                .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
                .count();
            let frequency = crossings as f64 * 48_000.0 / samples.len() as f64;
            println!(
                "seek {seconds} s: {:.1} ms, {:.0} Hz",
                time.elapsed().as_secs_f64() * 1000.0,
                frequency
            );
            assert!((frequency - expected).abs() < 15.0);
            let lock = source.state.lock().unwrap();
            assert!(lock.recent.len() <= 2);
        }
        assert!(reader.largest.load(Ordering::Relaxed) <= 128 * 1024);
    }
}
