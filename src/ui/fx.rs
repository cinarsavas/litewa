//! Motion & effects: eased transitions, particles, click ripples, shimmer, typing dots.
//! Everything respects the Animations setting (Full / Reduced / Off).

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnimLevel {
    Off,
    Reduced,
    Full,
}

impl AnimLevel {
    pub(crate) fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Off,
            1 => Self::Reduced,
            _ => Self::Full,
        }
    }
    pub(crate) fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Reduced => 1,
            Self::Full => 2,
        }
    }
}


struct Particle {
    pos: egui::Pos2,
    vel: Vec2,
    life: f32,
    max: f32,
    size: f32,
    spin: f32,
    tex: TextureHandle,
}

#[derive(Default)]
pub(crate) struct Fx {
    particles: Vec<Particle>,
    at: f64,
}

/// Animations turned off (for helpers that don't have the App).
pub(crate) static ANIM_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Ease-out cubic.
pub(crate) fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Ease-out with a little overshoot (for "pop" effects).
pub(crate) fn ease_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    // a barely-there overshoot: settles, doesn't bounce
    let c1 = 0.45;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

impl App {
    pub(super) fn anim_secs(&self, full: f32) -> f32 {
        match self.anim {
            AnimLevel::Off => 0.0,
            AnimLevel::Reduced => full * 0.6,
            AnimLevel::Full => full,
        }
    }

    /// A value that glides to `target` on a spring.
    pub(super) fn anim_value(&self, ctx: &egui::Context, id: impl std::hash::Hash + std::fmt::Debug, target: f32, secs: f32) -> f32 {
        motion::go(ctx, egui::Id::unique(id), target, Tuning::new(secs * 1.4, 0.84)).0
    }

    /// 0..1, fading with `on`.
    pub(super) fn anim_bool(&self, ctx: &egui::Context, id: impl std::hash::Hash + std::fmt::Debug, on: bool, secs: f32) -> f32 {
        flow::on(ctx, egui::Id::unique(id), on, secs)
    }

    /// Hover highlight: fades in and out, but leaves no trail while a list scrolls by.
    pub(super) fn anim_hover(&self, ctx: &egui::Context, id: impl std::hash::Hash + std::fmt::Debug, on: bool) -> f32 {
        let scrolling = self.wheel_pending != Vec2::ZERO;
        flow::on(ctx, egui::Id::unique(id), on, if !on && scrolling { 0.0 } else { 0.1 })
    }

    fn particles_on(&self) -> bool {
        self.anim == AnimLevel::Full
    }

    /// Floating emoji that fan out upwards (reacting).
    pub(super) fn fx_emoji(&mut self, ctx: &egui::Context, at: egui::Pos2, emoji: &str) {
        if !self.particles_on() {
            return;
        }
        let Some(png) = picker::twemoji(emoji) else { return };
        let Some(tex) = self.texture(ctx, &format!("em:{emoji}"), 72, || Some(png.to_vec())) else { return };
        for _ in 0..7 {
            self.fx.particles.push(Particle {
                pos: at,
                vel: Vec2::new((fastrand_f32() - 0.5) * 160.0, -120.0 - fastrand_f32() * 160.0),
                life: 0.0,
                max: 0.8 + fastrand_f32() * 0.5,
                size: 16.0 + fastrand_f32() * 14.0,
                spin: (fastrand_f32() - 0.5) * 4.0,
                tex: tex.clone(),
            });
        }
    }

