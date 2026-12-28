//! Things laid on a picture: text, emoji, stickers, shapes, pen strokes, blurred parts. The photo
//! editor and the sticker maker share them.
//!
//! On screen every layer is one textured quad, so moving, turning and scaling cost nothing at any
//! refresh rate; it's only drawn anew when its content changes. Saving puts the same pictures
//! together at full size.

use super::*;
use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};

pub(crate) type Rgb = [u8; 3];

pub(crate) const PALETTE: [Rgb; 12] = [
    [255, 255, 255], [0, 0, 0], [142, 142, 147], [255, 59, 48], [255, 149, 0], [255, 204, 0], [52, 199, 89], [0, 199, 190], [0, 122, 255], [88, 86, 214], [175, 82, 222], [255, 45, 85],
];

// ───────────── geometry ─────────────

/// Turns, scales, flips and moves points.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Xf {
    m: [f32; 4],
    t: Vec2,
}

impl Xf {
    pub const ONE: Xf = Xf { m: [1.0, 0.0, 0.0, 1.0], t: Vec2::ZERO };

    pub fn shift(t: Vec2) -> Self {
        Xf { t, ..Self::ONE }
    }
    pub fn turn(a: f32) -> Self {
        let (s, c) = a.sin_cos();
        Xf { m: [c, -s, s, c], t: Vec2::ZERO }
    }
    pub fn scale(x: f32, y: f32) -> Self {
        Xf { m: [x, 0.0, 0.0, y], t: Vec2::ZERO }
    }
    /// first this, then `n`
    pub fn then(self, n: Xf) -> Self {
        let (a, b) = (self.m, n.m);
        Xf {
            m: [b[0] * a[0] + b[1] * a[2], b[0] * a[1] + b[1] * a[3], b[2] * a[0] + b[3] * a[2], b[2] * a[1] + b[3] * a[3]],
            t: n.apply(self.t),
        }
    }
    pub fn apply(&self, p: Vec2) -> Vec2 {
        Vec2::new(self.m[0] * p.x + self.m[1] * p.y, self.m[2] * p.x + self.m[3] * p.y) + self.t
    }
    pub fn pos(&self, p: Vec2) -> egui::Pos2 {
        self.apply(p).to_pos2()
    }
    fn det(&self) -> f32 {
        self.m[0] * self.m[3] - self.m[1] * self.m[2]
    }
    /// how much bigger things get
    pub fn size(&self) -> f32 {
        self.det().abs().sqrt()
    }
    pub fn mirrored(&self) -> bool {
        self.det() < 0.0
    }
    pub fn back(&self) -> Self {
        let d = self.det();
        let d = if d.abs() < 1e-9 { 1e-9 } else { d };
        let m = [self.m[3] / d, -self.m[1] / d, -self.m[2] / d, self.m[0] / d];
        let r = Xf { m, t: Vec2::ZERO };
        Xf { m, t: -r.apply(self.t) }
    }
}

// ───────────── motion (moving stickers) ─────────────

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Motion {
    Still,
    Shake,
    Swing,
    Bounce,
    Pulse,
    Heartbeat,
    Float,
    Jelly,
    Spin,
    Flip,
}

pub(crate) const MOTIONS: [(Motion, &str); 10] = [
    (Motion::Still, "Still"),
    (Motion::Shake, "Shake"),
    (Motion::Swing, "Swing"),
    (Motion::Bounce, "Bounce"),
    (Motion::Pulse, "Pulse"),
    (Motion::Heartbeat, "Heartbeat"),
    (Motion::Float, "Float"),
    (Motion::Jelly, "Jelly"),
    (Motion::Spin, "Spin"),
    (Motion::Flip, "Flip"),
];

impl Motion {
    /// Where something `side` big is at `t` (0..1, the end meets the start), around its middle.
    pub fn at(self, t: f32, k: f32, side: f32) -> Xf {
        use std::f32::consts::{PI, TAU};
        let w = t * TAU;
        match self {
            Motion::Still => Xf::ONE,
            Motion::Shake => Xf::turn((w * 4.0).sin() * 0.09 * k).then(Xf::shift(Vec2::new((w * 5.0).sin(), (w * 3.0).cos() - 1.0) * side * 0.018 * k)),
            Motion::Swing => Xf::shift(Vec2::new(0.0, side * 0.45)).then(Xf::turn(w.sin() * 0.22 * k)).then(Xf::shift(Vec2::new(0.0, -side * 0.45))),
            Motion::Bounce => {
                let h = (t * PI).sin().abs();
                let squash = (1.0 - h * 4.0).max(0.0) * 0.16 * k;
                Xf::shift(Vec2::new(0.0, -side * 0.5)).then(Xf::scale(1.0 + squash, 1.0 - squash)).then(Xf::shift(Vec2::new(0.0, side * 0.5 - h * side * 0.17 * k)))
            }
            Motion::Pulse => {
                let s = 1.0 - 0.10 * k * (0.5 - 0.5 * w.cos());
                Xf::scale(s, s)
            }
            Motion::Heartbeat => {
                let beat = |c: f32| (-((t - c) * 13.0).powi(2)).exp();
                let s = 1.0 - 0.12 * k + 0.12 * k * (beat(0.18) + 0.7 * beat(0.40)).min(1.0);
                Xf::scale(s, s)
            }
            Motion::Float => Xf::turn(w.cos() * 0.03 * k).then(Xf::shift(Vec2::new(0.0, w.sin() * side * 0.05 * k))),
            Motion::Jelly => {
                let s = (w * 2.0).sin() * 0.085 * k;
                Xf::scale(1.0 + s, 1.0 - s)
            }
            Motion::Spin => Xf::turn(w),
            Motion::Flip => {
                let c = w.cos();
                Xf::scale(if c.abs() < 0.03 { 0.03f32.copysign(c) } else { c }, 1.0)
            }
        }
    }

    /// How much smaller something has to be so it stays inside the sticker while it moves.
    pub fn room(self, k: f32) -> f32 {
        match self {
            Motion::Still | Motion::Pulse | Motion::Heartbeat | Motion::Flip => 1.0,
            Motion::Shake => 1.0 - 0.12 * k,
            Motion::Swing => 1.0 - 0.17 * k,
            Motion::Bounce => 1.0 - 0.19 * k,
            Motion::Float => 1.0 - 0.13 * k,
            Motion::Jelly => 1.0 - 0.09 * k,
            Motion::Spin => 0.72,
        }
    }
}

// ───────────── layers ─────────────

#[derive(Clone, Copy, PartialEq, Debug, Hash)]
pub(crate) enum TextStyle {
    Plain,
    Outline,
    Label,
    Neon,
    Shadow,
}
pub(crate) const TEXT_STYLES: [(TextStyle, &str); 5] =
    [(TextStyle::Outline, "Outline"), (TextStyle::Plain, "Plain"), (TextStyle::Label, "Label"), (TextStyle::Neon, "Neon"), (TextStyle::Shadow, "Shadow")];

#[derive(Clone, PartialEq)]
pub(crate) struct TextLayer {
    pub text: String,
    pub font: usize,
    pub style: TextStyle,
    pub color: Rgb,
    /// outline, label or glow colour; None picks one that stands out
    pub second: Option<Rgb>,
    /// 0 left, 1 middle, 2 right
    pub align: u8,
    /// bent up (>0) or down (<0), -1..1
    pub bend: f32,
}

#[derive(Clone, Copy, PartialEq, Debug, Hash)]
pub(crate) enum Figure {
    Arrow,
    Line,
    Rect,
    Oval,
    Heart,
    Star,
    Bubble,
}
pub(crate) const FIGURES: [(Figure, &str); 7] = [
    (Figure::Arrow, "Arrow"),
    (Figure::Line, "Line"),
    (Figure::Rect, "Box"),
    (Figure::Oval, "Circle"),
    (Figure::Heart, "Heart"),
    (Figure::Star, "Star"),
    (Figure::Bubble, "Speech bubble"),
];

#[derive(Clone, Copy, PartialEq, Debug, Hash)]
pub(crate) enum Pen {
    Pen,
    Marker,
    Neon,
    Blur,
    Pixel,
}

#[derive(Clone)]
pub(crate) enum Kind {
    Text(TextLayer),
    Picture(Arc<RgbaImage>),
    /// w and h at scale 1; `line`: how thick, 0 = filled
    Figure { what: Figure, size: Vec2, color: Rgb, line: f32 },
    /// points around the layer's middle
    Stroke { pen: Pen, pts: Arc<Vec<Vec2>>, width: f32, color: Rgb },
}

#[derive(Clone)]
pub(crate) struct Layer {
    pub id: u64,
    pub kind: Kind,
    pub pos: Vec2,
    pub scale: f32,
    pub turn: f32,
    pub flip: bool,
    pub opacity: f32,
    /// sticker border around just this layer, in units at scale 1 of the canvas
    pub outline: f32,
    pub outline_color: Rgb,
    pub shadow: bool,
    pub motion: Motion,
}

