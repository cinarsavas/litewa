//! Voice notes: record from the mic into Ogg/Opus (what WhatsApp uses), and play them back
//! in-app. Pure-Rust Opus (opus-pure), so no C codec to build.

use crate::audio;
use anyhow::{Result, anyhow};
use opus_pure::{Application, MAX_PACKET_BYTES, OggOpusReader, OggOpusWriter, OpusDecoder, OpusEncoder, OpusHead, Trim};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const RATE: i32 = 16_000;
const OPUS_FRAME: usize = 320; // 20 ms @ 16 kHz

pub struct Recorder {
    _mic: audio::AudioIo,
    samples: Arc<Mutex<Vec<i16>>>,
    /// how loud each 60 ms of it was so far (0..1), for the live wave
    pub levels: Arc<Mutex<Vec<f32>>>,
    started: Instant,
    stop: Arc<AtomicBool>,
}

#[derive(Debug)]
pub struct VoiceNote {
    pub ogg: Vec<u8>,
    pub seconds: u32,
    pub waveform: Vec<u8>,
}

impl Recorder {
    pub fn start(repaint: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let (mic, rx) = audio::start_mic()?;
        let samples = Arc::new(Mutex::new(Vec::<i16>::with_capacity(RATE as usize * 60)));
        let levels = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s2, l2, st2) = (samples.clone(), levels.clone(), stop.clone());
        std::thread::spawn(move || {
            while !st2.load(Ordering::Relaxed) {
                let Ok(f) = rx.recv_blocking() else { break };
                l2.lock().push(height(rms(&f), 6000.0));
                s2.lock().extend_from_slice(&f);
                repaint();
            }
        });
        Ok(Self { _mic: mic, samples, levels, started: Instant::now(), stop })
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Stop, and give back what was recorded.
    pub fn samples(self) -> Vec<i16> {
        self.stop.store(true, Ordering::Relaxed);
        std::mem::take(&mut *self.samples.lock())
    }

    /// Stop and encode. Returns None for recordings under half a second.
    pub fn finish(self) -> Result<Option<VoiceNote>> {
        self.stop.store(true, Ordering::Relaxed);
        let pcm = std::mem::take(&mut *self.samples.lock());
        drop(self);
        if pcm.len() < (RATE as usize) / 2 {
            return Ok(None);
        }
        Ok(Some(encode(&pcm)?))
    }
}

pub fn encode(pcm: &[i16]) -> Result<VoiceNote> {
    encode_as(pcm, Application::Voip, 24_000)
}

/// Music and effects (the sound of a sticker): stereo at 48 kHz.
pub fn encode_sound(pcm: &[f32]) -> Result<Vec<u8>> {
    const FRAME: usize = 960; // 20 ms
    let mut enc = OpusEncoder::new(48_000, 2, Application::Audio).map_err(|e| anyhow!("opus: {e}"))?;
    enc.bitrate_bps = 112_000;
    let head = OpusHead::for_encoder(&enc, 48_000);
    let pre_skip = head.pre_skip as usize;
    let mut out = Vec::new();
    let mut w = OggOpusWriter::new(&mut out, head).map_err(|e| anyhow!("ogg: {e}"))?;
    let mut f = pcm.to_vec();
    f.resize((f.len() / 2 + pre_skip).div_ceil(FRAME) * FRAME * 2, 0.0);
    let mut packet = vec![0u8; MAX_PACKET_BYTES];
    for block in f.chunks_exact(FRAME * 2) {
        let n = enc.encode(block, FRAME, &mut packet).map_err(|e| anyhow!("encode: {e}"))?;
        w.write_packet(&packet[..n]).map_err(|e| anyhow!("ogg write: {e}"))?;
    }
    w.finish().map_err(|e| anyhow!("ogg finish: {e}"))?;
    Ok(out)
}