    /// Paint and advance all live effects on the foreground layer.
    pub(super) fn fx_paint(&mut self, ctx: &egui::Context) {
        if self.fx.particles.is_empty() {
            return;
        }
        // (another pass of the same frame must not move them twice)
        let at = motion::now();
        let dt = if self.fx.at == at { 0.0 } else { ctx.input(|i| i.stable_dt).min(0.05) };
        self.fx.at = at;
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("litewa_fx")));
        self.fx.particles.retain_mut(|p| {
            p.life += dt;
            if p.life >= p.max {
                return false;
            }
            p.vel.y += 260.0 * dt; // gravity
            p.vel *= 1.0 - 1.8 * dt; // drag
            p.pos += p.vel * dt;
            let k = 1.0 - p.life / p.max;
            let s = p.size * (0.6 + 0.4 * ease_back((p.life / 0.25).min(1.0)));
            let rect = egui::Rect::from_center_size(p.pos, Vec2::splat(s));
            let rot = egui::emath::Rot2::from_angle(p.spin * p.life);
            let mut mesh = egui::Mesh::with_texture(p.tex.id());
            mesh.add_rect_with_uv(rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(k));
            mesh.rotate(rot, rect.center());
            painter.add(mesh);
            true
        });
        ctx.request_repaint();
    }
}

// ───────────── send animations ─────────────
// A sent message starts where it was made (the message box, the photo you edited, the sticker you
// picked) and ends exactly where its bubble lives. Everything moves on the same springs as the
// rest of the app. The real bubble stays invisible until the flight ends; we draw (a) a copy of
// it on its own layer with a transform, and/or (b) extra shapes.

/// (number it's stored under, name, what it does), in the order they're offered.
pub(crate) const SEND_ANIMS: [(u8, &str, &str); 8] = [
    (7, "Lift", "What you typed lifts out of the message box and becomes the bubble"),
    (0, "Paper plane", "The plane on the send button flies to the message's spot and unfolds into it"),
    (1, "Glide", "The bubble leaves the button small, glides along an arc and lands softly"),
    (2, "Morph", "The send button flows into the message bubble like a drop"),
    (3, "Spring", "Launches out of the button and bounces before settling"),
    (4, "Slingshot", "Pulls back, then snaps into place"),
    (5, "Soap bubble", "Floats up like a soap bubble and pops into the message"),
    (6, "Fade up", "Subtle: rises a little and fades in"),
];

/// Where a message comes from.
pub(crate) enum From {
    Button,
    /// typed: the text, where it stood, and how wide it could run
    Text { text: String, at: egui::Pos2, wrap: f32 },
    /// a photo or sticker that is on the screen already
    Picture(egui::Rect),
}

/// The picture a photo or sticker flies as, taken from the screen when it was sent.
pub(crate) struct Ghost {
    pub shapes: Vec<egui::epaint::ClippedShape>,
    /// keeps its textures alive
    pub _keep: Vec<Box<dyn std::any::Any>>,
}

pub(crate) struct Launch {
    pub at: Moment,
    pub btn: egui::Pos2,
    pub from: From,
    pub ghost: Option<Ghost>,
}

impl Launch {
    pub fn plain(btn: egui::Pos2) -> Self {
        Self { at: Moment::now(), btn, from: From::Button, ghost: None }
    }
    /// Photos and stickers always travel from where they are.
    fn style(&self, picked: u8) -> u8 {
        match self.from {
            From::Picture(_) => PICTURE,
            From::Button if picked == 7 => 1,
            _ => picked,
        }
    }
    /// How long it takes (s).
    pub fn secs(&self, picked: u8) -> f32 {
        match self.style(picked) {
            0 => 0.95,
            1 => 0.72,
            2 => 0.70,
            3 => 1.05,
            4 => 0.85,
            5 => 1.0,
            7 => 0.62,
            PICTURE => 0.70,
            _ => 0.42,
        }
    }
}