/// Font size (units) of text at scale 1.
const EM: f32 = 64.0;

pub(crate) fn new_id() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

impl Layer {
    pub fn new(kind: Kind, pos: Vec2, scale: f32) -> Self {
        Self { id: new_id(), kind, pos, scale, turn: 0.0, flip: false, opacity: 1.0, outline: 0.0, outline_color: [255; 3], shadow: false, motion: Motion::Still }
    }

    pub fn stroke(pen: Pen, pts: &[Vec2], width: f32, color: Rgb) -> Self {
        let (lo, hi) = pts.iter().fold((pts[0], pts[0]), |(a, b), p| (a.min(*p), b.max(*p)));
        let mid = (lo + hi) / 2.0;
        Self::new(Kind::Stroke { pen, pts: Arc::new(pts.iter().map(|p| *p - mid).collect()), width, color }, mid, 1.0)
    }

    /// Covers up a part of the picture: stays where it was painted.
    pub fn is_cover(&self) -> bool {
        matches!(self.kind, Kind::Stroke { pen: Pen::Blur | Pen::Pixel, .. })
    }

    /// Layer (units at scale 1 around its middle) → canvas.
    pub fn place(&self) -> Xf {
        Xf::scale(self.scale * if self.flip { -1.0 } else { 1.0 }, self.scale).then(Xf::turn(self.turn)).then(Xf::shift(self.pos))
    }

    /// The same at a moment of its motion.
    pub fn place_at(&self, t: f32, k: f32, size: Vec2) -> Xf {
        self.motion.at(t, k, size.x.min(size.y)).then(self.place())
    }

    fn content(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match &self.kind {
            Kind::Text(t) => (0u8, picker::CUSTOM_ON_PHOTOS.load(Ordering::Relaxed), &t.text, t.font, t.style, t.color, t.second, t.align, t.bend.to_bits()).hash(&mut h),
            Kind::Picture(p) => (1u8, Arc::as_ptr(p) as usize).hash(&mut h),
            Kind::Figure { what, size, color, line } => (2u8, what, size.x.to_bits(), size.y.to_bits(), color, line.to_bits()).hash(&mut h),
            Kind::Stroke { pen, pts, width, color } => (3u8, pen, Arc::as_ptr(pts) as usize, pts.len(), width.to_bits(), color).hash(&mut h),
        }
        (self.outline.to_bits(), self.outline_color, self.shadow).hash(&mut h);
        if self.is_cover() {
            (self.pos.x.to_bits(), self.pos.y.to_bits()).hash(&mut h);
        }
        h.finish()
    }

    /// Its picture at `res` pixels per unit (at scale 1), and how many units that is.
    /// `under`: the canvas picture and its pixels per canvas unit, for the parts that blur it.
    pub fn draw(&self, res: f32, under: Option<(&RgbaImage, f32)>) -> (RgbaImage, Vec2) {
        let mut res = res.max(0.01);
        if let Kind::Picture(p) = &self.kind {
            // a picture is 100 units long; more pixels than it has don't make it sharper
            res = res.min(p.width().max(p.height()) as f32 / 100.0 * 1.6).max(0.05);
        }
        let img = match &self.kind {
            Kind::Text(t) => draw_text(t, EM * res),
            Kind::Picture(p) => {
                let k = 100.0 * res / p.width().max(p.height()) as f32;
                let (w, h) = (((p.width() as f32 * k).round() as u32).max(1), ((p.height() as f32 * k).round() as u32).max(1));
                let small = image::imageops::resize(&**p, w, h, image::imageops::FilterType::Triangle);
                padded(&small, 1)
            }
            Kind::Figure { what, size, color, line } => draw_figure(*what, *size * res, *color, *line * res),
            Kind::Stroke { pen, pts, width, color } => draw_stroke(*pen, pts, *width, *color, res, under, self.pos),
        };
        let img = if self.outline >= 0.5 || self.shadow { bordered(&img, self.outline * res / self.scale.max(0.01), self.outline_color, if self.shadow { 9.0 * res / self.scale.max(0.01) } else { 0.0 }) } else { img };
        let units = Vec2::new(img.width() as f32, img.height() as f32) / res;
        (img, units)
    }
}

/// Paints layers on screen and remembers their pictures.
#[derive(Default)]
pub(crate) struct Tiles {
    have: HashMap<u64, Tile>,
}

struct Tile {
    content: u64,
    res: f32,
    /// scale it was drawn for (borders keep their width when a layer grows)
    tex: TextureHandle,
    units: Vec2,
    seen: bool,
}

impl Tiles {
    /// The picture of a layer, drawn anew if it changed; `still`: nothing is being dragged.
    fn get(&mut self, ctx: &egui::Context, l: &Layer, view: f32, still: bool, under: Option<(&RgbaImage, f32)>) -> (egui::TextureId, Vec2) {
        // enough pixels for the screen, not more
        let want = (l.scale * view * ctx.pixels_per_point()).clamp(0.02, 14.0);
        let content = l.content();
        let old = self.have.get_mut(&l.id);
        let same = old.as_ref().is_some_and(|t| t.content == content && (!still || (t.res / want).max(want / t.res) < 1.3));
        if !same {
            let mut res = want;
            let (mut img, mut units) = l.draw(res, under);
            if img.width().max(img.height()) > 2048 {
                res *= 2048.0 / img.width().max(img.height()) as f32;
                (img, units) = l.draw(res, under);
            }
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            match old {
                Some(t) => {
                    t.tex.set(ci, TextureOptions::LINEAR);
                    (t.content, t.res, t.units, t.seen) = (content, want, units, true);
                }
                None => {
                    let tex = ctx.load_texture(format!("layer{}", l.id), ci, TextureOptions::LINEAR);
                    self.have.insert(l.id, Tile { content, res: want, tex, units, seen: true });
                }
            }
        }
        let t = self.have.get_mut(&l.id).unwrap();
        t.seen = true;
        (t.tex.id(), t.units)
    }

    pub fn units(&self, id: u64) -> Option<Vec2> {
        self.have.get(&id).map(|t| t.units)
    }

    /// Paint all layers. `view`: canvas → screen. `at`: moment (0..1) and strength of the motion.
    pub fn paint(&mut self, p: &egui::Painter, layers: &[Layer], view: Xf, still: bool, at: Option<(f32, f32)>, under: Option<(&RgbaImage, f32)>) {
        for l in layers {
            let (tex, units) = self.get(p.ctx(), l, view.size(), still, under);
            let place = match at {
                Some((t, k)) => l.place_at(t, k, units),
                None => l.place(),
            };
            quad(p, tex, units, place.then(view), l.opacity);
        }
        self.have.retain(|_, t| std::mem::take(&mut t.seen));
    }
}

/// A picture `size` big around its middle, through `xf`.
pub(crate) fn quad(p: &egui::Painter, tex: egui::TextureId, size: Vec2, xf: Xf, opacity: f32) {
    let mut mesh = egui::Mesh::with_texture(tex);
    let c = Color32::WHITE.gamma_multiply(opacity);
    for (x, y) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
        mesh.vertices.push(egui::epaint::Vertex { pos: xf.pos(Vec2::new(x - 0.5, y - 0.5) * size), uv: egui::pos2(x, y), color: c });
    }
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    p.add(mesh);
}

/// Put a layer into a picture for saving. `to`: canvas → pixels of `out`.
pub(crate) fn stamp(out: &mut RgbaImage, l: &Layer, to: Xf, at: Option<(f32, f32)>, under: Option<(&RgbaImage, f32)>) {
    let res = (l.scale * to.size()).clamp(0.02, 60.0);
    let (mut img, mut units) = l.draw(res, under);
    if img.width().max(img.height()) > 6000 {
        (img, units) = l.draw(res * 6000.0 / img.width().max(img.height()) as f32, under);
    }
    let place = match at {
        Some((t, k)) => l.place_at(t, k, units),
        None => l.place(),
    };
    blit(out, &img, units, place.then(to), l.opacity);
}

