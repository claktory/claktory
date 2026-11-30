//! Sound files in the viewer: their length and waveform
//! (ReadFile.waveform), and a copy every app plays (ReadFile.playable) of
//! those some players can't (Ogg Vorbis and Opus, FLAC, AIFF, CAF, WAVs
//! that aren't 8- or 16-bit PCM): AAC in an M4A where an encoder is here
//! (macOS's own `afconvert`, else ffmpeg on the PATH), else a 16-bit WAV.
//!
//! Decoding is done by a child, `factoryd audio` (`child_main`): symphonia,
//! with Xiph's libopus for Opus, reading the file it's given on its
//! standard input, so it reads only the file the reader opened and checked
//! (a worker's, in its agents' areas), and writing a WAV, when asked, to
//! the file it's given as its standard output. Before it reads a byte it
//! shuts itself in (`shut_in`): no file opened by its path,
//! no program, no network; without factoryd's environment, and on Linux
//! within a memory limit. A sound file could come from anywhere (a pipe, a
//! download), so ffmpeg, whose demuxers read far more kinds of file, never
//! decodes one: it only encodes the child's own WAV. Workers run the same,
//! for files on their computer.
//!
//! Kept as other previews are (`super::FOLDER`), by the original's SHA-256:
//! `<sha>.audio` (what the child said: length, waveform, or why there's
//! none), `<sha>.m4a` or `<sha>.wav` (the copy).

use std::ffi::OsStr;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;
use std::time::Duration;

use factory_protocol::v1;
use serde::{Deserialize, Serialize};

use crate::extensions::viewer;

mod shut_in;

/// The most levels a waveform has.
const LEVELS: usize = 1000;
/// The waveform's moments: 10 ms each, the loudest of those in a level.
const MOMENTS_PER_SECOND: u32 = 100;
/// A copy is made of sound files up to this long.
const LONGEST_COPY_MS: u64 = 3 * 60 * 60 * 1000;
/// `show` makes copies ahead of sound files up to this long.
const AHEAD_MOST_MS: u64 = 30 * 60 * 1000;
/// A WAV copy is at most this big: mono, then at half the rate, to fit.
const WAV_MOST: u64 = 256 << 20;
/// The highest rate of a copy, which AAC takes.
const RATE_MOST: u32 = 48_000;
/// A WAV copy isn't halved below this rate.
const RATE_LEAST: u32 = 16_000;
/// A copy's range, as viewer.rs reads sound files.
const RANGE: u64 = 8 * 1024 * 1024;
/// How long decoding or encoding may take.
const MAKING_MOST: Duration = Duration::from_secs(10 * 60);
/// The most memory the child or ffmpeg may map, on Linux.
#[cfg(target_os = "linux")]
const MEMORY_MOST: libc::rlim_t = 2 << 30;

/// One sound file is decoded at a time; a second ask for the same then
/// finds it kept.
static MAKING: Mutex<()> = Mutex::new(());

/// What the child says, as kept: the length, the rate and channels of the
/// sound, and the waveform in hex; or why there's none (`code`, `error`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Said {
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    rate: u32,
    #[serde(default)]
    channels: u32,
    #[serde(default)]
    levels: String,
    /// "unsupported", "damaged", "silent", "too_long" or "unconfined" (it
    /// couldn't shut itself in, so it read nothing); empty when it was
    /// decoded.
    #[serde(default)]
    code: String,
    #[serde(default)]
    error: String,
}

/// A sound file's length and waveform.
#[derive(Clone, Debug, PartialEq)]
struct Summary {
    duration_ms: u64,
    rate: u32,
    channels: u32,
    /// Up to `LEVELS`, 0 to 255, the loudest 255.
    levels: Vec<u8>,
}

impl Said {
    fn summary(&self) -> Option<Summary> {
        (self.code.is_empty() && self.rate > 0).then(|| Summary {
            duration_ms: self.duration_ms,
            rate: self.rate,
            channels: self.channels,
            levels: crate::encoding::unhex(&self.levels).unwrap_or_default(),
        })
    }
}

// ---- The child: `factoryd audio` ----

/// How the child writes its WAV: mono, and at half the rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Shape {
    mono: bool,
    halve: bool,
}

