//! Signal processing for calls: resampling, microphone clean-up and playout. No devices and no
//! threads in here, so all of it is covered by the tests at the bottom.

use crate::audio::RATE;
use std::collections::VecDeque;
use std::f32::consts::PI;

/// Streaming resampler: a windowed-sinc low-pass evaluated between the samples. It keeps speech
/// crisp up to the limit of the slower rate and stops what lies above from folding back as
/// hiss and whistling, which averaging or drawing straight lines between samples doesn't.
pub struct Resampler {
    /// input samples per output sample
    step: f64,
    pos: f64,
    hist: VecDeque<f32>,
    /// kernel values for `PHASES` positions between two samples, `2 * half` taps each
    table: Vec<f32>,
    half: usize,
}

const PHASES: usize = 256;

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let step = from as f64 / to as f64;
        // cut a little below half of the slower rate
        let cut = 0.92 * (1.0 / step).min(1.0) as f32;
        let half = (16.0 / cut).ceil() as usize;
        let taps = 2 * half;
        let mut table = Vec::with_capacity((PHASES + 1) * taps);
        for ph in 0..=PHASES {
            let frac = ph as f32 / PHASES as f32;
            let row: Vec<f32> = (0..taps)
                .map(|i| {
                    let x = i as f32 - (half as f32 - 1.0) - frac;
                    let sinc = if x.abs() < 1e-6 { cut } else { (PI * x * cut).sin() / (PI * x) };
                    let w = (x / half as f32).clamp(-1.0, 1.0);
                    // Blackman window
                    sinc * (0.42 + 0.5 * (PI * w).cos() + 0.08 * (2.0 * PI * w).cos())
                })
                .collect();
            let sum: f32 = row.iter().sum();
            table.extend(row.iter().map(|v| v / sum));
        }
        Self { step, pos: 0.0, hist: VecDeque::from(vec![0.0; half - 1]), table, half }
    }

    pub fn push(&mut self, s: f32) {
        self.hist.push_back(s);
    }

    /// The next output sample, or None until more input arrives. `speed` 1.01 plays 1% faster.
    pub fn pull(&mut self, speed: f64) -> Option<f32> {
        let i = self.pos as usize;
        let taps = 2 * self.half;
        if i + taps > self.hist.len() {
            return None;
        }
        let fine = (self.pos - i as f64) as f32 * PHASES as f32;
        let ph = (fine as usize).min(PHASES - 1);
        let mix = fine - ph as f32;
        let (a, b) = (&self.table[ph * taps..(ph + 1) * taps], &self.table[(ph + 1) * taps..(ph + 2) * taps]);
        let mut out = 0.0;
        for (k, s) in self.hist.range(i..i + taps).enumerate() {
            out += s * (a[k] + (b[k] - a[k]) * mix);
        }
        self.pos += self.step * speed;
        let used = (self.pos as usize).min(self.hist.len());
        self.hist.drain(..used);
        self.pos -= used as f64;
        Some(out)
    }

    pub fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        for &s in input {
            self.push(s);
            while let Some(v) = self.pull(1.0) {
                out.push(v);
            }
        }
    }
}

/// Second-order high-pass: removes rumble, desk bumps and the offset cheap microphones have.
struct HighPass {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl HighPass {
    fn new(rate: f32, hz: f32) -> Self {
        let w = 2.0 * PI * hz / rate;
        let alpha = w.sin() / std::f32::consts::SQRT_2;
        let (c, a0) = (w.cos(), 1.0 + alpha);
        Self { b: [(1.0 + c) / 2.0 / a0, -(1.0 + c) / a0, (1.0 + c) / 2.0 / a0], a: [-2.0 * c / a0, (1.0 - alpha) / a0], z: [0.0; 2] }
    }
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Brings quiet and loud speakers to the same level. Only adjusts while someone talks, so
/// silence isn't pumped up into hiss.
struct Leveler {
    gain: f32,
}

impl Leveler {
    const TARGET: f32 = 0.10; // about -20 dBFS

