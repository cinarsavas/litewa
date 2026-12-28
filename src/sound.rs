//! Synthesised UI sounds: message "pop", incoming-call ringtone, outgoing ringback.
//! No audio files to ship; everything is generated at 16 kHz and played through cpal.

use crate::audio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const RATE: f32 = 16_000.0;

fn tone(freqs: &[(f32, f32)], vol: f32) -> Vec<i16> {
    // (frequency Hz, duration s) segments with soft attack/release
    let mut out = Vec::new();
    for &(f, d) in freqs {
        let n = (d * RATE) as usize;
        for i in 0..n {
            let t = i as f32 / RATE;
            let env = (i as f32 / 160.0).min(1.0) * ((n - i) as f32 / 400.0).min(1.0);
            let s = if f > 0.0 { (t * f * std::f32::consts::TAU).sin() + 0.25 * (t * f * 2.0 * std::f32::consts::TAU).sin() } else { 0.0 };
            out.push((s * env * vol * 22_000.0) as i16);
        }
    }
    out
}

fn play_blocking(pcm: Vec<i16>, stop: &AtomicBool) {
    // the output device can be busy for a moment (another app, a device switch): try again
    let mut io = None;
    for attempt in 0..4 {
        match audio::start_speaker() {
            Ok(x) => {
                io = Some(x);
                break;
            }
            Err(e) => {
                log::warn!("sound: speaker not available (try {}): {e:#}", attempt + 1);
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    let Some((_io, tx)) = io else { return };
    // a short silent lead-in: sleeping / Bluetooth outputs drop the first moments while they
    // wake up, which used to swallow short notification sounds completely
    let lead = vec![0i16; audio::FRAME * 4];
    for chunk in lead.chunks(audio::FRAME).chain(pcm.chunks(audio::FRAME)) {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let mut f = chunk.to_vec();
        f.resize(audio::FRAME, 0);
        if tx.send_blocking(f).is_err() {
            log::warn!("sound: speaker stopped while playing");
            return;
        }
        std::thread::sleep(Duration::from_millis(58));
    }
    // let the device's buffer drain before closing (Bluetooth buffers a lot)
    std::thread::sleep(Duration::from_millis(800));
}

#[derive(Clone, Copy)]
enum Voice {
    Soft,
    Bell,
    Marimba,
    Pluck,
    Beep,
}

/// One synthesised note with a voice-specific timbre and envelope.
fn note(out: &mut Vec<i16>, f: f32, d: f32, v: Voice, vol: f32) {
    let n = (d * RATE) as usize;
    let tau = std::f32::consts::TAU;
    for i in 0..n {
        let t = i as f32 / RATE;
        let attack = (i as f32 / 80.0).min(1.0);
        let release = ((n - i) as f32 / 240.0).min(1.0);
        let s = if f <= 0.0 {
            0.0
        } else {
            match v {
                Voice::Soft => ((t * f * tau).sin() + 0.2 * (t * f * 2.0 * tau).sin()) * (1.0 - t / d).max(0.0).powf(0.6),
                Voice::Bell => {
                    // inharmonic partials, long ring
                    let e = (-t * 3.5).exp();
                    ((t * f * tau).sin() + 0.5 * (t * f * 2.0 * tau).sin() * (-t * 6.0).exp() + 0.35 * (t * f * 2.76 * tau).sin() * (-t * 8.0).exp() + 0.15 * (t * f * 5.4 * tau).sin() * (-t * 14.0).exp()) * e
                }
                Voice::Marimba => ((t * f * tau).sin() + 0.3 * (t * f * 4.0 * tau).sin() * (-t * 40.0).exp()) * (-t * 9.0).exp(),
                Voice::Pluck => ((t * f * tau).sin() + 0.4 * (t * f * 2.0 * tau).sin() * (-t * 12.0).exp() + 0.2 * (t * f * 3.0 * tau).sin() * (-t * 18.0).exp()) * (-t * 7.0).exp(),
                Voice::Beep => ((t * f * tau).sin() + 0.15 * (t * f * 3.0 * tau).sin()) * 0.8,
            }
        };
        out.push((s * attack * release * vol * 20_000.0).clamp(-32000.0, 32000.0) as i16);
    }
}

fn melody(notes: &[(f32, f32)], v: Voice, vol: f32) -> Vec<i16> {
    let mut out = Vec::new();
    for &(f, d) in notes {
        note(&mut out, f, d, v, vol);
    }
    out
}

/// Pick-able message sounds (index → name). `CUSTOM` = the user's own file.
pub const MESSAGE_SOUNDS: [&str; 10] = ["Pop", "Chime", "Marimba", "Bubble", "Ding", "Glass", "Tri-tone", "Drop", "Knock", "Sparkle"];
/// Pick-able ringtones.
pub const RINGTONES: [&str; 10] = ["Classic", "Marimba", "Digital", "Bells", "Soft", "Old phone", "Synth", "Harp", "Xylophone", "Pulse"];
pub const CUSTOM: u8 = 255;

pub static MESSAGE_SOUND: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub static RINGTONE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Imported sounds, already decoded (16 kHz mono).
static CUSTOM_MSG: parking_lot::Mutex<Option<Arc<Vec<i16>>>> = parking_lot::Mutex::new(None);
static CUSTOM_RING: parking_lot::Mutex<Option<Arc<Vec<i16>>>> = parking_lot::Mutex::new(None);

fn sweep(f0: f32, f1: f32, d: f32, vol: f32) -> Vec<i16> {
    let n = (d * RATE) as usize;
    let mut ph = 0.0f32;
    (0..n)
        .map(|k| {
            let t = k as f32 / n as f32;
            ph += (f0 + (f1 - f0) * t * t) / RATE;
            let env = (k as f32 / 60.0).min(1.0) * (1.0 - t).powf(1.5);
            ((ph * std::f32::consts::TAU).sin() * env * vol * 20_000.0) as i16
        })
        .collect()
}

fn message_pcm(i: u8) -> Vec<i16> {
    if i == CUSTOM
        && let Some(p) = CUSTOM_MSG.lock().clone()
    {
        return (*p).clone();
    }
    match i {
        1 => melody(&[(1318.5, 0.12), (1760.0, 0.5)], Voice::Bell, 0.3),
        2 => melody(&[(1046.5, 0.09), (1318.5, 0.09), (1568.0, 0.3)], Voice::Marimba, 0.45),
        3 => sweep(500.0, 1400.0, 0.16, 0.4),
        4 => melody(&[(1174.7, 0.08), (1568.0, 0.45)], Voice::Pluck, 0.45),
        5 => melody(&[(2093.0, 0.06), (2637.0, 0.5)], Voice::Bell, 0.22),
        6 => melody(&[(1318.5, 0.11), (1046.5, 0.11), (1568.0, 0.35)], Voice::Pluck, 0.4),
        7 => sweep(1300.0, 450.0, 0.18, 0.45),
        8 => melody(&[(220.0, 0.06), (0.0, 0.05), (220.0, 0.12)], Voice::Marimba, 0.8),
        9 => melody(&[(1568.0, 0.05), (2093.0, 0.05), (2637.0, 0.05), (3136.0, 0.3)], Voice::Bell, 0.18),
        _ => tone(&[(880.0, 0.07), (1318.5, 0.11)], 0.35),
    }
}

fn ring_pcm(i: u8) -> (Vec<i16>, Duration) {
    if i == CUSTOM
        && let Some(p) = CUSTOM_RING.lock().clone()
    {
        return ((*p).clone(), Duration::from_millis(400));
    }
    match i {
        1 => (melody(&[(784.0, 0.13), (987.8, 0.13), (1174.7, 0.13), (1568.0, 0.3), (1174.7, 0.13), (1568.0, 0.45)], Voice::Marimba, 0.5), Duration::from_millis(700)),
        2 => (melody(&[(1400.0, 0.08), (0.0, 0.05), (1400.0, 0.08), (0.0, 0.05), (1400.0, 0.08), (0.0, 0.3), (1800.0, 0.08), (0.0, 0.05), (1800.0, 0.08)], Voice::Beep, 0.22), Duration::from_millis(900)),
        3 => (melody(&[(1046.5, 0.35), (1318.5, 0.35), (1568.0, 0.35), (2093.0, 0.8)], Voice::Bell, 0.3), Duration::from_millis(600)),
        4 => (melody(&[(523.3, 0.4), (659.3, 0.4), (784.0, 0.4), (659.3, 0.6)], Voice::Soft, 0.35), Duration::from_millis(900)),
        5 => {
            // classic bell phone: 440+480 Hz warble, 2 s
            let n = (2.0 * RATE) as usize;
            let pcm = (0..n)
                .map(|k| {
                    let t = k as f32 / RATE;
                    let on = ((t * 20.0) as i32) % 2 == 0;
                    let v = if on { ((t * 440.0 * std::f32::consts::TAU).sin() + (t * 480.0 * std::f32::consts::TAU).sin()) * 0.5 } else { 0.0 };
                    (v * 0.3 * 20_000.0) as i16
                })
                .collect();
            (pcm, Duration::from_millis(1800))
        }
        6 => (melody(&[(440.0, 0.12), (554.4, 0.12), (659.3, 0.12), (880.0, 0.12), (659.3, 0.12), (554.4, 0.12), (440.0, 0.3)], Voice::Beep, 0.25), Duration::from_millis(700)),
        7 => (melody(&[(523.3, 0.12), (659.3, 0.12), (784.0, 0.12), (1046.5, 0.12), (1318.5, 0.12), (1568.0, 0.5)], Voice::Pluck, 0.4), Duration::from_millis(900)),
        8 => (melody(&[(1568.0, 0.12), (1318.5, 0.12), (1046.5, 0.12), (1318.5, 0.12), (1568.0, 0.12), (2093.0, 0.4)], Voice::Marimba, 0.5), Duration::from_millis(800)),
        9 => (melody(&[(880.0, 0.1), (0.0, 0.1), (880.0, 0.1), (0.0, 0.1), (880.0, 0.1), (0.0, 0.1), (1174.7, 0.35)], Voice::Soft, 0.4), Duration::from_millis(900)),
        _ => {
            let notes = [(659.3, 0.14), (0.0, 0.04), (784.0, 0.14), (0.0, 0.04), (1046.5, 0.22), (0.0, 0.25), (659.3, 0.14), (0.0, 0.04), (784.0, 0.14), (0.0, 0.04), (1046.5, 0.22)];
            (tone(&notes, 0.45), Duration::from_millis(1200))
        }
    }
}

fn read_mono(path: &std::path::Path, max_secs: f32) -> anyhow::Result<(Vec<f32>, f32)> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;
    let file = std::fs::File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())?;
    let mut format = probed.format;
    let track = format.default_track().ok_or_else(|| anyhow::anyhow!("no audio track"))?;
    let tid = track.id;
    let mut dec = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let src_rate = track.codec_params.sample_rate.unwrap_or(44_100) as f32;
    let mut mono: Vec<f32> = Vec::new();
    let max_in = (max_secs * src_rate) as usize;
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != tid {
            continue;
        }
        let Ok(buf) = dec.decode(&packet) else { continue };
        let spec = *buf.spec();
        let ch = spec.channels.count().max(1);
        let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
        sb.copy_interleaved_ref(buf);
        for fr in sb.samples().chunks(ch) {
            mono.push(fr.iter().sum::<f32>() / ch as f32);
        }
        if mono.len() >= max_in {
            break;
        }
    }
    mono.truncate(max_in);
    if mono.is_empty() {
        anyhow::bail!("no audio in that file");
    }
    Ok((mono, src_rate))
}