const PICTURE: u8 = 100;

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    motion::smoothstep(e0, e1, x)
}
/// Spring from 0 to 1, `t` seconds after it was let go.
fn spring(t: f32, response: f32, damping: f32) -> f32 {
    if t <= 0.0 { 0.0 } else { motion::curve(t, Tuning::new(response, damping)) }
}
fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}
fn bezier(a: egui::Pos2, c: egui::Pos2, b: egui::Pos2, t: f32) -> egui::Pos2 {
    let u = 1.0 - t;
    egui::pos2(u * u * a.x + 2.0 * u * t * c.x + t * t * b.x, u * u * a.y + 2.0 * u * t * c.y + t * t * b.y)
}
fn bezier_tangent(a: egui::Pos2, c: egui::Pos2, b: egui::Pos2, t: f32) -> Vec2 {
    2.0 * (1.0 - t) * (c - a) + 2.0 * t * (b - c)
}
/// Control point that bows the path to the left/up of the straight line.
fn arc_ctrl(from: egui::Pos2, to: egui::Pos2, bow: f32) -> egui::Pos2 {
    let mid = from + (to - from) * 0.5;
    let d = to - from;
    let n = Vec2::new(d.y, -d.x).normalized(); // perpendicular
    let n = if n.x > 0.0 { -n } else { n }; // bow towards the left (into the chat)
    mid + n * bow * d.length().min(500.0) / 500.0 + Vec2::new(0.0, -bow * 0.35)
}

/// Copy-of-bubble transform: scale `s` about the bubble centre, bubble centre placed at `q`.
fn place(to: egui::Rect, q: egui::Pos2, s: f32) -> egui::emath::TSTransform {
    egui::emath::TSTransform::new(q.to_vec2() - to.center().to_vec2() * s, s)
}

/// Text inside a bubble starts this far from its corner.
const INSET: Vec2 = Vec2::new(11.0, 7.0);

/// The flowing body of "Lift" and "Morph" at `t` seconds.
fn body(style: u8, t: f32, l: &Launch, to: egui::Rect) -> egui::Rect {
    if style == 7
        && let From::Text { at, .. } = &l.from
    {
        // up first, then across: the path bends by itself
        let (x, y) = (spring(t, 0.44, 0.88), spring(t, 0.36, 0.80));
        let from = *at - INSET;
        return egui::Rect::from_min_size(egui::pos2(mix(from.x, to.left(), x), mix(from.y, to.top(), y)), to.size());
    }
    let (p, w, h) = (spring(t, 0.42, 0.84), spring(t, 0.46, 0.74), spring(t, 0.34, 0.70));
    // drawn out along the way while it's fast
    let pull = (1.0 - (p * 2.0 - 1.0).abs()).max(0.0);
    let c = egui::pos2(mix(l.btn.x, to.center().x, p), mix(l.btn.y, to.center().y, spring(t, 0.36, 0.80)));
    let size = Vec2::new(mix(40.0, to.width(), w) * (1.0 - 0.10 * pull), mix(40.0, to.height(), h) * (1.0 + 0.16 * pull));
    egui::Rect::from_center_size(c, size.max(Vec2::splat(12.0)))
}

