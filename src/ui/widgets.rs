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
    let hov = flow::on(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    let press = flow::press(ui.ctx(), resp.id, resp.is_pointer_button_down_on());
    let p = ui.painter();
    if hov > 0.0 || active {
        let a = if active { 1.0 } else { hov };
        p.circle_filled(r.center(), side / 2.0 * (0.85 + 0.15 * a) * (1.0 - 0.10 * press), if active { ACCENT().gamma_multiply(0.18) } else { SELECTED().gamma_multiply(a) });
    }
    let col = if active { ACCENT() } else { MUTED().lerp_to_gamma(TEXT(), hov) };
    paint_icon(p, r.center(), glyph, size * (1.0 - 0.16 * press), col, active && glyph != icons::X);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// Pill-shaped filter chip.
pub(crate) fn chip(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    let font = FontId::new(13.5, egui::FontFamily::Name("bold".into()));
    let g = ui.painter().layout_no_wrap(text.to_string(), font, TEXT());
    let size = Vec2::new(g.size().x + 26.0, 30.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let gliding = GLIDE.with(|g| g.borrow().is_some());
    let k = if gliding { 0.0 } else { flow::on(ui.ctx(), resp.id.with("sel"), selected, 0.18) };
    let hov = flow::on(ui.ctx(), resp.id.with("hov"), resp.hovered(), 0.12);
    let on = CARD().lerp_to_gamma(ACCENT(), if light() { 0.2 } else { 0.25 });
    let bg = CARD().lerp_to_gamma(on, k).lerp_to_gamma(SELECTED(), hov * (1.0 - k) * 0.6);
    if super::style::style() == 0 {
        ui.painter().rect_filled(r, 15.0, CARD().lerp_to_gamma(ACCENT().gamma_multiply(0.22), k).lerp_to_gamma(SELECTED(), hov * (1.0 - k) * 0.6));
    } else {
        super::style::surface(ui.painter(), r, look_pill(15.0), bg);
    }
    let sel_col = if light() { shade(ACCENT(), -0.25) } else { shade(ACCENT(), 0.25) };
    if gliding {
        let kt = flow::on(ui.ctx(), resp.id.with("sel"), selected, 0.25);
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
        let (r, moving) = flow::travel(&ctx, egui::Id::unique(("glide", id)), ui.max_rect().min, t, Tuning::new(0.36, 0.78));
        let on = ACCENT().gamma_multiply(if light() { 0.2 } else { 0.28 });
        if super::style::real_glass() {
            p.add(super::style::selection_glass(r, look_pill(15.0), on, moving));
        } else {
            p.rect_filled(r, look_pill(15.0), on);
        }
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
    let k = flow::on(ui.ctx(), resp.id, *on, 0.2);
    let hov = flow::on(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    let p = ui.painter();
    if hov > 0.0 {
        p.rect_filled(r.expand2(Vec2::new(6.0, 0.0)), 8.0, SELECTED().gamma_multiply(0.5 * hov));
    }
    p.galley(egui::pos2(r.left(), r.center().y - g.size().y / 2.0), g, TEXT());
    let track = egui::Rect::from_center_size(egui::pos2(r.right() - 22.0, r.center().y), Vec2::new(40.0, 22.0));
    p.rect_filled(track, 11.0, SELECTED().lerp_to_gamma(MUTED(), 0.35).lerp_to_gamma(ACCENT(), k));
    // the knob travels on a spring, stretches with its speed, and is held as a clear lens
    let held = flow::on(ui.ctx(), resp.id.with("held"), resp.is_pointer_button_down_on(), 0.1);
    let rest = Vec2::splat(17.0);
    let size = rest + Vec2::new(7.0 * held, 0.0);
    let end = if *on { track.right() - 11.0 - 3.5 * held } else { track.left() + 11.0 + 3.5 * held };
    let to = egui::Rect::from_center_size(egui::pos2(end, track.center().y), size);
    let (knob, moving) = flow::travel(ui.ctx(), resp.id.with("knob"), track.min, to, Tuning::new(0.30, 0.72));
    let k_lens = held.max(moving);
    let radius = knob.height() / 2.0;
    if super::style::real_glass() && k_lens > 0.02 {
        let lens = knob.expand2(Vec2::new(4.0, 3.5) * k_lens);
        p.add(super::style::selection_glass(lens, lens.height() / 2.0, Color32::from_white_alpha((235.0 * (1.0 - 0.8 * k_lens)) as u8), k_lens));
    } else {
        p.rect_filled(knob.translate(Vec2::new(0.0, 1.0)), radius, Color32::from_black_alpha(40));
        p.rect_filled(knob, radius, Color32::WHITE);
    }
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
    // sliding selection pill (relative to the row, so moving or scrolling it doesn't set it off)
    if let Some(cr) = rects.get(current) {
        let (pill, moving) = flow::travel(ui.ctx(), egui::Id::unique(("seg", id)), r.min, *cr, Tuning::new(0.34, 0.78));
        let sel = if light() { Color32::WHITE } else { SELECTED() };
        let radius = (look_pill(10.0) - 2.0).clamp(2.0, 14.0);
        if super::style::real_glass() {
            let lifted = pill.expand2(Vec2::new(3.0, 3.0) * moving);
            ui.painter().add(super::style::selection_glass(lifted, radius, sel, moving));
        } else {
            ui.painter().rect_filled(pill, radius, sel);
        }
    }
    let mut out = None;
    for (i, (o, rr)) in options.iter().zip(&rects).enumerate() {
        let resp = ui.interact(*rr, egui::Id::unique(("seg", id, i)), Sense::click());
        let col = MUTED().lerp_to_gamma(TEXT(), flow::on(ui.ctx(), resp.id.with("sel"), i == current, 0.16));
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
    let k = flow::on(ui.ctx(), id.with("f"), focused, 0.15);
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

/// Width of a menu: as wide as its longest row needs, and no wider. Rows report what they need;
/// the menu follows from the next (still invisible) pass on.
fn menu_width(ui: &egui::Ui, need: f32) -> f32 {
    #[derive(Clone, Copy, Default)]
    struct W {
        frame: u64,
        widest: f32,
        last: f32,
    }
    let id = ui.scope_id().with("menu_w");
    let frame = ui.ctx().cumulative_frame_nr();
    let mut w = ui.ctx().data(|d| d.get_temp::<W>(id)).unwrap_or_default();
    if w.frame != frame {
        // closed for a while: other rows may be in it now
        w = W { frame, last: if frame - w.frame <= 2 { w.widest } else { 0.0 }, widest: 0.0 };
    }
    w.widest = w.widest.max(need);
    ui.ctx().data_mut(|d| d.insert_temp(id, w));
    if w.widest > w.last + 0.5 {
        ui.ctx().request_discard("menu width");
    }
    w.widest.max(w.last)
}

fn menu_row(ui: &mut egui::Ui, label: &str, danger: bool, arrow: bool) -> (egui::Rect, egui::Response, Arc<egui::Galley>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(14.5), if danger { DANGER() } else { TEXT() });
    let w = menu_width(ui, 36.0 + g.size().x + if arrow { 34.0 } else { 16.0 });
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::click());
    (r, resp, g)
}

fn paint_menu_row(ui: &egui::Ui, r: egui::Rect, g: Arc<egui::Galley>, glyph: &str, danger: bool, hov: f32) {
    let p = ui.painter();
    if hov > 0.0 {
        p.rect_filled(r, (super::style::look().card as f32 * 0.6).clamp(3.0, 10.0), if danger { DANGER().gamma_multiply(0.14 * hov) } else { SELECTED().gamma_multiply(hov) });
    }
    paint_icon(p, r.left_center() + Vec2::new(18.0, 0.0), glyph, 17.0, if danger { DANGER() } else { MUTED().lerp_to_gamma(TEXT(), hov) }, false);
    p.galley(egui::pos2(r.left() + 36.0, r.center().y - g.size().y / 2.0), g, TEXT());
}

/// One row in a popup / context menu: icon + label, hover highlight.
pub(crate) fn menu_item(ui: &mut egui::Ui, glyph: &str, label: &str, danger: bool) -> bool {
    let (r, resp, g) = menu_row(ui, label, danger, false);
    let hov = flow::on(ui.ctx(), resp.id, resp.hovered(), 0.08);
    paint_menu_row(ui, r, g, glyph, danger, hov);
    resp.clicked()
}

/// A menu row (same look as `menu_item`) with a ▸ that opens `content` beside it.
pub(crate) fn submenu_item(ui: &mut egui::Ui, glyph: &str, label: &str, content: impl FnOnce(&mut egui::Ui)) {
    let (r, resp, g) = menu_row(ui, label, false, true);
    let open = egui::containers::menu::SubMenu::new().show(ui, &resp, content);
    let hov = flow::on(ui.ctx(), resp.id, resp.hovered() || open.is_some(), 0.08);
    paint_menu_row(ui, r, g, glyph, false, hov);
    paint_icon(ui.painter(), r.right_center() - Vec2::new(14.0, 0.0), super::icons::CARET_RIGHT, 13.0, MUTED(), false);
}

/// Thin divider inside a menu.
pub(crate) fn menu_sep(ui: &mut egui::Ui) {
    let w = menu_width(ui, 0.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 9.0), Sense::hover());
    ui.painter().line_segment([r.left_center() + Vec2::new(8.0, 0.0), r.right_center() - Vec2::new(8.0, 0.0)], Stroke::new(1.0, LINE()));
}

/// Pill radius: classic keeps `classic`, other styles use their own.
pub(crate) fn look_pill(classic: f32) -> f32 {
    if super::style::style() == 0 { classic } else { super::style::look().pill as f32 }
}

/// A toggle with a letter or two in a ring ("HD", "1").
pub(crate) fn letter_btn(ui: &mut egui::Ui, text: &str, on: bool, tip: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::click());
    let k = flow::on(ui.ctx(), resp.id.with("on"), on, 0.18);
    let hov = flow::on(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
    let press = flow::press(ui.ctx(), resp.id, resp.is_pointer_button_down_on());
    let b = egui::Rect::from_center_size(r.center(), Vec2::new(if text.len() > 1 { 28.0 } else { 22.0 }, 21.0) * (1.0 + 0.05 * hov - 0.12 * press));
    let p = ui.painter();
    p.rect_filled(b, if text.len() > 1 { 7.0 } else { 11.0 }, ACCENT().gamma_multiply(k));
    p.rect_stroke(b, if text.len() > 1 { 7.0 } else { 11.0 }, Stroke::new(1.6, MUTED().lerp_to_gamma(TEXT(), hov).lerp_to_gamma(ACCENT(), k)), egui::StrokeKind::Inside);
    p.text(b.center(), Align2::CENTER_CENTER, text, bold(12.0), MUTED().lerp_to_gamma(TEXT(), hov).lerp_to_gamma(Color32::WHITE, k));
    resp.on_hover_text(tip).clicked()
}

/// An icon and a label for a button. (Icons need their own font: in others the same code can be
/// a different sign.)
pub(crate) fn labeled(icon: &str, text: &str) -> LayoutJob {
    let mut j = LayoutJob::default();
    j.append(icon, 0.0, egui::TextFormat { valign: Align::Center, ..egui::TextFormat::simple(ico(16.0), Color32::PLACEHOLDER) });
    j.append(text, 7.0, egui::TextFormat { valign: Align::Center, ..egui::TextFormat::simple(FontId::proportional(14.5), Color32::PLACEHOLDER) });
    j
}

/// A window over the chat. The chat's own bars are drawn after everything on egui's usual layer
/// for windows, so ours are one layer higher.
pub(crate) fn window<'a>(ctx: &egui::Context, id: &str, title: impl Into<egui::WidgetText>) -> egui::Window<'a> {
    let id = egui::Id::unique(("window", id));
    flow::dialog(ctx, id);
    egui::Window::new(title).id(id).order(egui::Order::Foreground)
}