/// `factoryd audio [--extension EXT] [--wav [--mono] [--halve] [--most-ms N]]`,
/// the sound file on standard input: one JSON line on standard error
/// (`Said`), and with `--wav`, the sound as a 16-bit WAV on standard output
/// (at most 2 channels and 48 kHz), which is a file it can seek in. It
/// shuts itself in first (`shut_in`): one it can't shut in, it doesn't
/// read. `--probe SECRET PORT`: shut in, it tries what a hostile file
/// would, and prints what got through (`shut_in::probe`).
pub fn child_main(args: &[String]) -> ExitCode {
    if let ["--probe", secret, port] = args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        return shut_in::probe(Path::new(secret), port.parse().unwrap_or(0));
    }
    let mut extension = None;
    let mut wav = false;
    let mut shape = Shape::default();
    let mut most_ms = u64::MAX;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--extension" => extension = rest.next().cloned(),
            "--wav" => wav = true,
            "--mono" => shape.mono = true,
            "--halve" => shape.halve = true,
            "--most-ms" => most_ms = rest.next().and_then(|most| most.parse().ok()).unwrap_or(u64::MAX),
            _ => {
                eprintln!("usage: factoryd audio [--extension EXT] [--wav [--mono] [--halve] [--most-ms N]] < SOUND [> WAV]");
                return ExitCode::from(2);
            }
        }
    }
    let streams = || -> std::io::Result<(std::fs::File, Option<std::fs::File>)> {
        let input = shut_in::standard(0)?;
        Ok((input, if wav { Some(shut_in::standard(1)?) } else { None }))
    };
    let decoded = match streams() {
        Err(error) => Err(("damaged", format!("standard input or output: {error}"))),
        Ok((input, output)) => match shut_in::shut_in() {
            Err(why) => Err(("unconfined", why)),
            Ok(()) => decode(input, extension.as_deref(), output.map(|out| (out, shape)), most_ms),
        },
    };
    let said = match decoded {
        Ok(summary) => Said {
            duration_ms: summary.duration_ms,
            rate: summary.rate,
            channels: summary.channels,
            levels: crate::encoding::hex(&summary.levels),
            ..Said::default()
        },
        Err((code, error)) => Said { code: code.to_owned(), error, ..Said::default() },
    };
    eprintln!("{}", serde_json::to_string(&said).unwrap_or_default());
    if said.code.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// symphonia's decoders, and libopus for Opus.
fn codecs() -> &'static symphonia::core::codecs::registry::CodecRegistry {
    static CODECS: std::sync::LazyLock<symphonia::core::codecs::registry::CodecRegistry> = std::sync::LazyLock::new(|| {
        let mut codecs = symphonia::core::codecs::registry::CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut codecs);
        codecs.register_audio_decoder::<symphonia_adapter_libopus::OpusDecoder>();
        codecs
    });
    &CODECS
}

/// A 16-bit WAV being written: its channels and rate, every `factor`
/// frames of the sound averaged into one.
struct Wav {
    out: std::io::BufWriter<std::fs::File>,
    channels: usize,
    rate: u32,
    factor: u32,
    sums: Vec<f32>,
    taken: u32,
    frames: u64,
}

impl Wav {
    fn create(file: std::fs::File, shape: Shape, rate: u32, channels: usize) -> std::io::Result<Wav> {
        let channels = if shape.mono || channels > 2 { 1 } else { channels };
        let factor = rate.div_ceil(RATE_MOST).max(1) * if shape.halve { 2 } else { 1 };
        let mut out = std::io::BufWriter::new(file);
        out.write_all(&[0; 44])?;
        Ok(Wav { out, channels, rate: rate / factor, factor, sums: vec![0.0; channels], taken: 0, frames: 0 })
    }

    /// A frame of the sound, its channels' samples and their mean.
    fn push(&mut self, frame: &[f32], mean: f32) -> std::io::Result<()> {
        if self.channels == 1 {
            self.sums[0] += mean;
        } else {
            for (sum, sample) in self.sums.iter_mut().zip(frame) {
                *sum += sample;
            }
        }
        self.taken += 1;
        if self.taken < self.factor {
            return Ok(());
        }
        for sum in &mut self.sums {
            let sample = (*sum / self.taken as f32).clamp(-1.0, 1.0);
            self.out.write_all(&((sample * f32::from(i16::MAX)).round() as i16).to_le_bytes())?;
            *sum = 0.0;
        }
        self.taken = 0;
        self.frames += 1;
        Ok(())
    }

    /// Writes its header, now that its length is known.
    fn finish(mut self) -> std::io::Result<()> {
        let header = wav_header(self.channels as u16, self.rate, self.frames).ok_or_else(|| std::io::Error::other("over 4 GB"))?;
        self.out.flush()?;
        let mut file = self.out.into_inner().map_err(|error| error.into_error())?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header)?;
        file.sync_all()
    }
}

