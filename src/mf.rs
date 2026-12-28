//! What Windows can decode (Media Foundation and its picture codecs): HEVC, AV1, VP9, VP8, MPEG,
//! WMV… in MKV, WebM, AVI, MOV and so on, any sound, and HEIC and AVIF pictures. LiteWA's own
//! decoders do the everyday H.264 MP4s; this takes the rest, so nothing has to be shipped with it.
//! It also turns videos and sounds into what every phone plays: H.264 and AAC in an MP4.

use anyhow::{Result, anyhow, bail};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::core::{GUID, HSTRING};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
/// Media Foundation counts in 100 ns.
const TICKS: f64 = 1e7;

fn start() -> Result<()> {
    static UP: std::sync::OnceLock<std::result::Result<(), String>> = std::sync::OnceLock::new();
    unsafe {
        // each thread that uses it says so; saying it twice does no harm
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        UP.get_or_init(|| MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.message())).clone().map_err(|e| anyhow!("Windows' media features are missing: {e}"))
    }
}

fn attributes() -> Result<IMFAttributes> {
    let mut a = None;
    unsafe { MFCreateAttributes(&mut a, 4)? };
    a.ok_or_else(|| anyhow!("no attributes"))
}

fn pair(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}
fn join(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

/// "HEVC", "AV1"… from the code in the file.
fn codec_name(t: &GUID) -> String {
    let code: Vec<u8> = t.data1.to_le_bytes().into_iter().filter(|c| (32..127).contains(c)).collect();
    match String::from_utf8_lossy(&code).trim() {
        "HEVC" | "hvc1" | "hev1" | "HEVS" => "HEVC (H.265)".into(),
        "AV01" => "AV1".into(),
        "VP90" => "VP9".into(),
        "VP80" => "VP8".into(),
        "" => "an unknown codec".into(),
        o => o.to_string(),
    }
}

fn open(path: &Path) -> Result<IMFSourceReader> {
    start()?;
    let a = attributes()?;
    unsafe {
        // scales, turns pictures into RGB
        a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &a).map_err(|_| anyhow!("Windows doesn't know this kind of file"))
    }
}

fn seconds(r: &IMFSourceReader) -> f64 {
    unsafe { r.GetPresentationAttribute(SOURCE, &MF_PD_DURATION).map(|v| v.Anonymous.Anonymous.Anonymous.uhVal as f64 / TICKS).unwrap_or(0.0) }
}

pub struct Info {
    pub secs: f64,
    /// upright size
    pub w: usize,
    pub h: usize,
    fps: (u32, u32),
}

/// Pictures a second, counted. (For MKV and WebM Windows believes half of it, and would then
/// leave out every other picture.)
fn count_rate(path: &Path) -> Option<(u32, u32)> {
    unsafe {
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).ok()?;
        r.SetStreamSelection(ALL, false).ok()?;
        r.SetStreamSelection(VIDEO, true).ok()?;
        // as they are stored: nothing is decoded
        let mut at: Vec<i64> = vec![];
        for _ in 0..90 {
            let (mut flags, mut t, mut s) = (0u32, 0i64, None);
            r.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut t), Some(&mut s)).ok()?;
            if s.is_some() {
                at.push(t);
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || at.len() >= 64 {
                break;
            }
        }
        at.sort();
        // pictures are stored out of order: the last ones may have gaps
        at.truncate(at.len().saturating_sub(4).max(at.len().min(3)));
        let (a, b) = (*at.first()?, *at.last()?);
        if at.len() < 3 || b <= a {
            return None;
        }
        let fps = (at.len() - 1) as f64 * TICKS / (b - a) as f64;
        const USUAL: [(u32, u32); 11] = [(24_000, 1001), (24, 1), (25, 1), (30_000, 1001), (30, 1), (50, 1), (60_000, 1001), (60, 1), (15, 1), (12, 1), (120, 1)];
        let near = USUAL.into_iter().min_by(|x, y| (x.0 as f64 / x.1 as f64 - fps).abs().total_cmp(&(y.0 as f64 / y.1 as f64 - fps).abs()))?;
        if (near.0 as f64 / near.1 as f64 / fps - 1.0).abs() < 0.012 { Some(near) } else { Some(((fps * 100.0).round().clamp(100.0, 24_000.0) as u32, 100)) }
    }
}