/// Draw `img` (`units` big around its middle) through `xf` onto `out`.
pub(crate) fn blit(out: &mut RgbaImage, img: &RgbaImage, units: Vec2, xf: Xf, opacity: f32) {
    let (ow, oh) = (out.width() as i32, out.height() as i32);
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let c: Vec<Vec2> = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].iter().map(|(x, y)| xf.apply(Vec2::new(*x, *y) * units)).collect();
    let lo = c.iter().fold(c[0], |a, b| a.min(*b)).floor();
    let hi = c.iter().fold(c[0], |a, b| a.max(*b)).ceil();
    let back = xf.back();
    let k = Vec2::new(iw as f32 / units.x.max(1e-4), ih as f32 / units.y.max(1e-4));
    let raw = img.as_raw();
    for y in (lo.y as i32).max(0)..(hi.y as i32).min(oh) {
        for x in (lo.x as i32).max(0)..(hi.x as i32).min(ow) {
            let s = back.apply(Vec2::new(x as f32 + 0.5, y as f32 + 0.5));
            let (u, v) = ((s.x + units.x / 2.0) * k.x - 0.5, (s.y + units.y / 2.0) * k.y - 0.5);
            if u <= -1.0 || v <= -1.0 || u >= iw as f32 || v >= ih as f32 {
                continue;
            }
            let s = sample(raw, iw, ih, u, v);
            let a = s[3] * opacity;
            if a > 0.002 {
                over(out.get_pixel_mut(x as u32, y as u32), [s[0], s[1], s[2]], a);
            }
        }
    }
}

/// Between four pixels: colour (0..255) and alpha (0..1); outside is see-through.
pub(crate) fn sample(raw: &[u8], w: i32, h: i32, u: f32, v: f32) -> [f32; 4] {
    let (x0, y0) = (u.floor(), v.floor());
    let (tx, ty) = (u - x0, v - y0);
    let (x0, y0) = (x0 as i32, y0 as i32);
    let mut acc = [0f32; 4];
    for (dx, dy, wgt) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
        let (x, y) = (x0 + dx, y0 + dy);
        if x < 0 || y < 0 || x >= w || y >= h || wgt == 0.0 {
            continue;
        }
        let i = ((y * w + x) * 4) as usize;
        let a = raw[i + 3] as f32 / 255.0 * wgt;
        acc[0] += raw[i] as f32 * a;
        acc[1] += raw[i + 1] as f32 * a;
        acc[2] += raw[i + 2] as f32 * a;
        acc[3] += a;
    }
    if acc[3] > 0.0 {
        let k = 1.0 / acc[3];
        [acc[0] * k, acc[1] * k, acc[2] * k, acc[3]]
    } else {
        [0.0; 4]
    }
}

/// Colour over a (not premultiplied) pixel.
pub(crate) fn over(p: &mut Rgba<u8>, c: [f32; 3], a: f32) {
    let pa = p.0[3] as f32 / 255.0;
    let na = a + pa * (1.0 - a);
    if na <= 0.0 {
        return;
    }
    for i in 0..3 {
        p.0[i] = ((c[i] * a + p.0[i] as f32 * pa * (1.0 - a)) / na + 0.5) as u8;
    }
    p.0[3] = (na * 255.0 + 0.5) as u8;
}

fn f3(c: Rgb) -> [f32; 3] {
    [c[0] as f32, c[1] as f32, c[2] as f32]
}

pub(crate) fn padded(img: &RgbaImage, n: u32) -> RgbaImage {
    let mut out = RgbaImage::new(img.width() + 2 * n, img.height() + 2 * n);
    image::imageops::replace(&mut out, img, n as i64, n as i64);
    out
}

// ───────────── borders ─────────────

/// Distance to the nearest "on" pixel, in pixels (two passes, O(n)).
pub(crate) fn distance_field(on: &[bool], w: usize, h: usize) -> Vec<f32> {
    const INF: f32 = 1e9;
    let mut d: Vec<f32> = on.iter().map(|&b| if b { 0.0 } else { INF }).collect();
    // weights that keep a circle round to about 2 %
    let (a, b) = (0.955f32, 1.369f32);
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

/// A coloured border of radius `r` around everything visible (and a soft shadow), without making
/// the picture bigger.
pub(crate) fn add_outline(img: &RgbaImage, r: f32, color: Rgb, shadow: f32) -> RgbaImage {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let on: Vec<bool> = img.pixels().map(|p| p.0[3] >= 128).collect();
    let d = distance_field(&on, w, h);
    let mut out = RgbaImage::new(w as u32, h as u32);
    if shadow > 0.0 {
        let drop = (shadow * 0.45) as usize;
        for y in drop..h {
            for x in 0..w {
                let k = (1.0 - (d[(y - drop) * w + x] - r).max(0.0) / shadow).max(0.0);
                if k > 0.0 {
                    out.get_pixel_mut(x as u32, y as u32).0 = [0, 0, 0, (k * k * 120.0) as u8];
                }
            }
        }
    }
    let c = f3(color);
    if r >= 0.5 {
        for (i, p) in out.pixels_mut().enumerate() {
            let a = (r + 0.5 - d[i]).clamp(0.0, 1.0);
            if a > 0.0 {
                over(p, c, a);
            }
        }
    }
    for (p, s) in out.pixels_mut().zip(img.pixels()) {
        if s.0[3] > 0 {
            over(p, f3([s.0[0], s.0[1], s.0[2]]), s.0[3] as f32 / 255.0);
        }
    }
    out
}

fn bordered(img: &RgbaImage, r: f32, color: Rgb, shadow: f32) -> RgbaImage {
    let r = r.min(300.0);
    let shadow = shadow.min(120.0);
    add_outline(&padded(img, (r + shadow * 1.5).ceil() as u32 + 1), r, color, shadow)
}

// ───────────── text ─────────────

pub(crate) const FONTS: [(&str, &[&str]); 9] = [
    ("Impact", &["impact.ttf"]),
    ("Bold", &["segoeuib.ttf", "arialbd.ttf"]),
    ("Heavy", &["ariblk.ttf", "seguibl.ttf"]),
    ("Comic", &["comicbd.ttf", "comic.ttf"]),
    ("Hand", &["segoeprb.ttf", "segoepr.ttf"]),
    ("Script", &["segoescb.ttf", "segoesc.ttf"]),
    ("Ink", &["Inkfree.ttf"]),
    ("Serif", &["georgiab.ttf", "timesbd.ttf"]),
    ("Typewriter", &["courbd.ttf", "consolab.ttf"]),
];

pub(crate) fn font(i: usize) -> FontArc {
    static HAVE: parking_lot::Mutex<Option<HashMap<usize, FontArc>>> = parking_lot::Mutex::new(None);
    let mut g = HAVE.lock();
    g.get_or_insert_default()
        .entry(i)
        .or_insert_with(|| {
            let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
            let names = FONTS.get(i).map(|f| f.1).unwrap_or(&[]);
            names
                .iter()
                .map(|n| format!("{dir}\\Fonts\\{n}"))
                .chain(["/usr/share/fonts/TTF/DejaVuSans-Bold.ttf".to_string(), "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf".to_string()])
                .find_map(|p| FontArc::try_from_vec(std::fs::read(p).ok()?).ok())
                .unwrap_or_else(|| FontArc::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).expect("built-in font"))
        })
        .clone()
}

/// A colour that stands out from `c`.
pub(crate) fn against(c: Rgb) -> Rgb {
    if c[0] as u32 * 3 + c[1] as u32 * 6 + c[2] as u32 > 1150 { [0, 0, 0] } else { [255, 255, 255] }
}

