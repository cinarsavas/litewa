//! In-app video player (status videos and chat videos).
//! Video: mp4 demux → OpenH264 → RGBA frames. Audio: Symphonia (AAC in MP4) → cpal.
//! Everything else (HEVC, AV1, VP9, MKV, WebM, AVI…) is decoded by Windows, see mf.rs.
//! The audio cursor is the clock when there's sound; otherwise wall time.

use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    pub seq: u64,
}

/// Files that are videos, by their ending.
pub const VIDEOS: [&str; 19] = ["mp4", "m4v", "mov", "3gp", "3g2", "mkv", "webm", "avi", "wmv", "asf", "mpg", "mpeg", "m2v", "ts", "mts", "m2ts", "vob", "qt", "divx"];
/// Files that are sounds.
pub const SOUNDS: [&str; 13] = ["mp3", "m4a", "aac", "ogg", "opus", "oga", "wav", "flac", "wma", "amr", "aif", "aiff", "mka"];

pub fn ends_in(path: &std::path::Path, kinds: &[&str]) -> bool {
    path.extension().is_some_and(|e| kinds.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// Sounds to leave to Windows if it can: all in videos and AAC. Our own AAC reader doesn't know the
/// high-efficiency kinds (HE-AAC, as in TikTok's videos): it reads half of the sound and it plays
/// twice as fast. It can also take other files for a broken MP3.
pub fn foreign(path: &std::path::Path) -> bool {
    ends_in(path, &VIDEOS) || ends_in(path, &["m4a", "aac", "wma", "amr", "mka"])
}

/// Where picture and sound of an MP4 begin, in seconds of their tracks: encoders put a run-up in
/// front, and the file says how much of it to leave out.
pub fn begins(path: &std::path::Path) -> (f64, f64) {
    let Ok(f) = std::fs::File::open(path) else { return (0.0, 0.0) };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if !ends_in(path, &["mp4", "m4v", "mov", "3gp", "3g2", "qt", "m4a"]) {
        return (0.0, 0.0);
    }
    let Ok(r) = mp4::Mp4Reader::read_header(std::io::BufReader::new(f), len) else { return (0.0, 0.0) };
    let of = |sound: bool| {
        r.tracks()
            .values()
            .find(|t| &t.trak.mdia.hdlr.handler_type.value == if sound { b"soun" } else { b"vide" })
            .and_then(|t| {
                let e = t.trak.edts.as_ref()?.elst.as_ref()?.entries.iter().find(|e| e.media_time != u32::MAX as u64 && e.media_time != u64::MAX)?;
                Some(e.media_time as f64 / t.timescale().max(1) as f64)
            })
            .filter(|s| (0.0..2.0).contains(s))
            .unwrap_or(0.0)
    };
    (of(false), of(true))
}

/// Longer ones than this are left to the system's player (their sound is kept in memory).
const LONGEST: f64 = 25.0 * 60.0;

type Mp4 = mp4::Mp4Reader<std::io::BufReader<std::fs::File>>;

/// A video LiteWA's own decoder plays: H.264 with the usual colours, in an MP4.
struct Own {
    reader: Mp4,
    track: u32,
    turn: u8,
    secs: f64,
    /// upright
    size: (usize, usize),
}

fn own(path: &std::path::Path) -> Result<Own> {
    let f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let reader = mp4::Mp4Reader::read_header(std::io::BufReader::new(f), len).map_err(|e| anyhow!("not a playable mp4: {e}"))?;
    let secs = reader.duration().as_secs_f64();
    let t = reader.tracks().values().find(|t| matches!(t.media_type(), Ok(mp4::MediaType::H264))).ok_or_else(|| anyhow!("this video isn't H.264"))?;
    // 10-bit and 4:2:2 are beyond OpenH264
    let profile = t.sequence_parameter_set().ok().and_then(|s| s.get(1).copied()).unwrap_or(0);
    if !matches!(profile, 66 | 77 | 88 | 100) {
        return Err(anyhow!("this kind of H.264 isn't common"));
    }
    let (track, turn, w, h) = (t.track_id(), rotation(t.trak.tkhd.matrix.a, t.trak.tkhd.matrix.b), t.width() as usize, t.height() as usize);
    Ok(Own { reader, track, turn, secs, size: if turn % 2 == 1 { (h, w) } else { (w, h) } })
}

/// Can every phone play this as it is? (WhatsApp wants H.264 and AAC in an MP4.)
pub fn phone_ready(path: &std::path::Path) -> bool {
    let Ok(o) = own(path) else { return false };
    let mut head = [0u8; 12];
    let brand = std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok();
    brand && &head[4..8] == b"ftyp" && &head[8..12] != b"qt  " && o.reader.tracks().values().all(|t| !matches!(t.track_type(), Ok(mp4::TrackType::Audio)) || matches!(t.media_type(), Ok(mp4::MediaType::AAC)))
}

struct Clock {
    /// microseconds of media time, written by the audio callback (or the wall-clock thread)
    pos_us: AtomicU64,
    paused: AtomicBool,
    stop: AtomicBool,
    audio_ok: AtomicBool,
    started: AtomicBool,
    muted: AtomicBool,
}

pub struct VideoPlayer {
    pub path: PathBuf,
    pub duration: f64,
    pub size: (usize, usize),
    frame: Arc<Mutex<Option<Frame>>>,
    clock: Arc<Clock>,
    done: Arc<AtomicBool>,
}

impl VideoPlayer {
    /// Open `path` and start playing from `start` seconds.
    pub fn open(path: PathBuf, start: f64, repaint: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let (source, duration, size) = match own(&path) {
            Ok(o) => {
                let (d, z) = (o.secs, o.size);
                (Some(o), d, z)
            }
            Err(_) => {
                let i = crate::mf::info(&path)?;
                if i.secs > LONGEST {
                    return Err(anyhow!("this video is very long"));
                }
                (None, i.secs, (i.w, i.h))
            }
        };
        // always try: some phones write audio boxes the mp4 parser can't classify, symphonia still plays them
        let has_audio = true;

        let clock = Arc::new(Clock {
            pos_us: AtomicU64::new((start * 1e6) as u64),
            paused: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            audio_ok: AtomicBool::new(false),
            started: AtomicBool::new(false),
            muted: AtomicBool::new(false),
        });
        let frame = Arc::new(Mutex::new(None));
        let done = Arc::new(AtomicBool::new(false));

        // audio (also the clock); falls back to wall time if there's no sound or no speaker
        {
            let (clock, path, repaint) = (clock.clone(), path.clone(), repaint.clone());
            std::thread::Builder::new().name("video-audio".into()).spawn(move || {
                let ok = has_audio
                    && match audio_thread(&path, start, &clock) {
                        Ok(()) => true,
                        Err(e) => {
                            log::warn!("video has no sound: {e:#}");
                            false
                        }
                    };
                if !ok {
                    wall_clock(&clock, start, &repaint);
                }
            })?;
        }
        {
            let (clock, frame, done, repaint, path) = (clock.clone(), frame.clone(), done.clone(), repaint.clone(), path.clone());
            std::thread::Builder::new().name("video-decode".into()).spawn(move || {
                if let Err(e) = video_thread(source, &path, start, &clock, &frame, &repaint) {
                    log::warn!("video: {e:#}");
                }
                done.store(true, Ordering::Relaxed);
                repaint();
            })?;
        }
        Ok(Self { path, duration, size, frame, clock, done })
    }

    pub fn position(&self) -> f64 {
        self.clock.pos_us.load(Ordering::Relaxed) as f64 / 1e6
    }
    pub fn is_paused(&self) -> bool {
        self.clock.paused.load(Ordering::Relaxed)
    }
    pub fn set_muted(&self, m: bool) {
        self.clock.muted.store(m, Ordering::Relaxed);
    }
    pub fn toggle_pause(&self) {
        self.clock.paused.fetch_xor(true, Ordering::Relaxed);
    }
    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed) && self.position() >= self.duration - 0.15
    }
    /// Take the newest decoded frame if it's newer than `seen`.
    pub fn take_frame(&self, seen: u64) -> Option<Frame> {
        let mut g = self.frame.lock();
        if g.as_ref().is_some_and(|f| f.seq > seen) { g.take() } else { None }
    }
}

