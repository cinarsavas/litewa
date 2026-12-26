//! Everything that opens on top moves the way it does on an iPhone: a menu pours out of the spot
//! you clicked like a drop, swells round, stretches into its shape, and flows back when it
//! closes. Dialogs spring up and sink away, tooltips fade.
//!
//! It works on the finished shapes at the end of a frame, so it covers every popup there is
//! (egui's own menus included), in every style, and none of them needs to know about it. A
//! popup that is gone is played back from its last picture.

use super::motion::{Flow, Liquid, Spring, Tuning, go, now, since, smoothstep, tuned};
use super::*;
use egui::epaint::ClippedShape;
use egui::{LayerId, Rect, Shape, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// pours out of a point
    Pop,
    /// springs up around its middle
    Dialog,
    /// fades (tooltips, the dimmed background behind dialogs)
    Fade,
}

struct Surface {
    kind: Kind,
    origin: Rect,
    /// the background panes (the message menu has two) and the drop each of them flows from
    panes: Vec<(Rect, Liquid)>,
    t: Spring,
    at: f64,
    moving: bool,
    rect: Rect,
    /// its last picture, before any motion was put on it
    shapes: Vec<ClippedShape>,
}

#[derive(Default)]
pub(super) struct Surfaces {
    open: HashMap<LayerId, Surface>,
    leaving: Vec<(u64, Surface)>,
    next: u64,
    /// where the mouse was last pressed, and when
    press: Option<(egui::Pos2, Moment)>,
}

/// Content shows up once the pane is on its way and leaves first.
fn content_shown(t: f32) -> f32 {
    smoothstep(0.30, 0.85, t)
}

/// Say where a popup comes from, if that isn't where the mouse was pressed.
pub(super) fn from(ctx: &egui::Context, area: egui::Id, origin: Rect) {
    ctx.data_mut(|d| d.insert_temp(area.with("flow_from"), origin));
}

/// Mark an area as a dialog's dimmed background (it only fades) or as a dialog.
pub(super) fn backdrop(ctx: &egui::Context, area: egui::Id) {
    ctx.data_mut(|d| d.insert_temp(area.with("flow_kind"), 2u8));
}
pub(super) fn dialog(ctx: &egui::Context, area: egui::Id) {
    ctx.data_mut(|d| d.insert_temp(area.with("flow_kind"), 1u8));
}

/// Is `r` the background (or its shadow, or outline) of the pane at `full`?
fn is_pane(r: Rect, full: Rect, blurred: bool) -> bool {
    let slack = if blurred { 40.0 } else { 3.0 };
    (r.size() - full.size()).abs().max_elem() <= slack && (r.center() - full.center()).abs().max_elem() <= slack
}

