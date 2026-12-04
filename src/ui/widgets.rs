//! Small design-system pieces used everywhere: icon fonts, icon buttons, chips, switches,
//! search pills, gradient fills, badges and the chat wallpaper.

use super::*;
use parking_lot::Mutex;

pub(crate) fn ico(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("ph".into()))
}
pub(crate) fn icof(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("phf".into()))
}

pub(crate) fn paint_icon(p: &egui::Painter, center: egui::Pos2, glyph: &str, size: f32, color: Color32, filled: bool) {
    p.text(center, Align2::CENTER_CENTER, glyph, if filled { icof(size) } else { ico(size) }, color);
}

/// Round, frameless icon button with an animated hover disc.
pub(crate) fn icon_btn(ui: &mut egui::Ui, glyph: &str, size: f32, tip: &str, active: bool) -> egui::Response {
    let side = size + 16.0;
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let hov = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    let press = ui.ctx().animate_bool_with_time(resp.id.with("p"), resp.is_pointer_button_down_on(), 0.08);
    let p = ui.painter();
    if hov > 0.0 || active {
        let a = if active { 1.0 } else { hov };
        p.circle_filled(r.center(), side / 2.0 * (0.85 + 0.15 * a) * (1.0 - 0.06 * press), if active { ACCENT().gamma_multiply(0.18) } else { SELECTED().gamma_multiply(a) });
    }
    let col = if active { ACCENT() } else { MUTED().lerp_to_gamma(TEXT(), hov) };
    paint_icon(p, r.center(), glyph, size * (1.0 - 0.08 * press), col, active && glyph != icons::X);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// Pill-shaped filter chip.
pub(crate) fn chip(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    let font = FontId::new(13.5, egui::FontFamily::Name("bold".into()));
    let g = ui.painter().layout_no_wrap(text.to_string(), font, TEXT());
    let size = Vec2::new(g.size().x + 26.0, 30.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let gliding = GLIDE.with(|g| g.borrow().is_some());
    let k = if gliding { 0.0 } else { ui.ctx().animate_bool_with_time(resp.id.with("sel"), selected, 0.18) };
    let hov = ui.ctx().animate_bool_with_time(resp.id.with("hov"), resp.hovered(), 0.12);
    let on = CARD().lerp_to_gamma(ACCENT(), if light() { 0.2 } else { 0.25 });
    let bg = CARD().lerp_to_gamma(on, k).lerp_to_gamma(SELECTED(), hov * (1.0 - k) * 0.6);
    if super::style::style() == 0 {
        ui.painter().rect_filled(r, 15.0, CARD().lerp_to_gamma(ACCENT().gamma_multiply(0.22), k).lerp_to_gamma(SELECTED(), hov * (1.0 - k) * 0.6));
    } else {
        super::style::surface(ui.painter(), r, look_pill(15.0), bg);
    }
    let sel_col = if light() { shade(ACCENT(), -0.25) } else { shade(ACCENT(), 0.25) };
    if gliding {
        let kt = ui.ctx().animate_bool_with_time(resp.id.with("sel"), selected, 0.25);
        let col = MUTED().lerp_to_gamma(sel_col, kt);
        if selected {
            GLIDE.with(|gl| {
                if let Some(v) = gl.borrow_mut().as_mut() {
                    v.0 = Some(r);
                }
            });
        }
        let pos = r.center() - g.size() / 2.0;
        // text goes on top of the gliding highlight, which is painted after all chips
        GLIDE.with(|gl| {
            if let Some(v) = gl.borrow_mut().as_mut() {
                v.1.push(egui::Shape::galley(pos, g, col));
            }
        });
        return resp;
    }
    let col = MUTED().lerp_to_gamma(sel_col, k);
    ui.painter().galley(r.center() - g.size() / 2.0, g, col);
    resp
}

thread_local! {
    /// Chips inside `glide_chips`: the selected chip's rect, and their labels (painted last).
    static GLIDE: std::cell::RefCell<Option<(Option<egui::Rect>, Vec<egui::Shape>)>> = const { std::cell::RefCell::new(None) };
}

/// A row of chips whose selection highlight slides from chip to chip.
pub(crate) fn glide_chips<R>(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    GLIDE.with(|g| *g.borrow_mut() = Some((None, vec![])));
    let out = add(ui);
    let (sel, labels) = GLIDE.with(|g| g.borrow_mut().take()).unwrap_or_default();
    let ctx = ui.ctx().clone();
    let p = ui.painter();
    if let Some(t) = sel {
        let secs = if super::fx::ANIM_OFF.load(std::sync::atomic::Ordering::Relaxed) { 0.0 } else { 0.28 };
        let a = |n: &str, v: f32, s: f32| ctx.animate_value_with_time(egui::Id::unique(("glide", id, n)), v, s);
        let secs = secs * 0.8;
        let (x0, x1, y0) = (a("x0", t.left(), secs), a("x1", t.right(), secs), a("y0", t.top(), secs));
        let r = egui::Rect::from_min_size(egui::pos2(x0, y0), Vec2::new((x1 - x0).max(4.0), t.height()));
        let on = ACCENT().gamma_multiply(if light() { 0.2 } else { 0.28 });
        p.rect_filled(r, look_pill(15.0), on);
        p.rect_stroke(r, look_pill(15.0), Stroke::new(1.0, ACCENT().gamma_multiply(0.35)), egui::StrokeKind::Inside);
    }
    p.extend(labels);
    out
}

/// iOS-style switch with a label on the left; returns true when toggled.
pub(crate) fn switch(ui: &mut egui::Ui, on: &mut bool, label: &str) -> bool {
    let w = ui.available_width();
    // long labels wrap onto a second line and the row grows with them
    let g = ui.painter().layout(label.to_string(), FontId::proportional(14.5), TEXT(), w - 64.0);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, (g.size().y + 14.0).max(36.0)), Sense::click());
    let k = ui.ctx().animate_bool_with_time(resp.id, *on, 0.2);
    let hov = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    let p = ui.painter();
    if hov > 0.0 {
        p.rect_filled(r.expand2(Vec2::new(6.0, 0.0)), 8.0, SELECTED().gamma_multiply(0.5 * hov));
    }
    p.galley(egui::pos2(r.left(), r.center().y - g.size().y / 2.0), g, TEXT());
    let track = egui::Rect::from_center_size(egui::pos2(r.right() - 22.0, r.center().y), Vec2::new(40.0, 22.0));
    p.rect_filled(track, 11.0, SELECTED().lerp_to_gamma(ACCENT(), k));
    let x = egui::lerp(track.left() + 11.0..=track.right() - 11.0, fx::ease_back(k));
    // the knob stretches while it's pressed, like iOS
    let press = ui.ctx().animate_bool_with_time(resp.id.with("p"), resp.is_pointer_button_down_on(), 0.1);
    let knob = egui::Rect::from_center_size(egui::pos2(x, track.center().y), Vec2::new(17.0 + 5.0 * press, 17.0));
    let knob = knob.translate(Vec2::new(if *on { -2.5 * press } else { 2.5 * press }, 0.0));
    p.rect_filled(knob.translate(Vec2::new(0.0, 1.0)), 8.5, Color32::from_black_alpha(40));
    p.rect_filled(knob, 8.5, Color32::WHITE);
    if resp.clicked() {
        *on = !*on;
        return true;
    }
    false
}

