//! Sticker maker.
//!
//! From a photo, a GIF or a video: cut out the subject (U²-Net-p on the CPU, a magic eraser, a
//! lasso, brushes), put text, emoji, drawings and shapes on it (see layers.rs), give it an
//! outline, a shadow, a filter, let it move, and give it a sound. Comes out as the 512×512 WebP
//! WhatsApp wants, small enough for it.
//!
//! The picture itself is put together on the CPU once per change; everything on it are quads on
//! the graphics card, so the canvas stays smooth while things are moved around.

use super::layers::*;
use super::*;
use image::{Rgba, RgbaImage};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::Receiver;
use unicode_segmentation::UnicodeSegmentation;

const S: u32 = 512;
const SIDE: Vec2 = Vec2::splat(S as f32);
/// Sounds on stickers: WhatsApp plays up to 30 seconds.
const MAX_SOUND: f32 = 30.0;
const HZ: f32 = 48_000.0;
/// Moving stickers. WhatsApp recommends 10 seconds; what it really checks is the file size.
const MAX_SECS: f32 = 30.0;
const NICE_SECS: f32 = 10.0;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Shape {
    Free,
    Square,
    Rounded,
    Circle,
    Heart,
    Star,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cut {
    Magic,
    Lasso,
    Erase,
    Restore,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Photo,
    Cut,
    Text,
    Decor,
    Draw,
    Figure,
    Look,
    Move,
    Sound,
    Info,
}

const TABS: [(Tab, &str, &str); 10] = [
    (Tab::Photo, icons::HAND_GRABBING, "Picture · drag to move, wheel to zoom"),
    (Tab::Cut, icons::SCISSORS, "Cut out"),
    (Tab::Text, icons::TEXT_T, "Text"),
    (Tab::Decor, icons::SMILEY, "Emoji and stickers"),
    (Tab::Draw, icons::PEN, "Draw"),
    (Tab::Figure, icons::SQUARE, "Shapes"),
    (Tab::Look, icons::PALETTE, "Outline, shape and filters"),
    (Tab::Move, icons::LIGHTNING, "Motion and length"),
    (Tab::Sound, icons::SPEAKER_HIGH, "Sound"),
    (Tab::Info, icons::INFO, "Pack name and emoji"),
];

#[derive(Clone)]
struct Sound {
    /// stereo at 48 kHz
    pcm: Arc<Vec<f32>>,
    name: String,
    start: f32,
    len: f32,
    volume: f32,
}

impl Sound {
    fn new(pcm: Vec<f32>, name: String) -> Self {
        let len = (pcm.len() as f32 / 2.0 / HZ).min(MAX_SOUND);
        Self { pcm: Arc::new(pcm), name, start: 0.0, len, volume: 1.0 }
    }
    /// From the microphone (16 kHz mono).
    fn spoken(pcm: &[i16]) -> Self {
        let at = |i: usize| pcm.get(i).or(pcm.last()).copied().unwrap_or(0) as f32 / 32_768.0;
        let v = (0..pcm.len() * 3).flat_map(|i| { let k = (i % 3) as f32 / 3.0; let s = at(i / 3) * (1.0 - k) + at(i / 3 + 1) * k; [s, s] }).collect();
        Self::new(v, "Your voice".into())
    }
    fn secs(&self) -> f32 {
        self.pcm.len() as f32 / 2.0 / HZ
    }
    fn cut(&self) -> Vec<f32> {
        let all = self.pcm.len() / 2;
        let a = ((self.start * HZ) as usize).min(all);
        let b = (a + (self.len.min(MAX_SOUND) * HZ) as usize).min(all);
        let n = b - a;
        // a few milliseconds of fade, so a cut in the middle doesn't click
        let fade = 960.min(n / 2).max(1);
        self.pcm[a * 2..b * 2].iter().enumerate().map(|(i, s)| (s * self.volume * (((i / 2).min(n - i / 2)) as f32 / fade as f32).min(1.0)).clamp(-0.98, 0.98)).collect()
    }
    /// Heights for drawing it.
    fn wave(&self, bars: usize) -> Vec<f32> {
        let mono: Vec<i16> = self.pcm.chunks_exact(2).step_by(3).map(|c| ((c[0] + c[1]) * 16_000.0) as i16).collect();
        voice::wave(&mono, bars)
    }
}

/// Everything that makes up the sticker (big parts are shared, so copies for undo are cheap).
#[derive(Clone)]
struct Project {
    /// pictures and how long each is shown (ms); more than one: a GIF or video
    frames: Arc<Vec<(RgbaImage, u32)>>,
    /// per pixel of the source: 255 keep, 0 cut away
    mask: Arc<Vec<u8>>,
    /// the same for each picture of a video (AI cut-out)
    cuts: Option<Arc<Vec<Vec<u8>>>>,
    zoom: f32,
    offset: Vec2,
    rotation: f32,
    flip: bool,
    shape: Shape,
    outline: f32,
    outline_color: Rgb,
    shadow: bool,
    /// behind cut-out parts
    back: Option<Rgb>,
    tone: Tone,
    layers: Vec<Layer>,
    motion: Motion,
    strength: f32,
    /// seconds of one round of the motion
    period: f32,
    /// part of a video that's used
    trim: (f32, f32),
    speed: f32,
    /// forwards, then backwards
    boomerang: bool,
    sound: Option<Sound>,
}

impl Project {
    fn blank() -> Self {
        Self {
            frames: Arc::new(vec![]),
            mask: Arc::new(vec![]),
            cuts: None,
            zoom: 1.0,
            offset: Vec2::ZERO,
            rotation: 0.0,
            flip: false,
            shape: Shape::Free,
            outline: 10.0,
            outline_color: [255; 3],
            shadow: false,
            back: None,
            tone: Tone::default(),
            layers: vec![],
            motion: Motion::Still,
            strength: 1.0,
            period: 1.2,
            trim: (0.0, 0.0),
            speed: 1.0,
            boomerang: false,
            sound: None,
        }
    }

    fn dims(&self) -> Option<(usize, usize)> {
        self.frames.first().map(|f| (f.0.width() as usize, f.0.height() as usize))
    }
    fn source_secs(&self) -> f32 {
        self.frames.iter().map(|f| f.1).sum::<u32>() as f32 / 1000.0
    }
    fn film(&self) -> bool {
        self.frames.len() > 1
    }
    fn moves(&self) -> bool {
        self.motion != Motion::Still || self.layers.iter().any(|l| l.motion != Motion::Still)
    }
    /// Length of the finished sticker (s); 0: it doesn't move.
    fn total(&self) -> f32 {
        if self.film() {
            ((self.trim.1 - self.trim.0).max(0.1) / self.speed * if self.boomerang { 2.0 } else { 1.0 }).min(MAX_SECS)
        } else if self.moves() {
            self.period
        } else {
            0.0
        }
    }
    /// The picture of the source shown `t` seconds in.
    fn frame_at(&self, t: f32) -> usize {
        if !self.film() {
            return 0;
        }
        let part = (self.trim.1 - self.trim.0).max(0.1);
        let mut s = t * self.speed;
        if self.boomerang && s > part {
            s = (2.0 * part - s).max(0.0);
        }
        let ms = ((self.trim.0 + s.min(part - 0.001)) * 1000.0) as u32;
        let mut sum = 0;
        for (i, f) in self.frames.iter().enumerate() {
            sum += f.1;
            if ms < sum {
                return i;
            }
        }
        self.frames.len() - 1
    }
    /// How far the motion is (0..1) `t` seconds in; rounds fit the length, so it loops.
    fn phase(&self, t: f32) -> f32 {
        let total = self.total().max(0.01);
        let rounds = (total / self.period).round().max(1.0);
        (t / total * rounds).rem_euclid(1.0)
    }
    /// The motion of the whole sticker.
    fn sway(&self, phase: f32) -> Xf {
        let room = self.motion.room(self.strength);
        Xf::shift(-SIDE / 2.0).then(Xf::scale(room, room)).then(self.motion.at(phase, self.strength, S as f32 * room)).then(Xf::shift(SIDE / 2.0))
    }

    /// canvas point → source pixel (unclamped)
    fn to_src_f(&self, c: Vec2) -> Option<Vec2> {
        let (sw, sh) = self.dims()?;
        let p = c - SIDE / 2.0 - self.offset;
        let (sn, cs) = self.rotation.sin_cos();
        let r = Vec2::new(p.x * cs + p.y * sn, -p.x * sn + p.y * cs) / self.zoom;
        Some(Vec2::new(if self.flip { -r.x } else { r.x } + sw as f32 / 2.0, r.y + sh as f32 / 2.0))
    }
    fn to_src(&self, c: Vec2) -> Option<(u32, u32)> {
        let (w, h) = self.dims()?;
        let p = self.to_src_f(c)?;
        (p.x >= 0.0 && p.y >= 0.0 && p.x < w as f32 && p.y < h as f32).then_some((p.x as u32, p.y as u32))
    }

    /// The picture alone: cut, shaped, coloured, with outline and shadow, 512×512.
    fn base(&self, frame: usize) -> RgbaImage {
        let mut out = RgbaImage::new(S, S);
        let Some((src, _)) = self.frames.get(frame) else { return out };
        let (w, h) = (src.width() as i32, src.height() as i32);
        let raw = src.as_raw();
        let cut = self.cuts.as_ref().and_then(|c| c.get(frame));
        let edge = if self.shape == Shape::Free { 0.0 } else { self.outline };
        let n = std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as u32;
        let rows = S.div_ceil(n);
        std::thread::scope(|sc| {
            for (part, o) in out.as_mut().chunks_mut((rows * S * 4) as usize).enumerate() {
                sc.spawn(move || {
                    for (i, px) in o.chunks_exact_mut(4).enumerate() {
                        let c = Vec2::new((i as u32 % S) as f32 + 0.5, (part as u32 * rows + i as u32 / S) as f32 + 0.5);
                        let shape = shaped(self.shape, c, edge);
                        if shape <= 0.0 {
                            continue;
                        }
                        let mut p = Rgba([0u8; 4]);
                        if let Some(b) = self.back {
                            over(&mut p, b.map(|v| v as f32), 1.0);
                        }
                        let Some(q) = self.to_src_f(c) else { continue };
                        let (u, v) = (q.x - 0.5, q.y - 0.5);
                        if u > -1.0 && v > -1.0 && u < w as f32 && v < h as f32 {
                            // between four pixels, each weighed with what's kept of it
                            let (x0, y0) = (u.floor(), v.floor());
                            let (tx, ty) = (u - x0, v - y0);
                            let mut acc = [0f32; 4];
                            for (dx, dy, wgt) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
                                let (x, y) = (x0 as i32 + dx, y0 as i32 + dy);
                                if x < 0 || y < 0 || x >= w || y >= h {
                                    continue;
                                }
                                let j = (y * w + x) as usize;
                                let keep = self.mask[j].min(cut.map_or(255, |c| c[j]));
                                let a = raw[j * 4 + 3] as f32 * keep as f32 * (1.0 / 65025.0) * wgt;
                                for k in 0..3 {
                                    acc[k] += raw[j * 4 + k] as f32 * a;
                                }
                                acc[3] += a;
                            }
                            if acc[3] > 0.004 {
                                over(&mut p, [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3]], acc[3].min(1.0));
                            }
                        }
                        p.0[3] = (p.0[3] as f32 * shape) as u8;
                        px.copy_from_slice(&p.0);
                    }
                });
            }
        });
        self.tone.apply(&mut out);
        if self.outline >= 1.0 || self.shadow { add_outline(&out, self.outline, self.outline_color, if self.shadow { 16.0 } else { 0.0 }) } else { out }
    }

    /// The finished sticker `t` seconds in. `base`: its picture, if it's there already.
    fn render(&self, t: f32, base: &RgbaImage) -> RgbaImage {
        let phase = self.phase(t);
        let moving = self.total() > 0.0;
        let at = moving.then_some((phase, self.strength));
        if moving && self.motion != Motion::Still {
            let w = self.sway(phase);
            let mut out = RgbaImage::new(S, S);
            blit(&mut out, base, SIDE, Xf::shift(SIDE / 2.0).then(w), 1.0);
            for l in &self.layers {
                stamp(&mut out, l, w, at, Some((base, 1.0)));
            }
            out
        } else {
            let mut out = base.clone();
            for l in &self.layers {
                stamp(&mut out, l, Xf::ONE, at, Some((base, 1.0)));
            }
            out
        }
    }

    // ───────────── cutting out ─────────────

    /// Magic eraser: grow a region from the clicked pixel. A pixel joins when it's close to the
    /// clicked colour, or close to the neighbour it was reached from (follows soft gradients like
    /// skies and walls) without drifting too far from the start colour.
    fn magic_erase(&mut self, sx: u32, sy: u32, tol: f32) -> usize {
        let frames = self.frames.clone();
        let Some((src, _)) = frames.first() else { return 0 };
        let mask = Arc::make_mut(&mut self.mask);
        let (w, h) = (src.width() as usize, src.height() as usize);
        let px = src.as_raw();
        let col = |i: usize| [px[i * 4] as f32, px[i * 4 + 1] as f32, px[i * 4 + 2] as f32];
        // perceptual-ish weights (green matters most)
        let dist = |a: [f32; 3], b: [f32; 3]| {
            let (dr, dg, db) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
            (0.3 * dr * dr + 0.59 * dg * dg + 0.11 * db * db).sqrt()
        };
        let seed = sy as usize * w + sx as usize;
        let target = col(seed);
        let mut seen = vec![false; w * h];
        let mut stack = vec![seed];
        seen[seed] = true;
        let mut n = 0;
        while let Some(i) = stack.pop() {
            mask[i] = 0;
            n += 1;
            let c = col(i);
            let mut visit = |j: usize| {
                if seen[j] {
                    return;
                }
                let cj = col(j);
                let ds = dist(cj, target);
                if ds <= tol || (dist(cj, c) <= tol * 0.35 && ds <= tol * 2.2) {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            around(i, w, h, &mut visit);
        }
        n
    }

    /// Magic-erase from the borders (great for screenshots and product shots).
    fn erase_background(&mut self, tol: f32) {
        let Some((w, h)) = self.dims() else { return };
        let step = (w.max(h) / 64).max(1);
        let mut seeds = vec![];
        for x in (0..w).step_by(step) {
            seeds.extend([(x, 0), (x, h - 1)]);
        }
        for y in (0..h).step_by(step) {
            seeds.extend([(0, y), (w - 1, y)]);
        }
        for (x, y) in seeds {
            if self.mask[y * w + x] != 0 {
                self.magic_erase(x as u32, y as u32, tol);
            }
        }
        self.clean_islands();
        self.feather();
    }

    /// Drop small leftover specks (they'd each get their own outline).
    fn clean_islands(&mut self) {
        let Some((w, h)) = self.dims() else { return };
        clean(Arc::<Vec<u8>>::make_mut(&mut self.mask), w, h);
    }

    /// Soften hard cut edges by one pixel.
    fn feather(&mut self) {
        let Some((w, h)) = self.dims() else { return };
        let mask = Arc::make_mut(&mut self.mask);
        let m = mask.clone();
        for y in 1..h.saturating_sub(1) {
            for x in 1..w.saturating_sub(1) {
                let i = y * w + x;
                if m[i] == 0 {
                    continue;
                }
                let n = [m[i - 1], m[i + 1], m[i - w], m[i + w]].iter().filter(|&&v| v == 0).count();
                if n > 0 {
                    mask[i] = mask[i].min((255 - n as u32 * 50).max(60) as u8);
                }
            }
        }
    }

    /// Erase (or bring back) along a line on the canvas.
    fn brush(&mut self, a: Vec2, b: Vec2, size: f32, keep: bool) {
        let (Some((w, h)), Some(a), Some(b)) = (self.dims(), self.to_src_f(a), self.to_src_f(b)) else { return };
        let r = (size / self.zoom).max(1.0);
        if keep && let Some(c) = &mut self.cuts {
            // a video cut out by the AI: bring it back in every picture
            for c in Arc::make_mut(c) {
                dab(c, w, h, a, b, r, true);
            }
        }
        dab(Arc::<Vec<u8>>::make_mut(&mut self.mask), w, h, a, b, r, keep);
    }

    /// Keep only what's inside the lasso (canvas points), or cut that out.
    fn lasso(&mut self, line: &[Vec2], keep: bool) {
        let Some((w, h)) = self.dims() else { return };
        let poly: Vec<Vec2> = line.iter().filter_map(|p| self.to_src_f(*p)).collect();
        if poly.len() < 3 {
            return;
        }
        let mask = Arc::make_mut(&mut self.mask);
        for y in 0..h {
            // even-odd fill, a row at a time
            let fy = y as f32 + 0.5;
            let mut xs: Vec<f32> = (0..poly.len())
                .filter_map(|k| {
                    let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
                    ((a.y <= fy) != (b.y <= fy)).then(|| a.x + (fy - a.y) / (b.y - a.y) * (b.x - a.x))
                })
                .collect();
            xs.sort_by(f32::total_cmp);
            let mut inside = vec![false; w];
            for pair in xs.chunks_exact(2) {
                let (a, b) = (pair[0].max(0.0).round() as usize, (pair[1].round().max(0.0) as usize).min(w));
                inside.iter_mut().take(b).skip(a).for_each(|v| *v = true);
            }
            for (x, i) in inside.into_iter().enumerate() {
                if i != keep {
                    mask[y * w + x] = 0;
                }
            }
        }
        self.feather();
    }

    /// Zoom and centre so the kept part fills the sticker (like the phone does after a cut-out).
    fn fit_to_subject(&mut self) {
        let Some((w, h)) = self.dims() else { return };
        let (mut lo, mut hi) = ((w, h), (0, 0));
        let mut look = |m: &dyn Fn(usize) -> u8| {
            for y in 0..h {
                for x in 0..w {
                    if m(y * w + x) > 128 {
                        lo = (lo.0.min(x), lo.1.min(y));
                        hi = (hi.0.max(x), hi.1.max(y));
                    }
                }
            }
        };
        match &self.cuts {
            // room for the subject wherever it goes
            Some(c) => c.iter().step_by((c.len() / 12).max(1)).for_each(|c| look(&|i| c[i].min(self.mask[i]))),
            None => look(&|i| self.mask[i].min(self.frames[0].0.as_raw()[i * 4 + 3])),
        }
        if lo.0 > hi.0 || lo.1 > hi.1 {
            return;
        }
        let (bw, bh) = ((hi.0 - lo.0 + 1) as f32, (hi.1 - lo.1 + 1) as f32);
        let room = S as f32 - 2.0 * self.outline - 36.0;
        self.zoom = (room / bw.max(bh)).clamp(0.05, 12.0);
        let c = Vec2::new((lo.0 + hi.0) as f32 / 2.0 + 0.5 - w as f32 / 2.0, (lo.1 + hi.1) as f32 / 2.0 + 0.5 - h as f32 / 2.0) * self.zoom;
        let c = Vec2::new(if self.flip { -c.x } else { c.x }, c.y);
        let (sn, cs) = self.rotation.sin_cos();
        self.offset = -Vec2::new(c.x * cs - c.y * sn, c.x * sn + c.y * cs);
    }

    fn all_back(&mut self) {
        if let Some((w, h)) = self.dims() {
            self.mask = Arc::new(vec![255; w * h]);
            self.cuts = None;
        }
    }

    // ───────────── saving ─────────────

    /// As WebP: still ones under WhatsApp's 100 KB, moving ones under 500 KB. `done`: percent.
    fn encode(&self, done: &AtomicU32) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(!self.frames.is_empty(), "nothing to export");
        let total = self.total();
        if total <= 0.0 {
            let out = self.render(0.0, &self.base(0));
            let mut q = 92.0;
            loop {
                let mem = webp::Encoder::from_rgba(out.as_raw(), S, S).encode(q);
                if mem.len() <= STILL_BYTES || q <= 12.0 {
                    return Ok(mem.to_vec());
                }
                q -= 10.0;
            }
        }
        let still = (!self.film()).then(|| self.base(0));
        let mut fps = if self.film() { (self.frames.len() as f32 / self.source_secs().max(0.1) * self.speed).clamp(5.0, 15.0) } else { 24.0f32.min(150.0 / total) };
        let (mut q, mut soft) = (if total > NICE_SECS { 55.0 } else { 78.0 }, S);
        for attempt in 0..9 {
            let n = ((total * fps).round() as usize).max(2);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let made: Vec<parking_lot::Mutex<Option<RgbaImage>>> = (0..n).map(|_| parking_lot::Mutex::new(None)).collect();
            std::thread::scope(|s| {
                for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8)) {
                    s.spawn(|| {
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            if i >= n {
                                break;
                            }
                            let t = i as f32 / n as f32 * total;
                            let film;
                            let base = match &still {
                                Some(b) => b,
                                None => {
                                    film = self.base(self.frame_at(t));
                                    &film
                                }
                            };
                            let mut img = self.render(t, base);
                            if soft < S {
                                // less detail to store: long clips still fit
                                let small = image::imageops::resize(&img, soft, soft, image::imageops::FilterType::Triangle);
                                img = image::imageops::resize(&small, S, S, image::imageops::FilterType::Triangle);
                            }
                            *made[i].lock() = Some(img);
                            done.fetch_max(((attempt * 100 + i * 60 / n) / 3).min(90) as u32, Ordering::Relaxed);
                        }
                    });
                }
            });
            let frames: Vec<(RgbaImage, u32)> = made.into_iter().filter_map(|m| m.into_inner()).enumerate().map(|(i, m)| (m, ((i + 1) as f32 * total / n as f32 * 1000.0) as u32 - (i as f32 * total / n as f32 * 1000.0) as u32)).collect();
            let b = anim_sticker::encode(&frames, q)?;
            log::info!("sticker: {n} pictures, quality {q}, detail {soft}: {} KB", b.len() / 1024);
            if b.len() <= MOVING_BYTES {
                return Ok(b);
            }
            let over = b.len() as f32 / MOVING_BYTES as f32;
            if q > 40.0 {
                q = (q - if over > 2.0 { 35.0 } else { 18.0 }).max(30.0);
            } else {
                q = (q - 8.0).max(12.0);
                fps = (fps * if over > 1.6 { 0.65 } else { 0.82 }).max(4.0);
                soft = (soft * 4 / 5).max(200);
            }
        }
        Err(anyhow::anyhow!("too much is going on to fit into a sticker; try a shorter piece"))
    }
}