/// The 44 bytes a 16-bit PCM WAV of `frames` frames starts with; None past
/// 4 GB.
fn wav_header(channels: u16, rate: u32, frames: u64) -> Option<Vec<u8>> {
    let block = u32::from(channels) * 2;
    let data = u32::try_from(frames.checked_mul(u64::from(block))?).ok().filter(|data| *data <= u32::MAX - 36)?;
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&channels.to_le_bytes());
    header.extend_from_slice(&rate.to_le_bytes());
    header.extend_from_slice(&(rate * block).to_le_bytes());
    header.extend_from_slice(&(block as u16).to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data.to_le_bytes());
    Some(header)
}

/// Whether the WAV the child wrote at `path` starts with exactly the
/// header a WAV of `summary`'s sound in `shape` has, for its length: the
/// encoder, or a device's player, then parses nothing the child chose but
/// its samples.
fn canonical(path: &Path, summary: &Summary, shape: Shape) -> bool {
    let channels: u16 = if shape.mono || summary.channels > 2 { 1 } else { summary.channels.max(1) as u16 };
    let rate = summary.rate / (summary.rate.div_ceil(RATE_MOST).max(1) * if shape.halve { 2 } else { 1 });
    let block = u64::from(channels) * 2;
    let mut start = [0u8; 44];
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let Ok(length) = file.metadata().map(|metadata| metadata.len()) else { return false };
    if length < 44 || (length - 44) % block != 0 || file.read_exact(&mut start).is_err() {
        return false;
    }
    wav_header(channels, rate, (length - 44) / block).is_some_and(|header| header == start)
}

/// Decodes the sound file `input` (its name's `extension` a hint): its
/// length and waveform, and with `wav`, the sound written to that file as
/// a WAV of that shape; refused past `most_ms`. Or the code and words of
/// why not.
fn decode(
    input: std::fs::File,
    extension: Option<&str>,
    mut wav: Option<(std::fs::File, Shape)>,
    most_ms: u64,
) -> Result<Summary, (&'static str, String)> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;

    let kind = |error: &Error| if matches!(error, Error::Unsupported(_)) { "unsupported" } else { "damaged" };
    let stream = MediaSourceStream::new(Box::new(input), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if let Some(extension) = extension {
        hint.with_extension(extension);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
        .map_err(|error| (kind(&error), format!("probe: {error}")))?;
    let track = format.default_track(TrackType::Audio).ok_or(("silent", "no audio track".to_owned()))?;
    let track_id = track.id;
    let params = track.codec_params.as_ref().and_then(|params| params.audio()).ok_or(("silent", "no audio parameters".to_owned()))?.clone();
    let mut decoder =
        codecs().make_audio_decoder(&params, &AudioDecoderOptions::default()).map_err(|error| (kind(&error), format!("codec: {error}")))?;

    let failed = |error: std::io::Error| ("damaged", format!("write: {error}"));
    let (mut rate, mut channels) = (0u32, 0usize);
    let mut frames: u64 = 0;
    let mut out: Option<Wav> = None;
    // The waveform: each moment's loudness (RMS), from the channels' mean.
    let mut moments: Vec<f32> = Vec::new();
    let (mut squares, mut counted, mut per_moment) = (0f32, 0u32, 0u32);
    let mut interleaved: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // Cut short (still being written): what came before.
            Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(("damaged", format!("read: {error}"))),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // One bad packet loses a moment of sound, not the file.
            Err(Error::DecodeError(_)) => continue,
            Err(error) => return Err(("damaged", format!("decode: {error}"))),
        };
        let spec = decoded.spec();
        if rate == 0 {
            (rate, channels) = (spec.rate(), spec.channels().count().max(1));
            if rate == 0 {
                return Err(("damaged", "a rate of 0".to_owned()));
            }
            per_moment = (rate / MOMENTS_PER_SECOND).max(1);
            if let Some((file, shape)) = wav.take() {
                out = Some(Wav::create(file, shape, rate, channels).map_err(failed)?);
            }
        } else if rate != spec.rate() || channels != spec.channels().count().max(1) {
            return Err(("damaged", "its rate or channels change partway".to_owned()));
        }
        decoded.copy_to_vec_interleaved(&mut interleaved);
        for frame in interleaved.chunks_exact(channels) {
            let mean = frame.iter().sum::<f32>() / channels as f32;
            squares += mean * mean;
            counted += 1;
            if counted == per_moment {
                moments.push((squares / counted as f32).sqrt());
                (squares, counted) = (0.0, 0);
            }
            if let Some(out) = &mut out {
                out.push(frame, mean).map_err(failed)?;
            }
        }
        frames += (interleaved.len() / channels) as u64;
        if frames.saturating_mul(1000) / u64::from(rate) > most_ms {
            return Err(("too_long", format!("over {most_ms} ms")));
        }
    }
    if rate == 0 || frames == 0 {
        return Err(("silent", "no sound".to_owned()));
    }
    if counted > 0 {
        moments.push((squares / counted as f32).sqrt());
    }
    if let Some(out) = out {
        out.finish().map_err(failed)?;
    }
    Ok(Summary { duration_ms: frames * 1000 / u64::from(rate), rate, channels: channels as u32, levels: levels(&moments) })
}