fn draw_text(t: &TextLayer, px: f32) -> RgbaImage {
    use unicode_segmentation::UnicodeSegmentation;
    enum Bit {
        Glyph(ab_glyph::GlyphId),
        Emoji(&'static [u8], f32),
    }
    let px = px.clamp(4.0, 1200.0);
    let main = font(t.font);
    let spare = font(1);
    let scale = PxScale::from(px);
    let sf = main.as_scaled(scale);
    let line_h = (sf.ascent() - sf.descent() + sf.line_gap()).max(px * 0.9) * if t.style == TextStyle::Label { 1.12 } else { 1.0 };
    let mut lines: Vec<(Vec<(Bit, f32, bool)>, f32)> = vec![];
    let text = if t.text.trim().is_empty() { " " } else { t.text.trim_end() };
    for line in text.split('\n') {
        let (mut x, mut bits) = (0.0, vec![]);
        for g in line.graphemes(true) {
            let c = g.chars().next().unwrap_or(' ');
            let id = main.glyph_id(c);
            let emoji = if (g.chars().count() > 1 || id.0 == 0 || c as u32 > 0x2100) && emojis::get(g).is_some() { picker::photo_emoji(g) } else { None };
            if let Some(png) = emoji {
                bits.push((Bit::Emoji(png, px * 1.02), x, false));
                x += px * 1.08;
                continue;
            }
            for c in g.chars() {
                let id = main.glyph_id(c);
                let (f, id, other) = if id.0 == 0 && !c.is_whitespace() { (&spare, spare.glyph_id(c), true) } else { (&main, id, false) };
                let adv = f.as_scaled(scale).h_advance(id);
                bits.push((Bit::Glyph(id), x, other));
                x += adv;
            }
        }
        lines.push((bits, x));
    }
    let width = lines.iter().map(|l| l.1).fold(1.0, f32::max);
    let pad = match t.style {
        TextStyle::Neon => px * 0.42,
        TextStyle::Label => px * 0.3,
        _ => px * 0.16,
    }
    .ceil()
        + 2.0;
    let (w, h) = ((width + 2.0 * pad).ceil() as usize, (line_h * lines.len() as f32 + 2.0 * pad).ceil() as usize);
    let mut cov = vec![0f32; w * h];
    let mut pics: Vec<(RgbaImage, i64, i64)> = vec![];
    let mut boxes: Vec<egui::Rect> = vec![];
    for (n, (bits, lw)) in lines.iter().enumerate() {
        let x0 = pad + (width - lw) * match t.align { 0 => 0.0, 2 => 1.0, _ => 0.5 };
        let top = pad + line_h * n as f32;
        let base = top + (line_h - (sf.ascent() - sf.descent())) / 2.0 + sf.ascent();
        if *lw > 0.0 {
            boxes.push(egui::Rect::from_min_max(egui::pos2(x0 - px * 0.22, top - px * 0.02), egui::pos2(x0 + lw + px * 0.22, top + line_h + px * 0.02)));
        }
        for (b, x, other) in bits {
            match b {
                Bit::Glyph(id) => {
                    let f = if *other { &spare } else { &main };
                    let Some(og) = f.outline_glyph(id.with_scale_and_position(scale, ab_glyph::point(x0 + x, base))) else { continue };
                    let b = og.px_bounds();
                    og.draw(|gx, gy, v| {
                        let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                        if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                            let i = py as usize * w + px as usize;
                            cov[i] = cov[i].max(v);
                        }
                    });
                }
                Bit::Emoji(png, side) => {
                    if let Ok(img) = image::load_from_memory(png) {
                        let s = (*side as u32).max(1);
                        // your own pictures aren't always square
                        let img = img.resize(s, s, image::imageops::FilterType::Triangle).to_rgba8();
                        let (dx, dy) = ((s - img.width().min(s)) as f32 / 2.0, (s - img.height().min(s)) as f32 / 2.0);
                        pics.push((img, (x0 + x + dx) as i64, (top + (line_h - side) / 2.0 + dy) as i64));
                    }
                }
            }
        }
    }
    let mut out = RgbaImage::new(w as u32, h as u32);
    let col = f3(t.color);
    let second = f3(t.second.unwrap_or_else(|| if t.style == TextStyle::Neon { t.color } else { against(t.color) }));
    let dist = || {
        let on: Vec<bool> = cov.iter().map(|&v| v >= 0.5).collect();
        distance_field(&on, w, h)
    };
    match t.style {
        TextStyle::Label => {
            let r = px * 0.2;
            for (i, p) in out.pixels_mut().enumerate() {
                let q = egui::pos2((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                let a = boxes
                    .iter()
                    .map(|b| {
                        let d = (q - b.center()).abs() - b.size() / 2.0 + Vec2::splat(r);
                        (0.5 - (d.max(Vec2::ZERO).length() + d.max_elem().min(0.0) - r)).clamp(0.0, 1.0)
                    })
                    .fold(0.0, f32::max);
                if a > 0.0 {
                    over(p, second, a);
                }
            }
        }
        TextStyle::Outline => {
            let (d, r) = (dist(), (px / 11.0).max(1.0));
            for (i, p) in out.pixels_mut().enumerate() {
                let a = (r + 0.5 - d[i]).clamp(0.0, 1.0).max(cov[i]);
                if a > 0.0 {
                    over(p, second, a);
                }
            }
        }
        TextStyle::Neon => {
            let (d, r) = (dist(), px * 0.38);
            for (i, p) in out.pixels_mut().enumerate() {
                let k = (1.0 - d[i] / r).max(0.0);
                let a = (0.75 * k * k + (px * 0.05 + 0.5 - d[i]).clamp(0.0, 1.0)).min(1.0);
                if a > 0.0 {
                    over(p, second, a);
                }
            }
        }
        TextStyle::Shadow => {
            let off = (px * 0.06).ceil() as usize;
            for y in off..h {
                for x in off..w {
                    let a = cov[(y - off) * w + x - off];
                    if a > 0.0 {
                        over(out.get_pixel_mut(x as u32, y as u32), second, a * 0.8);
                    }
                }
            }
        }
        TextStyle::Plain => {}
    }
    let fill = if t.style == TextStyle::Neon { [255.0; 3].map(|v: f32| v * 0.93).iter().zip(col).map(|(a, b)| a + b * 0.07).collect::<Vec<_>>().try_into().unwrap_or(col) } else { col };
    for (i, p) in out.pixels_mut().enumerate() {
        if cov[i] > 0.0 {
            over(p, fill, cov[i]);
        }
    }
    for (img, x, y) in &pics {
        image::imageops::overlay(&mut out, img, *x, *y);
    }
    if t.bend.abs() > 0.02 { bend(&out, t.bend) } else { out }
}

/// Wraps a strip around a circle: `k` = 1 is a half circle, ends down; negative: ends up.
fn bend(img: &RgbaImage, k: f32) -> RgbaImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let angle = k.abs() * std::f32::consts::PI;
    let r = w / angle; // radius of the middle line
    let half = angle / 2.0;
    let outer = r + h / 2.0;
    let inner = (r - h / 2.0).max(0.0);
    let ow = if half < std::f32::consts::FRAC_PI_2 { 2.0 * outer * half.sin() } else { 2.0 * outer };
    let oh = outer - inner * half.cos().max(if half > std::f32::consts::FRAC_PI_2 { -1.0 } else { 0.0 });
    let (ow, oh) = ((ow.ceil() + 4.0) as u32, (oh.ceil() + 4.0) as u32);
    let mut out = RgbaImage::new(ow, oh);
    let raw = img.as_raw();
    for y in 0..oh {
        for x in 0..ow {
            let yy = if k > 0.0 { y as f32 } else { oh as f32 - 1.0 - y as f32 };
            let (dx, dy) = (x as f32 + 0.5 - ow as f32 / 2.0, outer + 2.0 - yy);
            let (rad, a) = (dx.hypot(dy), dx.atan2(dy));
            if a.abs() > half {
                continue;
            }
            let u = (a / angle + 0.5) * w - 0.5;
            let v = if k > 0.0 { outer - rad } else { h - (outer - rad) } - 0.5;
            let s = sample(raw, img.width() as i32, img.height() as i32, u, v);
            if s[3] > 0.0 {
                out.get_pixel_mut(x, y).0 = [s[0] as u8, s[1] as u8, s[2] as u8, (s[3] * 255.0) as u8];
            }
        }
    }
    out
}

// ───────────── shapes ─────────────

/// Outline of a shape in a `w`×`h` box around zero.
fn corners(what: Figure, w: f32, h: f32, line: f32) -> Vec<Vec2> {
    use std::f32::consts::TAU;
    let (hw, hh) = (w / 2.0, h / 2.0);
    let v = Vec2::new;
    match what {
        Figure::Line => vec![v(-hw, -line / 2.0), v(hw, -line / 2.0), v(hw, line / 2.0), v(-hw, line / 2.0)],
        Figure::Arrow => {
            let (t, head) = (line / 2.0, (line * 3.4).min(w * 0.6));
            let b = head * 0.62;
            vec![v(-hw, -t), v(hw - head * 0.82, -t), v(hw - head, -b), v(hw, 0.0), v(hw - head, b), v(hw - head * 0.82, t), v(-hw, t)]
        }
        Figure::Rect => vec![v(-hw, -hh), v(hw, -hh), v(hw, hh), v(-hw, hh)],
        Figure::Oval => (0..72).map(|i| { let a = i as f32 / 72.0 * TAU; v(a.cos() * hw, a.sin() * hh) }).collect(),
        Figure::Heart => (0..72)
            .map(|i| {
                let a = i as f32 / 72.0 * TAU;
                let x = a.sin().powi(3);
                let y = -(13.0 * a.cos() - 5.0 * (2.0 * a).cos() - 2.0 * (3.0 * a).cos() - (4.0 * a).cos()) / 14.5;
                v(x * hw, (y - 0.17) * hh)
            })
            .collect(),
        Figure::Star => (0..10).map(|i| { let (a, r) = (i as f32 / 10.0 * TAU, if i % 2 == 0 { 1.0 } else { 0.45 }); v(a.sin() * hw * r, -a.cos() * hh * r) }).collect(),
        Figure::Bubble => {
            let r = hw.min(hh) * 0.5;
            let bot = hh * 0.68;
            let mut p = vec![];
            for (cx, cy, a0) in [(hw - r, -hh + r, -0.25), (hw - r, bot - r, 0.0), (-hw + r, bot - r, 0.25), (-hw + r, -hh + r, 0.5)] {
                if a0 == 0.25 {
                    // the tail, on the way back along the bottom
                    p.extend([v(-hw * 0.15, bot), v(-hw * 0.62, hh), v(-hw * 0.5, bot)]);
                }
                for i in 0..=8 {
                    let a = (a0 + i as f32 / 32.0) * TAU;
                    p.push(v(cx + a.cos() * r, cy + a.sin() * r));
                }
            }
            p
        }
    }
}

/// Signed distance to a polygon (negative inside).
fn poly_dist(p: Vec2, v: &[Vec2]) -> f32 {
    let mut d = f32::MAX;
    let mut inside = false;
    let mut j = v.len() - 1;
    for i in 0..v.len() {
        let e = v[j] - v[i];
        let w = p - v[i];
        let b = w - e * (w.dot(e) / e.length_sq().max(1e-6)).clamp(0.0, 1.0);
        d = d.min(b.length_sq());
        if (v[i].y > p.y) != (v[j].y > p.y) && p.x < (v[j].x - v[i].x) * (p.y - v[i].y) / (v[j].y - v[i].y) + v[i].x {
            inside = !inside;
        }
        j = i;
    }
    if inside { -d.sqrt() } else { d.sqrt() }
}

fn draw_figure(what: Figure, size: Vec2, color: Rgb, line: f32) -> RgbaImage {
    let solid = line <= 0.0 || matches!(what, Figure::Arrow | Figure::Line);
    let thick = if matches!(what, Figure::Arrow | Figure::Line) { line.max(1.0) } else { line };
    let round = if matches!(what, Figure::Heart | Figure::Oval) { 0.0 } else { size.min_elem().min(line.max(4.0) * 3.0) * 0.12 };
    let tall = if matches!(what, Figure::Arrow | Figure::Line) { thick * 4.6 } else { size.y };
    let pad = thick / 2.0 + 3.0;
    let (w, h) = ((size.x + 2.0 * pad).ceil().max(2.0) as u32, (tall + 2.0 * pad).ceil().max(2.0) as u32);
    let pts = corners(what, (size.x - 2.0 * round).max(1.0), (size.y - 2.0 * round).max(1.0), (thick - 2.0 * round).max(0.5));
    let c = f3(color);
    RgbaImage::from_fn(w, h, |x, y| {
        let d = poly_dist(Vec2::new(x as f32 + 0.5 - w as f32 / 2.0, y as f32 + 0.5 - h as f32 / 2.0), &pts) - round;
        let a = if solid { 0.5 - d } else { thick / 2.0 + 0.5 - d.abs() }.clamp(0.0, 1.0);
        Rgba([c[0] as u8, c[1] as u8, c[2] as u8, (a * 255.0) as u8])
    })
}

// ───────────── strokes ─────────────

/// Smooth line through hand-drawn points.
pub(crate) fn smooth(pts: &[Vec2], step: f32) -> Vec<Vec2> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let at = |i: i32| pts[i.clamp(0, pts.len() as i32 - 1) as usize];
    let mut out = vec![pts[0]];
    for i in 0..pts.len() as i32 - 1 {
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        let n = ((c - b).length() / step.max(0.1)).ceil().clamp(1.0, 24.0) as i32;
        for k in 1..=n {
            let t = k as f32 / n as f32;
            let (t2, t3) = (t * t, t * t * t);
            out.push((b * 2.0 + (c - a) * t + (a * 2.0 - b * 5.0 + c * 4.0 - d) * t2 + (b * 3.0 - a - c * 3.0 + d) * t3) * 0.5);
        }
    }
    out
}