// a little room for the pack name and emoji
const STILL_BYTES: usize = 99 * 1024;
const MOVING_BYTES: usize = 498 * 1024;

fn around(i: usize, w: usize, h: usize, f: &mut impl FnMut(usize)) {
    let (x, y) = (i % w, i / w);
    if x > 0 {
        f(i - 1);
    }
    if x + 1 < w {
        f(i + 1);
    }
    if y > 0 {
        f(i - w);
    }
    if y + 1 < h {
        f(i + w);
    }
}

fn clean(mask: &mut [u8], w: usize, h: usize) {
    let mut label = vec![0u32; w * h];
    let mut sizes = vec![0usize];
    let mut stack = vec![];
    for start in 0..w * h {
        if mask[start] < 128 || label[start] != 0 {
            continue;
        }
        let id = sizes.len() as u32;
        let mut n = 0;
        label[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            n += 1;
            around(i, w, h, &mut |j| {
                if label[j] == 0 && mask[j] >= 128 {
                    label[j] = id;
                    stack.push(j);
                }
            });
        }
        sizes.push(n);
    }
    let biggest = sizes.iter().copied().max().unwrap_or(0);
    let min = (biggest / 40).max(150);
    for i in 0..w * h {
        let l = label[i] as usize;
        if l != 0 && sizes[l] < min {
            mask[i] = 0;
        } else if l == 0 && mask[i] < 128 && mask[i] > 0 {
            // soft edge pixels next to a removed speck go with it
            let mut near = false;
            around(i, w, h, &mut |j| near |= label[j] != 0 && sizes[label[j] as usize] >= min);
            if !near {
                mask[i] = 0;
            }
        }
    }
}

/// A soft brush stroke in a mask.
fn dab(mask: &mut [u8], w: usize, h: usize, a: Vec2, b: Vec2, r: f32, keep: bool) {
    let e = b - a;
    let l = e.length_sq().max(1e-6);
    let lo = (a.min(b) - Vec2::splat(r)).floor().max(Vec2::ZERO);
    let hi = (a.max(b) + Vec2::splat(r)).ceil().min(Vec2::new(w as f32, h as f32));
    for y in lo.y as usize..hi.y.max(0.0) as usize {
        for x in lo.x as usize..hi.x.max(0.0) as usize {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a;
            let d = (p - e * (p.dot(e) / l).clamp(0.0, 1.0)).length();
            let soft = ((r - d) / (r * 0.25).max(1.0)).clamp(0.0, 1.0);
            let m = &mut mask[y * w + x];
            *m = if keep { (*m).max((255.0 * soft) as u8) } else { (*m).min((255.0 * (1.0 - soft)) as u8) };
        }
    }
}