/// The waveform of moments' loudness: up to `LEVELS` levels, each the
/// loudest moment of an equal slice, the loudest of all 255; all 0 when
/// there's next to no sound.
fn levels(moments: &[f32]) -> Vec<u8> {
    let count = moments.len().min(LEVELS);
    let slices: Vec<f32> = (0..count)
        .map(|slice| {
            let (from, to) = (slice * moments.len() / count, ((slice + 1) * moments.len() / count).max(slice * moments.len() / count + 1));
            moments[from..to].iter().copied().fold(0.0, f32::max)
        })
        .collect();
    let loudest = slices.iter().copied().fold(0.0, f32::max);
    if loudest < 1e-4 {
        return vec![0; count];
    }
    slices.iter().map(|level| (level / loudest * 255.0).round().clamp(0.0, 255.0) as u8).collect()
}

// ---- The reader's side ----

/// A sound file being read, here or by a worker: how to open it, and what
/// the read found.
pub(crate) struct Source<'a> {
    /// Opens it again, from its start: the file the reader opened and
    /// checked, for a worker.
    pub open: &'a dyn Fn() -> std::io::Result<std::fs::File>,
    /// Its path, as the answer has it.
    pub path: &'a str,
    /// The whole file's SHA-256, as read.
    pub sha: &'a str,
    pub mime: &'a str,
    pub size: u64,
    pub modified_ms: i64,
    /// Its first bytes.
    pub start: &'a [u8],
    /// Its SHA-256 now, to keep only what was made of the version read.
    pub sha_now: &'a dyn Fn() -> Option<String>,
}

/// What a read asked of a sound file.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ask {
    pub playable: bool,
    pub waveform: bool,
    pub offset: u64,
    pub max_bytes: u64,
}

impl Ask {
    pub(crate) fn of(request: &v1::ReadFile) -> Ask {
        Ask { playable: request.playable, waveform: request.waveform, offset: request.offset, max_bytes: request.max_bytes }
    }
}

/// ReadFile of a sound file with `playable` or `waveform`, here.
pub(super) fn read(data: &Path, request: &v1::ReadFile, start: &v1::FileContent) -> v1::FileContent {
    let path = PathBuf::from(&start.path);
    let source = Source {
        open: &|| std::fs::File::open(&path),
        path: &start.path,
        sha: &start.sha256,
        mime: &start.mime,
        size: start.size,
        modified_ms: start.modified_ms,
        start: &start.data,
        sha_now: &|| viewer::whole_sha256(&path).ok(),
    };
    answer(data, Ask::of(request), &source, &|| viewer::read_requested(request))
}

/// The answer to a read of a sound file that asked for `ask`: its copy
/// when one is asked for and needed (or the original marked
/// FILE_PREVIEW_UNAVAILABLE when none can be made), else `original`; with
/// its length, and the waveform when asked.
pub(crate) fn answer(data: &Path, ask: Ask, source: &Source, original: &dyn Fn() -> v1::FileContent) -> v1::FileContent {
    if source.sha.is_empty() || !(ask.playable || ask.waveform) {
        return original();
    }
    let summary = summary(data, source);
    let mut content = if ask.playable && !plays_everywhere(source.mime, source.start) {
        match copy(data, source, summary.as_ref()).and_then(|(file, mime)| Some((range(&file, ask)?, mime, file))) {
            Some(((bytes, size), mime, file)) => {
                super::touch(&file);
                let offset = ask.offset.min(size);
                v1::FileContent {
                    path: source.path.to_owned(),
                    mime: mime.to_owned(),
                    size,
                    truncated: offset > 0 || offset + (bytes.len() as u64) < size,
                    data: bytes,
                    modified_ms: source.modified_ms,
                    sha256: source.sha.to_owned(),
                    offset,
                    preview: v1::FilePreview::Made.into(),
                    original_size: source.size,
                    ..v1::FileContent::default()
                }
            }
            None => {
                let mut content = original();
                if content.error.is_empty() {
                    content.preview = v1::FilePreview::Unavailable.into();
                }
                content
            }
        }
    } else {
        original()
    };
    if content.error.is_empty()
        && let Some(summary) = summary
    {
        content.duration_ms = summary.duration_ms;
        if ask.waveform {
            content.waveform = summary.levels;
        }
    }
    content
}