fn encode_as(pcm: &[i16], what: Application, bitrate: i32) -> Result<VoiceNote> {
    let mut enc = OpusEncoder::new(RATE, 1, what).map_err(|e| anyhow!("opus: {e}"))?;
    enc.bitrate_bps = bitrate;
    let head = OpusHead::for_encoder(&enc, RATE as u32);
    let pre_skip = head.pre_skip as usize / 3; // 48 kHz ticks -> 16 kHz samples
    let mut out = Vec::new();
    {
        let mut w = OggOpusWriter::new(&mut out, head).map_err(|e| anyhow!("ogg: {e}"))?;
        let mut f: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
        f.resize((f.len() + pre_skip).div_ceil(OPUS_FRAME) * OPUS_FRAME, 0.0);
        let mut packet = vec![0u8; MAX_PACKET_BYTES];
        for block in f.chunks_exact(OPUS_FRAME) {
            let n = enc.encode(block, OPUS_FRAME, &mut packet).map_err(|e| anyhow!("encode: {e}"))?;
            w.write_packet(&packet[..n]).map_err(|e| anyhow!("ogg write: {e}"))?;
        }
        w.finish().map_err(|e| anyhow!("ogg finish: {e}"))?;
    }
    Ok(VoiceNote { ogg: out, seconds: (pcm.len() as u32).div_ceil(RATE as u32), waveform: waveform(pcm) })
}

fn rms(pcm: &[i16]) -> f32 {
    (pcm.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / pcm.len().max(1) as f64).sqrt() as f32
}

/// How tall a sound of loudness `rms` is drawn next to the loudest one, the way ears judge it:
/// a tenth of the strength still sounds (and looks) about half as loud, pauses are flat.
fn height(rms: f32, loudest: f32) -> f32 {
    let db = 20.0 * (rms.max(1.0) / loudest.max(1.0)).log10();
    (1.0 + db / 32.0).clamp(0.0, 1.0)
}

/// The sound as `bars` heights (0..1), each the real loudness of its part of the message.
pub fn wave(pcm: &[i16], bars: usize) -> Vec<f32> {
    let part = |i: usize| i * pcm.len() / bars;
    let loud: Vec<f32> = (0..bars).map(|i| rms(&pcm[part(i)..part(i + 1)])).collect();
    // at least this loud, so the hiss of an empty recording isn't blown up
    let loudest = loud.iter().copied().fold(300.0, f32::max);
    loud.iter().map(|r| height(*r, loudest)).collect()
}

/// The same for the wave the sender's phone put into the message (values 0..=100), for messages
/// that aren't downloaded yet.
pub fn wave_from_sender(w: &[u8], bars: usize) -> Vec<f32> {
    let most = w.iter().copied().max().unwrap_or(0).max(1) as f32;
    (0..bars)
        .map(|i| {
            let (a, b) = (i * w.len() / bars, ((i + 1) * w.len()).div_ceil(bars));
            w.get(a..b).and_then(|p| p.iter().max()).map_or(0.0, |m| *m as f32 / most)
        })
        .collect()
}

/// WhatsApp's 64-bar waveform (values 0..=100), sent along with our own messages.
fn waveform(pcm: &[i16]) -> Vec<u8> {
    wave(pcm, 64).iter().map(|h| (h * 100.0) as u8).collect()
}

/// Decode an Ogg/Opus file to 16 kHz mono.
pub fn decode_ogg(bytes: &[u8]) -> Result<Vec<i16>> {
    let (pcm, ch) = decode_at(bytes, RATE)?;
    Ok(pcm.chunks(ch).map(|f| ((f.iter().sum::<f32>() / ch as f32).clamp(-1.0, 1.0) * 32767.0) as i16).collect())
}

/// Decode an Ogg/Opus file in full quality: stereo at 48 kHz.
pub fn decode_ogg_full(bytes: &[u8]) -> Result<Vec<f32>> {
    let (pcm, ch) = decode_at(bytes, 48_000)?;
    Ok(pcm.chunks(ch).flat_map(|f| [f[0], *f.get(1).unwrap_or(&f[0])]).collect())
}