/// How much of a canvas point is inside the sticker's shape.
fn shaped(s: Shape, c: Vec2, edge: f32) -> f32 {
    let p = c - SIDE / 2.0;
    let h = 256.0 - edge;
    let d = match s {
        Shape::Free => return 1.0,
        Shape::Square => p.abs().max_elem() - h,
        Shape::Circle => p.length() - h,
        Shape::Rounded => {
            let q = p.abs() - Vec2::splat(h - 90.0);
            q.max(Vec2::ZERO).length() + q.max_elem().min(0.0) - 90.0
        }
        Shape::Heart => {
            // the classic curve, sideways symmetric
            let (x, y) = (p.x.abs() / h, -(p.y + 0.05 * h) / h);
            let f = (x * x * 1.35 + (y * 1.22 - (x * 1.16).powf(0.667) * 0.72).powi(2)) - 0.98;
            f * h * 0.42
        }
        Shape::Star => {
            let a = p.x.atan2(-p.y);
            let step = std::f32::consts::TAU / 5.0;
            let k = ((a / step).rem_euclid(1.0) * 2.0 - 1.0).abs(); // 1 at a tip, 0 between
            let (r1, r0) = (h, h * 0.52);
            let (tip, dent) = (Vec2::new(0.0, r1), Vec2::angled(std::f32::consts::FRAC_PI_2 - step / 2.0) * r0);
            let q = Vec2::angled(std::f32::consts::FRAC_PI_2 - (1.0 - k) * step / 2.0) * p.length();
            let e = dent - tip;
            let n = Vec2::new(-e.y, e.x).normalized();
            let d = (q - tip).dot(n);
            if (Vec2::ZERO - tip).dot(n) > 0.0 { -d } else { d }
        }
    };
    (0.5 - d).clamp(0.0, 1.0)
}

// ───────────── the window ─────────────

/// What a file turned out to be: its pictures, and the sound of a video.
type Opened = Result<(Vec<(RgbaImage, u32)>, Option<Vec<f32>>, String), String>;
/// The finished files: sticker and sound.
type Made = Result<(PathBuf, Option<PathBuf>), String>;

pub(crate) struct StickerMaker {
    p: Project,
    past: History<Project>,
    tab: Tab,
    cut: Cut,
    lasso_out: bool,
    tolerance: f32,
    brush: f32,
    pen: Pen,
    pen_size: f32,
    color: Rgb,
    filled: bool,
    rub: bool,
    hands: Hands,
    tiles: Tiles,
    line: Vec<Vec2>,
    last: Option<Vec2>,
    /// the picture as painted, and which one it is
    shown: Option<(usize, Arc<RgbaImage>)>,
    tex: Option<TextureHandle>,
    dirty: bool,
    play: bool,
    clock: f32,
    strip: Vec<TextureHandle>,
    loading: Option<Receiver<Opened>>,
    ai: Option<(Receiver<Result<Vec<Vec<u8>>, String>>, Arc<AtomicU32>)>,
    making: Option<(Receiver<Made>, Arc<AtomicU32>, bool)>,
    record: Option<voice::Recorder>,
    player: Option<crate::player::SoundPlayer>,
    query: String,
    write: bool,
    status: String,
    pack: Option<(String, String)>,
    tags: String,
}

impl StickerMaker {
    pub fn new() -> Self {
        let p = Project::blank();
        #[allow(unused_mut)]
        let mut sm = Self {
            past: History::new(&p),
            p,
            tab: Tab::Photo,
            cut: Cut::Magic,
            lasso_out: false,
            tolerance: 32.0,
            brush: 24.0,
            pen: Pen::Pen,
            pen_size: 10.0,
            color: [255, 59, 48],
            filled: true,
            rub: false,
            hands: Hands::default(),
            tiles: Tiles::default(),
            line: vec![],
            last: None,
            shown: None,
            tex: None,
            dirty: true,
            play: true,
            clock: 0.0,
            strip: vec![],
            loading: None,
            ai: None,
            making: None,
            record: None,
            player: None,
            query: String::new(),
            write: false,
            status: String::new(),
            pack: None,
            tags: String::new(),
        };
        // for screenshots: start with a picture or video
        #[cfg(feature = "demo")]
        if let Some(p) = std::env::var_os("LITEWA_STICKER_TEST") {
            sm.open(PathBuf::from(p), Arc::new(|| {}));
        }
        sm
    }

    pub fn load(&mut self, img: image::DynamicImage) {
        let img = if img.width() > 1024 || img.height() > 1024 { img.thumbnail(1024, 1024) } else { img };
        self.set_frames(vec![(img.to_rgba8(), 0)], None, String::new());
    }

    fn set_frames(&mut self, frames: Vec<(RgbaImage, u32)>, sound: Option<Vec<f32>>, name: String) {
        let (w, h) = frames[0].0.dimensions();
        let old = std::mem::replace(&mut self.p, Project::blank());
        // what was put on the last picture stays (a new background for the same joke)
        self.p.layers = old.layers;
        self.p.sound = old.sound.or(sound.map(|s| Sound::new(s, name)));
        self.p.mask = Arc::new(vec![255; (w * h) as usize]);
        self.p.zoom = S as f32 / w.max(h) as f32; // the longer side fills the canvas
        self.p.frames = Arc::new(frames);
        if self.p.film() {
            self.p.outline = 0.0;
            self.p.trim = (0.0, self.p.source_secs().min(NICE_SECS));
            if let Some(s) = &mut self.p.sound {
                s.len = s.secs().min(self.p.trim.1).min(MAX_SOUND);
            }
        }
        self.past = History::new(&self.p);
        self.strip.clear();
        self.shown = None;
        self.clock = 0.0;
        self.dirty = true;
        self.status.clear();
    }

    /// Read a picture, GIF or video in the background.
    pub fn open(&mut self, path: PathBuf, repaint: Arc<dyn Fn() + Send + Sync>) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(open_file(&path).map_err(|e| format!("{e:#}")));
            repaint();
        });
        self.loading = Some(rx);
        self.status = "Opening…".into();
    }

    fn has_image(&self) -> bool {
        !self.p.frames.is_empty()
    }
    fn busy(&self) -> bool {
        self.ai.is_some() || self.loading.is_some() || self.making.is_some()
    }

    fn change(&mut self) {
        self.past.touched = true;
        self.dirty = true;
    }

    /// Find the subject in the background, in every picture of a video.
    fn start_ai(&mut self, repaint: Arc<dyn Fn() + Send + Sync>) {
        let frames = self.p.frames.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let done = Arc::new(AtomicU32::new(0));
        let d2 = done.clone();
        std::thread::spawn(move || {
            let n = frames.len();
            let next = std::sync::atomic::AtomicUsize::new(0);
            let out: Vec<parking_lot::Mutex<Vec<u8>>> = (0..n).map(|_| Default::default()).collect();
            let failed = parking_lot::Mutex::new(None);
            std::thread::scope(|s| {
                for _ in 0..n.min(std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 6))) {
                    s.spawn(|| {
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            if i >= n || failed.lock().is_some() {
                                break;
                            }
                            match segment::cutout(&frames[i].0) {
                                Ok(m) => *out[i].lock() = m,
                                Err(e) => *failed.lock() = Some(format!("{e:#}")),
                            }
                            d2.fetch_max((i * 100 / n) as u32, Ordering::Relaxed);
                            repaint();
                        }
                    });
                }
            });
            let r = match failed.into_inner() {
                Some(e) => Err(e),
                None => {
                    let raw: Vec<Vec<u8>> = out.into_iter().map(|m| m.into_inner()).collect();
                    let (w, h) = (frames[0].0.width() as usize, frames[0].0.height() as usize);
                    // a video: each cut leans on its neighbours, so the edge doesn't flicker
                    let mut soft: Vec<Vec<u8>> = if n > 2 {
                        (0..n)
                            .map(|i| {
                                let (a, b, c) = (&raw[i.saturating_sub(1)], &raw[i], &raw[(i + 1).min(n - 1)]);
                                (0..b.len()).map(|k| ((a[k] as u32 + 2 * b[k] as u32 + c[k] as u32) / 4) as u8).collect()
                            })
                            .collect()
                    } else {
                        raw
                    };
                    soft.iter_mut().for_each(|m| clean(m, w, h));
                    Ok(soft)
                }
            };
            let _ = tx.send(r);
            repaint();
        });
        self.ai = Some((rx, done));
        self.status.clear();
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.loading
            && let Ok(r) = rx.try_recv()
        {
            self.loading = None;
            match r {
                Ok((frames, sound, name)) => {
                    let film = frames.len() > 1;
                    self.set_frames(frames, sound, name);
                    if film {
                        self.tab = Tab::Move;
                    }
                }
                Err(e) => self.status = format!("Can't open it: {e}"),
            }
        }
        if let Some((rx, _)) = &self.ai
            && let Ok(r) = rx.try_recv()
        {
            self.ai = None;
            match r {
                Ok(mut cuts) => {
                    if cuts.len() == 1 {
                        let c = cuts.remove(0);
                        Arc::make_mut(&mut self.p.mask).iter_mut().zip(c).for_each(|(m, p)| *m = (*m).min(p));
                    } else {
                        self.p.cuts = Some(Arc::new(cuts));
                    }
                    if self.p.outline == 0.0 {
                        self.p.outline = 10.0;
                    }
                    self.p.fit_to_subject();
                    self.change();
                    self.status = "Done. Touch it up with the eraser and the restore brush.".into();
                }
                Err(e) => self.status = format!("Cut-out failed: {e}"),
            }
        }
    }

    /// Write the files in the background.
    fn make(&mut self, dir: PathBuf, send: bool, repaint: Arc<dyn Fn() + Send + Sync>) {
        let p = self.p.clone();
        let (pack, author) = self.pack.clone().unwrap_or_default();
        let tags = self.tags.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let done = Arc::new(AtomicU32::new(0));
        let d2 = done.clone();
        std::thread::spawn(move || {
            let r = (|| -> anyhow::Result<(PathBuf, Option<PathBuf>)> {
                std::fs::create_dir_all(&dir)?;
                let stamp = format!("{}-{}", chrono::Utc::now().timestamp_millis(), new_id());
                let bytes = anim_sticker::with_info(p.encode(&d2)?, &pack, &author, &tags)?;
                let sound = match &p.sound {
                    Some(s) => {
                        let ogg = voice::encode_sound(&s.cut())?;
                        anyhow::ensure!(ogg.len() <= 1_000_000, "the sound is too long");
                        let f = dir.join(format!("sound-{stamp}.ogg"));
                        std::fs::write(&f, ogg)?;
                        Some(f)
                    }
                    None => None,
                };
                let f = dir.join(format!("made-{stamp}.webp"));
                std::fs::write(&f, bytes)?;
                Ok((f, sound))
            })();
            let _ = tx.send(r.map_err(|e| format!("{e:#}")));
            repaint();
        });
        self.making = Some((rx, done, send));
    }

    fn put(&mut self, kind: Kind, at: Vec2, scale: f32) {
        let l = Layer::new(kind, at, scale);
        self.hands.sel = Some(l.id);
        self.p.layers.push(l);
        self.change();
    }

    fn put_text(&mut self) {
        // meme places: top, bottom, middle
        let n = self.p.layers.iter().filter(|l| matches!(l.kind, Kind::Text(_))).count();
        let y = [70.0, 442.0, 256.0][n % 3];
        self.put(Kind::Text(TextLayer { text: "Text".into(), font: 0, style: TextStyle::Outline, color: [255; 3], second: None, align: 1, bend: 0.0 }), Vec2::new(256.0, y), 1.3);
        self.write = true;
    }

    fn hear(&mut self) {
        self.clock = 0.0;
        if let Some(s) = &self.p.sound {
            match crate::player::SoundPlayer::start("sticker".into(), s.cut()) {
                Ok(p) => self.player = Some(p),
                Err(e) => self.status = format!("Playback: {e:#}"),
            }
        }
    }
}

fn open_file(path: &std::path::Path) -> anyhow::Result<(Vec<(RgbaImage, u32)>, Option<Vec<f32>>, String)> {
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    if crate::player::ends_in(path, &crate::player::VIDEOS) {
        let (secs, _, _) = crate::player::video_info(path)?;
        let secs = secs.min(MAX_SECS as f64);
        let fps = if secs > NICE_SECS as f64 { 10.0 } else { 15.0 };
        let shots = crate::player::frames(path, 0.0, secs, fps, 480)?;
        let times: Vec<f64> = shots.iter().map(|s| s.1).chain([secs.max(shots.last().map_or(0.0, |s| s.1 + 0.05))]).collect();
        let frames = shots.into_iter().enumerate().map(|(i, s)| (s.0, (((times[i + 1] - times[i]) * 1000.0).round() as u32).max(20))).collect();
        return Ok((frames, crate::sound::decode_full(path, MAX_SOUND).ok(), name));
    }
    let bytes = std::fs::read(path)?;
    if bytes.starts_with(b"GIF8") || bytes.windows(4).take(4096).any(|w| w == b"ANIM") {
        let frames = anim_sticker::decode(&bytes, 480, MAX_SECS)?;
        if !frames.is_empty() {
            return Ok((frames, None, name));
        }
    }
    let img = media::load_picture(&bytes).ok_or_else(|| anyhow::anyhow!("not a picture LiteWA can read"))?;
    let img = image::DynamicImage::ImageRgba8(img);
    let img = if img.width() > 1024 || img.height() > 1024 { img.thumbnail(1024, 1024) } else { img };
    Ok((vec![(img.to_rgba8(), 0)], None, name))
}