/// Transform + opacity for the bubble copy `t` seconds in (None = copy not shown yet).
/// `media`: the photo or sticker inside the bubble.
pub(crate) fn fly_copy(picked: u8, t: f32, l: &Launch, to: egui::Rect, media: egui::Rect) -> Option<(egui::emath::TSTransform, f32)> {
    let c = to.center();
    let from = l.btn;
    match l.style(picked) {
        0 => {
            // unfolds where the plane arrives
            let k = t - 0.40;
            (k > 0.0).then(|| (place(to, c, mix(0.25, 1.0, spring(k, 0.38, 0.58))), smoothstep(0.0, 0.12, k)))
        }
        1 => {
            let k = spring(t, 0.46, 0.92);
            let q = bezier(from, arc_ctrl(from, c, 150.0), c, k);
            Some((place(to, q, mix(0.18, 1.0, spring(t, 0.44, 0.72))), smoothstep(0.0, 0.10, t)))
        }
        2 => {
            let b = body(2, t, l, to);
            let s = (b.width() / to.width()).min(b.height() / to.height()).clamp(0.05, 1.2);
            Some((place(to, b.center(), s), smoothstep(0.16, 0.40, t)))
        }
        3 => {
            let q = egui::pos2(mix(from.x, c.x, spring(t, 0.44, 0.62)), mix(from.y, c.y, spring(t, 0.40, 0.46)));
            Some((place(to, q, mix(0.25, 1.0, spring(t, 0.42, 0.50)).max(0.05)), smoothstep(0.0, 0.10, t)))
        }
        4 => {
            const PULL: f32 = 0.17;
            let back = Vec2::new(16.0, 14.0);
            if t < PULL {
                let k = spring(t, 0.20, 1.0);
                return Some((place(to, from + back * k, 0.22 + 0.10 * k), smoothstep(0.0, 0.08, t)));
            }
            let t = t - PULL;
            let q = from + back + (c - from - back) * spring(t, 0.24, 0.66);
            Some((place(to, q, mix(0.32, 1.0, spring(t, 0.34, 0.48))), 1.0))
        }
        5 => {
            // appears when it pops
            let k = t - POP;
            (k > 0.0).then(|| (place(to, c, mix(0.72, 1.0, spring(k, 0.34, 0.50))), smoothstep(0.0, 0.09, k)))
        }
        7 => {
            let b = body(7, t, l, to);
            // comes a little closer on the way
            let s = 1.0 + 0.045 * (std::f32::consts::PI * smoothstep(0.10, 0.50, t)).sin();
            Some((place(to, b.center(), s), smoothstep(0.0, 0.08, t)))
        }
        PICTURE => {
            // the bubble forms around the picture, which stays exactly in its place in it
            let r = picture(t, l, media);
            let s = (r.width() / media.width().max(1.0)).max(0.02);
            let shown = if l.ghost.is_some() { smoothstep(0.20, 0.38, t) } else { smoothstep(0.0, 0.1, t) };
            Some((place(media, r.center(), s), shown))
        }
        _ => {
            let k = spring(t, 0.34, 1.0);
            Some((place(to, c + Vec2::new(0.0, 28.0 * (1.0 - k)), 0.94 + 0.06 * k), smoothstep(0.0, 0.9, k)))
        }
    }
}

const POP: f32 = 0.62;

/// Where the bubble of a photo is on its way from its big picture.
fn picture(t: f32, l: &Launch, to: egui::Rect) -> egui::Rect {
    let From::Picture(r) = l.from else { return to };
    let (x, y, s) = (spring(t, 0.42, 0.86), spring(t, 0.36, 0.84), spring(t, 0.40, 0.80));
    egui::Rect::from_center_size(egui::pos2(mix(r.center().x, to.center().x, x), mix(r.center().y, to.center().y, y)), r.size() + (to.size() - r.size()) * s)
}