fn info_of(r: &IMFSourceReader, path: &Path) -> Result<Info> {
    unsafe {
        let t = r.GetNativeMediaType(VIDEO, 0).map_err(|_| anyhow!("there's no video in this file"))?;
        let stored = pair(t.GetUINT64(&MF_MT_FRAME_SIZE)?);
        if stored.0 == 0 || stored.1 == 0 {
            bail!("the video has no size");
        }
        // (Windows turns the pictures upright itself)
        let turn = (t.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0) / 90 % 4) as u8;
        let par = t.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO).map(pair).ok().filter(|p| p.0 > 0 && p.1 > 0).unwrap_or((1, 1));
        let told = t.GetUINT64(&MF_MT_FRAME_RATE).map(pair).ok().filter(|f| f.0 > 0 && f.1 > 0 && f.0 / f.1 <= 125);
        // the higher one: Windows halves it for some, others don't give every picture a time
        let fps = [told, count_rate(path)].into_iter().flatten().max_by(|a, b| (a.0 as f64 / a.1 as f64).total_cmp(&(b.0 as f64 / b.1 as f64))).unwrap_or((30, 1));
        let wide = (stored.0 as f64 * par.0 as f64 / par.1 as f64).round() as usize;
        let (mut w, mut h) = (wide.clamp(1, 16_384), stored.1 as usize);
        // codecs store whole blocks: this says how much of it is the picture
        let mut area = [0u8; 16];
        if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None).is_ok() {
            let n = |i: usize| i32::from_le_bytes([area[i], area[i + 1], area[i + 2], area[i + 3]]);
            let (cx, cy) = (n(8), n(12));
            if cx > 0 && cy > 0 && cx as u32 <= stored.0 && cy as u32 <= stored.1 {
                (w, h) = ((w as f64 * cx as f64 / stored.0 as f64).round() as usize, cy as usize);
            }
        }
        Ok(Info { secs: seconds(r), w: if turn % 2 == 1 { h } else { w }, h: if turn % 2 == 1 { w } else { h }, fps })
    }
}

pub fn info(path: &Path) -> Result<Info> {
    let r = open(path)?;
    let i = info_of(&r, path)?;
    // is there really a decoder for it?
    pictures(&r, &i, 320, &MFVideoFormat_RGB32)?;
    Ok(i)
}

/// Ask for pictures of the given kind, at most `side` long. Returns their size.
fn pictures(r: &IMFSourceReader, i: &Info, side: u32, kind: &GUID) -> Result<(u32, u32)> {
    let k = (side as f64 / i.w.max(i.h) as f64).min(1.0);
    let even = |v: usize| (((v as f64 * k / 2.0).round() as u32) * 2).max(2);
    let size = (even(i.w), even(i.h));
    unsafe {
        let _ = r.SetStreamSelection(VIDEO, true);
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, kind)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, join(size.0, size.1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, join(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, join(i.fps.0, i.fps.1))?;
        r.SetCurrentMediaType(VIDEO, None, &t).map_err(|_| {
            let name = r.GetNativeMediaType(VIDEO, 0).and_then(|t| t.GetGUID(&MF_MT_SUBTYPE)).map(|g| codec_name(&g)).unwrap_or_default();
            let hint = if name.starts_with("HEVC") || name == "AV1" || name == "VP9" { ". It's in the Microsoft Store" } else { "" };
            anyhow!("Windows has no codec for this video ({name}){hint}")
        })?;
    }
    Ok(size)
}

/// The bytes of a sample in one piece.
fn bytes<R>(s: &IMFSample, f: impl FnOnce(&[u8]) -> R) -> Result<R> {
    unsafe {
        let b = s.ConvertToContiguousBuffer()?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
        b.Lock(&mut p, None, Some(&mut n))?;
        let r = f(if p.is_null() { &[] } else { std::slice::from_raw_parts(p, n as usize) });
        let _ = b.Unlock();
        Ok(r)
    }
}

