//! LiteWA addition: covers up lost and late voice packets in 1:1 calls.
//!
//! The codec hands us 60 ms per packet, so one lost packet used to be a 60 ms hole followed by
//! a silent re-fill of the buffer. Voice is nearly periodic over such a short time: repeating
//! the last pitch period while fading it out is far less noticeable than a hole. The same trick
//! the other way round (dropping one period) catches up after a burst without skipping words.

use std::collections::VecDeque;

/// Samples of history kept: enough to compare two periods of the lowest voice (50 Hz).
const HIST: usize = 960;
const MIN_LAG: usize = 40; // 400 Hz
const MAX_LAG: usize = 320; // 50 Hz
/// A hole is filled for this long (120 ms), fading out all the way.
const FADE_SAMPLES: f32 = 1920.0;
/// Overlap when real audio takes over again.
const JOIN: usize = 80;

#[derive(Default)]
pub(crate) struct Conceal {
    hist: VecDeque<i16>,
    /// the period being repeated while concealing, and where in it we are
    cycle: Vec<i16>,
    at: usize,
    /// samples made up so far in this hole; 0 = real audio is playing
    made: usize,
    last_seq: Option<u16>,
}

/// Lag (pitch period) at which the end of `s` repeats best, and how well (-1..1).
fn best_lag(s: &[f32]) -> (usize, f32) {
    let n = s.len();
    let win = (n / 2).min(MAX_LAG);
    let mut best = (MAX_LAG.min(n / 2), -1.0f32);
    for lag in MIN_LAG..=MAX_LAG.min(n - win) {
        let (a, b) = (&s[n - win..], &s[n - win - lag..n - lag]);
        let (mut ab, mut aa, mut bb) = (0.0f32, 1.0f32, 1.0f32);
        for (x, y) in a.iter().zip(b) {
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        let c = ab / (aa * bb).sqrt();
        if c > best.1 {
            best = (lag, c);
        }
    }
    best
}

impl Conceal {
    /// What to do with a packet: `None` = it comes too late, its time was already filled;
    /// `Some(n)` = play it, `n` packets before it went missing.
    pub fn arrived(&mut self, seq: u16) -> Option<usize> {
        let ahead = self.last_seq.map(|l| seq.wrapping_sub(l) as i16);
        match ahead {
            // a stream that restarted elsewhere is far away, not just late
            Some(a) if a <= 0 && a > -50 => None,
            Some(a) if (1..=50).contains(&a) => {
                self.last_seq = Some(seq);
                Some(a as usize - 1)
            }
            _ => {
                self.last_seq = Some(seq);
                Some(0)
            }
        }
    }

    fn next_made(&mut self) -> i16 {
        if self.made == 0 {
            let h: Vec<f32> = self.hist.iter().map(|s| *s as f32).collect();
            self.cycle.clear();
            if h.len() == HIST {
                let (lag, _) = best_lag(&h);
                self.cycle.extend(self.hist.range(HIST - lag..));
                // the end of the period runs into its start: blend the seam
                let j = (lag / 4).min(JOIN);
                for i in 0..j {
                    let k = (i + 1) as f32 / (j + 1) as f32;
                    let lead = self.hist[HIST - lag - j + i] as f32;
                    let tail = &mut self.cycle[lag - j + i];
                    *tail = (*tail as f32 * (1.0 - k) + lead * k) as i16;
                }
            }
            self.at = 0;
        }
        self.made += 1;
        if self.cycle.is_empty() {
            return 0;
        }
        let gain = (1.0 - self.made as f32 / FADE_SAMPLES).max(0.0);
        let s = self.cycle[self.at] as f32 * gain;
        self.at = (self.at + 1) % self.cycle.len();
        s as i16
    }

    /// Finishes a playout slice whose first `real` samples are decoded audio and whose rest is
    /// missing: fills the rest and blends back in when real audio returns.
    pub fn finish(&mut self, frame: &mut [i16], real: usize) {
        if real > 0 {
            if self.made > 0 {
                for i in 0..JOIN.min(real) {
                    let k = (i + 1) as f32 / (JOIN + 1) as f32;
                    let m = self.next_made() as f32;
                    frame[i] = (m * (1.0 - k) + frame[i] as f32 * k) as i16;
                }
                self.made = 0;
            }
            self.hist.extend(&frame[..real]);
            let extra = self.hist.len().saturating_sub(HIST);
            self.hist.drain(..extra);
        }
        for s in &mut frame[real..] {
            *s = self.next_made();
        }
    }
}

/// Audio for `n` samples that never arrived, continuing what is queued. Goes into the queue in
/// the place of the lost packet, so what follows keeps its timing.
pub(crate) fn fill(queue: &mut VecDeque<i16>, n: usize) {
    let have = queue.len();
    let mut c = Conceal { hist: queue.range(have.saturating_sub(HIST)..).copied().collect(), ..Default::default() };
    for _ in 0..n {
        let s = c.next_made();
        queue.push_back(s);
    }
}

/// Appends a decoded packet, blended over the seam when the audio before it was made up.
pub(crate) fn append(queue: &mut VecDeque<i16>, pcm: &[i16], after_fill: bool) {
    let mut pcm = pcm.iter().copied();
    if after_fill && queue.len() >= JOIN {
        let from = queue.len() - JOIN;
        // the first samples replace the end of the made-up part (5 ms: catches up a little)
        for i in 0..JOIN {
            let Some(s) = pcm.next() else { break };
            let k = (i + 1) as f32 / (JOIN + 1) as f32;
            queue[from + i] = (queue[from + i] as f32 * (1.0 - k) + s as f32 * k) as i16;
        }
    }
    queue.extend(pcm);
}

/// Shortens the queue by one pitch period, unnoticeably. Used while it is fuller than needed.
pub(crate) fn squeeze(queue: &mut VecDeque<i16>) {
    if queue.len() < 2 * MAX_LAG {
        return;
    }
    let s: Vec<f32> = queue.range(..2 * MAX_LAG).map(|s| *s as f32).collect();
    let quiet = s.iter().all(|v| v.abs() < 200.0);
    let (lag, how) = best_lag(&s);
    if !quiet && how < 0.5 {
        return; // not periodic right now (a consonant): try again in the next slice
    }
    for i in 0..lag {
        let k = (i + 1) as f32 / (lag + 1) as f32;
        queue[lag + i] = (s[i] * (1.0 - k) + s[lag + i] * k) as i16;
    }
    queue.drain(..lag);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(n: usize, from: usize) -> Vec<i16> {
        (from..from + n).map(|i| ((i as f32 * 2.0 * std::f32::consts::PI * 160.0 / 16_000.0).sin() * 12_000.0) as i16).collect()
    }
    fn jump(v: &[i16]) -> i32 {
        v.windows(2).map(|w| (w[1] as i32 - w[0] as i32).abs()).max().unwrap_or(0)
    }

    #[test]
    fn hole_is_filled_and_fades() {
        let mut c = Conceal::default();
        let mut out = vec![];
        for i in 0..5 {
            let mut f = tone(320, i * 320);
            c.finish(&mut f, 320);
            out.extend(f);
        }
        let mut hole = vec![0; 960];
        c.finish(&mut hole, 0);
        // still sounding like the voice at first, and never clicking
        assert!(hole[..320].iter().any(|s| s.abs() > 8000));
        out.extend(&hole);
        let mut long = vec![0; 3200];
        c.finish(&mut long, 0);
        assert!(long[1600..].iter().all(|s| *s == 0), "a long outage must become silence");
        let mut back = tone(320, 0);
        c.finish(&mut back, 320);
        out.extend(long);
        out.extend(back);
        assert!(jump(&out) < 1800, "click of {}", jump(&out));
    }

    #[test]
    fn nothing_to_repeat_is_silence() {
        let mut c = Conceal::default();
        let mut f = vec![5; 320];
        c.finish(&mut f, 0);
        assert!(f.iter().all(|s| *s == 0));
    }

    #[test]
    fn packets_late_lost_and_restarted() {
        let mut c = Conceal::default();
        assert_eq!(c.arrived(65_534), Some(0));
        assert_eq!(c.arrived(65_535), Some(0));
        assert_eq!(c.arrived(1), Some(1)); // 0 went missing, across the wrap
        assert_eq!(c.arrived(0), None); // and shows up too late
        assert_eq!(c.arrived(1), None); // duplicate
        assert_eq!(c.arrived(30_000), Some(0)); // new stream
    }

    #[test]
    fn lost_packet_in_the_queue_keeps_timing() {
        let mut q: VecDeque<i16> = tone(960, 0).into();
        fill(&mut q, 960);
        append(&mut q, &tone(960, 1920), true);
        assert_eq!(q.len(), 960 * 3 - JOIN);
        assert!(jump(q.make_contiguous()) < 1800);
    }

    #[test]
    fn squeeze_drops_whole_periods() {
        let mut q: VecDeque<i16> = tone(4000, 0).into();
        squeeze(&mut q);
        let cut = 4000 - q.len();
        assert!(cut >= MIN_LAG && cut % 100 == 0, "cut {cut}, period is 100");
        assert!(jump(q.make_contiguous()) < 1800);
    }
}
