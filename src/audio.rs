//! Microphone/speaker plumbing for calls and voice notes. WhatsApp's media engine wants 16 kHz
//! mono i16 in 960-sample (60 ms) frames; sound cards usually run at 44.1/48 kHz stereo f32.
//! The signal processing (resampling, noise suppression, levelling, playout) is in `dsp.rs`.

use crate::dsp;
use anyhow::{Context as _, Result, anyhow};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::sync::mpsc;

pub const RATE: u32 = 16_000;
pub const FRAME: usize = 960;

/// Owns the audio streams on their own thread (cpal streams aren't Send on every platform).
/// Dropping it stops capture and playback.
pub struct AudioIo {
    stop: Option<mpsc::Sender<()>>,
}

impl Drop for AudioIo {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

/// Start mic + speaker. Returns the IO guard plus the channels the call engine plugs into.
pub fn start() -> Result<(AudioIo, async_channel::Receiver<Vec<i16>>, async_channel::Sender<Vec<i16>>)> {
    let (mic_tx, mic_rx) = async_channel::bounded::<Vec<i16>>(8);
    let (play_tx, play_rx) = async_channel::bounded::<Vec<i16>>(8);
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();

    std::thread::Builder::new()
        .name("call-audio".into())
        .spawn(move || {
            let streams = (|| -> Result<(cpal::Stream, cpal::Stream)> {
                let host = cpal::default_host();
                let input = pick_input(&host)?;
                let output = pick_output(&host)?;
                let on = |f: &std::sync::atomic::AtomicBool| f.load(std::sync::atomic::Ordering::Relaxed);
                let played = on(&ECHO_CANCELLATION).then(dsp::EchoRef::default);
                let i = build_input(&input, mic_tx, dsp::Clean { call: true, noise: on(&NOISE_SUPPRESSION), echo: played.clone() }).context("microphone")?;
                let o = build_output(&output, play_rx, dsp::Playout::CALL, played).context("speaker")?;
                i.play().map_err(|e| anyhow!("start mic: {e}"))?;
                o.play().map_err(|e| anyhow!("start speaker: {e}"))?;
                Ok((i, o))
            })();
            match streams {
                Ok(s) => {
                    let _ = ready_tx.send(Ok(()));
                    let _ = stop_rx.recv(); // park until the call ends
                    drop(s);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        })?;
    ready_rx.recv().map_err(|_| anyhow!("audio thread died"))??;
    Ok((AudioIo { stop: Some(stop_tx) }, mic_rx, play_tx))
}

/// Mic only (voice notes). Frames are 16 kHz mono, 960 samples.
pub fn start_mic() -> Result<(AudioIo, async_channel::Receiver<Vec<i16>>)> {
    let (tx, rx) = async_channel::bounded::<Vec<i16>>(64);
    let io = spawn_streams(move || {
        let host = cpal::default_host();
        let input = pick_input(&host)?;
        let i = build_input(&input, tx, dsp::Clean::default()).context("microphone")?;
        i.play().map_err(|e| anyhow!("start mic: {e}"))?;
        Ok(vec![i])
    })?;
    Ok((io, rx))
}

/// Speaker only (voice note playback). Push 16 kHz mono frames into the returned sender.
pub fn start_speaker() -> Result<(AudioIo, async_channel::Sender<Vec<i16>>)> {
    let (tx, rx) = async_channel::bounded::<Vec<i16>>(4);
    let io = spawn_streams(move || {
        let host = cpal::default_host();
        let output = pick_output(&host)?;
        let o = build_output(&output, rx, dsp::Playout::NOTE, None).context("speaker")?;
        o.play().map_err(|e| anyhow!("start speaker: {e}"))?;
        Ok(vec![o])
    })?;
    Ok((io, tx))
}

fn spawn_streams(build: impl FnOnce() -> Result<Vec<cpal::Stream>> + Send + 'static) -> Result<AudioIo> {
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
    std::thread::Builder::new().name("audio".into()).spawn(move || match build() {
        Ok(streams) => {
            let _ = ready_tx.send(Ok(()));
            let _ = stop_rx.recv();
            drop(streams);
        }
        Err(e) => {
            let _ = ready_tx.send(Err(e));
        }
    })?;
    ready_rx.recv().map_err(|_| anyhow!("audio thread died"))??;
    Ok(AudioIo { stop: Some(stop_tx) })
}

fn build_input(dev: &cpal::Device, tx: async_channel::Sender<Vec<i16>>, clean: dsp::Clean) -> Result<cpal::Stream> {
    let cfg = dev.default_input_config().map_err(|e| anyhow!("{e}"))?;
    let fmt = cfg.sample_format();
    let config = cfg.config();
    macro_rules! go {
        ($t:ty) => {
            input_stream::<$t>(dev, config, tx, clean)
        };
    }
    match fmt {
        SampleFormat::F32 => go!(f32),
        SampleFormat::I16 => go!(i16),
        SampleFormat::I32 => go!(i32),
        SampleFormat::U16 => go!(u16),
        SampleFormat::F64 => go!(f64),
        other => Err(anyhow!("unsupported mic sample format {other:?}")),
    }
}

fn input_stream<T>(dev: &cpal::Device, config: cpal::StreamConfig, tx: async_channel::Sender<Vec<i16>>, clean: dsp::Clean) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = config.channels.max(1) as usize;
    let mut chain = dsp::MicChain::new(config.sample_rate, clean);
    let mut mono: Vec<f32> = Vec::with_capacity(4096);
    let mut out: Vec<f32> = Vec::with_capacity(4096);
    let mut frame: Vec<i16> = Vec::with_capacity(FRAME);
    let stream = dev
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _| {
                mono.clear();
                mono.extend(data.chunks(ch).map(|c| c.iter().map(|x| f32::from_sample(*x)).sum::<f32>() / ch as f32));
                out.clear();
                chain.process(&mono, &mut out);
                for &s in &out {
                    frame.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
                    if frame.len() == FRAME {
                        let _ = tx.try_send(std::mem::replace(&mut frame, Vec::with_capacity(FRAME)));
                    }
                }
            },
            |e| log::warn!("mic error: {e}"),
            None,
        )
        .map_err(|e| anyhow!("{e}"))?;
    Ok(stream)
}

fn build_output(dev: &cpal::Device, rx: async_channel::Receiver<Vec<i16>>, buffer: dsp::Playout, played: Option<dsp::EchoRef>) -> Result<cpal::Stream> {
    let cfg = dev.default_output_config().map_err(|e| anyhow!("{e}"))?;
    let fmt = cfg.sample_format();
    let config = cfg.config();
    macro_rules! go {
        ($t:ty) => {
            output_stream::<$t>(dev, config, rx, buffer, played)
        };
    }
    match fmt {
        SampleFormat::F32 => go!(f32),
        SampleFormat::I16 => go!(i16),
        SampleFormat::I32 => go!(i32),
        SampleFormat::U16 => go!(u16),
        SampleFormat::F64 => go!(f64),
        other => Err(anyhow!("unsupported speaker sample format {other:?}")),
    }
}

fn output_stream<T>(dev: &cpal::Device, config: cpal::StreamConfig, rx: async_channel::Receiver<Vec<i16>>, buffer: dsp::Playout, played: Option<dsp::EchoRef>) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = config.channels.max(1) as usize;
    let mut player = dsp::Player::new(config.sample_rate, buffer);
    let mut to48 = (config.sample_rate != 48_000).then(|| dsp::Resampler::new(config.sample_rate, 48_000));
    let (mut heard, mut tmp) = (Vec::with_capacity(4096), Vec::with_capacity(4096));
    let stream = dev
        .build_output_stream::<T, _, _>(
            config,
            move |out: &mut [T], _| {
                while let Ok(f) = rx.try_recv() {
                    player.push(&f);
                }
                heard.clear();
                for frame in out.chunks_mut(ch) {
                    let v = player.next();
                    heard.push(v);
                    let s = T::from_sample(v);
                    for o in frame.iter_mut() {
                        *o = s;
                    }
                }
                if let Some(p) = &played {
                    p.played(&heard, &mut to48, &mut tmp);
                }
            },
            |e| log::warn!("speaker error: {e}"),
            None,
        )
        .map_err(|e| anyhow!("{e}"))?;
    Ok(stream)
}