/// Row of segments (one selected); returns the clicked index.
pub(crate) fn segmented(ui: &mut egui::Ui, id: &str, options: &[&str], current: usize) -> Option<usize> {
    let font = FontId::new(13.5, egui::FontFamily::Name("bold".into()));
    let widths: Vec<f32> = options.iter().map(|o| ui.painter().layout_no_wrap(o.to_string(), font.clone(), TEXT()).size().x + 20.0).collect();
    let total: f32 = widths.iter().sum::<f32>() + 6.0;
    let (r, _) = ui.allocate_exact_size(Vec2::new(total, 32.0), Sense::hover());
    super::style::surface(ui.painter(), r, look_pill(10.0).min(16.0), CARD());
    let mut x = r.left() + 3.0;
    let mut rects = vec![];
    for w in &widths {
        rects.push(egui::Rect::from_min_size(egui::pos2(x, r.top() + 3.0), Vec2::new(*w, 26.0)));
        x += w;
    }
    // sliding selection pill
    let sel_id = egui::Id::unique(("seg", id));
    let target = rects.get(current).map(|r| r.left()).unwrap_or(r.left());
    let left = ui.ctx().animate_value_with_time(sel_id, target, 0.24);
    let width = ui.ctx().animate_value_with_time(sel_id.with("w"), rects.get(current).map(|r| r.width()).unwrap_or(10.0), 0.24);
    if let Some(cr) = rects.get(current) {
        let pill = egui::Rect::from_min_size(egui::pos2(left, cr.top()), Vec2::new(width, cr.height()));
        let sel = if light() { Color32::WHITE } else { SELECTED() };
        ui.painter().rect_filled(pill, (look_pill(10.0) - 2.0).clamp(2.0, 14.0), sel);
    }
    let mut out = None;
    for (i, (o, rr)) in options.iter().zip(&rects).enumerate() {
        let resp = ui.interact(*rr, egui::Id::unique(("seg", id, i)), Sense::click());
        let col = if i == current { TEXT() } else { MUTED() };
        ui.painter().text(rr.center(), Align2::CENTER_CENTER, *o, font.clone(), col);
        if resp.clicked() && i != current {
            out = Some(i);
        }
    }
    out
}