/// The file's length and waveform added to an answer that it's unchanged,
/// when the read asked for the waveform.
pub(crate) fn add_waveform(data: &Path, source: &Source, content: &mut v1::FileContent) {
    if let Some(summary) = summary(data, source) {
        content.duration_ms = summary.duration_ms;
        content.waveform = summary.levels;
    }
}

/// An agent showed a sound file: its waveform, and its copy when it needs
/// one and isn't long, made now.
pub(super) fn ahead(data: &Path, path: &Path, start: &v1::FileContent, sha: &str) {
    let path_text = path.display().to_string();
    let source = Source {
        open: &|| std::fs::File::open(path),
        path: &path_text,
        sha,
        mime: &start.mime,
        size: start.size,
        modified_ms: start.modified_ms,
        start: &start.data,
        sha_now: &|| viewer::whole_sha256(path).ok(),
    };
    let summary = summary(data, &source);
    if !plays_everywhere(source.mime, source.start) && summary.as_ref().is_some_and(|summary| summary.duration_ms <= AHEAD_MOST_MS) {
        copy(data, &source, summary.as_ref());
    }
}

/// Whether every app's player plays it as it is: MP3, AAC (ADTS, or in an
/// M4A), and WAVs of 8- or 16-bit PCM in one or two channels.
fn plays_everywhere(mime: &str, start: &[u8]) -> bool {
    match mime {
        "audio/mpeg" | "audio/aac" | "audio/mp4" => true,
        "audio/wav" => {
            let word = |at: usize| start.get(at..at + 2).map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]));
            start.get(..4) == Some(b"RIFF")
                && start.get(12..16) == Some(b"fmt ")
                && word(20) == Some(1)
                && matches!(word(22), Some(1 | 2))
                && matches!(word(34), Some(8 | 16))
        }
        _ => false,
    }
}

fn making() -> std::sync::MutexGuard<'static, ()> {
    MAKING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The kept answer of the child about version `sha`, if it's kept.
fn kept_said(file: &Path) -> Option<Said> {
    let said: Said = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    super::touch(file);
    Some(said)
}

/// Keeps what the child said, written whole before it shows, then holds
/// the folder to its budget.
fn keep_said(folder: &Path, file: &Path, said: &Said) {
    let partial = file.with_extension("partial");
    if std::fs::write(&partial, serde_json::to_vec(said).unwrap_or_default()).and_then(|()| std::fs::rename(&partial, file)).is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    super::trim(folder, super::BUDGET);
}

/// The sound file's length and waveform, made now if they aren't kept;
/// None when it can't be decoded here.
fn summary(data: &Path, source: &Source) -> Option<Summary> {
    let folder = data.join(super::FOLDER);
    let file = folder.join(format!("{}.audio", source.sha));
    if let Some(said) = kept_said(&file) {
        return said.summary();
    }
    let _making = making();
    if let Some(said) = kept_said(&file) {
        return said.summary();
    }
    std::fs::create_dir_all(&folder).ok()?;
    match child(source, None) {
        Ok(said) => {
            if !said.code.is_empty() {
                tracing::info!("no waveform of {}: {} ({})", source.path, said.code, said.error);
            }
            // What it said of the version read (decoded, or not), kept; not
            // that this computer couldn't shut it in, which may change.
            if said.code != "unconfined" && (source.sha_now)().as_deref() == Some(source.sha) {
                keep_said(&folder, &file, &said);
            }
            said.summary()
        }
        Err(why) => {
            tracing::info!("no waveform of {}: {why}", source.path);
            None
        }
    }
}

/// Runs the child on the sound file, with `--wav` when `wav` says where it
/// goes, in what shape and up to how long; what it said. Err when it
/// couldn't be run to its end.
fn child(source: &Source, wav: Option<(&Path, Shape, u64)>) -> Result<Said, String> {
    let program = program().ok_or("factoryd isn't where it was started from")?;
    let mut command = Command::new(program);
    command.arg("audio");
    if let Some(extension) = Path::new(source.path).extension().and_then(OsStr::to_str) {
        command.args(["--extension", extension]);
    }
    let output = match wav {
        Some((path, shape, most_ms)) => {
            command.args(["--wav", "--most-ms", &most_ms.to_string()]);
            if shape.mono {
                command.arg("--mono");
            }
            if shape.halve {
                command.arg("--halve");
            }
            Some(std::fs::File::create(path).map_err(|error| error.to_string())?)
        }
        None => None,
    };
    limit_memory(&mut command);
    let input = (source.open)().map_err(|error| error.to_string())?;
    let ran = super::run_into(&mut command, input, output, MAKING_MOST)?;
    let said = ran.said.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or_default();
    serde_json::from_str::<Said>(said).map_err(|_| format!("{}: {}", ran.status, ran.said.trim()))
}