/// Every picture from `from` seconds on: `show` gets its time and a way to its RGBA, until it
/// says stop.
pub fn play(path: &Path, from: f64, side: u32, stop: &dyn Fn() -> bool, show: &mut dyn FnMut(f64, &dyn Fn() -> (usize, usize, Vec<u8>)) -> bool) -> Result<()> {
    let r = open(path)?;
    let i = info_of(&r, path)?;
    // where the picture really begins (Windows leaves that to us)
    let begins = crate::player::begins(path).0;
    unsafe {
        r.SetStreamSelection(ALL, false)?;
        let (w, h) = pictures(&r, &i, side, &MFVideoFormat_RGB32)?;
        let mut up = flipped(&r);
        // some files (TV recordings) don't start at zero; jumping in them doesn't work either, so
        // they are read from the beginning
        let zero = {
            let (mut at, mut s) = (0i64, None);
            for _ in 0..30 {
                let mut flags = 0u32;
                if r.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut s)).is_err() || s.is_some() || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
            if at as f64 / TICKS > 0.25 { at } else { 0 }
        };
        let _ = r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(if zero > 0 { 0 } else { ((from + begins) * TICKS) as i64 }));
        loop {
            if stop() {
                return Ok(());
            }
            let (mut flags, mut at, mut sample) = (0u32, 0i64, None);
            r.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                up = flipped(&r);
            }
            if let Some(s) = sample {
                let t = (at - zero) as f64 / TICKS - if zero > 0 { 0.0 } else { begins };
                // decoding goes from the last whole picture before the place asked for
                if t + 0.02 >= from {
                    let get = || bytes(&s, |b| rgba(b, w as usize, h as usize, up)).unwrap_or((1, 1, vec![0; 4]));
                    if !show(t, &get) {
                        return Ok(());
                    }
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(());
            }
        }
    }
}

/// Rows from bottom to top?
fn flipped(r: &IMFSourceReader) -> bool {
    unsafe { r.GetCurrentMediaType(VIDEO).and_then(|t| t.GetUINT32(&MF_MT_DEFAULT_STRIDE)).is_ok_and(|s| (s as i32) < 0) }
}

fn rgba(b: &[u8], w: usize, h: usize, up: bool) -> (usize, usize, Vec<u8>) {
    let mut px = vec![0u8; w * h * 4];
    let row = b.len() / h.max(1);
    for y in 0..h {
        let from = if up { h - 1 - y } else { y } * row;
        let Some(src) = b.get(from..from + w * 4) else { break };
        for (d, s) in px[y * w * 4..].chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            d.copy_from_slice(&[s[2], s[1], s[0], 255]);
        }
    }
    (w, h, px)
}