/// Rounded search field with a magnifier and a clear button.
pub(crate) fn search_pill(ui: &mut egui::Ui, text: &mut String, id: &str, hint: &str) -> egui::Response {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 38.0), Sense::hover());
    let id = egui::Id::unique(id);
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let k = ui.ctx().animate_bool_with_time(id.with("f"), focused, 0.15);
    let p = ui.painter();
    let rad = look_pill(19.0);
    super::style::surface(p, r, rad, CARD());
    if k > 0.0 {
        p.rect_stroke(r, rad, Stroke::new(1.5, ACCENT().gamma_multiply(k)), egui::StrokeKind::Inside);
    }
    paint_icon(p, egui::pos2(r.left() + 20.0, r.center().y), icons::MAGNIFYING_GLASS, 17.0, MUTED().lerp_to_gamma(ACCENT(), k), false);
    let edit = egui::Rect::from_min_max(egui::pos2(r.left() + 38.0, r.top() + 3.0), egui::pos2(r.right() - 34.0, r.bottom() - 3.0));
    let resp = ui.put(
        edit,
        egui::TextEdit::singleline(text).id(id).hint_text(RichText::new(hint).color(MUTED())).frame(egui::Frame::NONE).align(Align2::LEFT_CENTER).desired_width(edit.width()),
    );
    if !text.is_empty() {
        let cr = egui::Rect::from_center_size(egui::pos2(r.right() - 19.0, r.center().y), Vec2::splat(24.0));
        let c = ui.interact(cr, id.with("clear"), Sense::click());
        paint_icon(ui.painter(), cr.center(), icons::X, 15.0, if c.hovered() { TEXT() } else { MUTED() }, false);
        if c.clicked() {
            text.clear();
        }
    }
    resp
}

/// Unread badge with a ring in `ring` colour so it sits cleanly on top of an icon.
pub(crate) fn badge(p: &egui::Painter, center: egui::Pos2, text: &str, fill: Color32, ring: Color32) {
    let font = FontId::new(11.0, egui::FontFamily::Name("bold".into()));
    let g = p.layout_no_wrap(text.to_string(), font, Color32::WHITE);
    let w = (g.size().x + 10.0).max(18.0);
    let r = egui::Rect::from_center_size(center, Vec2::new(w, 18.0));
    p.rect_filled(r.expand(2.0), 11.0, ring);
    p.rect_filled(r, 9.0, fill);
    p.galley(r.center() - g.size() / 2.0, g, Color32::WHITE);
}

/// Cached vertical-gradient textures (top → bottom).
static GRADS: Mutex<Option<HashMap<[u8; 8], TextureHandle>>> = Mutex::new(None);

pub(crate) fn gradient_tex(ctx: &egui::Context, top: Color32, bottom: Color32) -> egui::TextureId {
    let key = [top.r(), top.g(), top.b(), top.a(), bottom.r(), bottom.g(), bottom.b(), bottom.a()];
    let mut g = GRADS.lock();
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(t) = map.get(&key) {
        return t.id();
    }
    let n = 64;
    let px: Vec<Color32> = (0..n).map(|i| top.lerp_to_gamma(bottom, i as f32 / (n - 1) as f32)).collect();
    let img = egui::ColorImage::new([1, n], px);
    let t = ctx.load_texture(format!("grad{key:?}"), img, TextureOptions::LINEAR);
    let id = t.id();
    map.insert(key, t);
    id
}

/// Rounded rectangle filled with a vertical gradient.
pub(crate) fn gradient_shape(ctx: &egui::Context, rect: egui::Rect, cr: CornerRadius, top: Color32, bottom: Color32) -> egui::Shape {
    let tex = gradient_tex(ctx, top, bottom);
    let uv = egui::Rect::from_min_max(egui::pos2(0.5, 0.0), egui::pos2(0.5, 1.0));
    egui::Shape::Rect(egui::epaint::RectShape::filled(rect, cr, Color32::WHITE).with_texture(tex, uv))
}

