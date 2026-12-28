//! In-app MP4 video player (status videos and chat videos).
//! Video: mp4 demux → OpenH264 → RGBA frames. Audio: Symphonia (AAC in MP4) → cpal.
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
        let f = std::fs::File::open(&path)?;
        let size = f.metadata()?.len();
        let reader = mp4::Mp4Reader::read_header(std::io::BufReader::new(f), size).map_err(|e| anyhow!("not a playable mp4: {e}"))?;
        let duration = reader.duration().as_secs_f64();
        let vtrack = reader
            .tracks()
            .values()
            .find(|t| matches!(t.media_type(), Ok(mp4::MediaType::H264)))
            .map(|t| (t.track_id(), t.width() as usize, t.height() as usize, rotation(t.trak.tkhd.matrix.a, t.trak.tkhd.matrix.b)));
        let Some((vid, w, h, rot)) = vtrack else { return Err(anyhow!("this video uses a codec LiteWA can't play (only H.264)")) };
        // always try: some phones write audio boxes the mp4 parser can't classify, symphonia still plays them
        let has_audio = true;
        let size = if rot % 2 == 1 { (h, w) } else { (w, h) };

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
            let (clock, frame, done, repaint) = (clock.clone(), frame.clone(), done.clone(), repaint.clone());
            std::thread::Builder::new().name("video-decode".into()).spawn(move || {
                if let Err(e) = video_thread(reader, vid, rot, start, &clock, &frame, &repaint) {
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

fn video_thread(
    r: mp4::Mp4Reader<std::io::BufReader<std::fs::File>>,
    tid: u32,
    rot: u8,
    start: f64,
    clock: &Clock,
    out: &Mutex<Option<Frame>>,
    repaint: &Arc<dyn Fn() + Send + Sync>,
) -> Result<()> {
    let mut seq = 1u64;
    let stop = || clock.stop.load(Ordering::Relaxed);
    decode_h264(r, tid, start, &stop, &mut |pts, yuv| {
        // wait for the clock
        loop {
            if stop() {
                return false;
            }
            let now = clock.pos_us.load(Ordering::Relaxed) as f64 / 1e6;
            if now + 0.005 >= pts {
                break;
            }
            std::thread::sleep(Duration::from_millis(((pts - now) * 1000.0).clamp(1.0, 15.0) as u64));
        }
        let (w, h, px) = picture(yuv, rot);
        *out.lock() = Some(Frame { w, h, px, seq });
        seq += 1;
        repaint();
        true
    })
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

/// Length of a video and whether it can be played here.
pub fn video_info(path: &std::path::Path) -> Result<(f64, usize, usize)> {
    let f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let r = mp4::Mp4Reader::read_header(std::io::BufReader::new(f), size).map_err(|e| anyhow!("not a playable mp4: {e}"))?;
    let t = r.tracks().values().find(|t| matches!(t.media_type(), Ok(mp4::MediaType::H264))).ok_or_else(|| anyhow!("this video uses a codec LiteWA can't play (only H.264)"))?;
    let (w, h) = (t.width() as usize, t.height() as usize);
    let rot = rotation(t.trak.tkhd.matrix.a, t.trak.tkhd.matrix.b);
    Ok((r.duration().as_secs_f64(), if rot % 2 == 1 { h } else { w }, if rot % 2 == 1 { w } else { h }))
}

/// Pictures of a video between `start` and `end` seconds, at most `fps` a second and `side` pixels
/// long: (picture, when it is shown). As fast as it decodes, not in real time.
pub fn frames(path: &std::path::Path, start: f64, end: f64, fps: f64, side: u32) -> Result<Vec<(image::RgbaImage, f64)>> {
    let f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let r = mp4::Mp4Reader::read_header(std::io::BufReader::new(f), size).map_err(|e| anyhow!("not a playable mp4: {e}"))?;
    let (tid, rot) = r
        .tracks()
        .values()
        .find(|t| matches!(t.media_type(), Ok(mp4::MediaType::H264)))
        .map(|t| (t.track_id(), rotation(t.trak.tkhd.matrix.a, t.trak.tkhd.matrix.b)))
        .ok_or_else(|| anyhow!("this video uses a codec LiteWA can't play (only H.264)"))?;
    let mut out: Vec<(image::RgbaImage, f64)> = vec![];
    let mut next = start;
    decode_h264(r, tid, start, &|| false, &mut |pts, yuv| {
        if pts >= end && !out.is_empty() {
            return false;
        }
        if pts + 0.002 >= next {
            let (w, h, px) = picture(yuv, rot);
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
    use cpal::traits::{DeviceTrait, StreamTrait};
    let (pcm, src_rate) = decode_audio(path, &clock.stop)?;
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
    hint.with_extension("mp4");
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