/// Any sound (or the sound of a video) in full quality: stereo at 48 kHz, at most `max_secs`.
pub fn decode_full(path: &std::path::Path, max_secs: f32) -> anyhow::Result<Vec<f32>> {
    if let Some(v) = std::fs::read(path).ok().filter(|b| b.starts_with(b"OggS")).and_then(|b| crate::voice::decode_ogg_full(&b).ok()) {
        return Ok(v);
    }
    let own = || read_mono(path, max_secs).map(|(v, r)| (v.iter().flat_map(|s| [*s, *s]).collect(), r as f64));
    let (pcm, rate) = crate::mf::sound(path, max_secs as f64, &|| false).or_else(|_| own())?;
    if rate == 48_000.0 {
        return Ok(pcm);
    }
    let n = pcm.len() / 2;
    let len = (n as f64 * 48_000.0 / rate) as usize;
    Ok((0..len)
        .flat_map(|i| {
            let x = i as f64 * rate / 48_000.0;
            let a = (x as usize).min(n - 1);
            let (b, k) = ((a + 1).min(n - 1), (x - a as f64) as f32);
            [pcm[a * 2] * (1.0 - k) + pcm[b * 2] * k, pcm[a * 2 + 1] * (1.0 - k) + pcm[b * 2 + 1] * k]
        })
        .collect())
}