/// AI subject segmentation (U²-Net-p, Apache-2.0, ~4.6 MB, pure-Rust inference via tract).
mod segment {
    use anyhow::Result;
    use image::RgbaImage;
    use tract_onnx::prelude::*;

    static MODEL: &[u8] = include_bytes!("../../assets/u2netp.onnx");
    const N: usize = 320;

    type Plan = std::sync::Arc<TypedRunnableModel>;

    fn model() -> Result<&'static Plan> {
        static M: std::sync::OnceLock<std::result::Result<Plan, String>> = std::sync::OnceLock::new();
        M.get_or_init(|| {
            tract_onnx::onnx()
                .model_for_read(&mut std::io::Cursor::new(MODEL))
                .and_then(|m| m.with_input_fact(0, f32::fact([1, 3, N, N]).into()))
                .and_then(|m| m.into_optimized())
                .and_then(|m| m.into_runnable())
                .map_err(|e| format!("{e:#}"))
        })
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Per-pixel "keep" values (0..255) for `img`.
    pub fn cutout(img: &RgbaImage) -> Result<Vec<u8>> {
        let plan = model()?;
        let small = image::imageops::resize(img, N as u32, N as u32, image::imageops::FilterType::Triangle);
        let mean = [0.485f32, 0.456, 0.406];
        let std = [0.229f32, 0.224, 0.225];
        let mx = small.pixels().map(|p| p.0[0].max(p.0[1]).max(p.0[2])).max().unwrap_or(255).max(1) as f32;
        let input: Tensor = tract_ndarray::Array4::from_shape_fn((1, 3, N, N), |(_, c, y, x)| (small.get_pixel(x as u32, y as u32)[c] as f32 / mx - mean[c]) / std[c]).into();
        let out = plan.run(tvec!(input.into()))?;
        let o = out[0].to_plain_array_view::<f32>()?;
        let (mn, mxv) = o.iter().fold((f32::MAX, f32::MIN), |a, &v| (a.0.min(v), a.1.max(v)));
        let span = (mxv - mn).max(1e-6);
        let prob = image::GrayImage::from_fn(N as u32, N as u32, |x, y| {
            let v = (o[[0, 0, y as usize, x as usize]] - mn) / span;
            // sharpen the soft map into a cleaner cut (keeps a little edge softness)
            let s = ((v - 0.5) * 9.0).clamp(-6.0, 6.0);
            let k = 1.0 / (1.0 + (-s).exp());
            image::Luma([(k * 255.0) as u8])
        });
        let full = image::imageops::resize(&prob, img.width(), img.height(), image::imageops::FilterType::Triangle);
        Ok(full.into_raw())
    }
}