/// Plays a sound in full quality (stickers; voice messages have their own player with speeds).
pub struct SoundPlayer {
    pub id: String,
    secs: f64,
    clock: Arc<Clock>,
}

impl SoundPlayer {
    /// `pcm`: stereo at 48 kHz.
    pub fn start(id: String, pcm: Vec<f32>) -> Result<Self> {
        let clock = Arc::new(Clock { pos_us: AtomicU64::new(0), paused: AtomicBool::new(false), stop: AtomicBool::new(false), audio_ok: AtomicBool::new(false), started: AtomicBool::new(false), muted: AtomicBool::new(false) });
        let secs = pcm.len() as f64 / 2.0 / 48_000.0;
        let c = clock.clone();
        std::thread::Builder::new().name("sticker-sound".into()).spawn(move || {
            if let Err(e) = play_pcm(pcm, 48_000.0, 0.0, &c) {
                log::warn!("sticker sound: {e:#}");
                c.pos_us.store(u64::MAX / 2, Ordering::Relaxed); // over before it began
            }
        })?;
        Ok(Self { id, secs, clock })
    }
    pub fn position(&self) -> f64 {
        (self.clock.pos_us.load(Ordering::Relaxed) as f64 / 1e6).min(self.secs)
    }
    pub fn finished(&self) -> bool {
        self.clock.pos_us.load(Ordering::Relaxed) as f64 / 1e6 >= self.secs
    }
}