fn draw_stroke(pen: Pen, pts: &[Vec2], width: f32, color: Rgb, res: f32, under: Option<(&RgbaImage, f32)>, pos: Vec2) -> RgbaImage {
    let r = (width * res / 2.0).max(0.5);
    let glow = if pen == Pen::Neon { r * 2.4 } else { 0.0 };
    let half = pts.iter().fold(Vec2::ZERO, |a, p| a.max(p.abs())) * res + Vec2::splat(r + glow + 2.0);
    let (w, h) = ((half.x * 2.0).ceil().max(2.0) as i32, (half.y * 2.0).ceil().max(2.0) as i32);
    let mid = Vec2::new(w as f32, h as f32) / 2.0;
    let line: Vec<Vec2> = smooth(pts, 3.0 / res).iter().map(|p| *p * res + mid).collect();
    // distance to the line, only near it
    let reach = r + glow + 1.0;
    let mut d = vec![f32::MAX; (w * h) as usize];
    let mut seg = |a: Vec2, b: Vec2| {
        let (lo, hi) = ((a.min(b) - Vec2::splat(reach)).floor(), (a.max(b) + Vec2::splat(reach)).ceil());
        let e = b - a;
        let l = e.length_sq().max(1e-6);
        for y in (lo.y as i32).max(0)..(hi.y as i32).min(h) {
            for x in (lo.x as i32).max(0)..(hi.x as i32).min(w) {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a;
                let q = (p - e * (p.dot(e) / l).clamp(0.0, 1.0)).length();
                let i = (y * w + x) as usize;
                d[i] = d[i].min(q);
            }
        }
    };
    if line.len() == 1 {
        seg(line[0], line[0]);
    }
    for s in line.windows(2) {
        seg(s[0], s[1]);
    }
    let small = matches!(pen, Pen::Blur | Pen::Pixel).then_some(under).flatten().map(|(img, k)| {
        // a tiny copy of the picture: spread out again it's a blur (or big pixels)
        let cell = (width * k * if pen == Pen::Blur { 0.34 } else { 0.30 }).max(3.0);
        let (sw, sh) = ((img.width() as f32 / cell).ceil().max(1.0) as u32, (img.height() as f32 / cell).ceil().max(1.0) as u32);
        (image::imageops::thumbnail(img, sw, sh), Vec2::new(sw as f32 / img.width() as f32, sh as f32 / img.height() as f32) * k)
    });
    let c = f3(color);
    let mut out = RgbaImage::new(w as u32, h as u32);
    for (i, p) in out.pixels_mut().enumerate() {
        let q = d[i];
        if q > reach {
            continue;
        }
        let a = (r + 0.5 - q).clamp(0.0, 1.0);
        match pen {
            Pen::Pen => over(p, c, a),
            Pen::Marker => over(p, c, a * 0.45),
            Pen::Neon => {
                let k = (1.0 - (q - r * 0.8).max(0.0) / glow).max(0.0);
                over(p, c, (k * k * 0.8).max(a));
                over(p, [255.0; 3], (r * 0.45 + 0.5 - q).clamp(0.0, 1.0) * 0.95);
            }
            Pen::Blur | Pen::Pixel => {
                let Some((s, k)) = &small else {
                    over(p, [150.0; 3], a);
                    continue;
                };
                let at = Vec2::new((i as i32 % w) as f32 + 0.5, (i as i32 / w) as f32 + 0.5);
                let uv = ((at - mid) / res + pos) * *k;
                let (sw, sh) = (s.width() as i32, s.height() as i32);
                let col = if pen == Pen::Pixel {
                    let q = s.get_pixel((uv.x as i32).clamp(0, sw - 1) as u32, (uv.y as i32).clamp(0, sh - 1) as u32).0;
                    [q[0] as f32, q[1] as f32, q[2] as f32, q[3] as f32 / 255.0]
                } else {
                    sample(s.as_raw(), sw, sh, (uv.x - 0.5).clamp(0.0, sw as f32 - 1.0), (uv.y - 0.5).clamp(0.0, sh as f32 - 1.0))
                };
                over(p, [col[0], col[1], col[2]], a * col[3]);
            }
        }
    }
    out
}

// ───────────── light and colour ─────────────

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Tone {
    /// -1..1 each
    pub light: f32,
    pub contrast: f32,
    pub color: f32,
    pub warmth: f32,
    pub filter: u8,
}

impl Default for Tone {
    fn default() -> Self {
        Self { light: 0.0, contrast: 0.0, color: 0.0, warmth: 0.0, filter: 0 }
    }
}

/// (name, light, contrast, colour, warmth, fade)
pub(crate) const FILTERS: [(&str, [f32; 5]); 8] = [
    ("Normal", [0.0; 5]),
    ("Pop", [0.03, 0.22, 0.38, 0.03, 0.0]),
    ("B&W", [0.02, 0.18, -1.0, 0.0, 0.0]),
    ("Cool", [0.02, 0.08, 0.05, -0.42, 0.0]),
    ("Warm", [0.03, 0.05, 0.12, 0.42, 0.0]),
    ("Chrome", [0.06, 0.32, -0.28, -0.08, 0.0]),
    ("Film", [0.04, -0.08, -0.22, 0.20, 0.13]),
    ("Noir", [-0.06, 0.55, -1.0, 0.0, 0.0]),
];