/// Decode any audio file (mp3, wav, ogg, flac, m4a…) to 16 kHz mono, at most `max_secs`.
pub fn decode_file(path: &std::path::Path, max_secs: f32) -> anyhow::Result<Vec<i16>> {
    // what we can't read ourselves (WMA, AMR, the sound of an MKV…), Windows often can
    let windows = || crate::mf::sound(path, max_secs as f64, &|| false).map(|(v, r)| (v.chunks_exact(2).map(|c| (c[0] + c[1]) / 2.0).collect::<Vec<f32>>(), r as f32));
    let (mono, src_rate) = if crate::player::foreign(path) { windows().or_else(|_| read_mono(path, max_secs)) } else { read_mono(path, max_secs).or_else(|_| windows()) }?;
    // resample (linear) + normalise a bit + fade the end
    let n = (mono.len() as f32 * RATE / src_rate) as usize;
    let peak = mono.iter().fold(0.0f32, |m, v| m.max(v.abs())).max(0.05);
    let gain = (0.8 / peak).min(4.0);
    let fade = (0.15 * RATE) as usize;
    Ok((0..n)
        .map(|i| {
            let x = i as f32 * src_rate / RATE;
            let a = x as usize;
            let f = x - a as f32;
            let v = mono[a.min(mono.len() - 1)] * (1.0 - f) + mono[(a + 1).min(mono.len() - 1)] * f;
            let env = if i + fade > n { (n - i) as f32 / fade as f32 } else { 1.0 };
            (v * gain * env * 32_000.0).clamp(-32_000.0, 32_000.0) as i16
        })
        .collect())
}