    fn run(&mut self, block: &mut [f32], voice: f32) {
        let rms = (block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32).sqrt();
        let before = self.gain;
        if voice > 0.6 && rms > 0.002 {
            let want = (Self::TARGET / rms).clamp(0.5, 6.0);
            // down quickly, up slowly
            self.gain += (want - self.gain) * if want < self.gain { 0.08 } else { 0.015 };
        }
        let n = block.len() as f32;
        for (i, s) in block.iter_mut().enumerate() {
            let v = *s * (before + (self.gain - before) * i as f32 / n);
            // soft limit: loud peaks bend instead of clipping
            *s = if v.abs() > 0.7 { v.signum() * (0.7 + 0.29 * ((v.abs() - 0.7) / 0.29).tanh()) } else { v };
        }
    }
}

const NS_RATE: u32 = 48_000;

/// What the speaker is playing, on its way to the echo canceller (48 kHz mono).
#[derive(Clone, Default)]
pub struct EchoRef(std::sync::Arc<parking_lot::Mutex<VecDeque<f32>>>);

impl EchoRef {
    /// From the speaker side. `rs` brings the sound card's rate to 48 kHz.
    pub fn played(&self, samples: &[f32], rs: &mut Option<Resampler>, tmp: &mut Vec<f32>) {
        tmp.clear();
        match rs {
            Some(r) => r.run(samples, tmp),
            None => tmp.extend_from_slice(samples),
        }
        let mut q = self.0.lock();
        q.extend(tmp.iter());
        // the microphone has stalled: old sound is no use any more
        let extra = q.len().saturating_sub(NS_RATE as usize / 2);
        q.drain(..extra);
    }
}

/// Takes the other person's voice, coming out of your speakers, back out of your microphone.
struct Echo {
    apm: sonora::AudioProcessing,
    played: EchoRef,
    frame: Vec<f32>,
}

impl Echo {
    const N: usize = NS_RATE as usize / 100;

    fn new(played: EchoRef) -> Self {
        let config = sonora::Config { echo_canceller: Some(Default::default()), ..Default::default() };
        let stream = || sonora::StreamConfig::new(NS_RATE, 1);
        let apm = sonora::AudioProcessing::builder().config(config).capture_config(stream()).render_config(stream()).build();
        Self { apm, played, frame: vec![0.0; Self::N] }
    }