/// The sound of a file: stereo, and its rate. At most `most` seconds.
pub fn sound(path: &Path, most: f64, stop: &dyn Fn() -> bool) -> Result<(Vec<f32>, f64)> {
    let r = open(path)?;
    unsafe {
        r.SetStreamSelection(ALL, false)?;
        let (mut ch, mut rate) = listen(&r)?;
        let mut out: Vec<f32> = vec![];
        let mut end = (most * rate as f64) as usize * 2;
        loop {
            if stop() {
                bail!("stopped");
            }
            let (mut flags, mut sample) = (0u32, None);
            r.ReadSample(AUDIO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 && out.is_empty() {
                // only the first piece told what it really is
                (ch, rate) = shape(&r)?;
                end = (most * rate as f64) as usize * 2;
            }
            if let Some(s) = &sample {
                bytes(s, |b| stereo(b, ch, &mut out))?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || out.len() >= end {
                break;
            }
        }
        // the encoder's run-up isn't part of the sound
        let skip = ((crate::player::begins(path).1 * rate as f64).round() as usize * 2).min(out.len());
        out.drain(..skip);
        out.truncate(end);
        if out.is_empty() {
            bail!("no sound in this file");
        }
        Ok((out, rate as f64))
    }
}

/// Ask for the sound as numbers; returns channels and rate.
fn listen(r: &IMFSourceReader) -> Result<(usize, u32)> {
    unsafe {
        r.SetStreamSelection(AUDIO, true).map_err(|_| anyhow!("no sound in this file"))?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        r.SetCurrentMediaType(AUDIO, None, &t).map_err(|_| anyhow!("Windows has no codec for this sound"))?;
        shape(r)
    }
}

fn shape(r: &IMFSourceReader) -> Result<(usize, u32)> {
    unsafe {
        let t = r.GetCurrentMediaType(AUDIO)?;
        Ok((t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize, t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?.max(1)))
    }
}

/// Any number of channels (left, right, middle, bass, back…) → two.
fn stereo(b: &[u8], ch: usize, out: &mut Vec<f32>) {
    let v = |c: &[u8], i: usize| c.get(i * 4..i * 4 + 4).map_or(0.0, |x| f32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    for f in b.chunks_exact(4 * ch) {
        let (l, r) = match ch {
            1 => (v(f, 0), v(f, 0)),
            2 => (v(f, 0), v(f, 1)),
            _ => {
                let mid = v(f, 2) * 0.7;
                let (bl, br) = if ch >= 6 { (v(f, 4) * 0.5, v(f, 5) * 0.5) } else { (0.0, 0.0) };
                (((v(f, 0) + mid + bl) * 0.6).clamp(-1.0, 1.0), ((v(f, 1) + mid + br) * 0.6).clamp(-1.0, 1.0))
            }
        };
        out.extend([l, r]);
    }
}

// ───────────── making files every phone plays ─────────────

const RATE: u32 = 48_000;

/// Write `path` as an MP4 with H.264 (at most `side` pixels long) and AAC; a file that is only
/// sound becomes an M4A. `done`: 0..1.
pub fn convert(path: &Path, to: &Path, side: u32, stop: &AtomicBool, done: &dyn Fn(f64)) -> Result<()> {
    let r = open(path)?;
    let secs = seconds(&r).max(0.01);
    unsafe {
        r.SetStreamSelection(ALL, false)?;
        let info = info_of(&r, path).ok();
        let a = attributes()?;
        a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 0)?;
        a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        let w = MFCreateSinkWriterFromURL(&HSTRING::from(to.as_os_str()), None, &a)?;
        let video = match &info {
            Some(i) => Some(add_video(&r, &w, i, side)?),
            None => None,
        };
        let heard = listen(&r).ok();
        if heard.is_none() {
            if r.GetNativeMediaType(AUDIO, 0).is_ok() {
                bail!("Windows has no codec for its sound"); // never send it silent
            }
            let _ = r.SetStreamSelection(AUDIO, false);
        }
        if video.is_none() && heard.is_none() {
            bail!("nothing in this file can be read");
        }
        let audio = match heard {
            Some((ch, rate)) => Some((add_audio(&w)?, ch, Resampler::new(rate))),
            None => None,
        };
        w.BeginWriting()?;
        // both read side by side, in step, the way the file wants them
        let (mut v_at, mut a_at) = (if video.is_some() { 0.0 } else { f64::MAX }, if audio.is_some() { 0.0 } else { f64::MAX });
        let mut audio = audio;
        let mut skip = (crate::player::begins(path).1 * RATE as f64).round() as usize * 2;
        let (mut written, mut last, mut first) = (0i64, -1i64, None);
        let frame = info.as_ref().map_or(333_333, |i| (TICKS * i.fps.1 as f64 / i.fps.0 as f64) as i64);
        while v_at != f64::MAX || a_at != f64::MAX {
            if stop.load(Ordering::Relaxed) {
                bail!("stopped");
            }
            let (mut flags, mut at, mut sample) = (0u32, 0i64, None);
            if v_at <= a_at {
                r.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample))?;
                if let (Some(s), Some(stream)) = (sample, video) {
                    let zero = *first.get_or_insert(at.max(0));
                    let t = (at - zero).max(last + 1);
                    s.SetSampleTime(t)?;
                    if s.GetSampleDuration().unwrap_or(0) <= 0 {
                        s.SetSampleDuration(frame)?;
                    }
                    w.WriteSample(stream, &s)?;
                    last = t;
                    v_at = t as f64 / TICKS;
                    done((v_at / secs).min(1.0));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    v_at = f64::MAX;
                }
            } else if let Some((stream, ch, res)) = &mut audio {
                r.ReadSample(AUDIO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    let (c, rate) = shape(&r)?;
                    *ch = c;
                    res.step = rate as f64 / RATE as f64;
                }
                let mut pcm = vec![];
                if let Some(s) = &sample {
                    bytes(s, |b| stereo(b, *ch, &mut pcm))?;
                }
                let mut out = res.run(&pcm);
                let cut = skip.min(out.len());
                out.drain(..cut);
                skip -= cut;
                if !out.is_empty() {
                    let raw: Vec<u8> = out.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes()).collect();
                    let b = MFCreateMemoryBuffer(raw.len() as u32)?;
                    let mut p = std::ptr::null_mut();
                    b.Lock(&mut p, None, None)?;
                    std::ptr::copy_nonoverlapping(raw.as_ptr(), p, raw.len());
                    b.Unlock()?;
                    b.SetCurrentLength(raw.len() as u32)?;
                    let s = MFCreateSample()?;
                    s.AddBuffer(&b)?;
                    let n = out.len() as i64 / 2;
                    s.SetSampleTime(written * 10_000_000 / RATE as i64)?;
                    s.SetSampleDuration(n * 10_000_000 / RATE as i64)?;
                    w.WriteSample(*stream, &s)?;
                    written += n;
                }
                a_at = written as f64 / RATE as f64;
                if video.is_none() {
                    done((a_at / secs).min(1.0));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    a_at = f64::MAX;
                }
            }
        }
        w.Finalize()?;
    }
    index_first(to)
}

