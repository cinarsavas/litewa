//! Sticker creator.
//!
//! Tools: move/zoom/rotate, AI subject cut-out (U²-Net-p, runs on the CPU in the background),
//! magic eraser (edge-aware region grow), lasso cut, erase/restore brushes, pen, draggable text
//! and emoji, shapes, white sticker outline → 512×512 WebP under WhatsApp's 100 KB limit.
//!
//! Everything heavy is O(pixels): outlines and text strokes use a chamfer distance transform
//! instead of dilation loops, text is rasterised once per change, and the canvas only
//! re-composes when something actually changed.

use super::*;
use std::time::Instant;
use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};
use std::sync::mpsc::Receiver;

const S: u32 = 512;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Shape {
    Free,
    Square,
    Rounded,
    Circle,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Tool {
    Move,
    MagicErase,
    Lasso,
    Erase,
    Restore,
    Pen,
}

#[derive(Clone)]
pub(crate) struct Stamp {
    pub emoji: String,
    pub pos: Vec2, // canvas px (0..512)
    pub size: f32,
}

#[derive(Clone)]
pub(crate) struct TextItem {
    pub text: String,
    pub pos: Vec2, // centre, canvas px
    pub size: f32,
    pub color: [u8; 3],
    /// rendered bounds (canvas px), for hit testing
    bounds: egui::Rect,
}

#[derive(Clone, Copy, PartialEq)]
enum Sel {
    Text(usize),
    Stamp(usize),
}

struct Snapshot {
    mask: Vec<u8>,
    ink: Vec<u8>,
}

pub(crate) struct StickerMaker {
    src: Option<RgbaImage>,
    mask: Vec<u8>, // per source pixel: 255 keep, 0 erased
    /// pen layer, canvas space, RGBA
    ink: RgbaImage,
    pub zoom: f32,
    pub offset: Vec2,
    pub rotation: f32,
    pub shape: Shape,
    pub outline: f32,
    pub tolerance: f32,
    pub brush: f32,
    pub pen_color: [u8; 3],
    pub pen_size: f32,
    pub tool: Tool,
    pub texts: Vec<TextItem>,
    pub stamps: Vec<Stamp>,
    sel: Option<Sel>,
    dirty: bool,
    out: Option<RgbaImage>,
    tex: Option<TextureHandle>,
    font: Option<FontArc>,
    pub status: String,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    drag: Option<Sel>,
    lasso: Vec<egui::Pos2>,
    last_pen: Option<egui::Pos2>,
    ai: Option<Receiver<Result<Vec<u8>, String>>>,
    ai_started: Option<Instant>,
    stamp_cache: HashMap<(String, u32), RgbaImage>,
}

impl StickerMaker {
    pub fn new() -> Self {
        let mut sm = Self::blank();
        // dev hook for screenshots: preload an image
        if let Some(p) = std::env::var_os("LITEWA_STICKER_TEST")
            && let Ok(img) = image::open(p)
        {
            sm.load(img);
        }
        sm
    }

    fn blank() -> Self {
        Self {
            src: None,
            mask: vec![],
            ink: RgbaImage::new(S, S),
            zoom: 1.0,
            offset: Vec2::ZERO,
            rotation: 0.0,
            shape: Shape::Free,
            outline: 10.0,
            tolerance: 32.0,
            brush: 24.0,
            pen_color: [255, 59, 48],
            pen_size: 10.0,
            tool: Tool::Move,
            texts: vec![],
            stamps: vec![],
            sel: None,
            dirty: true,
            out: None,
            tex: None,
            font: load_font(),
            status: String::new(),
            undo: vec![],
            redo: vec![],
            drag: None,
            lasso: vec![],
            last_pen: None,
            ai: None,
            ai_started: None,
            stamp_cache: HashMap::new(),
        }
    }

    pub fn load(&mut self, img: image::DynamicImage) {
        let img = if img.width() > 1024 || img.height() > 1024 { img.thumbnail(1024, 1024) } else { img };
        let rgba = img.to_rgba8();
        self.mask = rgba.pixels().map(|p| p.0[3]).collect();
        // fit: the longer side fills the canvas
        self.zoom = S as f32 / rgba.width().max(rgba.height()) as f32;
        self.offset = Vec2::ZERO;
        self.rotation = 0.0;
        self.src = Some(rgba);
        self.ink = RgbaImage::new(S, S);
        self.undo.clear();
        self.redo.clear();
        self.dirty = true;
        self.status.clear();
    }

    pub fn has_image(&self) -> bool {
        self.src.is_some()
    }

    fn push_undo(&mut self) {
        self.undo.push(Snapshot { mask: self.mask.clone(), ink: self.ink.as_raw().clone() });
        if self.undo.len() > 30 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn restore(&mut self, s: Snapshot) -> Snapshot {
        let cur = Snapshot { mask: std::mem::replace(&mut self.mask, s.mask), ink: self.ink.as_raw().clone() };
        if let Some(ink) = RgbaImage::from_raw(S, S, s.ink) {
            self.ink = ink;
        }
        self.dirty = true;
        cur
    }

    fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            let cur = self.restore(s);
            self.redo.push(cur);
        }
    }

    fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            let cur = self.restore(s);
            self.undo.push(cur);
        }
    }

    /// canvas point → source pixel coords (unclamped, float)
    fn to_src_f(&self, cx: f32, cy: f32) -> Option<(f32, f32)> {
        let src = self.src.as_ref()?;
        let (sw, sh) = (src.width() as f32, src.height() as f32);
        let (x, y) = (cx - S as f32 / 2.0 - self.offset.x, cy - S as f32 / 2.0 - self.offset.y);
        let (sn, cs) = self.rotation.sin_cos();
        let (rx, ry) = (x * cs + y * sn, -x * sn + y * cs);
        Some((rx / self.zoom + sw / 2.0, ry / self.zoom + sh / 2.0))
    }

    fn to_src(&self, cx: f32, cy: f32) -> Option<(u32, u32)> {
        let src = self.src.as_ref()?;
        let (u, v) = self.to_src_f(cx, cy)?;
        (u >= 0.0 && v >= 0.0 && u < src.width() as f32 && v < src.height() as f32).then_some((u as u32, v as u32))
    }

    /// Magic eraser: grow a region from the clicked pixel. A pixel joins when it's close to the
    /// clicked colour, or close to the neighbour it was reached from (follows soft gradients like
    /// skies and walls) without drifting too far from the start colour.
    fn magic_erase(&mut self, sx: u32, sy: u32) -> usize {
        let Some(src) = &self.src else { return 0 };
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
        let tol = self.tolerance;
        let mut seen = vec![false; w * h];
        let mut stack = vec![seed];
        seen[seed] = true;
        let mut n = 0;
        while let Some(i) = stack.pop() {
            self.mask[i] = 0;
            n += 1;
            let c = col(i);
            let (x, y) = (i % w, i / w);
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
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
        n
    }

    /// "Plain background": magic-erase from the borders (great for screenshots / product shots).
    pub fn auto_remove_bg(&mut self) {
        let Some((w, h)) = self.src.as_ref().map(|s| (s.width(), s.height())) else { return };
        self.push_undo();
        let step = (w.max(h) / 64).max(1) as usize;
        let mut seeds = vec![];
        for x in (0..w).step_by(step) {
            seeds.push((x, 0));
            seeds.push((x, h - 1));
        }
        for y in (0..h).step_by(step) {
            seeds.push((0, y));
            seeds.push((w - 1, y));
        }
        for (x, y) in seeds {
            if self.mask[(y * w + x) as usize] != 0 {
                self.magic_erase(x, y);
            }
        }
        self.clean_islands();
        self.feather();
        self.dirty = true;
    }

    /// Drop small leftover specks (they'd each get their own white outline).
    fn clean_islands(&mut self) {
        let Some(src) = &self.src else { return };
        let (w, h) = (src.width() as usize, src.height() as usize);
        let mut label = vec![0u32; w * h];
        let mut sizes = vec![0usize];
        let mut stack = vec![];
        for start in 0..w * h {
            if self.mask[start] < 128 || label[start] != 0 {
                continue;
            }
            let id = sizes.len() as u32;
            let mut n = 0;
            label[start] = id;
            stack.push(start);
            while let Some(i) = stack.pop() {
                n += 1;
                let (x, y) = (i % w, i / w);
                let mut go = |j: usize| {
                    if label[j] == 0 && self.mask[j] >= 128 {
                        label[j] = id;
                        stack.push(j);
                    }
                };
                if x > 0 {
                    go(i - 1);
                }
                if x + 1 < w {
                    go(i + 1);
                }
                if y > 0 {
                    go(i - w);
                }
                if y + 1 < h {
                    go(i + w);
                }
            }
            sizes.push(n);
        }
        let biggest = sizes.iter().copied().max().unwrap_or(0);
        let min = (biggest / 40).max(150);
        for i in 0..w * h {
            let l = label[i] as usize;
            if l != 0 && sizes[l] < min {
                self.mask[i] = 0;
            } else if l == 0 && self.mask[i] < 128 && self.mask[i] > 0 {
                // soft edge pixels next to a removed speck stay soft; isolated ones go
                let (x, y) = (i % w, i / w);
                let near = [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)]
                    .into_iter()
                    .flatten()
                    .any(|j| label[j] != 0 && sizes[label[j] as usize] >= min);
                if !near {
                    self.mask[i] = 0;
                }
            }
        }
    }

    /// Soften hard cut edges by one pixel.
    fn feather(&mut self) {
        let Some(src) = &self.src else { return };
        let (w, h) = (src.width() as usize, src.height() as usize);
        let m = self.mask.clone();
        for y in 1..h.saturating_sub(1) {
            for x in 1..w.saturating_sub(1) {
                let i = y * w + x;
                if m[i] == 0 {
                    continue;
                }
                let n = [m[i - 1], m[i + 1], m[i - w], m[i + w]].iter().filter(|&&v| v == 0).count();
                if n > 0 {
                    self.mask[i] = self.mask[i].min((255 - n as u32 * 50).max(60) as u8);
                }
            }
        }
    }

    fn brush_at(&mut self, cx: f32, cy: f32, keep: bool) {
        let Some((sx, sy)) = self.to_src(cx, cy) else { return };
        let Some(src) = &self.src else { return };
        let (w, h) = (src.width() as i32, src.height() as i32);
        let r = (self.brush / self.zoom).max(1.0);
        let ri = r.ceil() as i32;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                let d = ((dx * dx + dy * dy) as f32).sqrt();
                if d > r {
                    continue;
                }
                let (x, y) = (sx as i32 + dx, sy as i32 + dy);
                if x >= 0 && y >= 0 && x < w && y < h {
                    let i = (y * w + x) as usize;
                    // soft brush edge
                    let soft = ((r - d) / (r * 0.25).max(1.0)).clamp(0.0, 1.0);
                    let orig = src.as_raw()[i * 4 + 3];
                    self.mask[i] = if keep {
                        self.mask[i].max((orig as f32 * soft) as u8)
                    } else {
                        (self.mask[i] as f32 * (1.0 - soft)) as u8
                    };
                }
            }
        }
        self.dirty = true;
    }

    /// Keep only what's inside the lasso (canvas-space polygon).
    fn apply_lasso(&mut self) {
        if self.lasso.len() < 3 {
            self.lasso.clear();
            return;
        }
        let Some(src) = &self.src else { return };
        let (w, h) = (src.width() as usize, src.height() as usize);
        let poly: Vec<(f32, f32)> = self.lasso.iter().filter_map(|p| self.to_src_f(p.x, p.y)).collect();
        self.lasso.clear();
        if poly.len() < 3 {
            return;
        }
        self.push_undo();
        // scanline even-odd fill in source space
        let mut inside = vec![false; w * h];
        for y in 0..h {
            let fy = y as f32 + 0.5;
            let mut xs = vec![];
            for k in 0..poly.len() {
                let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
                if (a.1 <= fy) != (b.1 <= fy) {
                    xs.push(a.0 + (fy - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            xs.sort_by(|a, b| a.total_cmp(b));
            for pair in xs.chunks(2) {
                if let [x0, x1] = pair {
                    let (a, b) = (x0.max(0.0).round() as usize, (x1.round().max(0.0) as usize).min(w));
                    for x in a..b {
                        inside[y * w + x] = true;
                    }
                }
            }
        }
        for (m, keep) in self.mask.iter_mut().zip(inside) {
            if !keep {
                *m = 0;
            }
        }
        self.feather();
        self.dirty = true;
    }

    fn pen_line(&mut self, a: egui::Pos2, b: egui::Pos2) {
        let r = self.pen_size / 2.0;
        let steps = ((b - a).length() / (r * 0.4).max(0.5)).ceil().max(1.0) as i32;
        let c = self.pen_color;
        for s in 0..=steps {
            let p = a + (b - a) * (s as f32 / steps as f32);
            let ri = r.ceil() as i32 + 1;
            for dy in -ri..=ri {
                for dx in -ri..=ri {
                    let (x, y) = (p.x as i32 + dx, p.y as i32 + dy);
                    if x < 0 || y < 0 || x >= S as i32 || y >= S as i32 {
                        continue;
                    }
                    let d = ((x as f32 + 0.5 - p.x).powi(2) + (y as f32 + 0.5 - p.y).powi(2)).sqrt();
                    let a = (r + 0.5 - d).clamp(0.0, 1.0);
                    if a > 0.0 {
                        let px = self.ink.get_pixel_mut(x as u32, y as u32);
                        let na = (a * 255.0) as u8;
                        if na > px.0[3] {
                            *px = Rgba([c[0], c[1], c[2], na]);
                        }
                    }
                }
            }
        }
        self.dirty = true;
    }

    /// Zoom/centre so the kept part fills the sticker (like the phone does after a cut-out).
    fn fit_to_subject(&mut self) {
        let Some(src) = &self.src else { return };
        let (w, h) = (src.width() as usize, src.height() as usize);
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for y in 0..h {
            for x in 0..w {
                if self.mask[y * w + x] > 128 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        if x0 > x1 || y0 > y1 {
            return;
        }
        let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        let room = S as f32 - 2.0 * self.outline - 36.0;
        self.zoom = (room / bw.max(bh)).clamp(0.05, 12.0);
        let (cx, cy) = ((x0 + x1) as f32 / 2.0 + 0.5, (y0 + y1) as f32 / 2.0 + 0.5);
        let (rx, ry) = ((cx - w as f32 / 2.0) * self.zoom, (cy - h as f32 / 2.0) * self.zoom);
        let (sn, cs) = self.rotation.sin_cos();
        self.offset = -Vec2::new(rx * cs - ry * sn, rx * sn + ry * cs);
        self.dirty = true;
    }

    /// Start the AI subject cut-out in the background.
    fn start_ai(&mut self, repaint: Arc<dyn Fn() + Send + Sync>) {
        let Some(src) = self.src.clone() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("sticker-ai".into())
            .spawn(move || {
                let r = segment::cutout(&src).map_err(|e| format!("{e:#}"));
                let _ = tx.send(r);
                repaint();
            })
            .ok();
        self.ai = Some(rx);
        self.ai_started = Some(Instant::now());
        self.status = "Finding the subject…".into();
    }

    fn poll_ai(&mut self) {
        let Some(rx) = &self.ai else { return };
        match rx.try_recv() {
            Ok(Ok(prob)) => {
                self.push_undo();
                for (m, p) in self.mask.iter_mut().zip(prob) {
                    *m = (*m).min(p);
                }
                self.clean_islands();
                self.dirty = true;
                self.ai = None;
                self.fit_to_subject();
                let secs = self.ai_started.take().map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                self.status = format!("Subject cut out in {secs:.1}s. Use Erase / Restore to touch up.");
            }
            Ok(Err(e)) => {
                self.ai = None;
                self.status = format!("Cut-out failed: {e}");
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(_) => self.ai = None,
        }
    }

    /// Render the 512×512 result.
    fn compose(&mut self, ctx: Option<&egui::Context>) {
        let mut out = RgbaImage::new(S, S);
        if let Some(src) = &self.src {
            let (sw, sh) = (src.width() as f32, src.height() as f32);
            let srcw = src.width() as usize;
            let raw = src.as_raw();
            let (sn, cs) = self.rotation.sin_cos();
            let inv = 1.0 / self.zoom;
            let outline = if self.shape == Shape::Free { 0.0 } else { self.outline };
            let o = out.as_mut();
            for py in 0..S {
                let fy = py as f32 + 0.5;
                for px in 0..S {
                    let fx = px as f32 + 0.5;
                    let shape_a = match self.shape {
                        Shape::Free | Shape::Square => 1.0,
                        Shape::Circle => {
                            let d = ((fx - 256.0).powi(2) + (fy - 256.0).powi(2)).sqrt();
                            (256.0 - outline - d).clamp(0.0, 1.0)
                        }
                        Shape::Rounded => {
                            let r = 90.0;
                            let (qx, qy) = ((fx - 256.0).abs() - (256.0 - outline - r), (fy - 256.0).abs() - (256.0 - outline - r));
                            let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
                            (-d).clamp(0.0, 1.0)
                        }
                    };
                    if shape_a <= 0.0 {
                        continue;
                    }
                    let (x, y) = (fx - 256.0 - self.offset.x, fy - 256.0 - self.offset.y);
                    let (rx, ry) = (x * cs + y * sn, -x * sn + y * cs);
                    let (u, v) = (rx * inv + sw / 2.0 - 0.5, ry * inv + sh / 2.0 - 0.5);
                    if u < 0.0 || v < 0.0 || u >= sw - 1.0 || v >= sh - 1.0 {
                        continue;
                    }
                    // bilinear sample with premultiplied mask
                    let (x0, y0) = (u as usize, v as usize);
                    let (tx, ty) = (u - x0 as f32, v - y0 as f32);
                    let mut acc = [0f32; 4];
                    for (dx, dy, wgt) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
                        let i = (y0 + dy) * srcw + x0 + dx;
                        let a = raw[i * 4 + 3] as f32 * self.mask[i] as f32 * (1.0 / 65025.0) * wgt;
                        acc[0] += raw[i * 4] as f32 * a;
                        acc[1] += raw[i * 4 + 1] as f32 * a;
                        acc[2] += raw[i * 4 + 2] as f32 * a;
                        acc[3] += a;
                    }
                    let a = acc[3] * shape_a;
                    if a > 0.004 {
                        let k = 1.0 / acc[3];
                        let j = ((py * S + px) * 4) as usize;
                        o[j] = (acc[0] * k) as u8;
                        o[j + 1] = (acc[1] * k) as u8;
                        o[j + 2] = (acc[2] * k) as u8;
                        o[j + 3] = (a * 255.0) as u8;
                    }
                }
            }
            // pen strokes sit on the picture (inside the outline)
            image::imageops::overlay(&mut out, &self.ink, 0, 0);
            // white sticker outline around everything visible
            if self.outline >= 1.0 {
                out = add_outline(&out, self.outline);
            }
        }
        // emoji stamps (decoded + scaled once per emoji/size)
        for st in &self.stamps {
            let sz = st.size.max(8.0) as u32;
            let key = (st.emoji.clone(), sz);
            if !self.stamp_cache.contains_key(&key)
                && let Some(png) = picker::twemoji(&st.emoji)
                && let Ok(img) = image::load_from_memory(png)
            {
                if self.stamp_cache.len() > 64 {
                    self.stamp_cache.clear();
                }
                self.stamp_cache.insert(key.clone(), img.resize_exact(sz, sz, image::imageops::FilterType::Triangle).to_rgba8());
            }
            if let Some(e) = self.stamp_cache.get(&key) {
                image::imageops::overlay(&mut out, e, (st.pos.x - sz as f32 / 2.0) as i64, (st.pos.y - sz as f32 / 2.0) as i64);
            }
        }
        // captions (each rendered with a black outline)
        if let Some(font) = &self.font {
            for t in self.texts.iter_mut() {
                if !t.text.trim().is_empty() {
                    t.bounds = draw_text(&mut out, font, t.text.trim(), t.size, t.color, t.pos);
                }
            }
        }
        if let Some(ctx) = ctx {
            let ci = egui::ColorImage::from_rgba_unmultiplied([S as usize, S as usize], out.as_raw());
            match &mut self.tex {
                Some(t) => t.set(ci, TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture("sticker_maker", ci, TextureOptions::LINEAR)),
            }
        }
        self.out = Some(out);
        self.dirty = false;
    }

    /// Encode as WebP under WhatsApp's 100 KB static-sticker limit.
    pub fn export(&mut self, dir: &std::path::Path) -> anyhow::Result<PathBuf> {
        let out = self.out.as_ref().ok_or_else(|| anyhow::anyhow!("nothing to export"))?;
        let mut q = 90.0;
        let bytes = loop {
            let mem = webp::Encoder::from_rgba(out.as_raw(), S, S).encode(q);
            if mem.len() <= 100 * 1024 || q <= 20.0 {
                break mem.to_vec();
            }
            q -= 10.0;
        };
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("made-{}.webp", chrono::Utc::now().timestamp_millis()));
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    fn hit(&self, p: Vec2) -> Option<Sel> {
        if let Some(i) = self.texts.iter().rposition(|t| t.bounds.expand(8.0).contains(p.to_pos2())) {
            return Some(Sel::Text(i));
        }
        self.stamps.iter().rposition(|s| (s.pos - p).length() < s.size / 2.0).map(Sel::Stamp)
    }
}

fn load_font() -> Option<FontArc> {
    let candidates: &[&str] = if cfg!(windows) {
        &["C:\\Windows\\Fonts\\impact.ttf", "C:\\Windows\\Fonts\\arialbd.ttf", "C:\\Windows\\Fonts\\segoeuib.ttf"]
    } else {
        &["/usr/share/fonts/TTF/DejaVuSans-Bold.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"]
    };
    for p in candidates {
        if let Ok(b) = std::fs::read(p)
            && let Ok(f) = FontArc::try_from_vec(b)
        {
            return Some(f);
        }
    }
    FontArc::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).ok()
}

/// Two-pass chamfer (3-4) distance to the nearest "on" pixel, in pixels. O(n).
fn distance_field(on: &[bool], w: usize, h: usize) -> Vec<f32> {
    const INF: f32 = 1e9;
    let mut d: Vec<f32> = on.iter().map(|&b| if b { 0.0 } else { INF }).collect();
    let (a, b) = (1.0f32, std::f32::consts::SQRT_2);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut v = d[i];
            if x > 0 {
                v = v.min(d[i - 1] + a);
            }
            if y > 0 {
                v = v.min(d[i - w] + a);
                if x > 0 {
                    v = v.min(d[i - w - 1] + b);
                }
                if x + 1 < w {
                    v = v.min(d[i - w + 1] + b);
                }
            }
            d[i] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut v = d[i];
            if x + 1 < w {
                v = v.min(d[i + 1] + a);
            }
            if y + 1 < h {
                v = v.min(d[i + w] + a);
                if x + 1 < w {
                    v = v.min(d[i + w + 1] + b);
                }
                if x > 0 {
                    v = v.min(d[i + w - 1] + b);
                }
            }
            d[i] = v;
        }
    }
    d
}

/// White border of radius `r` around everything with alpha, under the picture.
fn add_outline(img: &RgbaImage, r: f32) -> RgbaImage {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let on: Vec<bool> = img.pixels().map(|p| p.0[3] >= 128).collect();
    let d = distance_field(&on, w, h);
    let mut out = RgbaImage::new(w as u32, h as u32);
    for (i, p) in out.pixels_mut().enumerate() {
        let a = (r + 0.5 - d[i]).clamp(0.0, 1.0);
        if a > 0.0 {
            *p = Rgba([255, 255, 255, (a * 255.0) as u8]);
        }
    }
    image::imageops::overlay(&mut out, img, 0, 0);
    out
}

/// Draws `text` centred at `center` (shrunk to fit), with a black stroke. Returns its bounds.
fn draw_text(img: &mut RgbaImage, font: &FontArc, text: &str, size: f32, col: [u8; 3], center: Vec2) -> egui::Rect {
    let mut scale = PxScale::from(size);
    let sf = font.as_scaled(scale);
    let mut width: f32 = text.chars().map(|c| sf.h_advance(font.glyph_id(c))).sum();
    if width > 490.0 {
        let k = 490.0 / width;
        scale = PxScale::from(size * k);
        width *= k;
    }
    let sf = font.as_scaled(scale);
    let height = sf.ascent() - sf.descent();
    let x0 = center.x - width / 2.0;
    let baseline = center.y + height / 2.0 + sf.descent();
    let stroke = (scale.y / 11.0).max(2.0);
    let pad = stroke.ceil() as i32 + 2;
    // local coverage buffer around the text only
    let bx0 = (x0 as i32 - pad).max(0);
    let by0 = ((center.y - height / 2.0) as i32 - pad).max(0);
    let bx1 = ((x0 + width) as i32 + pad).min(S as i32);
    let by1 = ((center.y + height / 2.0) as i32 + pad).min(S as i32);
    let (bw, bh) = ((bx1 - bx0).max(1) as usize, (by1 - by0).max(1) as usize);
    let mut cov = vec![0f32; bw * bh];
    let mut x = x0;
    for c in text.chars() {
        let gid = font.glyph_id(c);
        let g = gid.with_scale_and_position(scale, ab_glyph::point(x, baseline));
        x += sf.h_advance(gid);
        if let Some(og) = font.outline_glyph(g) {
            let b = og.px_bounds();
            og.draw(|gx, gy, v| {
                let (px, py) = (b.min.x as i32 + gx as i32 - bx0, b.min.y as i32 + gy as i32 - by0);
                if px >= 0 && py >= 0 && (px as usize) < bw && (py as usize) < bh {
                    let i = py as usize * bw + px as usize;
                    cov[i] = cov[i].max(v);
                }
            });
        }
    }
    let on: Vec<bool> = cov.iter().map(|&v| v >= 0.5).collect();
    let d = distance_field(&on, bw, bh);
    let blend = |p: &mut Rgba<u8>, c: [u8; 3], a: f32| {
        let pa = p.0[3] as f32 / 255.0;
        let na = a + pa * (1.0 - a);
        for i in 0..3 {
            p.0[i] = ((c[i] as f32 * a + p.0[i] as f32 * pa * (1.0 - a)) / na.max(1e-4)) as u8;
        }
        p.0[3] = (na * 255.0) as u8;
    };
    for yy in 0..bh {
        for xx in 0..bw {
            let i = yy * bw + xx;
            let s = (stroke + 0.5 - d[i]).clamp(0.0, 1.0).max(cov[i]);
            let f = cov[i];
            if s <= 0.0 {
                continue;
            }
            let p = img.get_pixel_mut((bx0 + xx as i32) as u32, (by0 + yy as i32) as u32);
            blend(p, [0, 0, 0], s);
            blend(p, col, f);
        }
    }
    egui::Rect::from_min_max(egui::pos2(bx0 as f32, by0 as f32), egui::pos2(bx1 as f32, by1 as f32))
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

const STAMPS: [&str; 24] = [
    "😂", "🔥", "💀", "❤️", "👍", "😭", "😎", "🥺", "✨", "💯", "🤡", "😡", "🙏", "👀", "🎉", "⭐", "😍", "🤣", "😱", "🥳", "👑", "💔", "🤝", "😈",
];
const PALETTE: [[u8; 3]; 10] = [
    [255, 255, 255], [0, 0, 0], [255, 59, 48], [255, 149, 0], [255, 204, 0], [52, 199, 89], [0, 199, 190], [0, 122, 255], [175, 82, 222], [255, 45, 85],
];

impl App {
    pub(super) fn sticker_maker_ui(&mut self, ctx: &egui::Context) {
        let Some(mut sm) = self.sticker_maker.take() else { return };
        sm.poll_ai();
        let mut open = true;
        let mut send = false;
        let mut save_only = false;
        if sm.dirty && sm.has_image() {
            sm.compose(Some(ctx));
        }
        if sm.ai.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        // keyboard: undo/redo/delete selection
        let (undo, redo, del) = ctx.input(|i| {
            let z = i.key_pressed(Key::Z) && i.modifiers.command;
            (z && !i.modifiers.shift, (z && i.modifiers.shift) || (i.key_pressed(Key::Y) && i.modifiers.command), i.key_pressed(Key::Delete))
        });
        if undo {
            sm.undo();
        }
        if redo {
            sm.redo();
        }
        if del && !ctx.egui_wants_keyboard_input() {
            match sm.sel.take() {
                Some(Sel::Text(i)) if i < sm.texts.len() => {
                    sm.texts.remove(i);
                    sm.dirty = true;
                }
                Some(Sel::Stamp(i)) if i < sm.stamps.len() => {
                    sm.stamps.remove(i);
                    sm.dirty = true;
                }
                _ => {}
            }
        }
        let repaint = self.repaint_fn();
        let mut ai_go = false;
        egui::Window::new(RichText::new(format!("{}  Sticker maker", icons::STICKER)).font(bold(16.0)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    // ── tool rail ──
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        let tools: [(Tool, &str, &str); 6] = [
                            (Tool::Move, icons::HAND_GRABBING, "Move · drag to move, scroll to zoom"),
                            (Tool::MagicErase, icons::MAGIC_WAND, "Magic eraser · click a colour to remove it"),
                            (Tool::Lasso, icons::LASSO, "Lasso · draw around what you want to keep"),
                            (Tool::Erase, icons::ERASER, "Eraser brush"),
                            (Tool::Restore, icons::PAINT_BRUSH, "Restore brush · paint parts back"),
                            (Tool::Pen, icons::PEN, "Pen · draw on the sticker"),
                        ];
                        for (t, g, tip) in tools {
                            if tool_btn(ui, g, tip, sm.tool == t).clicked() {
                                sm.tool = t;
                                sm.lasso.clear();
                            }
                        }
                        ui.add_space(8.0);
                        let busy = sm.ai.is_some();
                        if tool_btn(ui, icons::SPARKLE, "Cut out the subject automatically (AI)", busy).clicked() && sm.has_image() && !busy {
                            ai_go = true;
                        }
                        if tool_btn(ui, icons::TEXT_T, "Add text", false).clicked() {
                            let n = sm.texts.len();
                            let y = if n % 2 == 0 { 60.0 } else { 452.0 };
                            sm.texts.push(TextItem { text: if n == 0 { "TOP TEXT".into() } else { "TEXT".into() }, pos: Vec2::new(256.0, y), size: 72.0, color: [255, 255, 255], bounds: egui::Rect::NOTHING });
                            sm.sel = Some(Sel::Text(n));
                            sm.dirty = true;
                        }
                        ui.add_space(8.0);
                        if tool_btn(ui, icons::ARROW_COUNTER_CLOCKWISE, "Undo (Ctrl+Z)", false).clicked() {
                            sm.undo();
                        }
                        if tool_btn(ui, icons::ARROW_CLOCKWISE, "Redo (Ctrl+Y)", false).clicked() {
                            sm.redo();
                        }
                    });
                    ui.add_space(6.0);
                    // ── canvas ──
                    ui.vertical(|ui| {
                        let side = 500.0;
                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
                        let p = ui.painter().with_clip_rect(rect);
                        // checkerboard = transparency
                        p.rect_filled(rect, 12.0, Color32::from_gray(60));
                        let cell = 20.0;
                        for iy in 0..25 {
                            for ix in 0..25 {
                                if (ix + iy) % 2 == 0 {
                                    let r = egui::Rect::from_min_size(rect.min + Vec2::new(ix as f32 * cell, iy as f32 * cell), Vec2::splat(cell));
                                    p.rect_filled(r, 0.0, Color32::from_gray(80));
                                }
                            }
                        }
                        let k = S as f32 / rect.width();
                        let to_canvas = |q: egui::Pos2| Vec2::new((q.x - rect.left()) * k, (q.y - rect.top()) * k);
                        let to_screen = |v: Vec2| rect.min + v / k;
                        if let Some(t) = &sm.tex {
                            egui::Image::new(t).paint_at(ui, rect);
                        }
                        if !sm.has_image() {
                            paint_icon(&p, rect.center() - Vec2::new(0.0, 30.0), icons::IMAGES, 54.0, Color32::from_gray(200), false);
                            p.text(rect.center() + Vec2::new(0.0, 20.0), Align2::CENTER_CENTER, "Drop a photo here", bold(18.0), Color32::WHITE);
                            p.text(rect.center() + Vec2::new(0.0, 46.0), Align2::CENTER_CENTER, "or use Open / Paste below", FontId::proportional(14.0), Color32::from_gray(210));
                        }
                        if sm.ai.is_some() {
                            // scanning shimmer while the AI runs
                            let t = (ui.input(|i| i.time) as f32 * 0.8).fract();
                            let y = rect.top() + rect.height() * t;
                            p.rect_filled(rect, 0.0, Color32::from_black_alpha(80));
                            p.add(gradient_shape(ui.ctx(), egui::Rect::from_min_max(egui::pos2(rect.left(), y - 60.0), egui::pos2(rect.right(), y)), CornerRadius::ZERO, Color32::TRANSPARENT, ACCENT().gamma_multiply(0.5)));
                            p.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], Stroke::new(2.0, ACCENT()));
                            p.text(rect.center(), Align2::CENTER_CENTER, "Finding the subject…", bold(18.0), Color32::WHITE);
                        }
                        if sm.has_image() && sm.ai.is_none() {
                            // selection box for text / emoji
                            match sm.sel {
                                Some(Sel::Text(i)) if i < sm.texts.len() => {
                                    let b = sm.texts[i].bounds;
                                    if b.is_positive() {
                                        let r = egui::Rect::from_min_max(to_screen(b.min.to_vec2()), to_screen(b.max.to_vec2()));
                                        p.rect_stroke(r.expand(3.0), 6.0, Stroke::new(1.5, ACCENT()), egui::StrokeKind::Outside);
                                    }
                                }
                                Some(Sel::Stamp(i)) if i < sm.stamps.len() => {
                                    let s = &sm.stamps[i];
                                    let r = egui::Rect::from_center_size(to_screen(s.pos), Vec2::splat(s.size / k));
                                    p.rect_stroke(r.expand(3.0), 6.0, Stroke::new(1.5, ACCENT()), egui::StrokeKind::Outside);
                                }
                                _ => {}
                            }
                            if resp.drag_started()
                                && let Some(q) = resp.interact_pointer_pos()
                            {
                                let c = to_canvas(q);
                                sm.drag = sm.hit(c);
                                if sm.drag.is_some() {
                                    sm.sel = sm.drag;
                                } else {
                                    match sm.tool {
                                        Tool::Erase | Tool::Restore | Tool::Pen => sm.push_undo(),
                                        Tool::Lasso => sm.lasso = vec![c.to_pos2()],
                                        _ => {}
                                    }
                                    sm.last_pen = Some(c.to_pos2());
                                }
                            }
                            if resp.dragged()
                                && let Some(q) = resp.interact_pointer_pos()
                            {
                                let d = resp.drag_delta() * k;
                                let c = to_canvas(q);
                                match sm.drag {
                                    Some(Sel::Text(i)) if i < sm.texts.len() => {
                                        sm.texts[i].pos += d;
                                        sm.dirty = true;
                                    }
                                    Some(Sel::Stamp(i)) if i < sm.stamps.len() => {
                                        sm.stamps[i].pos += d;
                                        sm.dirty = true;
                                    }
                                    _ => match sm.tool {
                                        Tool::Move | Tool::MagicErase => {
                                            sm.offset += d;
                                            sm.dirty = true;
                                        }
                                        Tool::Erase => sm.brush_at(c.x, c.y, false),
                                        Tool::Restore => sm.brush_at(c.x, c.y, true),
                                        Tool::Pen => {
                                            let a = sm.last_pen.unwrap_or(c.to_pos2());
                                            sm.pen_line(a, c.to_pos2());
                                            sm.last_pen = Some(c.to_pos2());
                                        }
                                        Tool::Lasso => {
                                            if sm.lasso.last().is_none_or(|l| (*l - c.to_pos2()).length() > 3.0) {
                                                sm.lasso.push(c.to_pos2());
                                            }
                                        }
                                    },
                                }
                            }
                            if resp.drag_stopped() {
                                if sm.drag.is_none() && sm.tool == Tool::Lasso {
                                    sm.apply_lasso();
                                }
                                sm.drag = None;
                                sm.last_pen = None;
                            }
                            if resp.clicked()
                                && let Some(q) = resp.interact_pointer_pos()
                            {
                                let c = to_canvas(q);
                                if let Some(h) = sm.hit(c) {
                                    sm.sel = Some(h);
                                } else {
                                    sm.sel = None;
                                    match sm.tool {
                                        Tool::MagicErase => {
                                            if let Some((sx, sy)) = sm.to_src(c.x, c.y) {
                                                sm.push_undo();
                                                let n = sm.magic_erase(sx, sy);
                                                sm.clean_islands();
                                                sm.feather();
                                                sm.dirty = true;
                                                sm.status = format!("Removed {n} pixels. Not enough? Raise the tolerance and click again.");
                                            }
                                        }
                                        Tool::Pen => {
                                            sm.push_undo();
                                            sm.pen_line(c.to_pos2(), c.to_pos2());
                                        }
                                        Tool::Erase | Tool::Restore => {
                                            sm.push_undo();
                                            sm.brush_at(c.x, c.y, sm.tool == Tool::Restore);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            // lasso path
                            if sm.lasso.len() > 1 {
                                let pts: Vec<egui::Pos2> = sm.lasso.iter().map(|q| to_screen(q.to_vec2())).collect();
                                p.add(egui::Shape::line(pts.clone(), Stroke::new(3.5, Color32::from_black_alpha(160))));
                                p.add(egui::Shape::dashed_line(&pts, Stroke::new(2.0, Color32::WHITE), 6.0, 4.0));
                            }
                            if resp.hovered() {
                                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                                if scroll != 0.0 {
                                    match sm.sel {
                                        Some(Sel::Text(i)) if i < sm.texts.len() => sm.texts[i].size = (sm.texts[i].size * (1.0 + scroll * 0.002)).clamp(16.0, 200.0),
                                        Some(Sel::Stamp(i)) if i < sm.stamps.len() => sm.stamps[i].size = (sm.stamps[i].size * (1.0 + scroll * 0.002)).clamp(24.0, 400.0),
                                        _ => sm.zoom = (sm.zoom * (1.0 + scroll * 0.0015)).clamp(0.05, 12.0),
                                    }
                                    sm.dirty = true;
                                }
                                if let Some(h) = resp.hover_pos() {
                                    match sm.tool {
                                        Tool::Erase | Tool::Restore => {
                                            p.circle_stroke(h, sm.brush / k, Stroke::new(2.5, Color32::from_black_alpha(140)));
                                            p.circle_stroke(h, sm.brush / k, Stroke::new(1.2, Color32::WHITE));
                                        }
                                        Tool::Pen => {
                                            let c = sm.pen_color;
                                            p.circle_filled(h, sm.pen_size / k / 2.0, Color32::from_rgb(c[0], c[1], c[2]));
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button(format!("{}  Open", icons::FILE)).clicked()
                                && let Some(path) = rfd::FileDialog::new().add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif", "bmp"]).pick_file()
                            {
                                match image::open(&path) {
                                    Ok(img) => sm.load(img),
                                    Err(e) => sm.status = format!("Can't open: {e}"),
                                }
                            }
                            if ui.button(format!("{}  Paste", icons::COPY)).clicked() {
                                match paste_image().and_then(|p| image::open(p).ok()) {
                                    Some(img) => sm.load(img),
                                    None => sm.status = "No image on the clipboard".into(),
                                }
                            }
                            if ui.add_enabled(sm.has_image(), egui::Button::new(format!("{}  Plain background", icons::SELECTION_BACKGROUND))).on_hover_text("Removes a plain / single-colour background").clicked() {
                                sm.auto_remove_bg();
                            }
                        });
                        if !sm.status.is_empty() {
                            ui.label(RichText::new(&sm.status).size(12.5).color(MUTED()));
                        }
                    });
                    ui.add_space(8.0);
                    // ── properties ──
                    ui.vertical(|ui| {
                        ui.set_width(300.0);
                        ui.spacing_mut().slider_width = 170.0;
                        egui::ScrollArea::vertical().id_salt("sticker_maker_1146").max_height(470.0).show(ui, |ui| {
                            // tool options
                            match sm.tool {
                                Tool::MagicErase => {
                                    prop_title(ui, "Magic eraser");
                                    ui.label(RichText::new("Click the background to remove it. Raise the tolerance to remove more.").size(12.5).color(MUTED()));
                                    ui.add(egui::Slider::new(&mut sm.tolerance, 5.0..=120.0).text("tolerance"));
                                }
                                Tool::Erase | Tool::Restore => {
                                    prop_title(ui, if sm.tool == Tool::Erase { "Eraser" } else { "Restore" });
                                    ui.add(egui::Slider::new(&mut sm.brush, 4.0..=100.0).text("brush size"));
                                }
                                Tool::Pen => {
                                    prop_title(ui, "Pen");
                                    ui.add(egui::Slider::new(&mut sm.pen_size, 2.0..=40.0).text("size"));
                                    if let Some(c) = palette(ui, sm.pen_color) {
                                        sm.pen_color = c;
                                    }
                                }
                                Tool::Lasso => {
                                    prop_title(ui, "Lasso");
                                    ui.label(RichText::new("Draw around the part you want to keep. Everything outside is removed.").size(12.5).color(MUTED()));
                                }
                                Tool::Move => {
                                    prop_title(ui, "Position");
                                    if ui.add(egui::Slider::new(&mut sm.zoom, 0.05..=6.0).logarithmic(true).text("zoom")).changed() {
                                        sm.dirty = true;
                                    }
                                    let mut deg = sm.rotation.to_degrees();
                                    if ui.add(egui::Slider::new(&mut deg, -180.0..=180.0).text("rotate °")).changed() {
                                        sm.rotation = deg.to_radians();
                                        sm.dirty = true;
                                    }
                                }
                            }
                            // selected text / emoji
                            match sm.sel {
                                Some(Sel::Text(i)) if i < sm.texts.len() => {
                                    prop_title(ui, "Text");
                                    let t = &mut sm.texts[i];
                                    let mut ch = ui.add(egui::TextEdit::singleline(&mut t.text).desired_width(280.0)).changed();
                                    ch |= ui.add(egui::Slider::new(&mut t.size, 16.0..=200.0).text("size")).changed();
                                    if let Some(c) = palette(ui, t.color) {
                                        t.color = c;
                                        ch = true;
                                    }
                                    if ui.button(format!("{}  Delete text", icons::TRASH)).clicked() {
                                        sm.texts.remove(i);
                                        sm.sel = None;
                                        ch = true;
                                    }
                                    if ch {
                                        sm.dirty = true;
                                    }
                                }
                                Some(Sel::Stamp(i)) if i < sm.stamps.len() => {
                                    prop_title(ui, "Emoji");
                                    let mut ch = ui.add(egui::Slider::new(&mut sm.stamps[i].size, 24.0..=400.0).text("size")).changed();
                                    if ui.button(format!("{}  Delete emoji", icons::TRASH)).clicked() {
                                        sm.stamps.remove(i);
                                        sm.sel = None;
                                        ch = true;
                                    }
                                    if ch {
                                        sm.dirty = true;
                                    }
                                }
                                _ => {}
                            }
                            prop_title(ui, "Shape");
                            ui.horizontal_wrapped(|ui| {
                                for (s, l) in [(Shape::Free, "Cut-out"), (Shape::Square, "Square"), (Shape::Rounded, "Rounded"), (Shape::Circle, "Circle")] {
                                    if chip(ui, l, sm.shape == s).clicked() {
                                        sm.shape = s;
                                        sm.dirty = true;
                                    }
                                }
                            });
                            if ui.add(egui::Slider::new(&mut sm.outline, 0.0..=28.0).text("white outline")).changed() {
                                sm.dirty = true;
                            }
                            prop_title(ui, "Emoji");
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                                for e in STAMPS {
                                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
                                    if resp.hovered() {
                                        ui.painter().rect_filled(r, 8.0, SELECTED());
                                    }
                                    if let Some(t) = picker::twemoji(e).and_then(|png| self.texture(ctx, &format!("em:{e}"), 72, || Some(png.to_vec()))) {
                                        egui::Image::new(&t).paint_at(ui, r.shrink(4.0));
                                    }
                                    if resp.clicked() {
                                        let n = sm.stamps.len() as f32;
                                        sm.stamps.push(Stamp { emoji: e.to_string(), pos: Vec2::new(390.0 - (n * 22.0) % 200.0, 130.0 + (n * 22.0) % 200.0), size: 120.0 });
                                        sm.sel = Some(Sel::Stamp(sm.stamps.len() - 1));
                                        sm.dirty = true;
                                    }
                                }
                            });
                        });
                        ui.add_space(10.0);
                        let can_send = sm.has_image() && self.open.is_some() && sm.ai.is_none();
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(300.0, 44.0), if can_send { Sense::click() } else { Sense::hover() });
                        let a = if can_send { 1.0 } else { 0.4 };
                        ui.painter().rect_filled(r, 22.0, ACCENT().gamma_multiply(a));
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{}  Send sticker", icons::PAPER_PLANE_RIGHT), bold(16.0), Color32::WHITE);
                        if resp.clicked() {
                            send = true;
                        }
                        ui.add_space(4.0);
                        if ui.add_enabled(sm.has_image(), egui::Button::new("Save to my stickers").min_size(Vec2::new(300.0, 34.0))).clicked() {
                            save_only = true;
                        }
                    });
                });
            });
        if ai_go {
            sm.start_ai(repaint);
        }
        // drop an image onto the window to load it
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())).filter(|p| !p.as_os_str().is_empty())
            && let Ok(img) = image::open(&p)
        {
            sm.load(img);
        }
        if send || save_only {
            sm.sel = None;
            sm.compose(Some(ctx));
            let dir = dirs::data_dir().unwrap_or_default().join("LiteWA").join("media").join("stickers-made");
            match sm.export(&dir) {
                Ok(path) => {
                    let chat = if send { self.open.clone() } else { None };
                    let _ = self.cmd.send(Cmd::SendNewSticker { chat, path });
                    self.toast(if send { "Sticker sent".into() } else { "Saved to your stickers".into() });
                    let c = ACCENT();
                    let at = ctx.content_rect().center();
                    let _ = (at, c);
                    open = false;
                }
                Err(e) => sm.status = format!("Export failed: {e}"),
            }
        }
        if open {
            self.sticker_maker = Some(sm);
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

fn palette(ui: &mut egui::Ui, cur: [u8; 3]) -> Option<[u8; 3]> {
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(4.0);
        for c in PALETTE {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
            let col = Color32::from_rgb(c[0], c[1], c[2]);
            ui.painter().circle_filled(r.center(), 10.0, col);
            ui.painter().circle_stroke(r.center(), 10.0, Stroke::new(1.0, Color32::from_gray(120)));
            if c == cur {
                ui.painter().circle_stroke(r.center(), 12.5, Stroke::new(2.0, ACCENT()));
            }
            if resp.clicked() {
                out = Some(c);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_image() -> RgbaImage {
        // red circle on a white background with a slight vertical gradient (like a photo)
        let mut img = RgbaImage::new(300, 200);
        for y in 0..200 {
            for x in 0..300 {
                let g = 255 - (y / 8) as u8;
                let p = if (x as f32 - 150.0).powi(2) + (y as f32 - 100.0).powi(2) < 60.0f32.powi(2) { [220, 30, 30, 255] } else { [g, g, g, 255] };
                img.put_pixel(x, y, Rgba(p));
            }
        }
        img
    }

    #[test]
    fn make_sticker_end_to_end() {
        let mut sm = StickerMaker::new();
        sm.load(image::DynamicImage::ImageRgba8(test_image()));
        sm.auto_remove_bg();
        sm.texts.push(TextItem { text: "LiteWA".into(), pos: Vec2::new(256.0, 60.0), size: 72.0, color: [255, 255, 255], bounds: egui::Rect::NOTHING });
        sm.stamps.push(Stamp { emoji: "🔥".into(), pos: Vec2::new(400.0, 400.0), size: 100.0 });
        let t = Instant::now();
        sm.compose(None);
        eprintln!("compose took {:?}", t.elapsed());
        let t = Instant::now();
        sm.compose(None);
        eprintln!("compose again took {:?}", t.elapsed());
        let out = sm.out.as_ref().unwrap();
        assert_eq!(out.get_pixel(5, 500).0[3], 0);
        let c = out.get_pixel(256, 256).0;
        assert!(c[0] > 180 && c[1] < 80 && c[3] == 255, "{c:?}");
        assert!(sm.texts[0].bounds.is_positive());
        let dir = std::env::temp_dir().join("litewa-sticker-test");
        let path = sm.export(&dir).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() <= 100 * 1024, "{} bytes", bytes.len());
        assert_eq!(&bytes[8..12], b"WEBP");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn magic_eraser_follows_gradient() {
        let mut sm = StickerMaker::new();
        sm.load(image::DynamicImage::ImageRgba8(test_image()));
        let n = sm.magic_erase(2, 2);
        // whole gradient background goes, the red circle stays
        let w = 300;
        assert!(n > 300 * 200 - 12000, "only {n}");
        assert_eq!(sm.mask[100 * w + 150], 255);
        assert_eq!(sm.mask[199 * w + 299], 0);
    }

    #[test]
    fn lasso_keeps_inside() {
        let mut sm = StickerMaker::new();
        sm.load(image::DynamicImage::ImageRgba8(test_image()));
        // canvas square around the middle
        sm.lasso = vec![egui::pos2(200.0, 200.0), egui::pos2(312.0, 200.0), egui::pos2(312.0, 312.0), egui::pos2(200.0, 312.0)];
        sm.apply_lasso();
        let w = 300;
        assert!(sm.mask[100 * w + 150] > 0);
        assert_eq!(sm.mask[5 * w + 5], 0);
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