impl Drop for SoundPlayer {
    fn drop(&mut self) {
        self.clock.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.clock.stop.store(true, Ordering::Relaxed);
    }
}

fn rotation(a: i32, b: i32) -> u8 {
    // 16.16 fixed point; only the 90° steps phones write matter
    match (a.signum(), b.signum()) {
        (0, 1) => 1,
        (-1, 0) => 2,
        (0, -1) => 3,
        _ => 0,
    }
}

fn wall_clock(clock: &Clock, start: f64, repaint: &Arc<dyn Fn() + Send + Sync>) {
    let mut media = start;
    let mut last = Instant::now();
    clock.started.store(true, Ordering::Relaxed);
    while !clock.stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(5));
        let now = Instant::now();
        if !clock.paused.load(Ordering::Relaxed) {
            media += (now - last).as_secs_f64();
            clock.pos_us.store((media * 1e6) as u64, Ordering::Relaxed);
        }
        last = now;
        let _ = repaint;
    }
}

fn video_thread(source: Option<Own>, path: &std::path::Path, start: f64, clock: &Clock, out: &Mutex<Option<Frame>>, repaint: &Arc<dyn Fn() + Send + Sync>) -> Result<()> {
    let mut seq = 1u64;
    let stop = || clock.stop.load(Ordering::Relaxed);
    decode(source, path, start, 1280, &stop, &mut |pts, get| {
        // wait for the clock
        loop {
            if stop() {
                return false;
            }
            let now = clock.pos_us.load(Ordering::Relaxed) as f64 / 1e6;
            if now + 0.005 >= pts {
                // far behind (a huge video on a slow PC): leave this one out
                if now > pts + 0.25 && seq % 8 != 0 {
                    seq += 1;
                    return true;
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(((pts - now) * 1000.0).clamp(1.0, 15.0) as u64));
        }
        let (w, h, px) = get();
        *out.lock() = Some(Frame { w, h, px, seq });
        seq += 1;
        repaint();
        true
    })
}

/// A picture on demand: size and RGBA.
type Get<'a> = &'a dyn Fn() -> (usize, usize, Vec<u8>);

/// Every picture from `start` on, by our decoder or by Windows (then at most `side` pixels long).
fn decode(source: Option<Own>, path: &std::path::Path, start: f64, side: u32, stop: &dyn Fn() -> bool, show: &mut dyn FnMut(f64, Get) -> bool) -> Result<()> {
    match source {
        Some(o) => {
            let (turn, begins) = (o.turn, begins(path).0);
            decode_h264(o.reader, o.track, start + begins, stop, &mut |t, yuv| show(t - begins, &|| picture(yuv, turn)))
        }
        None => crate::mf::play(path, start, side, stop, show),
    }
}

fn picture(yuv: &openh264::decoder::DecodedYUV<'_>, rot: u8) -> (usize, usize, Vec<u8>) {
    use openh264::formats::YUVSource;
    let (w, h) = yuv.dimensions();
    let mut px = vec![0u8; w * h * 4];
    yuv.write_rgba8(&mut px);
    // big videos: halve on the decode thread so the window only uploads ~720p frames
    let (w, h, px) = if w > 1400 { halve(w, h, &px) } else { (w, h, px) };
    rotate(w, h, px, rot)
}

/// Every picture of the video from `start` seconds on, in the order they are shown, until `emit`
/// says stop.
fn decode_h264(
    mut r: mp4::Mp4Reader<std::io::BufReader<std::fs::File>>,
    tid: u32,
    start: f64,
    stop: &dyn Fn() -> bool,
    show: &mut dyn FnMut(f64, &openh264::decoder::DecodedYUV<'_>) -> bool,
) -> Result<()> {
    use openh264::OpenH264API;
    use openh264::decoder::{Decoder, DecoderConfig};
    let track = r.tracks().get(&tid).ok_or_else(|| anyhow!("no video track"))?;
    let timescale = track.timescale().max(1) as f64;
    let sps = track.sequence_parameter_set().map_err(|e| anyhow!("{e}"))?.to_vec();
    let pps = track.picture_parameter_set().map_err(|e| anyhow!("{e}"))?.to_vec();
    let n = r.sample_count(tid).map_err(|e| anyhow!("{e}"))?;
    let mut dec = Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new().flush_after_decode(openh264::decoder::Flush::NoFlush)).map_err(|e| anyhow!("{e}"))?;

    // display times, in display order (B-frames come out of the decoder reordered)
    let mut pts_all = Vec::with_capacity(n as usize);
    let mut first_key = 1u32;
    for i in 1..=n {
        // reading headers only would be nicer, but samples are small relative to decode cost
        if let Some(s) = r.read_sample(tid, i).map_err(|e| anyhow!("{e}"))? {
            let t = (s.start_time as i64 + s.rendering_offset as i64) as f64 / timescale;
            if s.is_sync && (s.start_time as f64 / timescale) <= start {
                first_key = i;
            }
            pts_all.push(t);
        }
    }
    let mut sorted = pts_all.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    // frames decoded before `first_key` aren't decoded at all; skip their display slots
    let skip_slots = pts_all[..(first_key - 1) as usize].len();
    let mut slots = sorted.into_iter().skip(skip_slots);
    let mut emit = |yuv: &openh264::decoder::DecodedYUV<'_>, slots: &mut dyn Iterator<Item = f64>| -> bool {
        let Some(pts) = slots.next() else { return true };
        // before `start`: only decoding up to the seek point
        pts + 0.02 < start || show(pts, yuv)
    };

    for i in first_key..=n {
        if stop() {
            return Ok(());
        }
        let Some(s) = r.read_sample(tid, i).map_err(|e| anyhow!("{e}"))? else { continue };
        let mut annexb = Vec::with_capacity(s.bytes.len() + 64);
        if s.is_sync {
            for ps in [&sps, &pps] {
                annexb.extend_from_slice(&[0, 0, 0, 1]);
                annexb.extend_from_slice(ps);
            }
        }
        // AVCC (4-byte lengths) → Annex-B start codes
        let b = &s.bytes[..];
        let mut p = 0;
        while p + 4 <= b.len() {
            let len = u32::from_be_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as usize;
            p += 4;
            if p + len > b.len() {
                break;
            }
            annexb.extend_from_slice(&[0, 0, 0, 1]);
            annexb.extend_from_slice(&b[p..p + len]);
            p += len;
        }
        match dec.decode(&annexb) {
            Ok(Some(yuv)) => {
                if !emit(&yuv, &mut slots) {
                    return Ok(());
                }
            }
            Ok(None) => {}
            Err(e) => log::debug!("h264 {i}: {e}"),
        }
    }
    if let Ok(rest) = dec.flush_remaining() {
        for yuv in rest {
            if !emit(&yuv, &mut slots) {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Length and size of a video that can be played here.
pub fn video_info(path: &std::path::Path) -> Result<(f64, usize, usize)> {
    match own(path) {
        Ok(o) => Ok((o.secs, o.size.0, o.size.1)),
        Err(_) => crate::mf::info(path).map(|i| (i.secs, i.w, i.h)),
    }
}

/// Pictures of a video between `start` and `end` seconds, at most `fps` a second and `side` pixels
/// long: (picture, when it is shown). As fast as it decodes, not in real time.
pub fn frames(path: &std::path::Path, start: f64, end: f64, fps: f64, side: u32) -> Result<Vec<(image::RgbaImage, f64)>> {
    let mut out: Vec<(image::RgbaImage, f64)> = vec![];
    let mut next = start;
    decode(own(path).ok(), path, start, side, &|| false, &mut |pts, get| {
        if pts >= end && !out.is_empty() {
            return false;
        }
        if pts + 0.002 >= next {
            let (w, h, px) = get();
            if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, px) {
                let big = img.width().max(img.height());
                let img = if big > side {
                    let k = side as f32 / big as f32;
                    image::imageops::resize(&img, ((img.width() as f32 * k) as u32).max(1), ((img.height() as f32 * k) as u32).max(1), image::imageops::FilterType::Triangle)
                } else {
                    img
                };
                out.push((img, pts));
            }
            next = (next + 1.0 / fps).max(pts + 0.5 / fps);
        }
        true
    })?;
    if out.is_empty() {
        return Err(anyhow!("couldn't read any pictures from this video"));
    }
    Ok(out)
}

fn rotate(w: usize, h: usize, px: Vec<u8>, q: u8) -> (usize, usize, Vec<u8>) {
    if q.is_multiple_of(4) {
        return (w, h, px);
    }
    let (nw, nh) = if q % 2 == 1 { (h, w) } else { (w, h) };
    let mut o = vec![0u8; px.len()];
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = match q % 4 {
                1 => (h - 1 - y, x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (y, w - 1 - x),
            };
            let s = (y * w + x) * 4;
            let d = (ny * nw + nx) * 4;
            o[d..d + 4].copy_from_slice(&px[s..s + 4]);
        }
    }
    (nw, nh, o)
}

/// Decode the whole AAC track to interleaved stereo f32, then play it; the playback cursor is the clock.
fn audio_thread(path: &std::path::Path, start: f64, clock: &Arc<Clock>) -> Result<()> {
    let (pcm, src_rate) = decode_audio(path, &clock.stop)?;
    play_pcm(pcm, src_rate, start, clock)
}

/// Play stereo sound until the clock says stop.
fn play_pcm(pcm: Vec<f32>, src_rate: f64, start: f64, clock: &Arc<Clock>) -> Result<()> {
    use cpal::traits::{DeviceTrait, StreamTrait};
    let host = cpal::default_host();
    let dev = crate::audio::pick_output(&host)?;
    let cfg = dev.default_output_config()?;
    let config: cpal::StreamConfig = cfg.config();
    let dev_rate = config.sample_rate as f64;
    let out_ch = config.channels.max(1) as usize;
    let step = src_rate / dev_rate;
    let frames = pcm.len() / 2;
    let mut pos = start * src_rate;
    let c2 = clock.clone();
    let pcm = Arc::new(pcm);
    let err_fn = |e| log::warn!("video audio: {e}");
    macro_rules! build {
        ($t:ty) => {{
            let pcm = pcm.clone();
            let c2 = c2.clone();
            dev.build_output_stream::<$t, _, _>(
                config.clone(),
                move |out: &mut [$t], _| {
                    let paused = c2.paused.load(Ordering::Relaxed);
                    let gain = if c2.muted.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
                    for fr in out.chunks_mut(out_ch) {
                        let (l, r) = if paused || pos as usize + 1 >= frames {
                            (0.0, 0.0)
                        } else {
                            let i = pos as usize;
                            let k = (pos - i as f64) as f32;
                            let l = pcm[i * 2] * (1.0 - k) + pcm[i * 2 + 2] * k;
                            let r = pcm[i * 2 + 1] * (1.0 - k) + pcm[i * 2 + 3] * k;
                            pos += step;
                            (l, r)
                        };
                        for (j, s) in fr.iter_mut().enumerate() {
                            let v = gain * if out_ch == 1 { (l + r) * 0.5 } else if j % 2 == 0 { l } else { r };
                            *s = <$t as cpal::FromSample<f32>>::from_sample_(v);
                        }
                    }
                    let t = if pos as usize + 1 >= frames { frames as f64 / src_rate + 1.0 } else { pos / src_rate };
                    c2.pos_us.store((t * 1e6) as u64, Ordering::Relaxed);
                },
                err_fn,
                None,
            )?
        }};
    }
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::U16 => build!(u16),
        other => return Err(anyhow!("speaker format {other:?}")),
    };
    stream.play()?;
    clock.audio_ok.store(true, Ordering::Relaxed);
    clock.started.store(true, Ordering::Relaxed);
    while !clock.stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(stream);
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Encodes a short clip with ffmpeg (if available) and plays it through the decoder.
    #[test]
    fn plays_mp4() {
        let dir = std::env::temp_dir().join("litewa-player-test");
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("t.mp4");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=2", "-f", "lavfi", "-i", "sine=f=440:d=2",
                "-c:v", "libx264", "-profile:v", "high", "-bf", "2", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
            .arg(&f)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("ffmpeg not available, skipping");
            return;
        }
        let p = super::VideoPlayer::open(f, 0.0, std::sync::Arc::new(|| {})).unwrap();
        assert_eq!(p.size, (320, 240));
        assert!((p.duration - 2.0).abs() < 0.2);
        let mut frames = 0;
        let mut seen = 0;
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_secs_f32() < 3.5 && !p.finished() {
            if let Some(fr) = p.take_frame(seen) {
                seen = fr.seq;
                frames += 1;
                assert_eq!(fr.w * fr.h * 4, fr.px.len());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(frames > 30, "only {frames} frames shown");
    }
}

/// Decode a video's audio track to stereo f32 (interleaved) + its sample rate.
fn decode_audio(path: &std::path::Path, stop: &AtomicBool) -> Result<(Vec<f32>, f64)> {
    let windows = || crate::mf::sound(path, LONGEST + 60.0, &|| stop.load(Ordering::Relaxed));
    let (first, second): (&dyn Fn() -> Result<(Vec<f32>, f64)>, &dyn Fn() -> Result<(Vec<f32>, f64)>) = if foreign(path) { (&windows, &|| own_audio(path, stop)) } else { (&|| own_audio(path, stop), &windows) };
    first().or_else(|e| if stop.load(Ordering::Relaxed) { Err(e) } else { second() })
}

fn own_audio(path: &std::path::Path, stop: &AtomicBool) -> Result<(Vec<f32>, f64)> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;
    let clock_stop = stop;
    let file = std::fs::File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(path.extension().and_then(|e| e.to_str()).unwrap_or("mp4"));
    let probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())?;
    let mut format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or_else(|| anyhow!("no audio"))?;
    let tid = track.id;
    let src_rate = track.codec_params.sample_rate.unwrap_or(44_100) as f64;
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let mut pcm: Vec<f32> = Vec::new(); // stereo interleaved
    while let Ok(packet) = format.next_packet() {
        if clock_stop.load(Ordering::Relaxed) {
            return Err(anyhow!("stopped"));
        }
        if packet.track_id() != tid {
            continue;
        }
        let Ok(buf) = decoder.decode(&packet) else { continue };
        let spec = *buf.spec();
        let ch = spec.channels.count().max(1);
        let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
        sb.copy_interleaved_ref(buf);
        for f in sb.samples().chunks(ch) {
            let l = f[0];
            let r = if ch > 1 { f[1] } else { f[0] };
            pcm.push(l);
            pcm.push(r);
        }
    }
    if pcm.is_empty() {
        return Err(anyhow!("no audio samples"));
    }
    Ok((pcm, src_rate))
}