/// Moves the index of an MP4 to its front, so phones can start before they have all of it.
fn index_first(path: &Path) -> Result<()> {
    let b = std::fs::read(path)?;
    let boxes = |b: &[u8]| -> Vec<(usize, usize, [u8; 4])> {
        let (mut p, mut v) = (0, vec![]);
        while p + 8 <= b.len() {
            let n = u32::from_be_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as usize;
            let n = match n {
                0 => b.len() - p,
                1 if p + 16 <= b.len() => u64::from_be_bytes(b[p + 8..p + 16].try_into().unwrap_or_default()) as usize,
                n => n,
            };
            if n < 8 || p + n > b.len() {
                break;
            }
            v.push((p, n, [b[p + 4], b[p + 5], b[p + 6], b[p + 7]]));
            p += n;
        }
        v
    };
    let top = boxes(&b);
    let at = |k: &[u8; 4]| top.iter().find(|x| &x.2 == k).copied();
    let (Some(moov), Some(mdat)) = (at(b"moov"), at(b"mdat")) else { bail!("the converted file is broken") };
    if moov.0 < mdat.0 {
        return Ok(());
    }
    let mut index = b[moov.0..moov.0 + moov.1].to_vec();
    // every place it points to moves back by its own size
    fn shift(b: &mut [u8], by: u64, boxes: &dyn Fn(&[u8]) -> Vec<(usize, usize, [u8; 4])>) {
        for (p, n, k) in boxes(b) {
            let inner = &mut b[p + 8..p + n];
            match &k {
                b"trak" | b"mdia" | b"minf" | b"stbl" => shift(inner, by, boxes),
                b"stco" if inner.len() >= 8 => inner[8..].chunks_exact_mut(4).for_each(|c| {
                    let v = u32::from_be_bytes([c[0], c[1], c[2], c[3]]) as u64 + by;
                    c.copy_from_slice(&(v as u32).to_be_bytes());
                }),
                b"co64" if inner.len() >= 8 => inner[8..].chunks_exact_mut(8).for_each(|c| {
                    let v = u64::from_be_bytes(c.try_into().unwrap_or_default()) + by;
                    c.copy_from_slice(&v.to_be_bytes());
                }),
                _ => {}
            }
        }
    }
    shift(&mut index[8..], moov.1 as u64, &boxes);
    let mut out = Vec::with_capacity(b.len());
    out.extend_from_slice(&b[..mdat.0]);
    out.extend_from_slice(&index);
    out.extend_from_slice(&b[mdat.0..moov.0]);
    out.extend_from_slice(&b[moov.0 + moov.1..]);
    std::fs::write(path, out)?;
    Ok(())
}