impl App {
    pub(super) fn sticker_maker_ui(&mut self, ctx: &egui::Context) {
        let Some(mut sm) = self.sticker_maker.take() else { return };
        sm.poll();
        if sm.pack.is_none() {
            sm.pack = Some((db::kv_get(&self.db, "sticker_pack").unwrap_or_else(|| "LiteWA".into()), db::kv_get(&self.db, "sticker_author").unwrap_or_default()));
        }
        // finished in the background
        let made = sm.making.as_ref().and_then(|(rx, _, send)| rx.try_recv().ok().map(|r| (r, *send)));
        if let Some((r, send)) = made {
            sm.making = None;
            match r {
                Ok((path, sound)) => {
                    let chat = if send { self.open.clone() } else { None };
                    if chat.is_some() {
                        // it flies from the canvas into the chat
                        let img = sm.p.render(0.0, &sm.p.base(sm.p.frame_at(0.0)));
                        let tex = ctx.load_texture("sticker_sent", egui::ColorImage::from_rgba_unmultiplied([S as usize, S as usize], img.as_raw()), TextureOptions::LINEAR);
                        let at = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("sticker_canvas"))).unwrap_or(egui::Rect::from_center_size(ctx.content_rect().center(), Vec2::splat(400.0)));
                        self.launch_picture(at, &tex);
                        self.scroll_bottom = true;
                    } else {
                        self.toast("Saved to your stickers".into());
                    }
                    let _ = self.cmd.send(Cmd::SendNewSticker { chat, path, sound });
                    return;
                }
                Err(e) => sm.status = format!("Couldn't make it: {e}"),
            }
        }
        let held = ctx.input(|i| i.pointer.any_down());
        let writing = ctx.egui_wants_keyboard_input();
        if !writing && self.confirm.is_none() {
            let (undo, redo, space) = ctx.input(|i| {
                let z = i.key_pressed(Key::Z) && i.modifiers.command;
                (z && !i.modifiers.shift, (z && i.modifiers.shift) || (i.key_pressed(Key::Y) && i.modifiers.command), i.key_pressed(Key::Space))
            });
            if undo || redo {
                if undo { sm.past.undo(&mut sm.p) } else { sm.past.redo(&mut sm.p) };
                sm.dirty = true;
            }
            if space {
                sm.play = !sm.play;
            }
        }
        // time
        let total = sm.p.total();
        if sm.player.is_some() {
            ctx.request_repaint();
        }
        if let Some(pl) = &sm.player
            && pl.finished()
        {
            sm.player = None;
        }
        let editing = held && (sm.hands.holding() || !sm.line.is_empty() || sm.last.is_some());
        if total > 0.0 && sm.play && !editing {
            sm.clock = (sm.clock + ctx.input(|i| i.stable_dt).min(0.1)).rem_euclid(total);
            ctx.request_repaint();
        } else if total > 0.0 {
            sm.clock = sm.clock.rem_euclid(total);
        } else {
            sm.clock = 0.0;
        }
        if sm.busy() || sm.record.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        // the picture under everything, made anew when it changed or the film went on
        let frame = sm.p.frame_at(sm.clock);
        if sm.has_image() && (sm.dirty || sm.shown.as_ref().is_none_or(|s| s.0 != frame)) {
            let img = sm.p.base(frame);
            let ci = egui::ColorImage::from_rgba_unmultiplied([S as usize, S as usize], img.as_raw());
            match &mut sm.tex {
                Some(t) => t.set(ci, TextureOptions::LINEAR),
                None => sm.tex = Some(ctx.load_texture("sticker_maker", ci, TextureOptions::LINEAR)),
            }
            sm.shown = Some((frame, Arc::new(img)));
            sm.dirty = false;
        }

        let screen = ctx.content_rect();
        let side = (screen.height() - 236.0).min(screen.width() - 470.0).clamp(240.0, 500.0);
        let mut open = true;
        let mut finish = None;
        window(ctx, "sticker maker", RichText::new(format!("{}  Sticker maker", icons::STICKER)).font(bold(16.0))).open(&mut open).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = if side < 440.0 { 0.0 } else { 3.0 };
                    for (t, icon, tip) in TABS {
                        if tool_btn(ui, icon, tip, sm.tab == t).clicked() {
                            sm.tab = t;
                            sm.line.clear();
                            if t == Tab::Text && sm.has_image() && !sm.p.layers.iter().any(|l| matches!(l.kind, Kind::Text(_))) {
                                sm.put_text();
                            }
                        }
                    }
                });
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.set_width(side);
                    self.sticker_canvas(ui, &mut sm, side, held);
                    ui.add_space(6.0);
                    if total > 0.0 {
                        self.sticker_timeline(ui, &mut sm, side);
                    }
                    ui.horizontal(|ui| {
                        let idle = !sm.busy();
                        if ui.add_enabled(idle, egui::Button::new(labeled(icons::FOLDER_OPEN, "Open"))).on_hover_text("A photo, GIF or video").clicked()
                            && let Some(path) = rfd::FileDialog::new().add_filter("Pictures, GIFs, videos", &media::pictures_and_videos()).pick_file()
                        {
                            sm.open(path, self.repaint_fn());
                        }
                        if ui.add_enabled(idle, egui::Button::new(labeled(icons::COPY, "Paste"))).clicked() {
                            match paste_image() {
                                Some(p) => sm.open(p, self.repaint_fn()),
                                None => sm.status = "No picture on the clipboard".into(),
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (on, icon, tip, back) in [(sm.past.can_redo(), icons::ARROW_CLOCKWISE, "Redo (Ctrl+Y)", false), (sm.past.can_undo(), icons::ARROW_COUNTER_CLOCKWISE, "Undo (Ctrl+Z)", true)] {
                                ui.scope(|ui| {
                                    if !on {
                                        ui.set_opacity(0.35);
                                    }
                                    if icon_btn(ui, icon, 19.0, tip, false).clicked() {
                                        if back { sm.past.undo(&mut sm.p) } else { sm.past.redo(&mut sm.p) };
                                        sm.dirty = true;
                                    }
                                });
                            }
                        });
                    });
                    let note = match (&sm.making, &sm.ai) {
                        (Some((_, d, _)), _) => format!("Making the sticker… {}%", d.load(Ordering::Relaxed)),
                        (_, Some((_, d))) if sm.p.film() => format!("Finding the subject in every picture… {}%", d.load(Ordering::Relaxed)),
                        (_, Some(_)) => "Finding the subject…".into(),
                        _ => sm.status.clone(),
                    };
                    if !note.is_empty() {
                        ui.label(RichText::new(note).size(12.5).color(MUTED()));
                    }
                });
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.set_width(306.0);
                    let h = side + if total > 0.0 { 40.0 } else { -14.0 };
                    ui.allocate_ui_with_layout(Vec2::new(306.0, h), Layout::top_down(Align::Min), |ui| {
                        ui.set_min_height(h);
                        egui::ScrollArea::vertical().id_salt(("sticker_side", sm.tab as u8)).max_height(h).auto_shrink([false, false]).show(ui, |ui| {
                            ui.set_width(292.0);
                            ui.spacing_mut().slider_width = 150.0;
                            ui.spacing_mut().item_spacing.y = 7.0;
                            clear_sliders(ui);
                            self.sticker_tab_ui(ui, &mut sm);
                        });
                    });
                    ui.add_space(6.0);
                    let can = sm.has_image() && !sm.busy();
                    let send = can && self.open.is_some();
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(300.0, 44.0), if send { Sense::click() } else { Sense::hover() });
                    let hov = flow::on(ui.ctx(), resp.id, resp.hovered() && send, 0.12);
                    let press = flow::press(ui.ctx(), resp.id, resp.is_pointer_button_down_on());
                    let b = egui::Rect::from_center_size(r.center(), r.size() * (1.0 + 0.012 * hov - 0.035 * press));
                    ui.painter().rect_filled(b, 22.0, ACCENT().gamma_multiply(if send { 1.0 } else { 0.4 }));
                    if let Some((_, d, _)) = &sm.making {
                        let k = motion::go(ui.ctx(), egui::Id::unique("sticker_done"), d.load(Ordering::Relaxed) as f32 / 100.0, Tuning::new(0.5, 1.0)).0;
                        let full = egui::Rect::from_min_size(b.min, Vec2::new((b.width() * k).max(44.0), b.height()));
                        ui.painter().rect_filled(full, 22.0, ACCENT());
                        ui.painter().text(b.center(), Align2::CENTER_CENTER, "Making it…", bold(16.0), Color32::WHITE);
                    } else {
                        ui.painter().text(b.center(), Align2::CENTER_CENTER, format!("{}  Send sticker", icons::PAPER_PLANE_RIGHT), bold(16.0), Color32::WHITE);
                    }
                    if resp.clicked() {
                        finish = Some(true);
                    }
                    ui.add_space(2.0);
                    if ui.add_enabled_ui(can, |ui| ui.add_sized(Vec2::new(300.0, 32.0), egui::Button::new("Save to my stickers"))).inner.clicked() {
                        finish = Some(false);
                    }
                });
            });
        });
        // drop a file onto the window to load it
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())).filter(|p| !p.as_os_str().is_empty())
            && !sm.busy()
        {
            sm.open(p, self.repaint_fn());
        }
        sm.past.tick(&sm.p, !held && !writing);
        if let Some(send) = finish {
            sm.hands.sel = None;
            sm.player = None;
            let dir = dirs::data_dir().unwrap_or_default().join("LiteWA").join("media").join("stickers-made");
            sm.make(dir, send, self.repaint_fn());
        }
        if open {
            self.sticker_maker = Some(sm);
        }
    }

    fn sticker_canvas(&mut self, ui: &mut egui::Ui, sm: &mut StickerMaker, side: f32, held: bool) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("sticker_canvas"), rect));
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        // a checkerboard shows what's see-through
        p.rect_filled(rect, 12.0, Color32::from_gray(62));
        let cell = side / 26.0;
        let mut m = egui::Mesh::default();
        for iy in 0..26 {
            for ix in (iy % 2..26).step_by(2) {
                m.add_colored_rect(egui::Rect::from_min_size(rect.min + Vec2::new(ix as f32, iy as f32) * cell, Vec2::splat(cell)), Color32::from_gray(80));
            }
        }
        p.add(m);
        let k = side / S as f32;
        let view = Xf::scale(k, k).then(Xf::shift(rect.min.to_vec2()));
        if !sm.has_image() {
            if sm.loading.is_some() {
                egui::Spinner::new().size(34.0).color(Color32::WHITE).paint_at(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(34.0)));
            } else {
                paint_icon(&p, rect.center() - Vec2::new(0.0, 34.0), icons::IMAGES, 54.0, Color32::from_gray(200), false);
                p.text(rect.center() + Vec2::new(0.0, 18.0), Align2::CENTER_CENTER, "Drop a photo, GIF or video here", bold(17.0), Color32::WHITE);
                p.text(rect.center() + Vec2::new(0.0, 44.0), Align2::CENTER_CENTER, "or click to pick one", FontId::proportional(14.0), Color32::from_gray(210));
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                    && let Some(path) = rfd::FileDialog::new().add_filter("Pictures, GIFs, videos", &media::pictures_and_videos()).pick_file()
                {
                    sm.open(path, self.repaint_fn());
                }
            }
            return;
        }
        // moving parts hold still while something is selected, so it can be grabbed
        let moving = sm.play && sm.p.total() > 0.0 && sm.hands.sel.is_none() && !(held && resp.contains_pointer());
        let phase = sm.p.phase(sm.clock);
        let sway = if moving && sm.p.motion != Motion::Still { sm.p.sway(phase).then(view) } else { view };

        // ── hands ──
        let paints = matches!(sm.tab, Tab::Cut | Tab::Draw);
        let t = if sm.busy() { Touched::default() } else { sm.hands.run(ui, &resp, &mut sm.p.layers, &sm.tiles, view, SIDE, !paints) };
        if t.changed {
            sm.past.touched = true;
        }
        if t.busy
            && held
            && !paints
            && let Some(l) = sm.hands.sel.and_then(|s| sm.p.layers.iter().find(|l| l.id == s))
        {
            sm.tab = match l.kind {
                _ if matches!(sm.tab, Tab::Move) => Tab::Move, // giving layers their motion
                Kind::Text(_) => Tab::Text,
                Kind::Picture(_) => Tab::Decor,
                Kind::Figure { .. } => Tab::Figure,
                Kind::Stroke { .. } => sm.tab,
            };
        }
        sm.write |= std::mem::take(&mut sm.hands.write);
        let back = view.back();
        let at = resp.interact_pointer_pos().or(resp.hover_pos()).map(|m| back.apply(m.to_vec2()));
        let down = resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        if !t.busy && !sm.busy() {
            match sm.tab {
                Tab::Cut => match sm.cut {
                    Cut::Magic => {
                        if resp.clicked()
                            && let Some((x, y)) = at.and_then(|c| sm.p.to_src(c))
                        {
                            sm.p.magic_erase(x, y, sm.tolerance);
                            sm.p.clean_islands();
                            sm.p.feather();
                            sm.change();
                        } else if resp.dragged() {
                            sm.p.offset += resp.drag_delta() / k;
                            sm.change();
                        }
                    }
                    Cut::Lasso => {
                        if down {
                            if let Some(c) = at
                                && sm.line.last().is_none_or(|l| (*l - c).length() > 3.0)
                            {
                                sm.line.push(c);
                            }
                        } else if !sm.line.is_empty() {
                            let line = std::mem::take(&mut sm.line);
                            if line.len() > 5 {
                                sm.p.lasso(&line, !sm.lasso_out);
                                sm.change();
                            }
                        }
                    }
                    Cut::Erase | Cut::Restore => {
                        if down && let Some(c) = at {
                            let from = sm.last.unwrap_or(c);
                            if sm.last.is_none() || (c - from).length() > 0.5 {
                                sm.p.brush(from, c, sm.brush, sm.cut == Cut::Restore);
                                sm.change();
                            }
                            sm.last = Some(c);
                        } else {
                            sm.last = None;
                        }
                    }
                },
                Tab::Draw => {
                    if sm.rub {
                        if down && let Some(c) = at {
                            let n = sm.p.layers.len();
                            sm.p.layers.retain(|l| match &l.kind {
                                Kind::Stroke { pts, width, .. } => !pts.iter().any(|x| (l.place().apply(*x) - c).length() < width * l.scale / 2.0 + 9.0),
                                _ => true,
                            });
                            if n != sm.p.layers.len() {
                                sm.change();
                            }
                        }
                    } else if down {
                        if let Some(c) = at
                            && sm.line.last().is_none_or(|l| (*l - c).length() > 2.0)
                        {
                            sm.line.push(c);
                        }
                    } else if !sm.line.is_empty() {
                        let l = Layer::stroke(sm.pen, &std::mem::take(&mut sm.line), sm.pen_size, sm.color);
                        sm.p.layers.push(l);
                        sm.change();
                    }
                }
                _ => {
                    if resp.dragged() {
                        sm.p.offset += resp.drag_delta() / k;
                        sm.change();
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    }
                }
            }
        }
        if resp.hovered() && sm.hands.sel.is_none() && !sm.busy() {
            let d = ui.input(|i| i.smooth_scroll_delta);
            if d.y != 0.0
                && let Some(c) = at
            {
                // zooms towards the mouse
                let z = (sm.p.zoom * (d.y * 0.0020).exp()).clamp(0.05, 12.0);
                let about = c - SIDE / 2.0;
                sm.p.offset = about - (about - sm.p.offset) * (z / sm.p.zoom);
                sm.p.zoom = z;
                sm.change();
            } else if d.x != 0.0 {
                sm.p.rotation += d.x * 0.004;
                sm.change();
            }
        }

        // ── picture ──
        if let Some(t) = &sm.tex {
            quad(&p, t.id(), SIDE, Xf::shift(SIDE / 2.0).then(sway), 1.0);
        }
        let under = sm.shown.as_ref().map(|s| (&*s.1, 1.0));
        let at_motion = moving.then_some((phase, sm.p.strength));
        if sm.tab == Tab::Draw && !sm.line.is_empty() {
            let mut l = Layer::stroke(sm.pen, &sm.line, sm.pen_size, sm.color);
            l.id = u64::MAX;
            let all: Vec<Layer> = sm.p.layers.iter().cloned().chain([l]).collect();
            sm.tiles.paint(&p, &all, sway, false, at_motion, under);
        } else {
            sm.tiles.paint(&p, &sm.p.layers, sway, !held, at_motion, under);
        }
        if !paints {
            // the handles may stick out over the edge
            sm.hands.paint(&ui.painter().with_clip_rect(rect.expand(14.0)), &sm.p.layers, &sm.tiles, view, SIDE);
        }
        if sm.tab == Tab::Cut && sm.line.len() > 1 {
            let pts: Vec<egui::Pos2> = sm.line.iter().map(|q| view.pos(*q)).collect();
            p.add(egui::Shape::line(pts.clone(), Stroke::new(3.5, Color32::from_black_alpha(160))));
            p.add(egui::Shape::dashed_line(&pts, Stroke::new(2.0, Color32::WHITE), 6.0, 4.0));
        }
        if let Some(h) = resp.hover_pos() {
            let r = match (sm.tab, sm.cut) {
                (Tab::Cut, Cut::Erase | Cut::Restore) => sm.brush * k,
                (Tab::Draw, _) => if sm.rub { 9.0 * k } else { sm.pen_size * k / 2.0 },
                _ => 0.0,
            };
            if r > 0.0 {
                p.circle_stroke(h, r.max(2.0), Stroke::new(2.6, Color32::from_black_alpha(140)));
                p.circle_stroke(h, r.max(2.0), Stroke::new(1.3, Color32::WHITE));
            }
        }
        if sm.ai.is_some() || sm.loading.is_some() {
            // a light passes over the picture while the AI looks at it
            let t = (ui.input(|i| i.time) as f32 * 0.7).fract();
            let y = rect.top() - 40.0 + (rect.height() + 80.0) * motion::smoothstep(0.0, 1.0, t);
            p.rect_filled(rect, 12.0, Color32::from_black_alpha(90));
            p.add(gradient_shape(ui.ctx(), egui::Rect::from_min_max(egui::pos2(rect.left(), y - 70.0), egui::pos2(rect.right(), y)), CornerRadius::ZERO, Color32::TRANSPARENT, ACCENT().gamma_multiply(0.45)));
            p.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], Stroke::new(2.0, ACCENT()));
            ui.ctx().request_repaint();
        }
        if sm.p.sound.is_some() {
            let c = rect.right_top() + Vec2::new(-24.0, 24.0);
            let r = ui.interact(egui::Rect::from_center_size(c, Vec2::splat(34.0)), egui::Id::unique("sm_hear"), Sense::click());
            let on = sm.player.is_some();
            p.circle_filled(c, 16.0, if on { ACCENT() } else { Color32::from_black_alpha(160) });
            paint_icon(&p, c, if on { icons::PAUSE } else { icons::SPEAKER_HIGH }, 17.0, Color32::WHITE, true);
            if r.on_hover_text(if on { "Stop" } else { "Listen" }).clicked() {
                if on {
                    sm.player = None;
                } else {
                    sm.hear();
                }
            }
        }
    }

    /// Play button, the film with its two ends to drag, the length.
    fn sticker_timeline(&mut self, ui: &mut egui::Ui, sm: &mut StickerMaker, side: f32) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            if icon_btn(ui, if sm.play { icons::PAUSE } else { icons::PLAY }, 18.0, "Play or pause (Space)", false).clicked() {
                sm.play = !sm.play;
            }
            let w = side - 34.0 - 78.0;
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::click_and_drag());
            let p = ui.painter();
            let total = sm.p.total();
            if sm.p.film() {
                let all = sm.p.source_secs().max(0.1);
                if sm.strip.is_empty() {
                    let n = (w / 44.0).ceil() as usize;
                    sm.strip = (0..n)
                        .map(|i| {
                            let f = &sm.p.frames[i * sm.p.frames.len() / n].0;
                            let small = image::imageops::thumbnail(f, (80 * f.width() / f.height().max(1)).max(1), 80);
                            ctx.load_texture(format!("film{i}"), egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw()), TextureOptions::LINEAR)
                        })
                        .collect();
                }
                p.rect_filled(r, 8.0, Color32::from_gray(40));
                let cw = r.width() / sm.strip.len() as f32;
                for (i, t) in sm.strip.iter().enumerate() {
                    let c = egui::Rect::from_min_size(egui::pos2(r.left() + cw * i as f32, r.top()), Vec2::new(cw + 0.5, r.height()));
                    p.add(egui::epaint::RectShape::filled(c, if i == 0 || i + 1 == sm.strip.len() { 4.0 } else { 0.0 }, Color32::WHITE).with_texture(t.id(), features::cover_uv(t.size_vec2(), c.size())));
                }
                let x = |t: f32| r.left() + t / all * r.width();
                let (a, b) = sm.p.trim;
                let id = egui::Id::unique("film_grab");
                if resp.drag_started()
                    && let Some(m) = ctx.input(|i| i.pointer.press_origin())
                {
                    let which = if (m.x - x(a)).abs() < 12.0 && (m.x - x(a)).abs() <= (m.x - x(b)).abs() { 1u8 } else if (m.x - x(b)).abs() < 12.0 { 2 } else if m.x > x(a) && m.x < x(b) { 3 } else { 0 };
                    ctx.data_mut(|d| d.insert_temp(id, which));
                }
                if resp.dragged() {
                    let d = resp.drag_delta().x / r.width() * all;
                    match ctx.data(|d| d.get_temp::<u8>(id)).unwrap_or(0) {
                        1 => sm.p.trim.0 = (a + d).clamp((b - MAX_SECS * sm.p.speed).max(0.0), b - 0.2),
                        2 => sm.p.trim.1 = (b + d).clamp(a + 0.2, (a + MAX_SECS * sm.p.speed).min(all)),
                        3 => {
                            let d = d.clamp(-a, all - b);
                            sm.p.trim = (a + d, b + d);
                        }
                        _ => {}
                    }
                    sm.clock = 0.0;
                    sm.change();
                }
                let (a, b) = sm.p.trim;
                for part in [egui::Rect::from_min_max(r.min, egui::pos2(x(a), r.bottom())), egui::Rect::from_min_max(egui::pos2(x(b), r.top()), r.max)] {
                    p.rect_filled(part, 0.0, Color32::from_black_alpha(165));
                }
                let kept = egui::Rect::from_min_max(egui::pos2(x(a), r.top()), egui::pos2(x(b), r.bottom()));
                p.rect_stroke(kept, 7.0, Stroke::new(3.0, ACCENT()), egui::StrokeKind::Inside);
                for e in [kept.left(), kept.right()] {
                    p.rect_filled(egui::Rect::from_center_size(egui::pos2(e, r.center().y), Vec2::new(9.0, 24.0)), 4.5, ACCENT());
                    p.rect_filled(egui::Rect::from_center_size(egui::pos2(e, r.center().y), Vec2::new(1.5, 11.0)), 1.0, Color32::WHITE);
                }
                // where it is
                let part = (b - a).max(0.1);
                let mut s = sm.clock * sm.p.speed;
                if sm.p.boomerang && s > part {
                    s = 2.0 * part - s;
                }
                let px = x(a + s.clamp(0.0, part));
                p.rect_filled(egui::Rect::from_center_size(egui::pos2(px, r.center().y), Vec2::new(2.5, r.height() + 4.0)), 1.0, Color32::WHITE);
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
            } else {
                let bar = egui::Rect::from_center_size(r.center(), Vec2::new(r.width(), 6.0));
                p.rect_filled(bar, 3.0, SELECTED());
                let x = bar.left() + bar.width() * (sm.clock / total.max(0.01));
                p.rect_filled(egui::Rect::from_min_max(bar.min, egui::pos2(x, bar.bottom())), 3.0, ACCENT());
            }
            let long = total > NICE_SECS;
            let t = ui.label(RichText::new(format!("{total:.1} s")).font(bold(13.5)).color(if long { Color32::from_rgb(0xf0, 0xa0, 0x30) } else { TEXT() }));
            if long {
                t.on_hover_text("WhatsApp recommends up to 10 seconds. Longer ones are squeezed harder to stay under its 500 KB, so they look softer and play less smoothly.");
            }
        });
    }

    fn sticker_tab_ui(&mut self, ui: &mut egui::Ui, sm: &mut StickerMaker) {
        let mut ch = false;
        let hint = |ui: &mut egui::Ui, t: &str| {
            ui.label(RichText::new(t).size(12.5).color(MUTED()));
        };
        if !sm.has_image() && sm.tab != Tab::Info && sm.tab != Tab::Sound {
            prop_title(ui, "Start with a picture");
            hint(ui, "Photos, GIFs and short videos all work. Everything here lights up once there's one on the canvas.");
            return;
        }
        match sm.tab {
            Tab::Photo => {
                prop_title(ui, "Picture");
                let p = &mut sm.p;
                ch |= ui.add(egui::Slider::new(&mut p.zoom, 0.05..=6.0).logarithmic(true).show_value(false).text("Zoom")).changed();
                let mut deg = p.rotation.to_degrees();
                if ui.add(egui::Slider::new(&mut deg, -180.0..=180.0).max_decimals(0).text("Turn °")).changed() {
                    p.rotation = deg.to_radians();
                    ch = true;
                }
                ui.horizontal_wrapped(|ui| {
                    if chip(ui, "Mirror", p.flip).clicked() {
                        p.flip = !p.flip;
                        p.offset.x = -p.offset.x;
                        p.rotation = -p.rotation;
                        ch = true;
                    }
                    if chip(ui, "Turn 90°", false).clicked() {
                        p.rotation = (p.rotation + std::f32::consts::FRAC_PI_2 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
                        ch = true;
                    }
                    if chip(ui, "Fit", false).clicked() {
                        p.fit_to_subject();
                        ch = true;
                    }
                    if chip(ui, "Fill", false).clicked()
                        && let Some((w, h)) = p.dims()
                    {
                        (p.zoom, p.offset, p.rotation) = (S as f32 / w.min(h) as f32, Vec2::ZERO, 0.0);
                        ch = true;
                    }
                });
                if !sm.p.layers.is_empty() {
                    prop_title(ui, "On top of it");
                    let mut act = None;
                    for l in sm.p.layers.iter().rev() {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
                        let on = sm.hands.sel == Some(l.id);
                        let hov = flow::on(ui.ctx(), resp.id, resp.hovered() || on, 0.12);
                        let pt = ui.painter();
                        pt.rect_filled(r, 9.0, SELECTED().gamma_multiply(hov));
                        let (icon, name) = match &l.kind {
                            Kind::Text(t) => (icons::TEXT_T, t.text.replace('\n', " ")),
                            Kind::Picture(_) => (icons::STICKER, "Emoji or sticker".into()),
                            Kind::Figure { what, .. } => (icons::SQUARE, FIGURES.iter().find(|f| f.0 == *what).map_or("", |f| f.1).to_string()),
                            Kind::Stroke { .. } => (icons::PEN, "Drawing".into()),
                        };
                        paint_icon(pt, r.left_center() + Vec2::new(17.0, 0.0), icon, 16.0, if on { ACCENT() } else { MUTED() }, on);
                        let g = one_line_font(pt, &name, r.width() - 130.0, FontId::proportional(13.5), TEXT());
                        pt.galley(egui::pos2(r.left() + 34.0, r.center().y - g.size().y / 2.0), g, TEXT());
                        let mut x = r.right() - 16.0;
                        for (n, icon) in [(1, icons::TRASH), (2, icons::CARET_DOWN), (3, icons::ARROW_DOWN)] {
                            // the arrow stands for "down", turned over for "up"
                            let b = egui::Rect::from_center_size(egui::pos2(x, r.center().y), Vec2::splat(26.0));
                            if n < 3 {
                                paint_icon(ui.painter(), b.center(), icon, 15.0, MUTED().gamma_multiply(hov), false);
                                if resp.clicked() && resp.interact_pointer_pos().is_some_and(|m| b.contains(m)) {
                                    act = Some((l.id, n));
                                }
                            }
                            x -= 27.0;
                        }
                        if resp.clicked() && act.is_none() {
                            act = Some((l.id, 0));
                        }
                    }
                    match act {
                        Some((id, 0)) => sm.hands.sel = Some(id),
                        Some((id, 1)) => {
                            sm.p.layers.retain(|l| l.id != id);
                            ch = true;
                        }
                        Some((id, _)) => ch |= raise(&mut sm.p.layers, id, false),
                        None => {}
                    }
                }
            }
            Tab::Cut => {
                prop_title(ui, "Cut out");
                let idle = !sm.busy();
                if ui.add_enabled(idle, egui::Button::new(egui::WidgetText::from(labeled(icons::SPARKLE, "Cut out the subject"))).fill(ACCENT())).clicked() {
                    sm.start_ai(self.repaint_fn());
                }
                hint(ui, if sm.p.film() { "Finds the person, animal or thing in every picture of the video. Runs on this PC and takes a moment." } else { "Finds the person, animal or thing by itself. Runs on this PC." });
                ui.horizontal_wrapped(|ui| {
                    for (c, name) in [(Cut::Magic, "Magic eraser"), (Cut::Lasso, "Lasso"), (Cut::Erase, "Eraser"), (Cut::Restore, "Restore")] {
                        if chip(ui, name, sm.cut == c).clicked() {
                            sm.cut = c;
                            sm.line.clear();
                        }
                    }
                });
                match sm.cut {
                    Cut::Magic => {
                        hint(ui, "Click a colour to remove it, like a wall or the sky. Not enough gone? Raise the tolerance and click again.");
                        ui.add(egui::Slider::new(&mut sm.tolerance, 5.0..=120.0).show_value(false).text("Tolerance"));
                        if ui.add_enabled(idle, egui::Button::new("Remove a plain background")).clicked() {
                            sm.p.erase_background(sm.tolerance);
                            ch = true;
                        }
                    }
                    Cut::Lasso => {
                        ui.horizontal(|ui| {
                            for (out, name) in [(false, "Keep inside"), (true, "Remove inside")] {
                                if chip(ui, name, sm.lasso_out == out).clicked() {
                                    sm.lasso_out = out;
                                }
                            }
                        });
                        hint(ui, "Draw around a part of the picture.");
                    }
                    Cut::Erase | Cut::Restore => {
                        ui.add(egui::Slider::new(&mut sm.brush, 4.0..=100.0).show_value(false).text("Brush size"));
                    }
                }
                ui.horizontal(|ui| {
                    if ui.button("Fit to canvas").clicked() {
                        sm.p.fit_to_subject();
                        ch = true;
                    }
                    if ui.button("Bring it all back").clicked() {
                        sm.p.all_back();
                        ch = true;
                    }
                });
            }
            Tab::Text => {
                prop_title(ui, "Text");
                let write = std::mem::take(&mut sm.write);
                let sel = sm.hands.sel;
                let mut has = false;
                if let Some(Kind::Text(t)) = sm.p.layers.iter_mut().find(|l| Some(l.id) == sel).map(|l| &mut l.kind) {
                    ch |= text_controls(ui, t, write);
                    has = true;
                } else {
                    hint(ui, "Click a text on the sticker to change it.");
                }
                if ui.button(labeled(icons::PLUS, if has { "Another text" } else { "Add text" })).clicked() {
                    sm.put_text();
                }
            }
            Tab::Decor => {
                prop_title(ui, "Emoji and stickers");
                let h = if sm.hands.sel.is_some() { 230.0 } else { 380.0 };
                let mut q = std::mem::take(&mut sm.query);
                if let Some(kind) = self.decor_picker(ui, &mut q, h) {
                    let n = sm.p.layers.len() as f32;
                    sm.put(kind, Vec2::new(390.0 - (n * 26.0) % 220.0, 130.0 + (n * 26.0) % 220.0), 1.3);
                }
                sm.query = q;
                if ui.button(labeled(icons::IMAGE, "A picture from this PC")).clicked()
                    && let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "gif", "bmp", "heic", "avif", "tif"]).pick_file()
                {
                    match std::fs::read(&f).ok().and_then(|b| media::load_picture(&b)) {
                        Some(i) => {
                            let i = image::DynamicImage::ImageRgba8(i);
                            let i = if i.width().max(i.height()) > 1024 { i.thumbnail(1024, 1024) } else { i };
                            sm.put(Kind::Picture(Arc::new(i.into_rgba8())), SIDE / 2.0, 2.2);
                        }
                        None => sm.status = "Can't read that picture".into(),
                    }
                }
            }
            Tab::Draw => {
                prop_title(ui, "Draw");
                ui.horizontal_wrapped(|ui| {
                    for (p, name) in [(Pen::Pen, "Pen"), (Pen::Marker, "Highlighter"), (Pen::Neon, "Neon"), (Pen::Blur, "Blur"), (Pen::Pixel, "Pixelate")] {
                        if chip(ui, name, !sm.rub && sm.pen == p).clicked() {
                            (sm.pen, sm.rub) = (p, false);
                            if matches!(p, Pen::Blur | Pen::Pixel) {
                                sm.pen_size = sm.pen_size.max(30.0);
                            }
                        }
                    }
                    if chip(ui, "Eraser", sm.rub).clicked() {
                        sm.rub = true;
                    }
                });
                if sm.rub {
                    hint(ui, "Touch a line to remove it.");
                } else {
                    ui.add(egui::Slider::new(&mut sm.pen_size, 2.0..=80.0).show_value(false).text("Size"));
                    if !matches!(sm.pen, Pen::Blur | Pen::Pixel) {
                        ui.horizontal_wrapped(|ui| colors(ui, &mut sm.color));
                    }
                }
            }
            Tab::Figure => {
                prop_title(ui, "Shapes");
                let mut new = None;
                ui.horizontal_wrapped(|ui| {
                    for (f, name) in FIGURES {
                        if chip(ui, name, false).clicked() {
                            new = Some(f);
                        }
                    }
                });
                if let Some(what) = new {
                    let thin = matches!(what, Figure::Arrow | Figure::Line);
                    let size = if what == Figure::Bubble { Vec2::new(150.0, 110.0) } else if thin { Vec2::new(150.0, 20.0) } else { Vec2::splat(120.0) };
                    let color = if what == Figure::Bubble { [255; 3] } else { sm.color };
                    sm.put(Kind::Figure { what, size, color, line: if thin { 9.0 } else if sm.filled { 0.0 } else { 7.0 } }, Vec2::new(256.0, 150.0), 1.3);
                }
                let sel = sm.hands.sel;
                if ui.horizontal_wrapped(|ui| colors(ui, &mut sm.color)).inner {
                    for l in sm.p.layers.iter_mut().filter(|l| Some(l.id) == sel) {
                        if let Kind::Figure { color, .. } = &mut l.kind {
                            *color = sm.color;
                            ch = true;
                        }
                    }
                }
                let refill = switch(ui, &mut sm.filled, "Filled");
                if let Some(Kind::Figure { line, size, what, .. }) = sm.p.layers.iter_mut().find(|l| Some(l.id) == sel).map(|l| &mut l.kind) {
                    let thin = matches!(what, Figure::Arrow | Figure::Line);
                    if refill && !thin {
                        *line = if sm.filled { 0.0 } else { 7.0 };
                        ch = true;
                    }
                    if *line > 0.0 {
                        ch |= ui.add(egui::Slider::new(line, 2.0..=30.0).show_value(false).text("Thickness")).changed();
                    }
                    ch |= ui.add(egui::Slider::new(&mut size.x, 30.0..=400.0).show_value(false).text("Width")).changed();
                    if !thin {
                        ch |= ui.add(egui::Slider::new(&mut size.y, 30.0..=400.0).show_value(false).text("Height")).changed();
                    }
                }
            }
            Tab::Look => {
                prop_title(ui, "Shape");
                let p = &mut sm.p;
                ui.horizontal_wrapped(|ui| {
                    for (s, l) in [(Shape::Free, "Cut-out"), (Shape::Square, "Square"), (Shape::Rounded, "Rounded"), (Shape::Circle, "Circle"), (Shape::Heart, "Heart"), (Shape::Star, "Star")] {
                        if chip(ui, l, p.shape == s).clicked() {
                            p.shape = s;
                            ch = true;
                        }
                    }
                });
                prop_title(ui, "Outline and shadow");
                ch |= ui.add(egui::Slider::new(&mut p.outline, 0.0..=28.0).show_value(false).text("Outline")).changed();
                ui.horizontal_wrapped(|ui| ch |= colors(ui, &mut p.outline_color));
                ch |= switch(ui, &mut p.shadow, "Shadow");
                let mut back = p.back.is_some();
                if switch(ui, &mut back, "Colour behind the picture") {
                    p.back = back.then_some([255, 204, 0]);
                    if back && p.shape == Shape::Free {
                        p.shape = Shape::Rounded;
                    }
                    ch = true;
                }
                if let Some(b) = &mut p.back {
                    ui.horizontal_wrapped(|ui| ch |= colors(ui, b));
                }
                prop_title(ui, "Filter");
                ui.horizontal_wrapped(|ui| {
                    for (n, (name, _)) in FILTERS.iter().enumerate() {
                        if chip(ui, name, p.tone.filter == n as u8).clicked() {
                            p.tone.filter = n as u8;
                            ch = true;
                        }
                    }
                });
                for (name, v) in [("Brightness", &mut p.tone.light), ("Contrast", &mut p.tone.contrast), ("Colour", &mut p.tone.color), ("Warmth", &mut p.tone.warmth)] {
                    let r = ui.add(egui::Slider::new(v, -1.0..=1.0).show_value(false).text(name));
                    if r.double_clicked() {
                        *v = 0.0;
                    }
                    ch |= r.changed() || r.double_clicked();
                }
            }
            Tab::Move => {
                if sm.p.film() {
                    prop_title(ui, "Video");
                    hint(ui, "Drag the ends of the film under the picture to choose the part you want.");
                    ui.horizontal_wrapped(|ui| {
                        for v in [0.5, 1.0, 1.5, 2.0] {
                            if chip(ui, &format!("{v}×"), sm.p.speed == v).clicked() {
                                sm.p.speed = v;
                                ch = true;
                            }
                        }
                        if chip(ui, "Boomerang", sm.p.boomerang).clicked() {
                            sm.p.boomerang = !sm.p.boomerang;
                            ch = true;
                        }
                    });
                }
                let sel = sm.hands.sel;
                let layer = sm.p.layers.iter_mut().find(|l| Some(l.id) == sel);
                prop_title(ui, if layer.is_some() { "Motion of the selected part" } else { "Motion of the whole sticker" });
                let target = match layer {
                    Some(l) => &mut l.motion,
                    None => &mut sm.p.motion,
                };
                ui.horizontal_wrapped(|ui| {
                    for (m, name) in MOTIONS {
                        if chip(ui, name, *target == m).clicked() {
                            *target = m;
                            sm.play = true;
                            ch = true;
                        }
                    }
                });
                if sel.is_some() {
                    if ui.button(labeled(icons::PLAY, "Watch it")).clicked() {
                        sm.hands.sel = None;
                        sm.play = true;
                    }
                } else {
                    hint(ui, "Click a text or emoji on the sticker to move just that.");
                }
                if sm.p.moves() {
                    ch |= ui.add(egui::Slider::new(&mut sm.p.strength, 0.2..=1.6).show_value(false).text("Strength")).changed();
                    let mut pace = 1.0 / sm.p.period;
                    if ui.add(egui::Slider::new(&mut pace, 0.25..=2.5).show_value(false).text("Speed")).changed() {
                        sm.p.period = 1.0 / pace;
                        ch = true;
                    }
                }
            }
            Tab::Sound => {
                prop_title(ui, "Sound");
                hint(ui, "People tap the sticker to hear it. Up to 30 seconds. WhatsApp is still handing this out, so on older apps the sticker may not show up.");
                if let Some(rec) = &sm.record {
                    let t = rec.elapsed().as_secs_f32();
                    let (r, _) = ui.allocate_exact_size(Vec2::new(284.0, 54.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 12.0, SELECTED());
                    let lv = rec.levels.lock();
                    let n = 46;
                    for (i, v) in lv.iter().rev().take(n).enumerate() {
                        let x = r.right() - 10.0 - i as f32 * 5.9;
                        p.rect_filled(egui::Rect::from_center_size(egui::pos2(x, r.center().y), Vec2::new(3.2, 4.0 + v * 38.0)), 1.6, Color32::from_rgb(0xe5, 0x39, 0x35));
                    }
                    drop(lv);
                    if ui.button(labeled(icons::SQUARE, &format!("Stop · {t:.1} s"))).clicked() || t >= MAX_SOUND {
                        let pcm = sm.record.take().map(|r| r.samples()).unwrap_or_default();
                        if pcm.len() > 4_000 {
                            sm.p.sound = Some(Sound::spoken(&pcm));
                            sm.change();
                        }
                    }
                } else {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(labeled(icons::MICROPHONE, "Record your voice")).clicked() {
                            sm.player = None;
                            match voice::Recorder::start(self.repaint_fn()) {
                                Ok(r) => sm.record = Some(r),
                                Err(e) => sm.status = format!("Microphone: {e:#}"),
                            }
                        }
                        if ui.button(labeled(icons::MUSIC_NOTES, "From a file")).on_hover_text("Music, or the sound of a video").clicked()
                            && let Some(f) = rfd::FileDialog::new().add_filter("Sounds and videos", &crate::player::SOUNDS.iter().chain(&crate::player::VIDEOS).copied().collect::<Vec<_>>()).pick_file()
                        {
                            match crate::sound::decode_full(&f, 600.0) {
                                Ok(pcm) => {
                                    sm.p.sound = Some(Sound::new(pcm, f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()));
                                    sm.change();
                                }
                                Err(e) => sm.status = format!("Can't read that sound: {e:#}"),
                            }
                        }
                    });
                }
                let (mut hear, mut drop_it) = (false, false);
                let playing = sm.player.as_ref().map(|p| p.position() as f32);
                if let Some(s) = &mut sm.p.sound {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("{} · {:.1} s", s.name, s.len)).font(bold(13.5)).color(TEXT()));
                    // the wave, with the part that's used
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(284.0, 58.0), Sense::click_and_drag());
                    let p = ui.painter();
                    p.rect_filled(r, 12.0, SELECTED());
                    let inner = r.shrink2(Vec2::new(8.0, 6.0));
                    let all = s.secs().max(0.1);
                    let n = 60;
                    let id = egui::Id::unique(("sound_wave", Arc::as_ptr(&s.pcm) as usize));
                    let wave = ui.ctx().data(|d| d.get_temp::<Arc<Vec<f32>>>(id)).unwrap_or_else(|| {
                        let w = Arc::new(s.wave(n));
                        ui.ctx().data_mut(|d| d.insert_temp(id, w.clone()));
                        w
                    });
                    let x = |t: f32| inner.left() + t / all * inner.width();
                    for (i, v) in wave.iter().enumerate() {
                        let t = (i as f32 + 0.5) / n as f32 * all;
                        let on = t >= s.start && t <= s.start + s.len;
                        let past = playing.is_some_and(|p| on && t < s.start + p);
                        p.rect_filled(egui::Rect::from_center_size(egui::pos2(x(t), r.center().y), Vec2::new(3.0, 3.0 + v * 40.0)), 1.5, if past { TEXT() } else if on { ACCENT() } else { MUTED().gamma_multiply(0.4) });
                    }
                    let grab = egui::Id::unique("sound_grab");
                    if resp.drag_started()
                        && let Some(m) = ui.input(|i| i.pointer.press_origin())
                    {
                        let (a, b) = (x(s.start), x(s.start + s.len));
                        let w = if (m.x - a).abs() < 11.0 && (m.x - a).abs() <= (m.x - b).abs() { 1u8 } else if (m.x - b).abs() < 11.0 { 2 } else { 3 };
                        ui.ctx().data_mut(|d| d.insert_temp(grab, w));
                    }
                    if resp.dragged() {
                        let d = resp.drag_delta().x / inner.width() * all;
                        let end = s.start + s.len;
                        match ui.ctx().data(|d| d.get_temp::<u8>(grab)).unwrap_or(0) {
                            1 => {
                                s.start = (s.start + d).clamp((end - MAX_SOUND).max(0.0), end - 0.3);
                                s.len = end - s.start;
                            }
                            2 => s.len = (s.len + d).clamp(0.3, MAX_SOUND.min(all - s.start)),
                            _ => s.start = (s.start + d).clamp(0.0, all - s.len),
                        }
                        ch = true;
                    }
                    let kept = egui::Rect::from_min_max(egui::pos2(x(s.start), r.top() + 2.0), egui::pos2(x(s.start + s.len), r.bottom() - 2.0)).expand2(Vec2::new(4.0, 0.0));
                    p.rect_stroke(kept, 9.0, Stroke::new(2.0, ACCENT()), egui::StrokeKind::Inside);
                    ch |= ui.add(egui::Slider::new(&mut s.volume, 0.1..=2.0).show_value(false).text("Volume")).changed();
                    ui.horizontal(|ui| {
                        hear = ui.button(labeled(if playing.is_some() { icons::PAUSE } else { icons::PLAY }, if playing.is_some() { "Stop" } else { "Listen" })).clicked();
                        drop_it = ui.button(labeled(icons::TRASH, "Remove")).clicked();
                    });
                }
                if hear {
                    if sm.player.take().is_none() {
                        sm.hear();
                    }
                }
                if drop_it {
                    sm.p.sound = None;
                    sm.player = None;
                    ch = true;
                }
            }
            Tab::Info => {
                prop_title(ui, "Pack");
                hint(ui, "Shown on phones when someone taps your sticker.");
                if let Some((pack, author)) = &mut sm.pack {
                    for (key, v, name) in [("sticker_pack", pack, "Pack name"), ("sticker_author", author, "Made by")] {
                        ui.label(RichText::new(name).size(12.5).color(MUTED()));
                        if ui.add(egui::TextEdit::singleline(v).desired_width(280.0).char_limit(64)).changed() {
                            let _ = db::kv_set(&self.db, key, v);
                        }
                    }
                }
                prop_title(ui, "Goes with");
                hint(ui, "Up to three emoji. Phones suggest the sticker when you type one of them.");
                ui.add(egui::TextEdit::singleline(&mut sm.tags).desired_width(280.0).hint_text("Paste or type emoji (Win + .)"));
                let ctx = ui.ctx().clone();
                let tags: Vec<String> = sm.tags.graphemes(true).filter(|g| emojis::get(g).is_some()).take(3).map(String::from).collect();
                ui.horizontal(|ui| {
                    for e in tags {
                        if let Some(t) = self.emoji_tex(&ctx, &e) {
                            ui.add(egui::Image::new(&t).fit_to_exact_size(Vec2::splat(30.0)));
                        }
                    }
                });
            }
        }
        // what every part can do
        if let Some(id) = sm.hands.sel
            && !matches!(sm.tab, Tab::Cut | Tab::Draw | Tab::Sound | Tab::Info | Tab::Look | Tab::Move)
            && let Some(l) = sm.p.layers.iter_mut().find(|l| l.id == id)
        {
            prop_title(ui, "Selected");
            ch |= ui.add(egui::Slider::new(&mut l.opacity, 0.1..=1.0).show_value(false).text("Opacity")).changed();
            ch |= ui.add(egui::Slider::new(&mut l.outline, 0.0..=22.0).show_value(false).text("Outline")).changed();
            if l.outline > 0.5 {
                ui.horizontal_wrapped(|ui| ch |= colors(ui, &mut l.outline_color));
            }
            ch |= switch(ui, &mut l.shadow, "Shadow");
            let mut act = 0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (n, icon, tip) in [(1, icons::FLIP_HORIZONTAL, "Mirror"), (2, icons::CARET_DOWN, "Further back (Ctrl+Down)"), (3, icons::STACK, "Further front (Ctrl+Up)"), (4, icons::COPY, "Copy (Ctrl+D)"), (5, icons::TRASH, "Delete (Del)")] {
                    if icon_btn(ui, icon, 18.0, tip, false).clicked() {
                        act = n;
                    }
                }
            });
            match act {
                1 => l.flip = !l.flip,
                2 | 3 => {
                    raise(&mut sm.p.layers, id, act == 3);
                }
                4 => sm.hands.copy(&mut sm.p.layers, id, 24.0),
                5 => sm.p.layers.retain(|l| l.id != id),
                _ => {}
            }
            ch |= act > 0;
        }
        if ch {
            sm.change();
        }
    }

    // ───────────── hearing stickers in a chat ─────────────

    /// The speaker on a sticker that has a sound: tap to hear it, tap again to stop.
    pub(super) fn sticker_speaker(&mut self, ui: &mut egui::Ui, r: egui::Rect, chat: &str, id: &str, label: &str) -> bool {
        let playing = self.sticker_player.as_ref().is_some_and(|p| p.id == id && !p.finished());
        let wait = self.sound_wait.as_deref() == Some(id);
        let b = egui::Rect::from_min_size(r.left_top() + Vec2::new(4.0, 4.0), Vec2::new(if label.is_empty() { 30.0 } else { 62.0 }, 28.0));
        let resp = ui.interact(b, egui::Id::unique(("speaker", id)), Sense::click());
        let hov = flow::on(ui.ctx(), resp.id, resp.hovered(), 0.12);
        let press = flow::press(ui.ctx(), resp.id, resp.is_pointer_button_down_on());
        let b = egui::Rect::from_center_size(b.center(), b.size() * (1.0 + 0.05 * hov - 0.10 * press));
        let p = ui.painter();
        p.rect_filled(b, 14.0, if playing { ACCENT() } else { Color32::from_black_alpha(150) });
        let c = b.left_center() + Vec2::new(15.0, 0.0);
        if playing {
            // three little bars that dance to it
            let t = ui.input(|i| i.time) as f32;
            for i in 0..3 {
                let h = 5.0 + 5.0 * (t * (9.0 + i as f32 * 2.3) + i as f32).sin().abs();
                p.rect_filled(egui::Rect::from_center_size(c + Vec2::new((i as f32 - 1.0) * 5.0, 0.0), Vec2::new(3.0, h)), 1.5, Color32::WHITE);
            }
            ui.ctx().request_repaint();
        } else if wait {
            egui::Spinner::new().size(14.0).color(Color32::WHITE).paint_at(ui, egui::Rect::from_center_size(c, Vec2::splat(14.0)));
        } else {
            paint_icon(p, c, icons::SPEAKER_HIGH, 15.0, Color32::WHITE, true);
        }
        if !label.is_empty() {
            ui.painter().text(b.left_center() + Vec2::new(28.0, 0.0), Align2::LEFT_CENTER, label, bold(11.5), Color32::WHITE);
        }
        let hit = resp.clicked();
        if resp.on_hover_text(if playing { "Stop" } else { "Play the sound" }).clicked() {
            if playing {
                self.sticker_player = None;
            } else {
                self.sound_wait = Some(id.to_string());
                let _ = self.cmd.send(Cmd::StickerSound { chat: chat.to_string(), id: id.to_string() });
            }
        }
        hit
    }

    pub(super) fn sticker_sound_ready(&mut self, id: String, path: Option<PathBuf>) {
        if self.sound_wait.as_deref() != Some(id.as_str()) {
            return;
        }
        self.sound_wait = None;
        let pcm = path.and_then(|p| crate::sound::decode_full(&p, MAX_SOUND).ok());
        match pcm {
            Some(pcm) => match crate::player::SoundPlayer::start(id, pcm) {
                Ok(p) => {
                    self.player = None; // one thing at a time
                    self.sticker_player = Some(p);
                }
                Err(e) => self.toast(format!("Playback: {e:#}")),
            },
            None => self.toast("The sound of this sticker isn't available any more".into()),
        }
    }
}