    /// One 10 ms block at 48 kHz.
    fn run(&mut self, mic: &mut [f32]) {
        let mut sink = [0.0f32; Self::N];
        loop {
            {
                let mut q = self.played.0.lock();
                if q.len() < Self::N {
                    break;
                }
                for (a, b) in self.frame.iter_mut().zip(q.drain(..Self::N)) {
                    *a = b;
                }
            }
            let _ = self.apm.process_render_f32(&[&self.frame], &mut [&mut sink]);
        }
        // only a hint: it measures the real delay itself
        let _ = self.apm.set_stream_delay_ms(60);
        if self.apm.process_capture_f32(&[&*mic], &mut [&mut sink]).is_ok() {
            mic.copy_from_slice(&sink);
        }
    }
}

/// What to do to the microphone besides bringing it to 16 kHz mono.
#[derive(Default)]
pub struct Clean {
    /// a call: level the voice
    pub call: bool,
    /// remove background noise (RNNoise)
    pub noise: bool,
    /// remove what the speaker plays
    pub echo: Option<EchoRef>,
}

/// Microphone → 16 kHz mono. In calls also: echo cancellation, noise suppression, levelling.
pub struct MicChain {
    up: Option<Resampler>,
    down: Resampler,
    hp: HighPass,
    echo: Option<Echo>,
    /// tells voice from noise for the leveler, even when suppression is off
    ns: Option<(Box<nnnoiseless::DenoiseState<'static>>, Leveler)>,
    noise: bool,
    block: Vec<f32>,
    wide: Vec<f32>,
    first: bool,
}

impl MicChain {
    pub fn new(rate: u32, clean: Clean) -> Self {
        // RNNoise only works at 48 kHz
        let work = if clean.call { NS_RATE } else { rate };
        Self {
            up: (work != rate).then(|| Resampler::new(rate, work)),
            down: Resampler::new(work, RATE),
            hp: HighPass::new(work as f32, 80.0),
            echo: clean.echo.filter(|_| clean.call).map(Echo::new),
            ns: clean.call.then(|| (nnnoiseless::DenoiseState::new(), Leveler { gain: 1.0 })),
            noise: clean.noise,
            block: Vec::with_capacity(nnnoiseless::DenoiseState::FRAME_SIZE),
            wide: Vec::new(),
            first: true,
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let mut wide = std::mem::take(&mut self.wide);
        wide.clear();
        match &mut self.up {
            Some(up) => up.run(input, &mut wide),
            None => wide.extend_from_slice(input),
        }
        for s in &mut wide {
            *s = self.hp.run(*s);
        }
        match &mut self.ns {
            None => self.down.run(&wide, out),
            Some((ns, level)) => {
                const N: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
                for &s in &wide {
                    self.block.push(s);
                    if self.block.len() < N {
                        continue;
                    }
                    if let Some(e) = &mut self.echo {
                        e.run(&mut self.block);
                    }
                    // RNNoise expects samples in the i16 range
                    self.block.iter_mut().for_each(|s| *s *= 32767.0);
                    let mut done = [0.0f32; N];
                    let voice = ns.process_frame(&mut done, &self.block);
                    for (d, dry) in done.iter_mut().zip(&self.block) {
                        // a little of the original keeps it natural
                        *d = if self.noise { (*d * 0.94 + dry * 0.06) / 32767.0 } else { dry / 32767.0 };
                    }
                    self.block.clear();
                    if std::mem::take(&mut self.first) {
                        continue; // its first frame is a fade-in artefact
                    }
                    level.run(&mut done, voice);
                    self.down.run(&done, out);
                }
            }
        }
        self.wide = wide;
    }
}

/// How much sound to hold before playing, in 16 kHz samples.
#[derive(Clone, Copy)]
pub struct Playout {
    target: usize,
    max: usize,
}

impl Playout {
    /// Calls: the engine already evens out the network and delivers every 20 ms, so this only
    /// covers scheduling hiccups. Less waiting = less delay in the conversation.
    pub const CALL: Self = Self { target: 960, max: 4000 };
    /// Voice notes: delivered in 60 ms pieces, delay doesn't matter.
    pub const NOTE: Self = Self { target: 1920, max: 8000 };
}

/// Sound card side of playback: evens out delivery, follows the clock of the sound card and
/// fades in and out of gaps instead of clicking.
pub struct Player {
    rs: Resampler,
    buf: VecDeque<f32>,
    cfg: Playout,
    playing: bool,
    /// fade position, 0 silent .. 1 full, and how much it moves per sample
    fade: f32,
    fade_step: f32,
    last: f32,
    /// smoothed fill level, for the speed correction
    level: f32,
}

impl Player {
    pub fn new(rate: u32, cfg: Playout) -> Self {
        Self { rs: Resampler::new(RATE, rate), buf: VecDeque::with_capacity(cfg.max * 2), cfg, playing: false, fade: 0.0, fade_step: 1.0 / (rate as f32 * 0.005), last: 0.0, level: cfg.target as f32 }
    }

    pub fn push(&mut self, frame: &[i16]) {
        self.buf.extend(frame.iter().map(|s| *s as f32 / 32768.0));
        if self.buf.len() > self.cfg.max {
            // far behind (the PC was busy): jump forward once, blending over the seam
            let cut = self.buf.len() - self.cfg.target;
            let blend = 160.min(self.buf.len() - cut);
            for i in 0..blend {
                let k = i as f32 / blend as f32;
                let old = self.buf[i];
                self.buf[cut + i] = old * (1.0 - k) + self.buf[cut + i] * k;
            }
            self.buf.drain(..cut);
        }
        if !self.playing && self.buf.len() >= self.cfg.target {
            self.playing = true;
            self.level = self.buf.len() as f32;
        }
    }