fn add_video(r: &IMFSourceReader, w: &IMFSinkWriter, i: &Info, side: u32) -> Result<u32> {
    unsafe {
        let size = pictures(r, i, side, &MFVideoFormat_NV12)?;
        let fps = i.fps;
        let rate = (size.0 as f64 * size.1 as f64 * (fps.0 as f64 / fps.1 as f64).clamp(10.0, 60.0) * 0.095).clamp(300_000.0, 6_000_000.0);
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        t.SetUINT32(&MF_MT_AVG_BITRATE, rate as u32)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, join(size.0, size.1))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, join(fps.0, fps.1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, join(1, 1))?;
        let n = w.AddStream(&t)?;
        let from = r.GetCurrentMediaType(VIDEO)?;
        w.SetInputMediaType(n, &from, None)?;
        Ok(n)
    }
}

fn add_audio(w: &IMFSinkWriter) -> Result<u32> {
    unsafe {
        let make = |kind: &GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, kind)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            Ok(t)
        };
        let out = make(&MFAudioFormat_AAC)?;
        out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 20_000)?;
        let n = w.AddStream(&out)?;
        let from = make(&MFAudioFormat_PCM)?;
        from.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        from.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
        w.SetInputMediaType(n, &from, None)?;
        Ok(n)
    }
}

/// Stereo at any rate → 48 kHz, in pieces.
struct Resampler {
    step: f64,
    at: f64,
    left: Vec<f32>,
}

impl Resampler {
    fn new(rate: u32) -> Self {
        Self { step: rate as f64 / RATE as f64, at: 0.0, left: vec![] }
    }
    fn run(&mut self, pcm: &[f32]) -> Vec<f32> {
        if self.step == 1.0 {
            return pcm.to_vec();
        }
        self.left.extend_from_slice(pcm);
        let n = self.left.len() / 2;
        let mut out = Vec::with_capacity((pcm.len() as f64 / self.step) as usize + 4);
        while (self.at as usize) + 1 < n {
            let i = self.at as usize;
            let k = (self.at - i as f64) as f32;
            for c in 0..2 {
                out.push(self.left[i * 2 + c] * (1.0 - k) + self.left[i * 2 + 2 + c] * k);
            }
            self.at += self.step;
        }
        let used = (self.at as usize).min(n);
        self.left.drain(..used * 2);
        self.at -= used as f64;
        out
    }
}

// ───────────── pictures ─────────────

/// A picture Windows has a codec for (HEIC, AVIF, TIFF, camera RAW), as RGBA and upright.
pub fn picture(data: &[u8]) -> Result<image::RgbaImage> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let s = f.CreateStream()?;
        s.InitializeFromMemory(data)?;
        let d = f.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand).map_err(|_| anyhow!("Windows has no codec for this picture"))?;
        let frame = d.GetFrame(0)?;
        // which way up it was taken
        let turn = frame
            .GetMetadataQueryReader()
            .ok()
            .and_then(|m| {
                [windows::core::w!("System.Photo.Orientation")].iter().find_map(|k| {
                    let mut v = PROPVARIANT::default();
                    m.GetMetadataByName(*k, &mut v).ok()?;
                    Some(v.Anonymous.Anonymous.Anonymous.uiVal)
                })
            })
            .unwrap_or(1);
        // HEIC and AVIF come out upright already; what the camera noted beside it would turn them twice
        let turn = if data.get(4..8) == Some(b"ftyp") { 1 } else { turn };
        let c = f.CreateFormatConverter()?;
        c.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut w, mut h) = (0, 0);
        c.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 || w as u64 * h as u64 > 200_000_000 {
            bail!("the picture has an odd size");
        }
        let mut px = vec![0u8; w as usize * h as usize * 4];
        c.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        let img = image::RgbaImage::from_raw(w, h, px).ok_or_else(|| anyhow!("the picture is broken"))?;
        let mut img = image::DynamicImage::ImageRgba8(img);
        if let Some(o) = image::metadata::Orientation::from_exif(turn as u8) {
            img.apply_orientation(o);
        }
        Ok(img.into_rgba8())
    }
}