/// Extra shapes: the text, the plane, the drop, the soap bubble, the photo on its way.
pub(crate) fn fly_extras(p: &egui::Painter, picked: u8, t: f32, l: &Launch, to: egui::Rect, media: egui::Rect, fill: Color32) {
    let c = to.center();
    let from = l.btn;
    match l.style(picked) {
        0 => {
            // the send button's own white plane: lifts off, follows a curve with its nose along
            // the path, then shrinks into the bubble as it unfolds
            let ctrl = arc_ctrl(from, c, 190.0);
            let k = spring(t, 0.50, 1.0);
            let pos = bezier(from, ctrl, c, k);
            let tan = bezier_tangent(from, ctrl, c, k.clamp(0.02, 0.98));
            let fade = 1.0 - smoothstep(0.38, 0.52, t);
            if fade <= 0.0 {
                return;
            }
            let size = (22.0 + 14.0 * (std::f32::consts::PI * k).sin()) * (0.5 + 0.5 * fade);
            // PAPER_PLANE_RIGHT points right (0°): rotate along the tangent, but start level
            let ang = tan.y.atan2(tan.x) * smoothstep(0.0, 0.16, t);
            let rot = egui::emath::Rot2::from_angle(ang);
            let white = Color32::WHITE.gamma_multiply(fade);
            let g = p.layout_no_wrap(icons::PAPER_PLANE_RIGHT.to_string(), icof(size), white);
            // TextShape rotates around its top-left corner → rotate the offset ourselves
            let tl = pos + rot * (-(g.size() / 2.0));
            // dark halo so the white plane reads on any wallpaper
            let dark = Color32::from_black_alpha((110.0 * fade) as u8);
            let gs = p.layout_no_wrap(icons::PAPER_PLANE_RIGHT.to_string(), icof(size), dark);
            for o in [Vec2::new(1.5, 1.5), Vec2::new(-1.0, 1.0), Vec2::new(1.0, -1.0)] {
                p.add(egui::epaint::TextShape::new(tl + o, gs.clone(), dark).with_angle(ang));
            }
            p.add(egui::epaint::TextShape::new(tl, g, white).with_angle(ang));
        }
        2 => {
            let b = body(2, t, l, to);
            let a = 1.0 - smoothstep(0.26, 0.46, t);
            if a > 0.0 {
                let col = ACCENT().lerp_to_gamma(fill, smoothstep(0.04, 0.30, t));
                let radius = mix(20.0, 14.0, smoothstep(0.1, 0.45, t)).min(b.height() / 2.0).min(b.width() / 2.0);
                if style::real_glass() {
                    p.add(style::glass_shape_ex(b, radius, col.gamma_multiply(0.85), style::Glass::Bar, a));
                } else {
                    p.rect_filled(b, radius, col.gamma_multiply(a));
                }
            }
        }
        5 => {
            let r1 = (to.height() * 0.8).clamp(28.0, 70.0);
            if t < POP {
                // rising, wobbling soap bubble
                let k = spring(t, 0.62, 1.0);
                let pos = from + (c - from) * k + Vec2::new((t * 11.0).sin() * 9.0 * (1.0 - k), 0.0);
                let r = mix(14.0, r1, spring(t, 0.5, 0.7));
                let sq = 1.0 + 0.07 * (t * 19.0).sin();
                let rr = egui::Rect::from_center_size(pos, Vec2::new(r * 2.0 * sq, r * 2.0 / sq));
                if style::real_glass() {
                    p.add(style::glass_shape_ex(rr, r / sq.max(1.0 / sq), ACCENT().gamma_multiply(0.18), style::Glass::Bar, 1.0));
                } else {
                    p.rect_filled(rr, r, ACCENT().gamma_multiply(0.16));
                    p.rect_stroke(rr, r, Stroke::new(1.5, ACCENT().gamma_multiply(0.7)), egui::StrokeKind::Middle);
                }
                p.circle_filled(pos + Vec2::new(-r * 0.35, -r * 0.4), r * 0.17, Color32::from_white_alpha(150));
            } else {
                // pop: a ring and a few drops
                let k = spring(t - POP, 0.34, 1.0);
                let a = 1.0 - k;
                if a > 0.01 {
                    let r = r1 + 36.0 * k;
                    p.circle_stroke(c, r, Stroke::new(2.5 * a, ACCENT().gamma_multiply(a)));
                    for i in 0..9 {
                        let d = Vec2::angled(i as f32 / 9.0 * std::f32::consts::TAU + 0.2);
                        p.circle_filled(c + d * (r + 7.0 + (i % 3) as f32 * 5.0 * k), 2.8 * a, ACCENT().gamma_multiply(a));
                    }
                }
            }
        }
        7 => {
            // the words themselves, until the bubble around them has formed
            if let From::Text { text, wrap, .. } = &l.from {
                let b = body(7, t, l, to);
                typed(p, text, b.min + INSET, *wrap, 1.0 - smoothstep(0.02, 0.09, t));
            }
        }
        PICTURE => {
            if let (Some(g), From::Picture(r0)) = (&l.ghost, &l.from) {
                let r = picture(t, l, media);
                let a = 1.0 - smoothstep(0.44, 0.60, t);
                let s = (r.width() / r0.width()).min(r.height() / r0.height());
                g.paint(p, *r0, r.center(), s, a);
            }
        }
        _ => {}
    }
}