/// Where factoryd is, to run as the child: this program; a test's, the
/// factoryd cargo built beside its folder.
fn program() -> Option<PathBuf> {
    let running = crate::update::running_exe()?;
    let name = crate::home::program("factoryd");
    if running.file_name().is_some_and(|file| file == name.as_str()) {
        return Some(running);
    }
    let built = running.parent()?.parent()?.join(&name);
    built.is_file().then_some(built)
}

/// The child and ffmpeg map at most `MEMORY_MOST`, on Linux: a damaged
/// file can't make it take the computer's memory.
fn limit_memory(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: only setrlimit, async-signal-safe, between fork and exec.
        unsafe {
            command.pre_exec(|| {
                let most = libc::rlimit { rlim_cur: MEMORY_MOST, rlim_max: MEMORY_MOST };
                if libc::setrlimit(libc::RLIMIT_AS, &most) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

/// A program on the PATH.
fn on_path(name: &str) -> Option<PathBuf> {
    let name = crate::home::program(name);
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|folder| folder.join(&name))
        .find(|path| path.is_file())
}

/// What makes AAC here.
#[derive(Clone, Debug, PartialEq)]
enum Encoder {
    /// macOS's own.
    #[cfg(target_os = "macos")]
    Afconvert(PathBuf),
    Ffmpeg(PathBuf),
}

fn encoder() -> Option<Encoder> {
    #[cfg(target_os = "macos")]
    if Path::new("/usr/bin/afconvert").is_file() {
        return Some(Encoder::Afconvert(PathBuf::from("/usr/bin/afconvert")));
    }
    on_path("ffmpeg").map(Encoder::Ffmpeg)
}

/// The shape a WAV copy of `summary`'s sound fits `WAV_MOST` in, if any.
fn wav_shape(summary: &Summary) -> Option<Shape> {
    let rate = summary.rate / summary.rate.div_ceil(RATE_MOST).max(1);
    let channels = u64::from(if summary.channels > 2 { 1 } else { summary.channels.max(1) });
    let bytes = |shape: Shape| {
        let rate = u64::from(if shape.halve { rate / 2 } else { rate });
        let channels = if shape.mono { 1 } else { channels };
        summary.duration_ms * rate * channels * 2 / 1000
    };
    [Shape::default(), Shape { mono: true, halve: false }, Shape { mono: true, halve: true }]
        .into_iter()
        .filter(|shape| !shape.halve || rate / 2 >= RATE_LEAST)
        .find(|shape| bytes(*shape) <= WAV_MOST)
}

/// The kept copy of the sound file, made now if it isn't kept: where it
/// is and its type. None when none can be made here.
fn copy(data: &Path, source: &Source, summary: Option<&Summary>) -> Option<(PathBuf, &'static str)> {
    let summary = summary?;
    if summary.duration_ms > LONGEST_COPY_MS {
        return None;
    }
    let folder = data.join(super::FOLDER);
    let kept = [(folder.join(format!("{}.m4a", source.sha)), "audio/mp4"), (folder.join(format!("{}.wav", source.sha)), "audio/wav")];
    let found = || kept.iter().find(|(file, _)| file.is_file()).cloned();
    if let Some(found) = found() {
        return Some(found);
    }
    let _making = making();
    if let Some(found) = found() {
        return Some(found);
    }
    let encoder = encoder();
    // Encoded, the WAV is only a step on the way; kept, it has to fit.
    let shape = match encoder {
        Some(_) => Shape::default(),
        None => wav_shape(summary)?,
    };
    let job = super::Job::new(&folder).ok()?;
    let wav = job.file("copy.wav");
    match child(source, Some((&wav, shape, LONGEST_COPY_MS))) {
        Ok(said) if said.code.is_empty() && canonical(&wav, summary, shape) => {}
        Ok(said) if said.code.is_empty() => {
            tracing::warn!("no copy of {} that plays everywhere: the decoder wrote a WAV that isn't the one asked for", source.path);
            return None;
        }
        Ok(said) => {
            tracing::info!("no copy of {} that plays everywhere: {} ({})", source.path, said.code, said.error);
            return None;
        }
        Err(why) => {
            tracing::info!("no copy of {} that plays everywhere: {why}", source.path);
            return None;
        }
    }
    let (made, at, mime) = match encoder.and_then(|encoder| encode(&encoder, &wav, &job, summary.channels)) {
        Some(m4a) => (m4a, &kept[0].0, kept[0].1),
        None if encoder_free_fits(summary, shape) => (wav, &kept[1].0, kept[1].1),
        None => return None,
    };
    // Kept only as the version read.
    if (source.sha_now)().as_deref() != Some(source.sha) {
        return None;
    }
    let partial = at.with_extension("partial");
    if std::fs::rename(&made, &partial).and_then(|()| std::fs::rename(&partial, at)).is_err() {
        let _ = std::fs::remove_file(&partial);
        return None;
    }
    drop(job);
    super::trim(&folder, super::BUDGET);
    at.is_file().then(|| (at.clone(), mime))
}

/// Whether the WAV made in `shape` (for an encoder that then failed) may be
/// kept as the copy.
fn encoder_free_fits(summary: &Summary, shape: Shape) -> bool {
    wav_shape(summary).is_some_and(|fits| fits == shape)
}

/// `wav` encoded as AAC in an M4A, in the job's folder; None when the
/// encoder failed.
fn encode(encoder: &Encoder, wav: &Path, job: &super::Job, channels: u32) -> Option<PathBuf> {
    let m4a = job.file("copy.m4a");
    let bitrate: u32 = if channels == 1 { 64_000 } else { 128_000 };
    let mut command = match encoder {
        #[cfg(target_os = "macos")]
        Encoder::Afconvert(afconvert) => {
            let mut command = Command::new(afconvert);
            command.args(["-f", "m4af", "-d", "aac", "-b", &bitrate.to_string()]).arg(wav).arg(&m4a);
            command
        }
        Encoder::Ffmpeg(ffmpeg) => {
            let mut command = Command::new(ffmpeg);
            command
                .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-protocol_whitelist", "file", "-f", "wav", "-i"])
                .arg(wav)
                .args(["-c:a", "aac", "-b:a", &bitrate.to_string(), "-movflags", "+faststart", "-f", "mp4"])
                .arg(&m4a);
            limit_memory(&mut command);
            command
        }
    };
    match super::run(&mut command, MAKING_MOST) {
        Ok(ran) if ran.status.success() && m4a.is_file() => Some(m4a),
        Ok(ran) => {
            tracing::info!("couldn't encode AAC: {}: {}", ran.status, ran.said.trim());
            None
        }
        Err(why) => {
            tracing::info!("couldn't encode AAC: {why}");
            None
        }
    }
}

/// Up to a range of the copy kept at `file` from the read's offset, and
/// its whole size.
fn range(file: &Path, ask: Ask) -> Option<(Vec<u8>, u64)> {
    let mut open = std::fs::File::open(file).ok()?;
    let size = open.metadata().ok()?.len();
    open.seek(SeekFrom::Start(ask.offset.min(size))).ok()?;
    let take = if ask.max_bytes == 0 { RANGE } else { ask.max_bytes.min(RANGE) };
    let mut data = Vec::new();
    open.take(take).read_to_end(&mut data).ok()?;
    Some((data, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV of a 440 Hz tone, 16-bit PCM, loud in its second half only.
    fn tone(rate: u32, channels: u16, seconds: f32) -> Vec<u8> {
        let frames = (rate as f32 * seconds) as u32;
        let data = frames * u32::from(channels) * 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        bytes.extend_from_slice(&(channels * 2).to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        for frame in 0..frames {
            let loud = if frame < frames / 2 { 1_000.0 } else { 16_000.0 };
            let sample = ((frame as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * loud) as i16;
            for _ in 0..channels {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
        }
        bytes
    }

    /// A folder of a test's own, gone with it.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("claktory-audio-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("dir");
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_sound_file_is_decoded_to_its_length_waveform_and_a_wav() {
        let dir = Dir::new("decoded");
        let path = dir.0.join("tone.wav");
        std::fs::write(&path, tone(96_000, 2, 2.0)).expect("write");
        let wav = dir.0.join("out.wav");
        let open = || std::fs::File::open(&path).expect("open");
        let create = || std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&wav).expect("create");
        let summary = decode(open(), Some("wav"), Some((create(), Shape::default())), u64::MAX).expect("decoded");
        assert_eq!((summary.duration_ms, summary.rate, summary.channels), (2000, 96_000, 2));
        assert_eq!(summary.levels.len(), 200, "a level a moment, when there are fewer than 1000");
        let (quiet, loud) = summary.levels.split_at(100);
        assert!(quiet.iter().all(|level| *level < 30) && loud.iter().all(|level| *level > 200), "{:?}", summary.levels);
        assert_eq!(summary.levels.iter().max(), Some(&255));

        // At most 48 kHz: 96 kHz is halved.
        let written = std::fs::read(&wav).expect("wav");
        assert_eq!(&written[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(written[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u16::from_le_bytes(written[22..24].try_into().unwrap()), 2);
        assert_eq!(written.len(), 44 + 2 * 48_000 * 2 * 2);
        let again = decode(std::fs::File::open(&wav).expect("open"), Some("wav"), None, u64::MAX).expect("its WAV decodes");
        assert_eq!((again.duration_ms, again.rate), (2000, 48_000));

        // Mono at half the rate.
        decode(open(), Some("wav"), Some((create(), Shape { mono: true, halve: true })), u64::MAX).expect("decoded");
        let written = std::fs::read(&wav).expect("wav");
        assert_eq!((u32::from_le_bytes(written[24..28].try_into().unwrap()), written.len()), (24_000, 44 + 2 * 24_000 * 2));

        // The encoder reads only a WAV whose header is the one this shape gives.
        let halved = Shape { mono: true, halve: true };
        assert!(canonical(&wav, &summary, halved));
        assert!(!canonical(&wav, &summary, Shape::default()), "another shape");
        let mut crafted = written.clone();
        crafted[16..20].copy_from_slice(&40u32.to_le_bytes());
        std::fs::write(&wav, &crafted).expect("write");
        assert!(!canonical(&wav, &summary, halved), "a crafted header");
        std::fs::write(&wav, &written[..written.len() - 1]).expect("write");
        assert!(!canonical(&wav, &summary, halved), "a part frame");

        assert_eq!(decode(open(), Some("wav"), None, 1000).expect_err("too long").0, "too_long");
        std::fs::write(&path, b"not a sound at all, just words").expect("write");
        assert_eq!(decode(open(), Some("mp3"), None, u64::MAX).expect_err("not sound").0, "unsupported");
        std::fs::write(&path, tone(8000, 1, 0.0)).expect("write");
        assert_eq!(decode(open(), Some("wav"), None, u64::MAX).expect_err("empty").0, "silent");
    }

    /// An Ogg Opus voice note decodes through libopus.
    #[test]
    fn an_opus_voice_note_decodes() {
        let dir = Dir::new("opus");
        let path = dir.0.join("voice.ogg");
        std::fs::write(&path, include_bytes!("../../tests/fixtures/sound/tone.opus")).expect("write");
        let summary = decode(std::fs::File::open(&path).expect("open"), Some("ogg"), None, u64::MAX).expect("decoded");
        assert_eq!((summary.duration_ms, summary.rate, summary.channels, summary.levels.len()), (1000, 48_000, 1, 100));
    }

    #[test]
    fn a_waveform_has_up_to_1000_levels_the_loudest_255() {
        let moments: Vec<f32> = (0..2500).map(|at| at as f32 / 2500.0).collect();
        let levels = levels(&moments);
        assert_eq!(levels.len(), 1000);
        assert_eq!((levels[0], levels[999]), (0, 255));
        assert!(levels.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(super::levels(&[0.0; 30]), vec![0; 30], "silence is flat");
        assert!(super::levels(&[]).is_empty());
    }

    #[test]
    fn only_what_every_player_plays_comes_as_it_is() {
        let wav = tone(44_100, 2, 0.01);
        assert!(plays_everywhere("audio/wav", &wav));
        let mut float = wav.clone();
        float[20] = 3;
        assert!(!plays_everywhere("audio/wav", &float), "32-bit float");
        let mut many = wav.clone();
        many[22] = 6;
        assert!(!plays_everywhere("audio/wav", &many), "5.1");
        assert!(plays_everywhere("audio/mpeg", b"") && plays_everywhere("audio/mp4", b"") && plays_everywhere("audio/aac", b""));
        for mime in ["audio/ogg", "audio/flac", "audio/aiff", "audio/x-caf"] {
            assert!(!plays_everywhere(mime, b""), "{mime}");
        }
    }

    #[test]
    fn a_wav_copy_fits_its_budget_mono_then_at_half_the_rate() {
        let summary = |minutes: u64, rate: u32, channels: u32| Summary { duration_ms: minutes * 60_000, rate, channels, levels: Vec::new() };
        assert_eq!(wav_shape(&summary(10, 44_100, 2)), Some(Shape::default()));
        assert_eq!(wav_shape(&summary(40, 44_100, 2)), Some(Shape { mono: true, halve: false }));
        assert_eq!(wav_shape(&summary(80, 44_100, 2)), Some(Shape { mono: true, halve: true }));
        assert_eq!(wav_shape(&summary(200, 44_100, 2)), None);
        assert_eq!(wav_shape(&summary(80, 16_000, 1)), Some(Shape::default()), "already small");
        assert_eq!(wav_shape(&summary(200, 22_050, 1)), None, "never below 16 kHz");
    }
}