#[cfg(test)]
mod audio_tests {
    #[test]
    fn video_audio_decodes() {
        for f in ["/tmp/t.mp4", "/tmp/t2.mp4"] {
            if !std::path::Path::new(f).exists() {
                continue;
            }
            let r = super::decode_audio(std::path::Path::new(f), &std::sync::atomic::AtomicBool::new(false));
            match r {
                Ok((pcm, rate)) => assert!(pcm.len() > 1000 && rate > 8000.0, "{f}: {} {rate}", pcm.len()),
                Err(e) => panic!("{f}: {e:#}"),
            }
        }
    }
}

/// 2x2 box downscale of an RGBA image.
fn halve(w: usize, h: usize, px: &[u8]) -> (usize, usize, Vec<u8>) {
    let (nw, nh) = (w / 2, h / 2);
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            let i = ((y * 2) * w + x * 2) * 4;
            let j = i + w * 4;
            for c in 0..4 {
                let s = px[i + c] as u16 + px[i + 4 + c] as u16 + px[j + c] as u16 + px[j + 4 + c] as u16;
                out[(y * nw + x) * 4 + c] = (s / 4) as u8;
            }
        }
    }
    (nw, nh, out)
}

#[cfg(all(test, windows))]
mod format_tests {
    use super::*;
    use std::path::Path;