/// While the message is still on its way into the chat: it stays where it was, so nothing blinks.
pub(crate) fn waiting(p: &egui::Painter, picked: u8, l: &Launch) {
    match &l.from {
        From::Text { text, at, wrap } if l.style(picked) == 7 => typed(p, text, *at, *wrap, 1.0),
        From::Picture(r) => {
            if let Some(g) = &l.ghost {
                g.paint(p, *r, r.center(), 1.0, 1.0);
            }
        }
        _ => {}
    }
}

fn typed(p: &egui::Painter, text: &str, at: egui::Pos2, wrap: f32, a: f32) {
    if a > 0.0 {
        let col = TEXT().gamma_multiply(a);
        let g = p.layout(text.to_string(), FontId::proportional(15.5), col, wrap);
        p.galley(at, g, col);
    }
}

impl Ghost {
    fn paint(&self, p: &egui::Painter, r0: egui::Rect, center: egui::Pos2, scale: f32, a: f32) {
        if a <= 0.0 {
            return;
        }
        let xf = egui::emath::TSTransform::new(center.to_vec2() - r0.center().to_vec2() * scale, scale);
        for cs in &self.shapes {
            let mut s = cs.shape.clone();
            s.transform(xf);
            flow::fade(&mut s, a);
            p.with_clip_rect(xf * cs.clip_rect).add(s);
        }
    }
}

impl App {
    /// Something was sent: its bubble starts from here once it's in the chat.
    pub(super) fn launch(&mut self, from: From, ghost: Option<Ghost>) {
        self.pending_fly = Some(Launch { at: Moment::now(), btn: self.send_btn, from, ghost });
        self.plane_launch = Some(Moment::now());
    }

    /// A sticker flies out of the place it was picked from.
    pub(super) fn launch_picture(&mut self, rect: egui::Rect, tex: &TextureHandle) {
        let mut m = egui::Mesh::with_texture(tex.id());
        m.add_rect_with_uv(rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
        let ghost = Ghost { shapes: vec![egui::epaint::ClippedShape { clip_rect: egui::Rect::EVERYTHING, shape: egui::Shape::mesh(m), transform_after_tessellation: egui::emath::TSTransform::IDENTITY }], _keep: vec![Box::new(tex.clone())] };
        self.launch(From::Picture(rect), Some(ghost));
    }
}

/// Moving highlight over a loading placeholder.
pub(super) fn shimmer(ui: &egui::Ui, rect: egui::Rect, radius: f32) {
    let p = ui.painter();
    p.rect_filled(rect, radius, SELECTED());
    let t = (ui.input(|i| i.time) as f32 * 0.8).fract();
    let band = rect.width() * 0.35;
    let x = rect.left() - band + t * (rect.width() + band * 2.0);
    let steps = 8;
    for i in 0..steps {
        let f = i as f32 / steps as f32;
        let a = (1.0 - (f * 2.0 - 1.0).abs()) * 0.10;
        let r = egui::Rect::from_min_max(egui::pos2(x + band * f, rect.top()), egui::pos2(x + band * (f + 1.0 / steps as f32), rect.bottom()))
            .intersect(rect);
        if r.width() > 0.0 {
            p.rect_filled(r, 0.0, Color32::WHITE.gamma_multiply(a));
        }
    }
    ui.ctx().request_repaint();
}

/// Three bouncing dots (typing indicator).
pub(super) fn typing_dots(ui: &egui::Ui, left_center: egui::Pos2, color: Color32) -> f32 {
    let t = ui.input(|i| i.time) as f32;
    for i in 0..3 {
        let ph = t * 6.0 - i as f32 * 0.7;
        let y = -ph.sin().max(0.0) * 3.5;
        ui.painter().circle_filled(left_center + Vec2::new(4.0 + i as f32 * 8.0, y), 2.6, color);
    }
    ui.ctx().request_repaint();
    26.0
}

fn fastrand_f32() -> f32 {
    use std::cell::Cell;
    thread_local!(static S: Cell<u64> = const { Cell::new(0x9e37_79b9_7f4a_7c15) });
    S.with(|s| {
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        (x >> 40) as f32 / (1u64 << 24) as f32
    })
}

impl App {
    /// 0→1 with a small overshoot, starting the first time `key` is seen (badges, ticks,
    /// reactions pop in when they appear or change).
    pub(super) fn pop_in(&mut self, ctx: &egui::Context, key: impl std::hash::Hash, secs: f32) -> f32 {
        use std::hash::Hasher;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut h);
        let k = h.finish();
        if self.pops.len() > 4000 {
            self.pops.retain(|_, t| t.elapsed().as_secs_f32() < 2.0);
        }
        // things already there when the app starts or a chat opens don't pop, only changes do
        let quiet = self.chat_opened.elapsed().as_secs_f32() < 0.6;
        let t = *self.pops.entry(k).or_insert_with(|| {
            let now = Moment::now();
            if quiet { Moment::past() } else { now }
        });
        // it swells past its size and settles, like a drop
        let (tuning, t) = (Tuning::new(secs * 1.25, 0.55), t.secs());
        if t > secs * 5.0 {
            return 1.0;
        }
        ctx.request_repaint();
        motion::curve(t, tuning)
    }
}