fn decode_at(bytes: &[u8], rate: i32) -> Result<(Vec<f32>, usize)> {
    let mut r = OggOpusReader::new(std::io::Cursor::new(bytes)).map_err(|e| anyhow!("not an ogg/opus file: {e}"))?;
    let channels = r.head().channel_count as usize;
    let mut dec = OpusDecoder::new(rate, channels).map_err(|e| anyhow!("{e}"))?;
    let mut trim = Trim::new(r.head(), rate, channels).map_err(|e| anyhow!("{e}"))?;
    let mut out = Vec::new();
    let mut buf = vec![0f32; 5760 * channels];
    while let Some(p) = r.read_packet().map_err(|e| anyhow!("{e}"))? {
        let n = dec.decode(&p.data, 5760, &mut buf).map_err(|e| anyhow!("{e}"))?;
        let kept = trim.keep(&p, &buf[..n * channels]);
        out.extend_from_slice(kept);
    }
    Ok((out, channels))
}

/// Lets the call engine play phones that send plain Opus instead of WhatsApp's own codec.
pub fn register_call_decoder() {
    let _ = whatsapp_rust::voip::OPUS_DECODER.set(|| {
        let mut dec = OpusDecoder::new(RATE, 1).ok();
        let mut buf = vec![0f32; 5760];
        Box::new(move |packet| {
            let n = dec.as_mut().and_then(|d| d.decode(packet, 5760, &mut buf).ok()).unwrap_or(0);
            buf[..n].iter().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect()
        })
    });
}

/// In-app player for one voice note.
pub struct Player {
    pub id: String,
    pub total: Duration,
    pos_samples: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    seek: Arc<AtomicU64>,
    speed: Arc<std::sync::atomic::AtomicU32>,
}

const NO_SEEK: u64 = u64::MAX;