/// Settings → Calls: take background noise out of your microphone during calls.
pub static NOISE_SUPPRESSION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Settings → Calls: keep the other side from hearing themselves through your speakers.
pub static ECHO_CANCELLATION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Devices chosen in Settings (empty = system default).
pub static MIC: parking_lot::Mutex<String> = parking_lot::Mutex::new(String::new());
pub static SPEAKER: parking_lot::Mutex<String> = parking_lot::Mutex::new(String::new());

fn dev_name(d: &cpal::Device) -> String {
    use cpal::traits::DeviceTrait;
    d.description().map(|x| x.name().to_string()).unwrap_or_default()
}

pub(crate) fn pick_input(host: &cpal::Host) -> Result<cpal::Device> {
    use cpal::traits::HostTrait;
    let want = MIC.lock().clone();
    if !want.is_empty()
        && let Ok(mut it) = host.input_devices()
        && let Some(d) = it.find(|d| dev_name(d) == want)
    {
        return Ok(d);
    }
    host.default_input_device().ok_or_else(|| anyhow!("no microphone found"))
}

pub(crate) fn pick_output(host: &cpal::Host) -> Result<cpal::Device> {
    use cpal::traits::HostTrait;
    let want = SPEAKER.lock().clone();
    if !want.is_empty()
        && let Ok(mut it) = host.output_devices()
        && let Some(d) = it.find(|d| dev_name(d) == want)
    {
        return Ok(d);
    }
    host.default_output_device().ok_or_else(|| anyhow!("no speaker found"))
}