impl Tone {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// Changes a whole picture, on all cores.
    pub fn apply(&self, img: &mut RgbaImage) {
        if self.is_plain() {
            return;
        }
        let f = FILTERS[self.filter as usize % FILTERS.len()].1;
        let light = (self.light + f[0]) * 0.45;
        let contrast = 1.0 + (self.contrast + f[1]) * if self.contrast + f[1] > 0.0 { 1.0 } else { 0.7 };
        let color = (1.0 + self.color + f[2]).max(0.0);
        let warm = (self.warmth + f[3]) * 0.22;
        // light, contrast and warmth work on one channel at a time: a table each
        let table = |gain: f32| -> [f32; 256] {
            std::array::from_fn(|i| {
                let v = i as f32 / 255.0;
                let v = v.powf((-light * 1.6).exp2()) * gain;
                let v = (v - 0.5) * contrast + 0.5;
                (f[4] + v.clamp(0.0, 1.0) * (1.0 - f[4] * 1.4)) * 255.0
            })
        };
        let t = [table(1.0 + warm), table(1.0 + warm * 0.15), table(1.0 - warm)];
        let row = img.width() as usize * 4;
        let n = std::thread::available_parallelism().map_or(4, |n| n.get().min(12));
        let rows = (img.height() as usize).div_ceil(n).max(1);
        std::thread::scope(|s| {
            for part in img.as_mut().chunks_mut(row * rows) {
                let t = &t;
                s.spawn(move || {
                    for p in part.chunks_exact_mut(4) {
                        let c = [t[0][p[0] as usize], t[1][p[1] as usize], t[2][p[2] as usize]];
                        let grey = 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
                        for i in 0..3 {
                            p[i] = (grey + (c[i] - grey) * color).clamp(0.0, 255.0) as u8;
                        }
                    }
                });
            }
        });
    }
}

// ───────────── undo ─────────────

/// Undo for a whole project: a step is what changed between two moments of rest.
pub(crate) struct History<P: Clone> {
    saved: P,
    undo: Vec<P>,
    redo: Vec<P>,
    pub touched: bool,
}

impl<P: Clone> History<P> {
    pub fn new(p: &P) -> Self {
        Self { saved: p.clone(), undo: vec![], redo: vec![], touched: false }
    }
    /// Once a frame; `rest`: no button held.
    pub fn tick(&mut self, now: &P, rest: bool) {
        if self.touched && rest {
            self.undo.push(std::mem::replace(&mut self.saved, now.clone()));
            if self.undo.len() > 80 {
                self.undo.remove(0);
            }
            self.redo.clear();
            self.touched = false;
        }
    }
    pub fn can_undo(&self) -> bool {
        self.touched || !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self, now: &mut P) -> bool {
        self.tick(now, true);
        let Some(p) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(&mut self.saved, p.clone()));
        *now = p;
        true
    }
    pub fn redo(&mut self, now: &mut P) -> bool {
        let Some(p) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(&mut self.saved, p.clone()));
        *now = p;
        true
    }
}

// ───────────── moving layers around with the mouse ─────────────

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    /// layer, and where in it it's held
    Move(u64, Vec2),
    /// layer, its scale and turn, and the handle's angle and distance when it was grabbed
    Turn(u64, f32, f32, f32, f32),
}

#[derive(Default)]
pub(crate) struct Hands {
    pub sel: Option<u64>,
    grab: Option<Grab>,
    /// lines shown while something snaps to the middle
    snap: (bool, bool),
    /// a text was double-clicked: put the cursor in its field
    pub write: bool,
}

/// What happened on the canvas.
#[derive(Default)]
pub(crate) struct Touched {
    /// the mouse was busy with a layer: nothing for the tool below
    pub busy: bool,
    pub changed: bool,
}

impl Hands {
    pub fn holding(&self) -> bool {
        self.grab.is_some()
    }

    fn hit(&self, layers: &[Layer], tiles: &Tiles, at: Vec2, slack: f32) -> Option<u64> {
        layers
            .iter()
            .rev()
            .find(|l| {
                if l.is_cover() {
                    return false;
                }
                let Some(u) = tiles.units(l.id) else { return false };
                let q = l.place().back().apply(at);
                let s = slack / l.scale.max(0.01);
                if q.x.abs() > u.x / 2.0 + s || q.y.abs() > u.y / 2.0 + s {
                    return false;
                }
                // a line isn't its whole box
                match &l.kind {
                    Kind::Stroke { pts, width, .. } => pts.windows(2).any(|w| {
                        let e = w[1] - w[0];
                        let p = q - w[0];
                        (p - e * (p.dot(e) / e.length_sq().max(1e-6)).clamp(0.0, 1.0)).length() < width / 2.0 + s * 1.5
                    }),
                    _ => true,
                }
            })
            .map(|l| l.id)
    }