    /// Next sample for the sound card.
    pub fn next(&mut self) -> f32 {
        if self.playing {
            self.level += (self.buf.len() as f32 - self.level) * 0.0002;
            // up to 0.5% faster or slower keeps the buffer where it should be; inaudible
            let off = (self.level - self.cfg.target as f32 * 0.75) / self.cfg.target as f32;
            let speed = 1.0 + (off as f64 * 0.01).clamp(-0.005, 0.005);
            loop {
                if let Some(v) = self.rs.pull(speed) {
                    self.fade = (self.fade + self.fade_step).min(1.0);
                    self.last = v;
                    return v * self.fade;
                }
                match self.buf.pop_front() {
                    Some(s) => self.rs.push(s),
                    None => {
                        self.playing = false; // ran dry: fade out, then wait for the buffer
                        break;
                    }
                }
            }
        }
        self.fade = (self.fade - self.fade_step).max(0.0);
        self.last * self.fade
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, rate: u32, n: usize, amp: f32) -> Vec<f32> {
        (0..n).map(|i| (2.0 * PI * hz * i as f32 / rate as f32).sin() * amp).collect()
    }
    fn call() -> Clean {
        Clean { call: true, noise: true, echo: None }
    }
    /// Speech-like test signal: a buzzing tone whose pitch and loudness wander.
    fn voice(n: usize, base: f32, seed: f32) -> Vec<f32> {
        let mut ph = 0.0f32;
        (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                ph += (base + 25.0 * (t * 2.3 + seed).sin() + 12.0 * (t * 7.1 + seed).sin()) / 48_000.0;
                let syllable = (t * 3.7 + seed).sin().max(0.0).powf(0.6) * (0.6 + 0.4 * (t * 0.9 + seed).sin());
                (1..=14).map(|k| (2.0 * PI * ph * k as f32).sin() / (k as f32).powf(0.8)).sum::<f32>() * 0.12 * syllable
            })
            .collect()
    }

    #[test]
    fn echo_is_cancelled_and_your_voice_is_kept() {
        let secs = 12;
        let far = voice(48_000 * secs, 190.0, 0.0);
        // speaker → room → microphone: 70 ms later, quieter, with two reflections
        let tap = |i: usize, ms: usize| if i >= ms * 48 { far[i - ms * 48] } else { 0.0 };
        let echo: Vec<f32> = (0..far.len()).map(|i| 0.45 * tap(i, 70) + 0.2 * tap(i, 83) + 0.1 * tap(i, 101)).collect();
        let run = |mic: &[f32], cancel: bool| {
            let played = EchoRef::default();
            let mut chain = MicChain::new(48_000, Clean { call: true, noise: false, echo: cancel.then(|| played.clone()) });
            chain.ns.as_mut().unwrap().1.gain = 1.0;
            let (mut out, mut tmp) = (vec![], vec![]);
            for (f, m) in far.chunks(480).zip(mic.chunks(480)) {
                played.played(f, &mut None, &mut tmp);
                chain.process(m, &mut out);
            }
            out
        };
        // the last 6 seconds: it has had time to learn the room
        let tail = 16_000 * 6;
        let (with, without) = (run(&echo, true), run(&echo, false));
        let (a, b) = (rms(&with[with.len() - tail..]), rms(&without[without.len() - tail..]));
        assert!(a < b * 0.1, "echo {b} -> {a}");
        // you talking while the other side is silent goes through untouched
        let near = voice(48_000 * secs, 120.0, 2.0);
        let played = EchoRef::default();
        let mut chain = MicChain::new(48_000, Clean { call: true, noise: false, echo: Some(played.clone()) });
        let (mut out, mut tmp) = (vec![], vec![]);
        for m in near.chunks(480) {
            played.played(&[0.0; 480], &mut None, &mut tmp);
            chain.process(m, &mut out);
        }
        assert!(rms(&out[out.len() - tail..]) > rms(&near) * 0.6, "voice lost: {} of {}", rms(&out[out.len() - tail..]), rms(&near));
    }

    fn rms(v: &[f32]) -> f32 {
        (v.iter().map(|s| s * s).sum::<f32>() / v.len().max(1) as f32).sqrt()
    }
    /// Strength of `hz` in `v`, as an amplitude.
    fn at(v: &[f32], hz: f32, rate: u32) -> f32 {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, s) in v.iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * hz as f64 * i as f64 / rate as f64;
            re += *s as f64 * a.cos();
            im += *s as f64 * a.sin();
        }
        (2.0 * (re * re + im * im).sqrt() / v.len() as f64) as f32
    }