fn tool_btn(ui: &mut egui::Ui, glyph: &str, tip: &str, active: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::click());
    let hov = flow::on(ui.ctx(), resp.id, resp.hovered(), 0.1);
    let p = ui.painter();
    if active {
        p.rect_filled(r, 12.0, ACCENT().gamma_multiply(0.2));
    } else if hov > 0.0 {
        p.rect_filled(r, 12.0, SELECTED().gamma_multiply(hov));
    }
    paint_icon(p, r.center(), glyph, 22.0, if active { ACCENT() } else { MUTED().lerp_to_gamma(TEXT(), hov) }, active);
    resp.on_hover_text(tip)
}

fn prop_title(ui: &mut egui::Ui, t: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(t).font(bold(13.5)).color(ACCENT()));
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn test_image() -> RgbaImage {
        // red circle on a white background with a slight vertical gradient (like a photo)
        RgbaImage::from_fn(300, 200, |x, y| {
            let g = 255 - (y / 8) as u8;
            if (x as f32 - 150.0).powi(2) + (y as f32 - 100.0).powi(2) < 60.0f32.powi(2) { Rgba([220, 30, 30, 255]) } else { Rgba([g, g, g, 255]) }
        })
    }

    fn maker() -> StickerMaker {
        let mut sm = StickerMaker::new();
        sm.load(image::DynamicImage::ImageRgba8(test_image()));
        sm
    }

    /// Ten seconds of a moving, noisy picture: hard to pack.
    fn film(secs: u32) -> Vec<(RgbaImage, u32)> {
        (0..secs * 12)
            .map(|k| {
                let img = RgbaImage::from_fn(270, 480, |x, y| {
                    let n = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(1597334677) ^ k.wrapping_mul(3812015801)) >> 13;
                    let v = ((x + k * 7) % 256) as u8;
                    Rgba([v.wrapping_add((n % 40) as u8), ((y + k * 3) % 256) as u8, 128, 255])
                });
                (img, 83)
            })
            .collect()
    }

    #[test]
    fn make_sticker_end_to_end() {
        let mut sm = maker();
        sm.p.erase_background(32.0);
        sm.put_text();
        sm.put(Kind::Picture(Arc::new(RgbaImage::from_pixel(40, 40, Rgba([0, 200, 0, 255])))), Vec2::new(400.0, 400.0), 1.0);
        let t = Instant::now();
        let base = sm.p.base(0);
        eprintln!("base took {:?}", t.elapsed());
        let out = sm.p.render(0.0, &base);
        assert_eq!(out.get_pixel(5, 500).0[3], 0);
        let c = out.get_pixel(256, 256).0;
        assert!(c[0] > 180 && c[1] < 80 && c[3] == 255, "{c:?}");
        assert_eq!(out.get_pixel(400, 400).0, [0, 200, 0, 255]);
        let b = sm.p.encode(&AtomicU32::new(0)).unwrap();
        assert!(b.len() <= STILL_BYTES);
        assert!(!b.windows(4).any(|w| w == b"ANMF"));
    }

    #[test]
    fn magic_eraser_follows_gradient() {
        let mut sm = maker();
        sm.p.magic_erase(3, 3, 32.0);
        assert_eq!(sm.p.mask[195 * 300 + 290], 0, "the far corner is background too");
        assert_eq!(sm.p.mask[100 * 300 + 150], 255, "the circle stays");
    }

    #[test]
    fn lasso_keeps_inside_or_removes_it() {
        let square = [Vec2::new(200.0, 200.0), Vec2::new(312.0, 200.0), Vec2::new(312.0, 312.0), Vec2::new(200.0, 312.0)];
        for keep in [true, false] {
            let mut sm = maker();
            sm.p.lasso(&square, keep);
            assert_eq!(sm.p.mask[100 * 300 + 150] > 0, keep);
            assert_eq!(sm.p.mask[5 * 300 + 5] > 0, !keep);
        }
    }

    #[test]
    fn erased_parts_come_back() {
        let mut sm = maker();
        let c = Vec2::splat(256.0);
        sm.p.brush(c, c, 30.0, false);
        assert_eq!(sm.p.mask[100 * 300 + 150], 0);
        sm.p.brush(c, c, 40.0, true);
        assert_eq!(sm.p.mask[100 * 300 + 150], 255);
    }

    #[test]
    fn a_still_picture_can_move() {
        let mut sm = maker();
        sm.p.erase_background(32.0);
        for (m, name) in MOTIONS.into_iter().skip(1) {
            sm.p.motion = m;
            let b = sm.p.encode(&AtomicU32::new(0)).unwrap();
            assert!(b.len() <= MOVING_BYTES && b.windows(4).any(|w| w == b"ANMF"), "{name}");
            // nothing touches the edge of the sticker
            let base = sm.p.base(0);
            for k in 0..12 {
                let img = sm.p.render(k as f32 / 12.0 * sm.p.total(), &base);
                assert!((0..S).all(|i| img.get_pixel(i, 0).0[3] < 40 && img.get_pixel(i, S - 1).0[3] < 40), "{name} is cut off");
            }
        }
    }

    #[test]
    fn long_videos_fit() {
        for secs in [6, 30] {
            let mut sm = StickerMaker::new();
            sm.set_frames(film(secs), None, String::new());
            assert!(sm.p.total() <= NICE_SECS + 0.01);
            sm.p.trim.1 = sm.p.source_secs();
            let t = Instant::now();
            let b = sm.p.encode(&AtomicU32::new(0)).unwrap();
            let f = anim_sticker::decode(&b, S, 60.0).unwrap();
            let long = f.iter().map(|f| f.1).sum::<u32>() as f32 / 1000.0;
            eprintln!("{secs} s: {} KB, {} pictures, {long:.1} s long, took {:?}", b.len() / 1024, f.len(), t.elapsed());
            assert!(b.len() <= MOVING_BYTES);
            assert!((long - sm.p.total()).abs() < 1.0, "{long}");
        }
    }

    #[test]
    fn boomerang_goes_there_and_back() {
        let mut sm = StickerMaker::new();
        sm.set_frames(film(2), None, String::new());
        sm.p.boomerang = true;
        let t = sm.p.total();
        assert!((t - 4.0).abs() < 0.1);
        assert_eq!(sm.p.frame_at(0.0), 0);
        assert!(sm.p.frame_at(t / 2.0) >= 22);
        assert!(sm.p.frame_at(t - 0.05) <= 1);
    }

    #[test]
    fn the_sound_is_cut_and_packed() {
        // different left and right, to see that both arrive
        let pcm: Vec<f32> = (0..48_000 * 40).flat_map(|i| [(i as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin() * 0.4, (i as f32 * 9_000.0 / 48_000.0 * std::f32::consts::TAU).sin() * 0.2]).collect();
        let mut s = Sound::new(pcm, "x".into());
        assert_eq!(s.len, MAX_SOUND);
        s.start = 5.0;
        let ogg = voice::encode_sound(&s.cut()).unwrap();
        assert!(ogg.len() < 1_000_000, "{} bytes", ogg.len());
        let back = voice::decode_ogg_full(&ogg).unwrap();
        assert!((back.len() as f32 / 2.0 / HZ - 30.0).abs() < 0.05);
        let turns = |c: usize| back[HZ as usize * 2..HZ as usize * 4].chunks_exact(2).map(|f| f[c]).collect::<Vec<_>>().windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32;
        assert!((turns(0) - 440.0).abs() < 4.0 && (turns(1) - 9_000.0).abs() < 60.0, "{} {}", turns(0), turns(1));
        assert!((Sound::spoken(&vec![0; 16_000]).secs() - 1.0).abs() < 0.01);
    }

    #[test]
    fn ai_cutout_runs() {
        let img = test_image();
        let t = Instant::now();
        let m = segment::cutout(&img).unwrap();
        eprintln!("cutout took {:?}", t.elapsed());
        assert_eq!(m.len(), 300 * 200);
    }
}