    /// Move, turn, scale, copy and delete layers. `view`: canvas → screen; `size`: canvas size.
    /// `pick`: a click on a layer selects it (off while drawing).
    pub fn run(&mut self, ui: &egui::Ui, resp: &egui::Response, layers: &mut Vec<Layer>, tiles: &Tiles, view: Xf, size: Vec2, pick: bool) -> Touched {
        let mut t = Touched::default();
        if self.sel.is_some_and(|s| !layers.iter().any(|l| l.id == s)) {
            self.sel = None;
        }
        let back = view.back();
        let vs = view.size();
        let mouse = ui.input(|i| i.pointer.interact_pos()).or(resp.hover_pos());
        let (down, held) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
        let over_canvas = resp.contains_pointer() || resp.is_pointer_button_down_on();
        let handle = |l: &Layer, tiles: &Tiles, x: f32, y: f32| -> Option<egui::Pos2> {
            let u = tiles.units(l.id)?;
            let v = l.place().then(view);
            let c = v.pos(Vec2::ZERO);
            let p = v.pos(Vec2::new(u.x * x * if l.flip != view.mirrored() { -1.0 } else { 1.0 }, u.y * y) / 2.0);
            // a little outside, so small things can still be grabbed in the middle
            let d = p - c;
            Some(c + d * ((d.length() + 9.0) / d.length().max(1.0)).max(26.0 / d.length().max(1.0)))
        };
        let spots = self.sel.and_then(|s| layers.iter().find(|l| l.id == s)).filter(|l| !l.is_cover()).and_then(|l| Some([handle(l, tiles, -1.0, -1.0)?, handle(l, tiles, 1.0, -1.0)?, handle(l, tiles, 1.0, 1.0)?]));
        let on_spot = |m: egui::Pos2| spots.and_then(|s| s.iter().position(|p| p.distance(m) < 14.0));
        // hands off
        if !held && self.grab.take().is_some() {
            self.snap = (false, false);
            t.busy = true;
        }
        if let Some(m) = mouse
            && down
            && over_canvas
        {
            let at = back.apply(m.to_vec2());
            match (on_spot(m), self.sel) {
                (Some(0), Some(id)) => {
                    layers.retain(|l| l.id != id);
                    self.sel = None;
                    (t.busy, t.changed) = (true, true);
                    return t;
                }
                (Some(1), Some(id)) => {
                    self.copy(layers, id, 18.0 / vs);
                    (t.busy, t.changed) = (true, true);
                    return t;
                }
                (Some(2), Some(id)) => {
                    if let Some(l) = layers.iter().find(|l| l.id == id) {
                        let d = at - l.pos;
                        self.grab = Some(Grab::Turn(id, l.scale, l.turn, d.angle(), d.length().max(0.01)));
                    }
                }
                _ if pick => match self.hit(layers, tiles, at, 7.0 / vs) {
                    Some(id) => {
                        self.sel = Some(id);
                        let l = layers.iter().find(|l| l.id == id).unwrap();
                        self.grab = Some(Grab::Move(id, at - l.pos));
                        if matches!(l.kind, Kind::Text(_)) && ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)) {
                            self.write = true;
                        }
                    }
                    None => self.sel = None,
                },
                _ => {}
            }
        }
        if let (Some(g), Some(m)) = (self.grab, mouse) {
            t.busy = true;
            let at = back.apply(m.to_vec2());
            let shift = ui.input(|i| i.modifiers.shift);
            match g {
                Grab::Move(id, hold) => {
                    if let Some(l) = layers.iter_mut().find(|l| l.id == id) {
                        let mut to = at - hold;
                        let near = 6.0 / vs;
                        self.snap = ((to.x - size.x / 2.0).abs() < near && !shift, (to.y - size.y / 2.0).abs() < near && !shift);
                        if self.snap.0 {
                            to.x = size.x / 2.0;
                        }
                        if self.snap.1 {
                            to.y = size.y / 2.0;
                        }
                        if (to - l.pos).length() > 0.01 {
                            l.pos = to;
                            t.changed = true;
                        }
                    }
                }
                Grab::Turn(id, scale, turn, a0, d0) => {
                    if let Some(l) = layers.iter_mut().find(|l| l.id == id) {
                        let d = at - l.pos;
                        let s = (scale * d.length() / d0).clamp(0.02, 80.0);
                        let mut a = turn + d.angle() - a0;
                        let q = std::f32::consts::FRAC_PI_4;
                        let near = (a / q).round() * q;
                        if (a - near).abs() < 0.06 && !shift {
                            a = near;
                        }
                        if (s - l.scale).abs() > 1e-4 || (a - l.turn).abs() > 1e-4 {
                            (l.scale, l.turn) = (s, a);
                            t.changed = true;
                        }
                    }
                }
            }
            ui.ctx().set_cursor_icon(if matches!(g, Grab::Move(..)) { egui::CursorIcon::Grabbing } else { egui::CursorIcon::ResizeNwSe });
        } else if let Some(m) = resp.hover_pos() {
            if on_spot(m).is_some() {
                t.busy = true;
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            } else if pick && self.hit(layers, tiles, back.apply(m.to_vec2()), 0.0).is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        // wheel over a selected layer: bigger, smaller; with Shift: turn
        if let Some(id) = self.sel
            && resp.hovered()
        {
            let d = ui.input(|i| i.smooth_scroll_delta);
            if d != Vec2::ZERO
                && let Some(l) = layers.iter_mut().find(|l| l.id == id)
            {
                if d.x != 0.0 && d.y == 0.0 {
                    l.turn += d.x * 0.004;
                } else {
                    l.scale = (l.scale * (d.y * 0.0022).exp()).clamp(0.02, 80.0);
                }
                (t.busy, t.changed) = (true, true);
            }
        }
        // keys
        if let Some(id) = self.sel
            && !ui.ctx().egui_wants_keyboard_input()
        {
            let (del, dup, up, dn, step) = ui.input(|i| {
                let n = if i.modifiers.shift { 10.0 } else { 1.0 };
                let a = |k, x: f32, y: f32| if i.key_pressed(k) { Vec2::new(x, y) * n } else { Vec2::ZERO };
                (
                    i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                    i.modifiers.command && i.key_pressed(Key::D),
                    i.modifiers.command && i.key_pressed(Key::ArrowUp),
                    i.modifiers.command && i.key_pressed(Key::ArrowDown),
                    if i.modifiers.command { Vec2::ZERO } else { a(Key::ArrowLeft, -1.0, 0.0) + a(Key::ArrowRight, 1.0, 0.0) + a(Key::ArrowUp, 0.0, -1.0) + a(Key::ArrowDown, 0.0, 1.0) },
                )
            });
            if del {
                layers.retain(|l| l.id != id);
                self.sel = None;
                t.changed = true;
            } else if dup {
                self.copy(layers, id, 18.0 / vs);
                t.changed = true;
            } else if up || dn {
                t.changed |= raise(layers, id, up);
            } else if step != Vec2::ZERO
                && let Some(l) = layers.iter_mut().find(|l| l.id == id)
            {
                l.pos += step / vs;
                t.changed = true;
            }
        }
        t
    }

    pub fn copy(&mut self, layers: &mut Vec<Layer>, id: u64, by: f32) {
        if let Some(mut l) = layers.iter().find(|l| l.id == id).cloned() {
            l.id = new_id();
            l.pos += Vec2::splat(by);
            self.sel = Some(l.id);
            layers.push(l);
        }
    }

    /// The frame and handles around the selected layer, and the snap lines.
    pub fn paint(&self, p: &egui::Painter, layers: &[Layer], tiles: &Tiles, view: Xf, size: Vec2) {
        let line = Stroke::new(1.0, ACCENT());
        if self.snap.0 {
            p.line_segment([view.pos(Vec2::new(size.x / 2.0, 0.0)), view.pos(Vec2::new(size.x / 2.0, size.y))], line);
        }
        if self.snap.1 {
            p.line_segment([view.pos(Vec2::new(0.0, size.y / 2.0)), view.pos(Vec2::new(size.x, size.y / 2.0))], line);
        }
        let Some(l) = self.sel.and_then(|s| layers.iter().find(|l| l.id == s)) else { return };
        let Some(u) = tiles.units(l.id) else { return };
        let v = l.place().then(view);
        let side = if l.flip != view.mirrored() { -1.0 } else { 1.0 };
        let c = v.pos(Vec2::ZERO);
        let q: Vec<egui::Pos2> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .iter()
            .map(|(x, y)| {
                let d = v.pos(Vec2::new(u.x * x * side, u.y * y) / 2.0) - c;
                c + d * ((d.length() + 9.0) / d.length().max(1.0)).max(26.0 / d.length().max(1.0))
            })
            .collect();
        let mut ring = q.clone();
        ring.push(q[0]);
        p.add(egui::Shape::line(ring.clone(), Stroke::new(3.0, Color32::from_black_alpha(70))));
        p.add(egui::Shape::dashed_line(&ring, Stroke::new(1.5, Color32::WHITE), 6.0, 4.0));
        let k = flow::on(p.ctx(), egui::Id::unique(("layer_handles", l.id)), true, 0.12);
        for (at, icon, fill) in [(q[0], icons::X, Color32::from_rgb(0xe5, 0x39, 0x35)), (q[1], icons::COPY, Color32::from_gray(60)), (q[2], icons::ARROWS_CLOCKWISE, ACCENT())] {
            p.circle_filled(at + Vec2::new(0.0, 1.0), 12.0 * k, Color32::from_black_alpha(80));
            p.circle_filled(at, 11.0 * k, fill);
            p.circle_stroke(at, 11.0 * k, Stroke::new(1.5, Color32::WHITE));
            paint_icon(p, at, icon, 12.0 * k, Color32::WHITE, icon != icons::X);
        }
    }
}

/// One step up or down in the pile.
pub(crate) fn raise(layers: &mut [Layer], id: u64, up: bool) -> bool {
    let Some(i) = layers.iter().position(|l| l.id == id) else { return false };
    let j = if up { i + 1 } else { i.wrapping_sub(1) };
    if j < layers.len() {
        layers.swap(i, j);
        return true;
    }
    false
}

// ───────────── controls ─────────────

/// Sliders that can be seen on every style's cards: a grey track.
pub(crate) fn clear_sliders(ui: &mut egui::Ui) {
    let v = ui.visuals_mut();
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.bg_fill = CARD().lerp_to_gamma(MUTED(), 0.45).to_opaque();
    }
}

/// Round colour buttons and a free choice at the end.
pub(crate) fn colors(ui: &mut egui::Ui, cur: &mut Rgb) -> bool {
    let mut changed = false;
    ui.spacing_mut().item_spacing.x = 3.0;
    for c in PALETTE {
        let (r, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
        let on = flow::on(ui.ctx(), resp.id, c == *cur, 0.15);
        let hov = flow::on(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.1);
        let p = ui.painter();
        p.circle_filled(r.center(), 7.5 + 1.2 * hov - on, Color32::from_rgb(c[0], c[1], c[2]));
        p.circle_stroke(r.center(), 7.5 + 1.2 * hov - on, Stroke::new(1.0, Color32::from_gray(128)));
        if on > 0.01 {
            p.circle_stroke(r.center(), 10.0, Stroke::new(2.0 * on, ACCENT()));
        }
        if resp.clicked() {
            *cur = c;
            changed = true;
        }
    }
    ui.scope(|ui| {
        ui.spacing_mut().interact_size = Vec2::new(24.0, 20.0);
        changed |= ui.color_edit_button_srgb(cur).on_hover_text("Any colour").changed();
    });
    changed
}

/// Everything about a text: words, font, style, colours.
pub(crate) fn text_controls(ui: &mut egui::Ui, t: &mut TextLayer, focus: bool) -> bool {
    let mut ch = false;
    let r = ui.add(egui::TextEdit::multiline(&mut t.text).desired_rows(1).desired_width(ui.available_width().min(300.0)).hint_text("Your text"));
    if focus {
        r.request_focus();
        let mut st = egui::TextEdit::load_state(ui.ctx(), r.id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(t.text.chars().count()))));
        st.store(ui.ctx(), r.id);
    }
    ch |= r.changed();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(4.0);
        for (i, (name, _)) in FONTS.iter().enumerate() {
            if chip(ui, name, t.font == i).clicked() {
                t.font = i;
                ch = true;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(4.0);
        for (s, name) in TEXT_STYLES {
            if chip(ui, name, t.style == s).clicked() {
                t.style = s;
                ch = true;
            }
        }
    });
    ui.horizontal_wrapped(|ui| ch |= colors(ui, &mut t.color));
    if t.style != TextStyle::Plain {
        ui.horizontal(|ui| {
            let mut c = t.second.unwrap_or_else(|| if t.style == TextStyle::Neon { t.color } else { against(t.color) });
            ui.label(RichText::new(match t.style { TextStyle::Outline => "Outline", TextStyle::Label => "Label", TextStyle::Neon => "Glow", _ => "Shadow" }).size(12.5).color(MUTED()));
            if ui.color_edit_button_srgb(&mut c).changed() {
                t.second = Some(c);
                ch = true;
            }
            if t.second.is_some() && ui.small_button("Auto").clicked() {
                t.second = None;
                ch = true;
            }
        });
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = 110.0;
        ch |= ui.add(egui::Slider::new(&mut t.bend, -1.0..=1.0).show_value(false).text("bend")).changed();
        if t.bend != 0.0 && ui.small_button("Straight").clicked() {
            t.bend = 0.0;
            ch = true;
        }
        if t.text.contains('\n') {
            for (i, name) in ["Left", "Middle", "Right"].iter().enumerate() {
                if ui.selectable_label(t.align == i as u8, *name).clicked() {
                    t.align = i as u8;
                    ch = true;
                }
            }
        }
    });
    ch
}

