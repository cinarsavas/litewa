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

    /// 0..1 eased progress of a boolean transition.
    pub(super) fn anim_value(&self, ctx: &egui::Context, id: impl std::hash::Hash + std::fmt::Debug, target: f32, secs: f32) -> f32 {
        ctx.animate_value_with_time(egui::Id::unique(id), target, self.anim_secs(secs))
    }

    pub(super) fn anim_bool(&self, ctx: &egui::Context, id: impl std::hash::Hash + std::fmt::Debug, on: bool, secs: f32) -> f32 {
        let t = ctx.animate_bool_with_time(egui::Id::unique(id), on, self.anim_secs(secs));
        ease(t)
    }

    /// Hover highlight: fades in, disappears at once (no trails while scrolling).
    pub(super) fn anim_hover(&self, ctx: &egui::Context, id: impl std::hash::Hash + std::fmt::Debug, on: bool) -> f32 {
        let t = ctx.animate_bool_with_time(egui::Id::unique(id), on, if on { self.anim_secs(0.1) } else { 0.0 });
        ease(t)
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
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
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
// Every style starts at the send button and ends exactly where the bubble lives. No trails.
// The real bubble stays invisible until the flight ends; we draw (a) a copy of it on its own
// layer with a transform, and/or (b) extra shapes (paper plane, morphing blob, soap bubble).

pub(crate) const SEND_ANIMS: [(&str, &str); 7] = [
    ("Paper plane", "The plane on the send button flies to the message's spot and unfolds into it"),
    ("Glide", "The bubble leaves the button small, glides along an arc and springs into place"),
    ("Morph", "The send button stretches and morphs into the message bubble"),
    ("Spring", "Bouncy: launches out of the button and overshoots before settling"),
    ("Slingshot", "Pulls back, then snaps into place"),
    ("Soap bubble", "Floats up like a soap bubble and pops into the message"),
    ("Fade up", "Subtle: rises a little and fades in"),
];

pub(crate) fn fly_secs(style: u8) -> f32 {
    match style {
        0 => 0.78,
        1 => 0.52,
        2 => 0.46,
        3 => 0.85,
        4 => 0.62,
        5 => 0.9,
        _ => 0.3,
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}
fn ease_out_expo(t: f32) -> f32 {
    if t >= 1.0 { 1.0 } else { 1.0 - 2f32.powf(-10.0 * t.max(0.0)) }
}
/// Damped spring from 0 to 1 (`zeta` < 1 overshoots).
fn spring(t: f32, zeta: f32, omega: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    let wd = omega * (1.0 - zeta * zeta).max(0.0001).sqrt();
    1.0 - (-zeta * omega * t).exp() * ((wd * t).cos() + zeta * omega / wd * (wd * t).sin())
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

/// Transform + opacity for the bubble copy at progress `t` (None = copy not shown yet).
pub(crate) fn fly_copy(style: u8, t: f32, from: egui::Pos2, to: egui::Rect) -> Option<(egui::emath::TSTransform, f32)> {
    let c = to.center();
    let secs = fly_secs(style);
    let ts = t * secs; // seconds
    match style {
        // paper plane: bubble unfolds at its spot in the last ~40%
        0 => {
            if t < 0.56 {
                return None;
            }
            let k = (t - 0.56) / 0.44;
            let s = 0.35 + 0.65 * spring(k * 0.34, 0.55, 22.0);
            Some((place(to, c, s), smoothstep(0.0, 0.25, k)))
        }
        // glide along an arc, spring at the end
        1 => {
            let ctrl = arc_ctrl(from, c, 140.0);
            let k = ease_in_out(t);
            let q = bezier(from, ctrl, c, k);
            let s = 0.22 + 0.78 * spring(ts, 0.62, 16.0).min(1.08);
            Some((place(to, q, s), smoothstep(0.0, 0.18, t)))
        }
        // morph: the blob does the travelling; text fades in near the end
        2 => {
            if t < 0.55 {
                return None;
            }
            Some((place(to, c, 1.0), smoothstep(0.55, 0.9, t)))
        }
        // spring physics on position and scale
        3 => {
            let k = spring(ts, 0.42, 13.0);
            let q = from + (c - from) * k;
            let s = 0.3 + 0.7 * spring(ts, 0.5, 15.0);
            Some((place(to, q, s.max(0.05)), smoothstep(0.0, 0.12, t)))
        }
        // slingshot: pull back, snap, squash
        4 => {
            let pull = 0.2;
            if t < pull {
                let k = ease_in_out(t / pull);
                let q = from + Vec2::new(10.0, 12.0) * k;
                return Some((place(to, q, 0.2 + 0.08 * k), smoothstep(0.0, 0.5, t / pull)));
            }
            let k = (t - pull) / (1.0 - pull);
            let travel = ease_out_expo(k * 1.25);
            let q = from + Vec2::new(10.0, 12.0) * (1.0 - travel) + (c - from) * travel;
            let settle = spring(k * 0.5, 0.35, 24.0);
            let s = 0.28 + 0.72 * settle;
            Some((place(to, q, s), 1.0))
        }
        // soap bubble: copy appears when it pops
        5 => {
            if t < 0.7 {
                return None;
            }
            let k = (t - 0.7) / 0.3;
            let s = 0.82 + 0.18 * spring(k * 0.27, 0.45, 26.0);
            Some((place(to, c, s), smoothstep(0.0, 0.35, k)))
        }
        // fade up
        _ => {
            let k = fx_ease_out(t);
            Some((place(to, c + Vec2::new(0.0, 26.0 * (1.0 - k)), 0.94 + 0.06 * k), k))
        }
    }
}

fn fx_ease_out(t: f32) -> f32 {
    ease(t)
}

/// Extra shapes for styles that aren't just the bubble (plane, blob, soap bubble).
pub(crate) fn fly_extras(p: &egui::Painter, style: u8, t: f32, from: egui::Pos2, to: egui::Rect, fill: Color32) {
    let c = to.center();
    match style {
        0 => {
            // the send button's own white plane: lifts off, follows a curve with its nose along
            // the path, then shrinks into the bubble as it unfolds
            let ctrl = arc_ctrl(from, c, 180.0);
            let k = ease_in_out((t / 0.62).min(1.0));
            let pos = bezier(from, ctrl, c, k);
            let tan = bezier_tangent(from, ctrl, c, k.clamp(0.02, 0.98));
            let fade = 1.0 - smoothstep(0.52, 0.66, t);
            if fade <= 0.0 {
                return;
            }
            let size = (22.0 + 12.0 * (std::f32::consts::PI * k).sin()) * (0.55 + 0.45 * fade);
            // PAPER_PLANE_RIGHT points right (0°): rotate along the tangent, but start level
            let ang = tan.y.atan2(tan.x) * smoothstep(0.0, 0.25, t);
            let rot = egui::emath::Rot2::from_angle(ang);
            let white = Color32::WHITE.gamma_multiply(fade);
            let g = p.layout_no_wrap(icons::PAPER_PLANE_RIGHT.to_string(), icof(size), white);
            // TextShape rotates around its top-left corner → rotate the offset ourselves
            let tl = pos + rot * (-(g.size() / 2.0));
            // dark halo so the white plane reads on any wallpaper
            let gs = p.layout_no_wrap(icons::PAPER_PLANE_RIGHT.to_string(), icof(size), Color32::from_black_alpha((110.0 * fade) as u8));
            for o in [Vec2::new(1.5, 1.5), Vec2::new(-1.0, 1.0), Vec2::new(1.0, -1.0)] {
                p.add(egui::epaint::TextShape::new(tl + o, gs.clone(), Color32::from_black_alpha((110.0 * fade) as u8)).with_angle(ang));
            }
            p.add(egui::epaint::TextShape::new(tl, g, white).with_angle(ang));
        }
        2 => {
            // blob morph: circle at the button → bubble rect at its spot
            let k = ease_in_out((t / 0.8).min(1.0));
            let ctrl = arc_ctrl(from, c, 60.0);
            let center = bezier(from, ctrl, c, k);
            let size = Vec2::splat(38.0) + (to.size() - Vec2::splat(38.0)) * k;
            let r = egui::Rect::from_center_size(center, size);
            let radius = 19.0 + (14.0 - 19.0) * k;
            let col = ACCENT().lerp_to_gamma(fill, smoothstep(0.1, 0.8, t));
            let a = 1.0 - smoothstep(0.82, 1.0, t);
            p.rect_filled(r, radius, col.gamma_multiply(a));
        }
        5 => {
            if t < 0.7 {
                // rising, wobbling soap bubble
                let k = ease_in_out(t / 0.7);
                let wob = (t * 26.0).sin() * 10.0 * (1.0 - k);
                let pos = from + (c - from) * k + Vec2::new(wob, 0.0);
                let r = 16.0 + ((to.height() * 0.8).max(30.0) - 16.0) * k;
                let sq = 1.0 + 0.06 * (t * 30.0).sin();
                let rr = egui::Rect::from_center_size(pos, Vec2::new(r * 2.0 * sq, r * 2.0 / sq));
                p.rect_filled(rr, r, ACCENT().gamma_multiply(0.16));
                p.rect_stroke(rr, r, Stroke::new(1.5, ACCENT().gamma_multiply(0.7)), egui::StrokeKind::Middle);
                p.circle_filled(pos + Vec2::new(-r * 0.35, -r * 0.4), r * 0.18, Color32::from_white_alpha(150));
            } else {
                // pop: ring burst
                let k = (t - 0.7) / 0.3;
                let r0 = (to.height() * 0.8).max(30.0);
                let r = r0 + 40.0 * ease(k);
                p.circle_stroke(c, r, Stroke::new(2.5 * (1.0 - k), ACCENT().gamma_multiply(1.0 - k)));
                for i in 0..8 {
                    let a = i as f32 / 8.0 * std::f32::consts::TAU;
                    let d = Vec2::new(a.cos(), a.sin());
                    p.circle_filled(c + d * (r + 6.0), 2.5 * (1.0 - k), ACCENT().gamma_multiply(1.0 - k));
                }
            }
        }
        _ => {}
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
    ui.ctx().request_repaint_after(Duration::from_millis(33));
}

/// Three bouncing dots (typing indicator).
pub(super) fn typing_dots(ui: &egui::Ui, left_center: egui::Pos2, color: Color32) -> f32 {
    let t = ui.input(|i| i.time) as f32;
    for i in 0..3 {
        let ph = t * 6.0 - i as f32 * 0.7;
        let y = -ph.sin().max(0.0) * 3.5;
        ui.painter().circle_filled(left_center + Vec2::new(4.0 + i as f32 * 8.0, y), 2.6, color);
    }
    ui.ctx().request_repaint_after(Duration::from_millis(33));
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
            let now = std::time::Instant::now();
            if quiet { now.checked_sub(std::time::Duration::from_secs(5)).unwrap_or(now) } else { now }
        });
        let secs = self.anim_secs(secs);
        if secs <= 0.0 {
            return 1.0;
        }
        let x = t.elapsed().as_secs_f32() / secs;
        if x < 1.0 {
            ctx.request_repaint();
        }
        ease_back(x)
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
                self.look_fade = Some(std::time::Instant::now());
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

    /// Context menus, dropdowns and other popups unfold from their corner as they open.
    pub(super) fn unfold_popups(&mut self, ctx: &egui::Context) {
        if self.anim == AnimLevel::Off {
            return;
        }
        let now = ctx.input(|i| i.time);
        let secs = self.anim_secs(0.2) as f64;
        let layers = ctx.memory(|m| m.areas().visible_layer_ids());
        for l in layers {
            if l.order != egui::Order::Foreground {
                continue;
            }
            let Some(st) = egui::AreaState::load(ctx, l.id) else { continue };
            let Some(t0) = st.last_became_visible_at else { continue };
            let age = now - t0;
            let ours = self.unfolding.contains(&l);
            // leave layers that something else is moving (flying bubbles…) alone
            if !ours && ctx.layer_transform_to_global(l).is_some() {
                continue;
            }
            if age >= secs || st.size.is_none() {
                if ours {
                    ctx.set_transform_layer(l, egui::emath::TSTransform::IDENTITY);
                    self.unfolding.remove(&l);
                }
                continue;
            }
            let k = ease((age / secs) as f32);
            let s = 0.97 + 0.03 * k;
            let pivot = st.rect().left_top().to_vec2();
            ctx.set_transform_layer(l, egui::emath::TSTransform::new(pivot * (1.0 - s) + egui::vec2(0.0, -3.0 * (1.0 - k)), s));
            self.unfolding.insert(l);
            ctx.request_repaint();
        }
    }
}