impl Player {
    pub fn start(id: String, pcm: Vec<i16>, repaint: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let (io, tx) = audio::start_speaker()?;
        let total = Duration::from_secs_f64(pcm.len() as f64 / RATE as f64);
        let pos = Arc::new(AtomicU64::new(0));
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let seek = Arc::new(AtomicU64::new(NO_SEEK));
        let speed = Arc::new(std::sync::atomic::AtomicU32::new(100));
        let (p2, pa2, s2, d2, sk2, sp2) = (pos.clone(), paused.clone(), stop.clone(), done.clone(), seek.clone(), speed.clone());
        std::thread::spawn(move || {
            let _io = io;
            let frame = audio::FRAME;
            let period = Duration::from_millis(60);
            let mut next = Instant::now();
            // time-stretch (keeps the pitch): 50% overlap-add of Hann-windowed grains
            const G: usize = 480;
            const HO: usize = G / 2;
            let win: Vec<f32> = (0..G).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / G as f32).cos()).collect();
            let mut pos_f = 0.0f64;
            let mut tail = vec![0.0f32; HO];
            let mut out: std::collections::VecDeque<f32> = Default::default();
            while (pos_f as usize) < pcm.len() && !s2.load(Ordering::Relaxed) {
                let sk = sk2.swap(NO_SEEK, Ordering::Relaxed);
                if sk != NO_SEEK {
                    pos_f = (sk as f64).min(pcm.len() as f64);
                    out.clear();
                    tail.iter_mut().for_each(|t| *t = 0.0);
                    p2.store(pos_f as u64, Ordering::Relaxed);
                }
                if pa2.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(30));
                    next = Instant::now();
                    continue;
                }
                let speed = sp2.load(Ordering::Relaxed) as f64 / 100.0;
                let f: Vec<i16> = if (speed - 1.0).abs() < 0.01 && out.is_empty() {
                    let i = pos_f as usize;
                    let end = (i + frame).min(pcm.len());
                    let mut f = pcm[i..end].to_vec();
                    f.resize(frame, 0);
                    pos_f = end as f64;
                    f
                } else {
                    while out.len() < frame && (pos_f as usize) < pcm.len() {
                        let st = pos_f as usize;
                        let grain: Vec<f32> = (0..G).map(|k| pcm.get(st + k).copied().unwrap_or(0) as f32 * win[k]).collect();
                        for k in 0..HO {
                            out.push_back(tail[k] + grain[k]);
                        }
                        tail.copy_from_slice(&grain[HO..]);
                        pos_f += HO as f64 * speed;
                    }
                    let mut f: Vec<i16> = (0..frame).map(|_| out.pop_front().unwrap_or(0.0).clamp(-32768.0, 32767.0) as i16).collect();
                    f.resize(frame, 0);
                    f
                };
                let _ = tx.send_blocking(f);
                p2.store((pos_f as u64).min(pcm.len() as u64), Ordering::Relaxed);
                repaint();
                next += period;
                if let Some(d) = next.checked_duration_since(Instant::now()) {
                    std::thread::sleep(d);
                }
            }
            std::thread::sleep(Duration::from_millis(250)); // let the jitter buffer drain
            d2.store(true, Ordering::Relaxed);
            repaint();
        });
        Ok(Self { id, total, pos_samples: pos, paused, stop, done, seek, speed })
    }

    pub fn position(&self) -> Duration {
        Duration::from_secs_f64(self.pos_samples.load(Ordering::Relaxed) as f64 / RATE as f64)
    }
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }
    pub fn toggle_pause(&self) {
        self.paused.fetch_xor(true, Ordering::Relaxed);
    }
    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
    /// Jump to a fraction (0..1) of the note.
    pub fn seek(&self, frac: f32) {
        let s = (frac.clamp(0.0, 1.0) as f64 * self.total.as_secs_f64() * RATE as f64) as u64;
        self.pos_samples.store(s, Ordering::Relaxed);
        self.seek.store(s, Ordering::Relaxed);
    }
    pub fn set_speed(&self, x: f32) {
        self.speed.store((x * 100.0).round() as u32, Ordering::Relaxed);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_wave_is_the_sound() {
        // loud, silent, half as loud: also after having been a real voice message file
        let tone = |i: usize, a: f32| ((i as f32 * 300.0 * 2.0 * std::f32::consts::PI / 16_000.0).sin() * a) as i16;
        let pcm: Vec<i16> = (0..48_000).map(|i| tone(i, [16_000.0, 0.0, 5_000.0][i / 16_000])).collect();
        for sound in [pcm.clone(), super::decode_ogg(&super::encode(&pcm).unwrap().ogg).unwrap()] {
            let w = super::wave(&sound, 48);
            assert!(w[2..14].iter().all(|h| *h > 0.93), "loud part: {:?}", &w[2..14]);
            assert!(w[18..30].iter().all(|h| *h < 0.1), "pause: {:?}", &w[18..30]);
            assert!(w[34..46].iter().all(|h| (0.6..0.85).contains(h)), "quieter part: {:?}", &w[34..46]);
        }
        let sent = super::wave_from_sender(&super::encode(&pcm).unwrap().waveform, 48);
        assert!(sent[5] > 0.9 && sent[24] < 0.1 && (0.6..0.85).contains(&sent[40]));
        assert_eq!(super::wave_from_sender(&[], 48), vec![0.0; 48]);
        assert_eq!(super::wave(&[], 48).len(), 48);
    }

    #[test]
    fn ogg_roundtrip() {
        // 1 s of a 440 Hz tone
        let pcm: Vec<i16> = (0..16_000).map(|i| ((i as f32 * 440.0 * 2.0 * std::f32::consts::PI / 16_000.0).sin() * 12_000.0) as i16).collect();
        let note = super::encode(&pcm).unwrap();
        assert_eq!(note.seconds, 1);
        assert_eq!(note.waveform.len(), 64);
        assert!(note.ogg.starts_with(b"OggS"));
        let back = super::decode_ogg(&note.ogg).unwrap();
        assert!((back.len() as i64 - 16_000).abs() < 400, "decoded {} samples", back.len());
        let energy: f64 = back.iter().map(|&s| (s as f64).abs()).sum::<f64>() / back.len() as f64;
        assert!(energy > 2000.0, "decoded audio is too quiet: {energy}");
    }
}