    fn make(dir: &Path, name: &str, args: &str) -> Option<PathBuf> {
        let f = dir.join(name);
        // red and green over blue and white: shows flips and wrong colours
        let pic = "color=red:s=640x360:r=30:d=2,drawbox=x=320:y=0:w=320:h=180:color=lime:t=fill,drawbox=x=0:y=180:w=320:h=180:color=blue:t=fill,drawbox=x=320:y=180:w=320:h=180:color=white:t=fill";
        std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "quiet", "-f", "lavfi", "-i", pic, "-f", "lavfi", "-i", "sine=f=440:r=48000:d=2"])
            .args(args.split(' '))
            .arg(&f)
            .status()
            .is_ok_and(|s| s.success())
            .then_some(f)
    }

    fn colours(img: &image::RgbaImage) -> [[bool; 3]; 4] {
        let (w, h) = img.dimensions();
        [(1, 1), (7, 1), (1, 7), (7, 7)].map(|(x, y)| {
            let p = img.get_pixel(w * x / 8, h * y / 8).0;
            [p[0] > 127, p[1] > 127, p[2] > 127]
        })
    }
    const UPRIGHT: [[bool; 3]; 4] = [[true, false, false], [false, true, false], [false, false, true], [true, true, true]];

    /// Needs ffmpeg to make the files; codecs this Windows doesn't have are skipped.
    #[test]
    fn plays_and_converts_every_format() {
        let dir = std::env::temp_dir().join("litewa-format-test");
        let _ = std::fs::create_dir_all(&dir);
        let mut played = 0;
        for (name, args) in [
            ("a.mp4", "-c:v libx264 -pix_fmt yuv420p -c:a aac"),
            ("b.mov", "-c:v libx264 -pix_fmt yuv420p -c:a aac"),
            ("c.mkv", "-c:v libx264 -pix_fmt yuv420p -c:a libopus"),
            ("d.mp4", "-c:v libx265 -tag:v hvc1 -pix_fmt yuv420p10le -c:a aac"),
            ("e.webm", "-c:v libvpx-vp9 -deadline realtime -pix_fmt yuv420p -c:a libopus"),
            ("f.webm", "-c:v libvpx -pix_fmt yuv420p -c:a libvorbis"),
            ("g.mp4", "-c:v libsvtav1 -preset 10 -pix_fmt yuv420p -c:a aac"),
            ("h.avi", "-c:v mpeg4 -vtag XVID -pix_fmt yuv420p -c:a libmp3lame"),
            ("i.wmv", "-c:v wmv2 -pix_fmt yuv420p -c:a wmav2"),
            ("j.ts", "-c:v libx264 -pix_fmt yuv420p -c:a aac"),
        ] {
            let Some(f) = make(&dir, name, args) else {
                eprintln!("{name}: ffmpeg can't make it, skipped");
                continue;
            };
            let (secs, w, h) = match video_info(&f) {
                Ok(i) => i,
                Err(e) if !matches!(name, "a.mp4" | "b.mov" | "c.mkv") => {
                    eprintln!("{name}: {e}, skipped");
                    continue;
                }
                Err(e) => panic!("{name}: {e}"),
            };
            assert!((secs - 2.0).abs() < 0.3 && (w, h) == (640, 360), "{name}: {secs} s, {w}x{h}");
            let shots = frames(&f, 0.0, 9.0, 60.0, 640).unwrap();
            assert!((56..=62).contains(&shots.len()), "{name}: {} pictures", shots.len());
            assert_eq!(colours(&shots[20].0), UPRIGHT, "{name}");
            let late = frames(&f, 1.0, 1.05, 60.0, 640).unwrap();
            assert!((late[0].1 - 1.0).abs() < 0.12, "{name}: asked for 1.0 s, got {}", late[0].1);
            let (pcm, rate) = decode_audio(&f, &AtomicBool::new(false)).unwrap();
            assert!((pcm.len() as f64 / 2.0 / rate - 2.0).abs() < 0.15, "{name}: {} s of sound", pcm.len() as f64 / 2.0 / rate);
            assert_eq!(phone_ready(&f), name == "a.mp4", "{name}");
            let to = dir.join(format!("{name}.sent.mp4"));
            crate::mf::convert(&f, &to, 320, &AtomicBool::new(false), &|_| {}).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert!(phone_ready(&to), "{name} converted isn't for phones");
            let back = frames(&to, 0.0, 9.0, 60.0, 640).unwrap();
            assert!((56..=62).contains(&back.len()), "{name} converted: {} pictures", back.len());
            assert_eq!((colours(&back[20].0), back[20].0.width()), (UPRIGHT, 320), "{name} converted");
            let b = std::fs::read(&to).unwrap();
            let at = |k: &[u8]| b.windows(4).position(|w| w == k);
            assert!(at(b"moov") < at(b"mdat"), "{name}: the index comes last");
            played += 1;
        }
        eprintln!("{played} formats");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A white flash and a beep, both exactly one second in, still meet after everything.
    #[test]
    fn picture_and_sound_stay_together() {
        let dir = std::env::temp_dir().join("litewa-sync-test");
        let _ = std::fs::create_dir_all(&dir);
        for (name, args) in [("a.mp4", "-c:v libx264 -bf 3 -c:a aac"), ("b.mp4", "-c:v libx265 -tag:v hvc1 -c:a aac"), ("c.webm", "-c:v libvpx-vp9 -deadline realtime -c:a libopus"), ("d.mkv", "-c:v libx264 -bf 3 -c:a aac")] {
            let f = dir.join(name);
            let ok = std::process::Command::new("ffmpeg")
                .args(["-y", "-loglevel", "quiet", "-f", "lavfi", "-i", "color=black:s=320x180:r=30:d=2,drawbox=color=white:t=fill:enable='between(t,0.99,1.2)'"])
                .args(["-f", "lavfi", "-i", "sine=f=1000:r=44100:d=2,volume=0:enable='lt(t,1)'", "-pix_fmt", "yuv420p"])
                .args(args.split(' '))
                .arg(&f)
                .status()
                .is_ok_and(|s| s.success());
            if !ok || video_info(&f).is_err() {
                continue;
            }
            let to = dir.join(format!("sent-{name}.mp4"));
            crate::mf::convert(&f, &to, 320, &AtomicBool::new(false), &|_| {}).unwrap();
            for f in [&f, &to] {
                let flash = frames(f, 0.0, 2.0, 60.0, 320).unwrap().iter().find(|(i, _)| i.get_pixel(160, 90).0[0] > 128).unwrap().1;
                let (pcm, rate) = decode_audio(f, &AtomicBool::new(false)).unwrap();
                let beep = pcm.iter().position(|s| s.abs() > 0.05).unwrap() as f64 / 2.0 / rate;
                eprintln!("{f:?}: flash {flash:.3}, beep {beep:.3}");
                assert!((flash - 1.0).abs() < 0.036 && (beep - 1.0).abs() < 0.05, "{f:?}: flash {flash:.3}, beep {beep:.3}");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// LITEWA_DUMP=<video>: writes what is heard, for comparing with other programs.
    #[test]
    #[ignore]
    fn dump_sound() {
        let f = PathBuf::from(std::env::var("LITEWA_DUMP").unwrap());
        let out = f.parent().unwrap();
        let raw = |name: &str, v: &[f32]| std::fs::write(out.join(name), v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        let (pcm, rate) = decode_audio(&f, &AtomicBool::new(false)).unwrap();
        println!("played: {rate} Hz, {:.3} s", pcm.len() as f64 / 2.0 / rate);
        raw("played.raw", &pcm);
        let full = crate::sound::decode_full(&f, 30.0).unwrap();
        raw("sticker.raw", &crate::voice::decode_ogg_full(&crate::voice::encode_sound(&full).unwrap()).unwrap());
        let to = out.join("sent.mp4");
        crate::mf::convert(&f, &to, 1280, &AtomicBool::new(false), &|_| {}).unwrap();
        println!("{:?} → {:?}, begins {:?}", video_info(&f).unwrap(), video_info(&to).unwrap(), begins(&f));
        let t = Instant::now();
        let n = frames(&f, 0.0, 30.0, 10.0, 480).unwrap().len();
        println!("sticker pictures: {n} in {:.2?}", t.elapsed());
        let t = Instant::now();
        crate::sound::decode_full(&f, 30.0).unwrap();
        println!("sticker sound in {:.2?}", t.elapsed());
        println!("first picture {:.3}", frames(&f, 0.0, 0.1, 60.0, 320).unwrap()[0].1);
    }

    #[test]
    fn turned_phone_videos_are_upright() {
        let dir = std::env::temp_dir().join("litewa-turn-test");
        let _ = std::fs::create_dir_all(&dir);
        for (name, args) in [("a.mp4", "-c:v libx264 -pix_fmt yuv420p -c:a aac"), ("b.mp4", "-c:v libx265 -tag:v hvc1 -pix_fmt yuv420p -c:a aac")] {
            let Some(f) = make(&dir, name, args) else { continue };
            let t = dir.join(format!("turned-{name}"));
            let ok = std::process::Command::new("ffmpeg").args(["-y", "-loglevel", "quiet", "-display_rotation", "90", "-i"]).arg(&f).args(["-c", "copy"]).arg(&t).status().is_ok_and(|s| s.success());
            if !ok || video_info(&t).is_err() {
                continue;
            }
            let to = dir.join(format!("sent-{name}"));
            crate::mf::convert(&t, &to, 640, &AtomicBool::new(false), &|_| {}).unwrap();
            for f in [&t, &to] {
                let i = &frames(f, 0.0, 1.0, 30.0, 640).unwrap()[5].0;
                assert!(i.height() > i.width(), "{f:?}");
                // turned left: green comes to the top left
                assert_eq!(colours(i), [UPRIGHT[1], UPRIGHT[3], UPRIGHT[0], UPRIGHT[2]], "{f:?}");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unknown_sounds_are_read_by_windows() {
        let dir = std::env::temp_dir().join("litewa-sound-test");
        let _ = std::fs::create_dir_all(&dir);
        for (name, args) in [("a.wma", "-vn -c:a wmav2"), ("b.mka", "-vn -c:a libopus"), ("c.flac", "-vn -c:a flac"), ("d.amr", "-vn -ar 8000 -ac 1 -c:a libopencore_amrnb")] {
            let Some(f) = make(&dir, name, args) else { continue };
            let pcm = crate::sound::decode_file(&f, 60.0).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert!((pcm.len() as f32 / 16_000.0 - 2.0).abs() < 0.15, "{name}: {}", pcm.len());
            let up = pcm.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f32 / (pcm.len() as f32 / 16_000.0);
            assert!((up - 440.0).abs() < 25.0, "{name}: {up} Hz");
            let to = dir.join(format!("{name}.m4a"));
            crate::mf::convert(&f, &to, 0, &AtomicBool::new(false), &|_| {}).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert!(crate::sound::decode_file(&to, 60.0).is_ok_and(|p| p.len() > 28_000), "{name} converted");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