/// (microphones, speakers) by name, for Settings.
pub fn list_devices() -> (Vec<String>, Vec<String>) {
    use cpal::traits::HostTrait;
    let host = cpal::default_host();
    let ins = host.input_devices().map(|it| it.map(|d| dev_name(&d)).filter(|n| !n.is_empty()).collect()).unwrap_or_default();
    let outs = host.output_devices().map(|it| it.map(|d| dev_name(&d)).filter(|n| !n.is_empty()).collect()).unwrap_or_default();
    (ins, outs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole way a friend's voice takes through this PC during a call: into the call's speaker
    /// channel, and out of the real sound card (very quietly), as Windows records it there.
    #[test]
    #[ignore = "plays a quiet tone on the real sound card"]
    fn a_voice_in_a_call_comes_out_of_the_sound_card() {
        let host = cpal::default_host();
        let speaker = pick_output(&host).unwrap();
        println!("speaker: {}", dev_name(&speaker));
        let cfg = speaker.default_output_config().unwrap().config();
        let (rate, ch) = (cfg.sample_rate as f32, cfg.channels as usize);
        let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::<f32>::new()));
        let h = heard.clone();
        // an output device opened as input records what is being played on it
        let tap = speaker.build_input_stream::<f32, _, _>(cfg, move |d: &[f32], _| h.lock().extend(d.chunks(ch).map(|c| c[0])), |e| println!("{e}"), None).unwrap();
        tap.play().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        // how strong 6137 Hz is, in short pieces (the player runs a hair faster or slower to keep
        // up with the sound card, which would blur a long measurement); the middle one counts
        let level = || {
            let h = std::mem::take(&mut *heard.lock());
            let n = rate as usize / 50;
            let mut v: Vec<f32> = h[h.len() / 4..]
                .chunks_exact(n)
                .map(|c| {
                    let (mut re, mut im) = (0.0f32, 0.0f32);
                    for (i, s) in c.iter().enumerate() {
                        let p = 2.0 * std::f32::consts::PI * 6137.0 * i as f32 / rate;
                        re += s * p.cos();
                        im += s * p.sin();
                    }
                    2.0 * re.hypot(im) / n as f32
                })
                .collect();
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        };
        let before = level();
        let (_io, mic, play) = start().unwrap();
        let (t0, mut n) = (std::time::Instant::now(), 0usize);
        for k in 0..150u64 {
            let f: Vec<i16> = (0..320).map(|i| ((2.0 * std::f32::consts::PI * 6137.0 * (n + i) as f32 / RATE as f32).sin() * 330.0) as i16).collect();
            n += 320;
            let _ = play.try_send(f); // as the call engine does
            std::thread::sleep((t0 + std::time::Duration::from_millis(20 * (k + 1))).saturating_duration_since(std::time::Instant::now()));
        }
        let during = level();
        println!("before {before:.4}, during {during:.4} (sent 0.0101); {} microphone frames", mic.len());
        assert!(during - before > 0.005, "nothing came out");
        assert!(!mic.is_empty(), "the microphone gave nothing");
    }
}