impl App {
    /// Style / theme change: the old look is captured first and cross-fades into the new one.
    pub(super) fn change_look(&mut self, ctx: &egui::Context, style: Option<u8>, theme: Option<u8>) {
        if self.anim == AnimLevel::Off || super::liquid::GL_BROKEN.load(std::sync::atomic::Ordering::Relaxed) {
            self.apply_look(ctx, style, theme);
            return;
        }
        let (s0, t0) = self.pending_look.take().unwrap_or((None, None));
        self.pending_look = Some((style.or(s0), theme.or(t0)));
        ctx.request_repaint();
    }

    pub(super) fn apply_look(&mut self, ctx: &egui::Context, style: Option<u8>, theme: Option<u8>) {
        use std::sync::atomic::Ordering;
        if let Some(s) = style {
            super::style::STYLE.store(s, Ordering::Relaxed);
            let _ = crate::db::kv_set(&self.db, "style", &s.to_string());
            super::setup_fonts(ctx, super::FONT_SCALE);
            self.row_h.clear();
            self.bubble_w.clear();
        }
        if let Some(t) = theme {
            super::THEME.store(t, Ordering::Relaxed);
            let _ = crate::db::kv_set(&self.db, "theme", &t.to_string());
        }
        super::apply_visuals(ctx);
    }

    /// Start of a frame: apply a look change whose "before" picture was captured last frame.
    pub(super) fn look_frame_start(&mut self, ctx: &egui::Context) {
        if self.look_captured {
            self.look_captured = false;
            if let Some((s, t)) = self.pending_look.take() {
                self.apply_look(ctx, s, t);
                self.look_fade = Some(Moment::now());
            }
        }
    }

    /// End of a frame: capture for a pending change, or draw the fading "before" picture.
    pub(super) fn look_frame_end(&mut self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        let top = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("look_fade")));
        if self.pending_look.is_some() && !self.look_captured {
            top.add(super::liquid::capture(screen));
            self.look_captured = true;
            ctx.request_repaint();
            return;
        }
        if let Some(t) = self.look_fade {
            let k = t.elapsed().as_secs_f32() / self.anim_secs(0.4).max(0.001);
            if k >= 1.0 {
                self.look_fade = None;
            } else {
                top.add(super::liquid::fade_overlay(screen, 1.0 - ease(k)));
                ctx.request_repaint();
            }
        }
    }
}
