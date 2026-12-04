//! Microphone/speaker plumbing for calls. WhatsApp's media engine wants 16 kHz mono i16 in
//! 960-sample (60 ms) frames; sound cards usually run at 44.1/48 kHz stereo f32, so we resample here.

use anyhow::{Context as _, Result, anyhow};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::collections::VecDeque;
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
                let i = build_input(&input, mic_tx).context("microphone")?;
                let o = build_output(&output, play_rx).context("speaker")?;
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
        let i = build_input(&input, tx).context("microphone")?;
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
        let o = build_output(&output, rx).context("speaker")?;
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

fn build_input(dev: &cpal::Device, tx: async_channel::Sender<Vec<i16>>) -> Result<cpal::Stream> {
    let cfg = dev.default_input_config().map_err(|e| anyhow!("{e}"))?;
    let fmt = cfg.sample_format();
    let config = cfg.config();
    macro_rules! go {
        ($t:ty) => {
            input_stream::<$t>(dev, config, tx)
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

fn input_stream<T>(dev: &cpal::Device, config: cpal::StreamConfig, tx: async_channel::Sender<Vec<i16>>) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = config.channels.max(1) as usize;
    let step = config.sample_rate as f64 / RATE as f64; // input samples per output sample
    let mut pos = 0.0f64; // fractional read position into `hist`
    let mut hist: Vec<f32> = Vec::with_capacity(8192);
    let mut frame: Vec<i16> = Vec::with_capacity(FRAME);
    let stream = dev
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _| {
                // downmix to mono
                for c in data.chunks(ch) {
                    let s: f32 = c.iter().map(|x| f32::from_sample(*x)).sum::<f32>() / ch as f32;
                    hist.push(s);
                }
                // resample (box filter over each step: cheap anti-aliasing for voice)
                while pos + step < hist.len() as f64 {
                    let a = pos as usize;
                    let b = ((pos + step) as usize).max(a + 1).min(hist.len());
                    let avg = hist[a..b].iter().sum::<f32>() / (b - a) as f32;
                    frame.push((avg.clamp(-1.0, 1.0) * 32767.0) as i16);
                    pos += step;
                    if frame.len() == FRAME {
                        let _ = tx.try_send(std::mem::replace(&mut frame, Vec::with_capacity(FRAME)));
                    }
                }
                let used = pos as usize;
                hist.drain(..used);
                pos -= used as f64;
            },
            |e| log::warn!("mic error: {e}"),
            None,
        )
        .map_err(|e| anyhow!("{e}"))?;
    Ok(stream)
}

fn build_output(dev: &cpal::Device, rx: async_channel::Receiver<Vec<i16>>) -> Result<cpal::Stream> {
    let cfg = dev.default_output_config().map_err(|e| anyhow!("{e}"))?;
    let fmt = cfg.sample_format();
    let config = cfg.config();
    macro_rules! go {
        ($t:ty) => {
            output_stream::<$t>(dev, config, rx)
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

fn output_stream<T>(dev: &cpal::Device, config: cpal::StreamConfig, rx: async_channel::Receiver<Vec<i16>>) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = config.channels.max(1) as usize;
    let step = RATE as f64 / config.sample_rate as f64; // 16k samples per device sample
    let mut buf: VecDeque<f32> = VecDeque::with_capacity(RATE as usize);
    let mut pos = 0.0f64;
    let mut primed = false;
    let max_buffer = (RATE as usize) * 3 / 10; // cap latency at ~300 ms
    let prime = FRAME * 2; // ~120 ms jitter buffer before starting playout
    let stream = dev
        .build_output_stream::<T, _, _>(
            config,
            move |out: &mut [T], _| {
                while let Ok(f) = rx.try_recv() {
                    buf.extend(f.iter().map(|s| *s as f32 / 32768.0));
                }
                while buf.len() > max_buffer {
                    buf.pop_front();
                }
                if !primed && buf.len() >= prime {
                    primed = true;
                }
                for frame in out.chunks_mut(ch) {
                    let v = if primed && buf.len() >= 2 {
                        let i = pos as usize;
                        let frac = (pos - i as f64) as f32;
                        let v = buf[i] * (1.0 - frac) + buf[(i + 1).min(buf.len() - 1)] * frac;
                        pos += step;
                        let used = pos as usize;
                        if used > 0 {
                            let n = used.min(buf.len());
                            buf.drain(..n);
                            pos -= n as f64;
                        }
                        v
                    } else {
                        primed = false; // underrun: re-buffer
                        0.0
                    };
                    let s = T::from_sample(v);
                    for o in frame.iter_mut() {
                        *o = s;
                    }
                }
            },
            |e| log::warn!("speaker error: {e}"),
            None,
        )
        .map_err(|e| anyhow!("{e}"))?;
    Ok(stream)
}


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