/// Chat background: WhatsApp-style faint doodles (0) or plain (anything else).
pub(crate) fn paint_wallpaper(ctx: &egui::Context, p: &egui::Painter, rect: egui::Rect, style: u8) {
    let p = &p.with_clip_rect(rect.intersect(p.clip_rect()));
    if super::style::style() == 1 {
        return; // Glass: the backdrop shows through
    }
    p.rect_filled(rect, 0.0, BG());
    if style == 2 || super::style::style() != 0 {
        return; // doodles only in the classic look
    }
    let _ = ctx;
    if style != 0 {
        return;
    }
    const DOODLES: [&str; 12] = [
        icons::HEART, icons::STAR, icons::SMILEY, icons::CHAT_CIRCLE_DOTS, icons::CAMERA, icons::HEADPHONES,
        icons::PAPER_PLANE_TILT, icons::SPARKLE, icons::MAP_PIN, icons::SMILEY_WINK, icons::CROWN, icons::MOON,
    ];
    let col = if light() { Color32::from_rgba_unmultiplied(0x8a, 0x7f, 0x6c, 22) } else { Color32::from_white_alpha(7) };
    let step = 74.0;
    let cols = (rect.width() / step).ceil() as i32 + 1;
    let rows = (rect.height() / step).ceil() as i32 + 1;
    for y in 0..rows {
        for x in 0..cols {
            // deterministic jitter per cell so it doesn't shimmer
            let h = (x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663)) as u32;
            let jx = (h % 29) as f32 - 14.0;
            let jy = ((h >> 5) % 29) as f32 - 14.0;
            let ang = (((h >> 10) % 60) as f32 - 30.0).to_radians();
            let size = 18.0 + ((h >> 16) % 8) as f32;
            let glyph = DOODLES[(h >> 20) as usize % DOODLES.len()];
            let off = if y % 2 == 0 { 0.0 } else { step / 2.0 };
            let pos = rect.left_top() + Vec2::new(x as f32 * step + off + jx, y as f32 * step + jy);
            let g = p.layout_no_wrap(glyph.to_string(), ico(size), col);
            p.add(egui::epaint::TextShape::new(pos, g, col).with_angle(ang));
        }
    }
}

/// One row in a popup / context menu: icon + label, full width, hover highlight.
pub(crate) fn menu_item(ui: &mut egui::Ui, glyph: &str, label: &str, danger: bool) -> bool {
    let w = ui.available_width().max(200.0);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::click());
    let hov = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.08);
    let p = ui.painter();
    if hov > 0.0 {
        p.rect_filled(r, (super::style::look().card as f32 * 0.6).clamp(3.0, 10.0), if danger { DANGER().gamma_multiply(0.14 * hov) } else { SELECTED().gamma_multiply(hov) });
    }
    let fg = if danger { DANGER() } else { TEXT() };
    paint_icon(p, r.left_center() + Vec2::new(18.0, 0.0), glyph, 17.0, if danger { DANGER() } else { MUTED().lerp_to_gamma(TEXT(), hov) }, false);
    p.text(r.left_center() + Vec2::new(40.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(14.5), fg);
    resp.clicked()
}

/// A menu row (same look as `menu_item`) with a ▸ that opens `content` beside it.
pub(crate) fn submenu_item(ui: &mut egui::Ui, glyph: &str, label: &str, content: impl FnOnce(&mut egui::Ui)) {
    let w = ui.available_width().max(200.0);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::click());
    let open = egui::containers::menu::SubMenu::new().show(ui, &resp, |ui| {
        ui.set_width(210.0);
        content(ui)
    });
    let hov = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || open.is_some(), 0.08);
    let p = ui.painter();
    if hov > 0.0 {
        p.rect_filled(r, (super::style::look().card as f32 * 0.6).clamp(3.0, 10.0), SELECTED().gamma_multiply(hov));
    }
    paint_icon(p, r.left_center() + Vec2::new(18.0, 0.0), glyph, 17.0, MUTED().lerp_to_gamma(TEXT(), hov), false);
    p.text(r.left_center() + Vec2::new(40.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(14.5), TEXT());
    paint_icon(p, r.right_center() - Vec2::new(14.0, 0.0), super::icons::CARET_RIGHT, 13.0, MUTED(), false);
}

/// Thin divider inside a menu.
pub(crate) fn menu_sep(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 9.0), Sense::hover());
    ui.painter().line_segment([r.left_center() + Vec2::new(8.0, 0.0), r.right_center() - Vec2::new(8.0, 0.0)], Stroke::new(1.0, LINE()));
}

/// Pill radius: classic keeps `classic`, other styles use their own.
pub(crate) fn look_pill(classic: f32) -> f32 {
    if super::style::style() == 0 { classic } else { super::style::look().pill as f32 }
}