/// Load (or clear) an imported sound. `ring` = ringtone, else message sound.
pub fn set_custom(ring: bool, path: Option<&std::path::Path>) -> anyhow::Result<()> {
    let slot = if ring { &CUSTOM_RING } else { &CUSTOM_MSG };
    match path {
        None => *slot.lock() = None,
        Some(p) => {
            let pcm = decode_file(p, if ring { 30.0 } else { 4.0 })?;
            *slot.lock() = Some(Arc::new(pcm));
        }
    }
    Ok(())
}

/// The chosen new-message sound.
pub fn message() {
    let i = MESSAGE_SOUND.load(Ordering::Relaxed);
    std::thread::spawn(move || play_blocking(message_pcm(i), &AtomicBool::new(false)));
}

static PREVIEW: parking_lot::Mutex<Option<Arc<AtomicBool>>> = parking_lot::Mutex::new(None);

fn preview(pcm: Vec<i16>) {
    // a new preview stops the previous one
    if let Some(s) = PREVIEW.lock().take() {
        s.store(true, Ordering::Relaxed);
    }
    let stop = Arc::new(AtomicBool::new(false));
    *PREVIEW.lock() = Some(stop.clone());
    std::thread::spawn(move || play_blocking(pcm, &stop));
}

/// Play a ringtone once (settings preview).
pub fn preview_ring(i: u8) {
    preview(ring_pcm(i).0);
}

/// Play a message sound (settings preview).
pub fn preview_message(i: u8) {
    preview(message_pcm(i));
}


/// Looping sound until the guard is dropped.
pub struct Loop {
    stop: Arc<AtomicBool>,
}

impl Drop for Loop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn looping(pattern: Vec<i16>, gap: Duration) -> Loop {
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    std::thread::spawn(move || {
        while !s2.load(Ordering::Relaxed) {
            play_blocking(pattern.clone(), &s2);
            let mut waited = Duration::ZERO;
            while waited < gap && !s2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
                waited += Duration::from_millis(50);
            }
        }
    });
    Loop { stop }
}

/// Incoming call ringtone (the one picked in Settings).
pub fn ringtone() -> Loop {
    let (pcm, gap) = ring_pcm(RINGTONE.load(Ordering::Relaxed));
    looping(pcm, gap)
}

/// Outgoing call ringback (European 425 Hz, 1 s on / 4 s off).
pub fn ringback() -> Loop {
    looping(tone(&[(425.0, 1.0)], 0.25), Duration::from_secs(4))
}

#[cfg(test)]
mod tests {
    #[test]
    fn imports_a_wav() {
        // 0.5 s of 440 Hz, 44.1 kHz stereo 16-bit
        let (rate, n) = (44_100u32, 22_050usize);
        let mut data = Vec::new();
        for i in 0..n {
            let v = ((i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 12_000.0) as i16;
            data.extend_from_slice(&v.to_le_bytes());
            data.extend_from_slice(&v.to_le_bytes());
        }
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 4).to_le_bytes());
        w.extend_from_slice(&4u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(data.len() as u32).to_le_bytes());
        w.extend_from_slice(&data);
        let p = std::env::temp_dir().join("lw-test.wav");
        std::fs::write(&p, w).unwrap();
        let pcm = super::decode_file(&p, 4.0).unwrap();
        assert!((7_900..8_100).contains(&pcm.len()), "{}", pcm.len());
        assert!(pcm.iter().any(|v| v.abs() > 20_000));
    }
}