    #[test]
    fn resampler_keeps_speech_and_stops_aliases() {
        for from in [44_100u32, 48_000, 96_000] {
            for (hz, low, high) in [(300.0, 0.49, 0.51), (3000.0, 0.48, 0.52), (6000.0, 0.45, 0.52)] {
                let mut out = vec![];
                Resampler::new(from, 16_000).run(&tone(hz, from, from as usize, 0.5), &mut out);
                assert!((out.len() as i64 - 16_000).abs() < 60, "{from}: {} samples", out.len());
                let a = at(&out[2000..14_000], hz, 16_000);
                assert!((low..high).contains(&a), "{from} Hz, tone {hz}: {a}");
            }
            // 11 kHz can't exist at 16 kHz: it must vanish, not come back as 5 kHz
            let mut out = vec![];
            Resampler::new(from, 16_000).run(&tone(11_000.0, from, from as usize, 0.5), &mut out);
            assert!(rms(&out[2000..14_000]) < 0.001, "{from}: alias {}", rms(&out[2000..14_000]));
        }
    }

    #[test]
    fn mic_chain_removes_noise_and_rumble() {
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..48_000 * 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.06
            })
            .collect();
        let mut out = vec![];
        MicChain::new(48_000, call()).process(&noise, &mut out);
        let (before, after) = (rms(&noise), rms(&out[32_000..]));
        assert!(after < before * 0.25, "noise {before} -> {after}");
        // 44.1 kHz cards take the extra step up to 48 kHz
        let mut out = vec![];
        MicChain::new(44_100, call()).process(&vec![0.0; 44_100], &mut out);
        assert!((out.len() as i64 - 16_000).abs() < 400, "{}", out.len());
        let mut out = vec![];
        MicChain::new(48_000, Clean::default()).process(&tone(25.0, 48_000, 48_000, 0.5), &mut out);
        assert!(rms(&out[8000..]) < 0.05, "rumble {}", rms(&out[8000..]));
    }

    #[test]
    fn leveler_evens_out_and_never_clips() {
        for amp in [0.02f32, 0.9] {
            let mut l = Leveler { gain: 1.0 };
            let mut last = vec![];
            for _ in 0..800 {
                let mut b = tone(200.0, 48_000, 480, amp);
                l.run(&mut b, 1.0);
                assert!(b.iter().all(|s| s.abs() < 1.0));
                last = b;
            }
            let r = rms(&last);
            assert!((0.07..0.33).contains(&r), "amp {amp}: {r}");
        }
    }

    /// Biggest jump between neighbouring samples: a click is a jump.
    fn jump(v: &[f32]) -> f32 {
        v.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn player_survives_gaps_and_bursts_without_clicks() {
        let src: Vec<i16> = tone(200.0, 16_000, 16_000 * 6, 0.5).iter().map(|s| (s * 32767.0) as i16).collect();
        let mut p = Player::new(48_000, Playout::CALL);
        let mut out = vec![];
        for (i, f) in src.chunks(320).enumerate() {
            // 0.2 s without any delivery, then everything at once
            if !(100..110).contains(&i) {
                if i == 110 {
                    p.push(&src[100 * 320..110 * 320]);
                }
                p.push(f);
            }
            out.extend((0..960).map(|_| p.next()));
        }
        // a 200 Hz tone at this level moves by 0.013 per sample; a click would be 0.2 or more
        assert!(jump(&out) < 0.05, "jump {}", jump(&out));
        assert!(rms(&out[96_000 * 2..]) > 0.3);
    }

    #[test]
    fn player_follows_the_sound_cards_clock() {
        // a card running 0.2% fast or slow must neither run dry nor fall behind
        for per_frame in [958usize, 962] {
            let src: Vec<i16> = tone(200.0, 16_000, 320, 0.5).iter().map(|s| (s * 32767.0) as i16).collect();
            let mut p = Player::new(48_000, Playout::CALL);
            let mut dry = 0;
            for i in 0..50 * 120 {
                p.push(&src);
                for _ in 0..per_frame {
                    p.next();
                }
                if i > 50 && !p.playing {
                    dry += 1;
                }
                assert!(p.buf.len() < 2400, "fell behind: {}", p.buf.len());
            }
            assert_eq!(dry, 0, "{per_frame}: ran dry {dry} times");
        }
    }
}