/// The background panes among `shapes`.
fn find_panes(shapes: &[ClippedShape], area: Rect) -> Vec<Rect> {
    fn walk(s: &Shape, area: Rect, fill: Color32, out: &mut Vec<Rect>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, area, fill, out)),
            Shape::Rect(r) if r.blur_width == 0.0 && r.fill.a() > 0 => {
                let big = r.rect.width() * r.rect.height() > 0.8 * area.width() * area.height();
                let near = |a: u8, b: u8| a.abs_diff(b) <= 5;
                let [a, b, c, _] = r.fill.to_srgba_unmultiplied();
                let ours = near(a, fill.r()) && near(b, fill.g()) && near(c, fill.b()) && r.rect.width() > 40.0 && r.rect.height() > 24.0;
                if (big || ours) && !out.iter().any(|p| p.expand(2.0).contains_rect(r.rect)) {
                    out.push(r.rect);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    shapes.iter().for_each(|s| walk(&s.shape, area, style::popup_fill(), &mut out));
    out.truncate(4);
    out
}

pub(super) fn fade(s: &mut Shape, k: f32) {
    if k >= 0.999 {
        return;
    }
    match s {
        Shape::Vec(v) => v.iter_mut().for_each(|s| fade(s, k)),
        Shape::Callback(cb) => {
            if let Some(new) = liquid::faded(cb, k) {
                *s = new;
            }
        }
        Shape::Text(t) => t.opacity_factor *= k,
        other => egui::epaint::shape_transform::adjust_colors(other, move |c| {
            if *c != Color32::PLACEHOLDER {
                *c = c.gamma_multiply(k);
            }
        }),
    }
}

/// How much of `b` is inside the rounded pane `r`: 1 well inside, 0 as soon as a corner sticks
/// out. (egui only cuts at straight edges.)
fn inside(b: Rect, r: Rect, radius: f32) -> f32 {
    let q = r.size() / 2.0 - Vec2::splat(radius);
    let out = [b.left_top(), b.right_top(), b.left_bottom(), b.right_bottom()]
        .into_iter()
        .map(|p| {
            let d = (p - r.center()).abs() - q;
            d.max(Vec2::ZERO).length() + d.max_elem().min(0.0) - radius
        })
        .fold(f32::MIN, f32::max);
    1.0 - smoothstep(-7.0, 1.0, out)
}

/// Corner of a pane while it flows: round like a drop, but large ones only get softer corners.
fn flowing_radius(radius: f32, l: &Liquid) -> f32 {
    let r = l.rect();
    egui::lerp(radius..=(r.width().min(r.height()) / 2.0).min(90.0), l.unsettled())
}

impl Surface {
    fn step(&mut self, open: bool) {
        let dt = since(self.at, !self.moving);
        self.at = now();
        if dt == 0.0 {
            return;
        }
        let tuning = match (self.kind, open) {
            (Kind::Pop, true) => Tuning::new(0.30, 1.0),
            (Kind::Pop, false) => Tuning::new(0.24, 1.0),
            (Kind::Dialog, true) => Tuning::APPEAR,
            (Kind::Dialog, false) => Tuning::LEAVE,
            (Kind::Fade, _) => Tuning::SNAP,
        };
        let goal = if open { 1.0 } else { 0.0 };
        let Some(tuning) = tuned(tuning) else {
            self.t.set(goal);
            self.panes.iter_mut().for_each(|(full, l)| l.set(*full));
            self.moving = false;
            return;
        };
        self.moving = self.t.step(goal, tuning, dt);
        if self.kind == Kind::Pop {
            let calm = motion::LEVEL.load(Ordering::Relaxed) == 1;
            let plain = |f: Flow| if calm { Flow { stretch: Tuning::new(0.22, 1.0), volume: Tuning::new(0.22, 1.0), drain: 0.0, kick: 0.0 } } else { f };
            for (full, l) in &mut self.panes {
                self.moving |= l.step(if open { *full } else { self.origin }, plain(Flow::GROW), plain(Flow::SHRINK), dt);
            }
        }
    }

    /// `shapes` as they look at this moment of the motion.
    fn pose(&self, shapes: &[ClippedShape], open: bool) -> Vec<ClippedShape> {
        let t = self.t.value;
        if self.kind == Kind::Fade || self.kind == Kind::Dialog || self.panes.is_empty() {
            let k = if self.kind == Kind::Dialog { smoothstep(0.0, 0.7, t) } else { t.clamp(0.0, 1.0) };
            // up with a little give, and sinking back when it goes
            let s = if self.kind == Kind::Fade { 1.0 } else if open { 0.86 + 0.14 * t } else { 0.93 + 0.07 * t };
            let c = if self.kind == Kind::Pop { self.origin.center() } else { self.rect.center() };
            let xf = egui::emath::TSTransform::new(c.to_vec2() * (1.0 - s), s);
            return shapes
                .iter()
                .map(|cs| {
                    let mut n = cs.clone();
                    if s != 1.0 {
                        n.transform(xf);
                    }
                    fade(&mut n.shape, k);
                    n
                })
                .collect();
        }
        let shown = content_shown(t);
        let presence = smoothstep(0.0, 0.12, t);
        // two panes that are close pull at each other like drops
        let mut fused = false;
        let melt = (self.panes.len() == 2 && style::real_glass()).then(|| {
            let loose = self.panes[0].1.unsettled().max(self.panes[1].1.unsettled());
            26.0 * loose
        });
        let mut out = Vec::with_capacity(shapes.len());
        for cs in shapes {
            let mut n = cs.clone();
            let b = cs.shape.visual_bounding_rect();
            if matches!(cs.shape, Shape::Noop) || !b.is_positive() {
                out.push(n);
                continue;
            }
            let mut took = false;
            self.pose_pane(&mut n.shape, presence, melt, &mut fused, &mut took);
            if took {
                n.clip_rect = Rect::EVERYTHING;
            } else {
                // content rides along with the pane it sits in, and is cut off at its edge
                let c = b.center();
                let i = self.panes.iter().position(|(full, _)| full.contains(c)).unwrap_or(0);
                let (full, l) = &self.panes[i];
                let r = l.rect();
                let ride = (r.center() - full.center()) * 0.2;
                n.transform(egui::emath::TSTransform::from_translation(ride));
                n.clip_rect = n.clip_rect.intersect(r.shrink(1.0));
                let seen = b.intersect(cs.clip_rect).translate(ride);
                let edge = if l.unsettled() > 0.0 && seen.is_positive() { inside(seen, r, flowing_radius(14.0, l)) } else { 1.0 };
                fade(&mut n.shape, shown * edge);
            }
            out.push(n);
        }
        out
    }

    /// Puts the panes' own shapes (fill, outline, shadow) where the drops are now.
    fn pose_pane(&self, s: &mut Shape, presence: f32, melt: Option<f32>, fused: &mut bool, took: &mut bool) {
        match s {
            Shape::Vec(v) => v.iter_mut().for_each(|s| self.pose_pane(s, presence, melt, fused, took)),
            Shape::Rect(r) => {
                let Some(i) = self.panes.iter().position(|(full, _)| is_pane(r.rect, *full, r.blur_width > 0.0)) else { return };
                *took = true;
                if r.blur_width > 0.0 && style::real_glass() {
                    *s = Shape::Noop; // glass casts its own shadow
                    return;
                }
                let (full, l) = &self.panes[i];
                let to = l.rect();
                let radius = flowing_radius(r.corner_radius.nw as f32, l);
                if let Some(melt) = melt.filter(|m| *m > 0.5)
                    && r.fill.a() > 0
                    && r.blur_width == 0.0
                {
                    // both panes in one piece of glass, drawn in the place of the first
                    if std::mem::replace(fused, true) {
                        *s = Shape::Noop;
                        return;
                    }
                    let other = &self.panes[1 - i].1;
                    *s = style::melted_menu(to, radius, (other.rect(), flowing_radius(14.0, other), melt), presence);
                    return;
                }
                r.rect = Rect::from_min_max(to.min + (r.rect.min - full.min), to.max + (r.rect.max - full.max));
                if !r.rect.is_positive() {
                    *s = Shape::Noop;
                    return;
                }
                // (egui fades new popups in by itself; a drop is solid from the start)
                if r.fill.a() > 0 && r.blur_width == 0.0 {
                    r.fill = r.fill.to_opaque();
                }
                r.corner_radius = CornerRadius::same(radius.clamp(0.0, 255.0) as u8);
                fade(s, presence);
            }
            _ => {}
        }
    }
}

impl App {
    /// End of a frame: put the motion on everything that opened, and play what closed.
    pub(super) fn flow_popups(&mut self, ctx: &egui::Context) {
        let sf = &mut self.surfaces;
        if let Some(p) = ctx.input(|i| i.pointer.press_origin().filter(|_| i.pointer.any_pressed())) {
            sf.press = Some((p, Moment::now()));
        }
        let own_motion: HashSet<egui::Id> = ["litewa_toasts", "info_sheet", "viewer", "video_overlay", "lock", "litewa_call"]
            .iter()
            .map(egui::Id::unique)
            .chain(self.fly.keys().map(|r| egui::Id::unique(("fly", *r))))
            .collect();
        let layers: Vec<LayerId> = ctx.memory(|m| m.areas().visible_layer_ids()).into_iter().filter(|l| matches!(l.order, egui::Order::Middle | egui::Order::Foreground | egui::Order::Tooltip) && !own_motion.contains(&l.id)).collect();
        let screen = ctx.content_rect();
        let mut here: HashSet<LayerId> = HashSet::new();
        for l in layers {
            let Some(rect) = egui::AreaState::load(ctx, l.id).filter(|s| s.size.is_some()).map(|s| s.rect()) else { continue };
            let shapes: Vec<ClippedShape> = ctx.graphics(|g| g.get(l).map(|p| p.all_entries().cloned().collect())).unwrap_or_default();
            // the first pass of a popup only measures it
            if !shapes.iter().any(|s| !matches!(s.shape, Shape::Noop)) {
                continue;
            }
            here.insert(l);
            // the same menu opened somewhere else: the old one flows back while this one opens
            if sf.open.get(&l).is_some_and(|s| s.kind == Kind::Pop && (s.rect.min - rect.min).abs().min_elem() > 24.0 && sf.press.is_some_and(|p| p.1.secs() < 0.1)) {
                let old = sf.open.remove(&l).unwrap();
                sf.next += 1;
                sf.leaving.push((sf.next, old));
            }
            let s = sf.open.entry(l).or_insert_with(|| {
                let kind = match ctx.data(|d| d.get_temp::<u8>(l.id.with("flow_kind"))) {
                    Some(1) => Kind::Dialog,
                    Some(_) => Kind::Fade,
                    None if l.order == egui::Order::Tooltip => Kind::Fade,
                    None if l.order == egui::Order::Middle => Kind::Dialog,
                    None => Kind::Pop,
                };
                let origin = ctx.data(|d| d.get_temp::<Rect>(l.id.with("flow_from"))).unwrap_or_else(|| {
                    let at = sf.press.filter(|(p, t)| t.secs() < 1.0 && rect.distance_to_pos(*p) < 160.0).map(|p| p.0).unwrap_or(pos2(rect.center().x, rect.top()));
                    // a drop at the edge of the menu closest to the click
                    Rect::from_center_size(rect.shrink(10.0).clamp(at), Vec2::splat(19.0))
                });
                Surface { kind, origin, panes: vec![], t: Spring::new(0.0), at: -1.0, moving: false, rect, shapes: vec![] }
            });
            s.rect = rect;
            if s.kind == Kind::Pop {
                let found = find_panes(&shapes, rect);
                let settled = !s.moving && s.t.value == 1.0;
                if found.len() != s.panes.len() {
                    let origin = s.origin;
                    s.panes = found.into_iter().map(|full| (full, if settled { Liquid::new(full) } else { Liquid::new(origin) })).collect();
                } else {
                    for (p, full) in s.panes.iter_mut().zip(found) {
                        p.0 = full;
                        if settled {
                            p.1.set(full); // just growing or moving with its content
                        }
                    }
                }
            }
            if s.t.value != 1.0 || s.moving {
                s.step(true);
            } else {
                s.at = now();
            }
            if s.moving || s.t.value != 1.0 {
                ctx.request_repaint();
                let posed = s.pose(&shapes, true);
                ctx.graphics_mut(|g| {
                    if let Some(list) = g.get_mut(l) {
                        for (i, n) in posed.into_iter().enumerate() {
                            list.mutate_shape(egui::layers::ShapeIdx(i), |s| *s = n);
                        }
                    }
                });
            }
            s.shapes = shapes;
        }
        // what was here last frame and isn't any more
        let gone: Vec<LayerId> = sf.open.keys().filter(|l| !here.contains(l)).copied().collect();
        for l in gone {
            let mut s = sf.open.remove(&l).unwrap();
            s.moving = false;
            sf.next += 1;
            // a dialog that covered the window with another one right after it: no ghosts of ghosts
            if sf.leaving.len() < 6 && s.rect.intersects(screen) {
                sf.leaving.push((sf.next, s));
            }
        }
        sf.leaving.retain_mut(|(n, s)| {
            s.step(false);
            if s.t.value < 0.012 || motion::LEVEL.load(Ordering::Relaxed) == 0 {
                return false;
            }
            ctx.request_repaint();
            let p = ctx.layer_painter(LayerId::new(egui::Order::Foreground, egui::Id::unique(("flow_ghost", *n))));
            for mut cs in s.pose(&s.shapes, false) {
                style::glass_swap(&mut cs.shape);
                p.with_clip_rect(cs.clip_rect).add(cs.shape);
            }
            true
        });
    }
}

// ───────────── small things that move ─────────────

/// 0..1 that fades with `on` (hover, selection, focus).
pub(super) fn on(ctx: &egui::Context, id: egui::Id, on: bool, secs: f32) -> f32 {
    go(ctx, id, on as u8 as f32, Tuning::new(secs * 1.7, 1.0)).0.clamp(0.0, 1.0)
}

/// How far something is pressed in: springs back past its resting size when let go.
pub(super) fn press(ctx: &egui::Context, id: egui::Id, down: bool) -> f32 {
    go(ctx, id.with("press"), down as u8 as f32, if down { Tuning::new(0.16, 1.0) } else { Tuning::new(0.42, 0.45) }).0
}

/// Runs `add` and scales what it painted around `pivot` (only the picture: layout and clicks
/// stay where they are).
pub(super) fn scaled<R>(ui: &mut egui::Ui, scale: f32, pivot: impl FnOnce(&R) -> egui::Pos2, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let (ctx, layer) = (ui.ctx().clone(), ui.layer_id());
    let from = ctx.graphics(|g| g.get(layer).map(|l| l.next_idx()).unwrap_or(egui::layers::ShapeIdx(0)));
    let r = add(ui);
    if (scale - 1.0).abs() > 0.0005 {
        let c = pivot(&r).to_vec2();
        ctx.graphics_mut(|g| {
            if let Some(l) = g.get_mut(layer) {
                let to = l.next_idx();
                l.transform_range(from, to, egui::emath::TSTransform::new(c * (1.0 - scale), scale));
            }
        });
    }
    r
}

/// A selection that travels to `to` and stretches with its speed like a drop. Positions are kept
/// relative to `base`, so scrolling or moving the whole row doesn't set it off.
/// Returns where it is and how much it is on its way (0..1: turns into a clear drop).
pub(super) fn travel(ctx: &egui::Context, id: egui::Id, base: egui::Pos2, to: Rect, tuning: Tuning) -> (Rect, f32) {
    let rel = to.center() - base;
    let (x, vx) = go(ctx, id.with("x"), rel.x, tuning);
    let (y, vy) = go(ctx, id.with("y"), rel.y, tuning);
    let w = go(ctx, id.with("w"), to.width(), Tuning::SMOOTH).0;
    let h = go(ctx, id.with("h"), to.height(), Tuning::SMOOTH).0;
    let reduced = motion::LEVEL.load(Ordering::Relaxed) < 2;
    let give = |v: f32| if reduced { 0.0 } else { 0.22 * (v.abs() / 2300.0).tanh() };
    // the stretch itself trails the speed on a softer spring, so the drop wobbles as it lands
    let sx = go(ctx, id.with("sx"), give(vx), Tuning::new(0.30, 0.55)).0;
    let sy = go(ctx, id.with("sy"), give(vy), Tuning::new(0.30, 0.55)).0;
    let size = vec2(w * (1.0 + sx) / (1.0 + sy), h * (1.0 + sy) / (1.0 + sx));
    let speed = vx.hypot(vy);
    (Rect::from_center_size(base + vec2(x, y), size), smoothstep(40.0, 500.0, speed))
}