impl App {
    /// Emoji (with search) and your own stickers to put on a picture.
    pub(super) fn decor_picker(&mut self, ui: &mut egui::Ui, query: &mut String, height: f32) -> Option<Kind> {
        let ctx = ui.ctx().clone();
        let mut out = None;
        ui.add(egui::TextEdit::singleline(query).hint_text("Search emoji").desired_width(ui.available_width()));
        const FIRST: [&str; 40] = [
            "😂", "🔥", "💀", "❤️", "👍", "😭", "😎", "🥺", "✨", "💯", "🤡", "😡", "🙏", "👀", "🎉", "⭐", "😍", "🤣", "😱", "🥳", "👑", "💔", "🤝", "😈", "💩", "🤔", "😴", "🫡", "🎂", "☠️", "💥", "💢", "💤", "💦", "🕶️", "🎩", "🌹", "⚡", "🌈", "➡️",
        ];
        let q = query.trim().to_lowercase();
        let list: Vec<&str> = if q.is_empty() { FIRST.to_vec() } else { emojis::iter().filter(|e| e.name().contains(&q) || e.shortcodes().any(|s| s.contains(&q))).map(|e| e.as_str()).take(60).collect() };
        egui::ScrollArea::vertical().id_salt("decor").max_height(height).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                for e in list {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let hov = flow::on(ui.ctx(), resp.id, resp.hovered(), 0.1);
                    ui.painter().rect_filled(r, 9.0, SELECTED().gamma_multiply(hov));
                    if let Some(png) = picker::photo_emoji(e) {
                        if let Some(t) = self.texture(&ctx, &format!("emp:{e}"), 72, || Some(png.to_vec())) {
                            let b = r.shrink(5.0 - 2.0 * hov);
                            let s = t.size_vec2();
                            egui::Image::new(&t).paint_at(ui, egui::Rect::from_center_size(b.center(), s * (b.width() / s.x.max(s.y))));
                        }
                        if resp.clicked()
                            && let Ok(img) = image::load_from_memory(png)
                        {
                            out = Some(Kind::Picture(Arc::new(img.to_rgba8())));
                        }
                    }
                }
            });
            // your own emoji, all of them, whatever they stand for
            let own = if q.is_empty() && picker::CUSTOM_ON_PHOTOS.load(Ordering::Relaxed) { picker::custom_emoji_list() } else { vec![] };
            if !own.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new("Your emoji").font(bold(12.5)).color(MUTED()));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                    for (code, f) in own.iter().take(300) {
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        let hov = flow::on(ui.ctx(), resp.id, resp.hovered(), 0.1);
                        ui.painter().rect_filled(r, 9.0, SELECTED().gamma_multiply(hov));
                        let f2 = f.clone();
                        if let Some(t) = self.texture(&ctx, &format!("cem:{}", f.display()), 64, move || std::fs::read(f2).ok()) {
                            let b = r.shrink(5.0 - 2.0 * hov);
                            let s = t.size_vec2();
                            egui::Image::new(&t).paint_at(ui, egui::Rect::from_center_size(b.center(), s * (b.width() / s.x.max(s.y))));
                        }
                        if resp.on_hover_text(code).clicked()
                            && let Some(img) = std::fs::read(f).ok().and_then(|b| media::load_picture(&b))
                        {
                            let i = image::DynamicImage::ImageRgba8(img);
                            let i = if i.width().max(i.height()) > 1024 { i.thumbnail(1024, 1024) } else { i };
                            out = Some(Kind::Picture(Arc::new(i.into_rgba8())));
                        }
                    }
                });
            }
            let mine: Vec<String> = db::list_stickers(&self.db, 40).unwrap_or_default().into_iter().filter_map(|s| s.path).filter(|p| std::path::Path::new(p).exists()).collect();
            if !mine.is_empty() && q.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new("Your stickers").font(bold(12.5)).color(MUTED()));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                    for f in mine {
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::click());
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        let hov = flow::on(ui.ctx(), resp.id, resp.hovered(), 0.1);
                        ui.painter().rect_filled(r, 9.0, SELECTED().gamma_multiply(hov));
                        let f2 = f.clone();
                        if let Some(t) = self.texture(&ctx, &format!("pk:{f}"), 160, move || std::fs::read(f2).ok()) {
                            egui::Image::new(&t).paint_at(ui, r.shrink(4.0));
                        }
                        if resp.clicked()
                            && let Ok(img) = std::fs::read(&f).map_err(|_| ()).and_then(|b| image::load_from_memory(&b).map_err(|_| ()))
                        {
                            out = Some(Kind::Picture(Arc::new(img.to_rgba8())));
                        }
                    }
                });
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms_undo_themselves() {
        let x = Xf::scale(-2.0, 2.0).then(Xf::turn(0.7)).then(Xf::shift(Vec2::new(30.0, -9.0)));
        let p = Vec2::new(12.0, 5.0);
        assert!((x.back().apply(x.apply(p)) - p).length() < 1e-3);
        assert!((x.size() - 2.0).abs() < 1e-4 && x.mirrored());
    }

    #[test]
    fn motions_loop() {
        for (m, name) in MOTIONS {
            let (a, b) = (m.at(0.0, 1.0, 100.0), m.at(1.0, 1.0, 100.0));
            for p in [Vec2::new(50.0, 50.0), Vec2::new(-50.0, 20.0)] {
                assert!((a.apply(p) - b.apply(p)).length() < 0.5, "{name} jumps");
            }
        }
    }

    #[test]
    fn a_layer_lands_where_it_is_put() {
        let mut out = RgbaImage::from_pixel(200, 100, Rgba([0, 0, 0, 255]));
        let red = Arc::new(RgbaImage::from_pixel(50, 50, Rgba([255, 0, 0, 255])));
        // 100 units long at scale 1: 20 px here
        let l = Layer::new(Kind::Picture(red), Vec2::new(150.0, 30.0), 0.2);
        stamp(&mut out, &l, Xf::ONE, None, None);
        assert_eq!(out.get_pixel(150, 30).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(135, 30).0, [0, 0, 0, 255]);
        assert_eq!(out.get_pixel(150, 45).0, [0, 0, 0, 255]);
    }

    #[test]
    fn blur_covers_only_its_stroke() {
        // black and white stripes 2 px wide
        let img = RgbaImage::from_fn(200, 200, |x, _| if x / 2 % 2 == 0 { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 255]) });
        for pen in [Pen::Blur, Pen::Pixel] {
            let mut out = img.clone();
            let l = Layer::stroke(pen, &[Vec2::new(60.0, 100.0), Vec2::new(140.0, 100.0)], 40.0, [0; 3]);
            stamp(&mut out, &l, Xf::ONE, None, Some((&img, 1.0)));
            for x in 70..130 {
                let v = out.get_pixel(x, 100).0[0];
                assert!((60..200).contains(&v), "{pen:?} {x}: {v}");
            }
            assert_eq!(out.get_pixel(100, 20), img.get_pixel(100, 20));
        }
    }

    #[test]
    fn text_styles_draw_something() {
        for (style, name) in TEXT_STYLES {
            for bend in [0.0, 0.8, -0.5] {
                let t = TextLayer { text: "Merhaba 🎉\nşey".into(), font: 1, style, color: [255, 255, 255], second: None, align: 1, bend };
                let img = draw_text(&t, 40.0);
                let n = img.pixels().filter(|p| p.0[3] > 128).count();
                assert!(n > 800, "{name} {bend}: {n}");
            }
        }
    }

    #[test]
    fn undo_and_redo() {
        let mut p = 1;
        let mut h = History::new(&p);
        for v in [2, 3] {
            p = v;
            h.touched = true;
            h.tick(&p, true);
        }
        assert!(h.undo(&mut p) && p == 2);
        assert!(h.undo(&mut p) && p == 1);
        assert!(!h.undo(&mut p));
        assert!(h.redo(&mut p) && p == 2);
        p = 9;
        h.touched = true;
        h.tick(&p, true);
        assert!(!h.can_redo() && h.undo(&mut p) && p == 2);
    }
}
