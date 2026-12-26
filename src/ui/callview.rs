//! Call banner (ringing / voice calls) and the full call screen for video calls.

use super::*;
use crate::video::Rgba;

/// Video and group calls take over the main area (unless you put them aside); voice calls use
/// the small banner.
pub(super) fn wants_call_screen(call: &CallUi, _shared: &Shared) -> bool {
    match call {
        CallUi::Active { video, chat, .. } | CallUi::Outgoing { video, chat, .. } => *video || chat.ends_with("@g.us"),
        _ => false,
    }
}

thread_local! {
    /// Buttons are being drawn on the small call bar (not on the camera view).
    static ON_BAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Round button of the call bar. `fill`: None for one that isn't on.
fn round_btn(ui: &mut egui::Ui, glyph: &str, tip: &str, fill: Option<Color32>, on: bool) -> egui::Response {
    // quiet buttons: light on the dark camera view, the theme's colours on the call bar
    let on_bar = ON_BAR.with(|b| b.get());
    let (fill, ink) = match fill {
        Some(c) => (c, Color32::WHITE),
        None if on_bar => (SELECTED(), TEXT()),
        None => (Color32::from_white_alpha(38), Color32::WHITE),
    };
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::click());
    let hov = flow::on(ui.ctx(), resp.id, resp.hovered(), 0.12);
    let press = flow::press(ui.ctx(), resp.id, resp.is_pointer_button_down_on());
    ui.painter().circle_filled(r.center(), 21.0 * (1.0 + 0.04 * hov - 0.07 * press), fill.lerp_to_gamma(Color32::WHITE, 0.12 * hov));
    paint_icon(ui.painter(), r.center(), glyph, 20.0, ink, on);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip)
}

/// Behind the pictures of a call.
const VIEW_BG: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x12);
const RED: Color32 = Color32::from_rgb(0xea, 0x00, 0x38);

impl App {
    fn call_info(&self) -> Option<(String, String, String)> {
        let status = match &self.call {
            CallUi::Incoming { video: true, .. } => "Incoming video call".to_string(),
            CallUi::Incoming { .. } => "Incoming voice call".to_string(),
            CallUi::Outgoing { chat, .. } if chat.ends_with("@g.us") => "Calling the group…".to_string(),
            CallUi::Outgoing { .. } => "Calling…".to_string(),
            CallUi::Active { since, chat, .. } => {
                let d = (now() - since).max(0);
                let t = format!("{:02}:{:02}", d / 60, d % 60);
                let n = self.call_people.iter().filter(|p| p.joined).count();
                if chat.ends_with("@g.us") { format!("{} in the call · {t}", n + 1) } else { t }
            }
            CallUi::Idle => return None,
        };
        match &self.call {
            CallUi::Incoming { chat, name, .. } | CallUi::Outgoing { chat, name, .. } | CallUi::Active { chat, name, .. } => {
                Some((chat.clone(), name.clone(), status))
            }
            CallUi::Idle => None,
        }
    }

    fn call_buttons(&mut self, ui: &mut egui::Ui) {
        match self.call.clone() {
            CallUi::Incoming { video, .. } => {
                if video && ui.add(egui::Button::new(RichText::new("\u{E4DA} Video").color(Color32::WHITE)).fill(ACCENT())).clicked() {
                    let _ = self.cmd.send(Cmd::AcceptCall { video: true });
                }
                let label = if video { "\u{E3B8} Voice only" } else { "Accept" };
                if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(ACCENT())).clicked() {
                    let _ = self.cmd.send(Cmd::AcceptCall { video: false });
                }
                if ui.add(egui::Button::new(RichText::new("Decline").color(Color32::WHITE)).fill(RED)).clicked() {
                    let _ = self.cmd.send(Cmd::DeclineCall);
                }
            }
            CallUi::Idle => {}
            call => {
                if matches!(call, CallUi::Active { .. }) {
                    let tip = if self.muted { "Unmute" } else { "Mute" };
                    if round_btn(ui, icons::MICROPHONE, tip, if self.muted { Some(RED) } else { None }, !self.muted).clicked() {
                        self.muted = !self.muted;
                        let _ = self.cmd.send(Cmd::SetMuted(self.muted));
                    }
                    if self.video_upgrade && !self.camera_on && !self.screen_on {
                        if round_btn(ui, icons::VIDEO_CAMERA, "They want to switch to video: turn your camera on", Some(ACCENT()), true).clicked() {
                            self.video_upgrade = false;
                            let _ = self.cmd.send(Cmd::AcceptVideoUpgrade);
                        }
                    } else if round_btn(ui, icons::VIDEO_CAMERA, if self.camera_on { "Turn camera off" } else { "Turn camera on" }, if self.camera_on { Some(ACCENT()) } else { None }, self.camera_on).clicked() {
                        let _ = self.cmd.send(Cmd::SetCamera(!self.camera_on));
                    }
                    self.share_button(ui);
                }
                if round_btn(ui, icons::PHONE, "Hang up", Some(RED), true).clicked() {
                    let _ = self.cmd.send(Cmd::Hangup);
                }
            }
        }
    }

    /// Share a screen or a window; while sharing, the button stops it.
    fn share_button(&mut self, ui: &mut egui::Ui) {
        let r = round_btn(ui, icons::MONITOR, if self.screen_on { "Stop sharing" } else { "Share your screen" }, if self.screen_on { Some(ACCENT()) } else { None }, self.screen_on);
        if self.screen_on {
            if r.clicked() {
                let _ = self.cmd.send(Cmd::ShareScreen(None));
            }
            return;
        }
        if r.clicked() {
            self.screens = crate::video::list_screens();
        }
        egui::Popup::menu(&r).align(egui::RectAlign::TOP).show(|ui| {
            egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                let mut pick = None;
                for (i, (name, what)) in self.screens.iter().enumerate() {
                    let window = matches!(what, crate::video::ScreenSource::Window(_));
                    if window && i > 0 && !matches!(self.screens[i - 1].1, crate::video::ScreenSource::Window(_)) {
                        menu_sep(ui);
                    }
                    let mut label: String = name.chars().take(44).collect();
                    if label.len() < name.len() {
                        label.push('…');
                    }
                    if menu_item(ui, if window { icons::ARROW_SQUARE_OUT } else { icons::MONITOR }, &label, false) {
                        pick = Some(what.clone());
                    }
                }
                if self.screens.is_empty() {
                    ui.label(RichText::new("Nothing to share").color(MUTED()));
                }
                if let Some(w) = pick {
                    let _ = self.cmd.send(Cmd::ShareScreen(Some(w)));
                    ui.close();
                }
            });
        });
    }

    /// The call as the camera view, and not on its way to or from it: it is drawn in the main area.
    pub(super) fn call_screen_open(&self) -> bool {
        self.call_wants_screen() && self.call_at_rest
    }

    pub(super) fn call_wants_screen(&self) -> bool {
        !self.call_aside && wants_call_screen(&self.call, &self.shared)
    }

    /// The call floats at the top as a small bar, or fills the main area. Both are one piece: it
    /// drops out of the top edge when a call starts, the bar grows into the camera view and
    /// shrinks back into it, and it slips away again at the end. `full`: the main area.
    pub(super) fn call_surface(&mut self, ctx: &egui::Context, full: egui::Rect) {
        let big = self.call_wants_screen();
        let info = self.call_info();
        if let Some((jid, name, status)) = info.clone() {
            self.call_seen = Some((jid, name, status, big));
        }
        let Some((jid, name, status, was_big)) = self.call_seen.clone() else {
            self.call_at_rest = true;
            return;
        };
        let live = info.is_some();
        let id = egui::Id::unique("call_surface");
        // out of the top edge and back
        let v = if self.call_shown { motion::go(ctx, id.with("v"), live as u8 as f32, if live { Tuning::APPEAR } else { Tuning::new(0.30, 1.0) }).0 } else { motion::go(ctx, id.with("v"), 0.0, Tuning::APPEAR).0 };
        // bar (0) .. camera view (1)
        let x = motion::go(ctx, id.with("x"), if live { big } else { was_big } as u8 as f32, Tuning::new(0.46, 0.84)).0;
        if !std::mem::replace(&mut self.call_shown, true) {
            ctx.request_repaint();
        }
        if !live && v < 0.01 {
            self.call_seen = None;
            self.call_shown = false;
            self.call_at_rest = true;
            return;
        }
        let was_at_rest = std::mem::replace(&mut self.call_at_rest, v == 1.0 && (x == 0.0 || x == 1.0));
        if was_at_rest && self.call_at_rest && x == 1.0 {
            return; // `call_screen` draws it (from the frame after the one it arrives in)
        }
        let can_open = self.call_aside && wants_call_screen(&self.call, &self.shared);
        let screen = ctx.content_rect();
        let size = ctx.data(|d| d.get_temp::<Vec2>(id.with("size"))).unwrap_or(Vec2::new(420.0, 68.0));
        let size = Vec2::new(motion::go(ctx, id.with("w"), size.x, Tuning::SMOOTH).0, motion::go(ctx, id.with("h"), size.y, Tuning::SMOOTH).0);
        let bar = egui::Rect::from_min_size(egui::pos2(screen.center().x - size.x / 2.0, screen.top() + 12.0), size);
        let seed = egui::Rect::from_center_size(egui::pos2(screen.center().x, screen.top() - 16.0), Vec2::new(110.0, 26.0));
        let mix = |a: egui::Rect, b: egui::Rect, k: f32| egui::Rect::from_min_max(a.min + (b.min - a.min) * k, a.max + (b.max - a.max) * k);
        let rect = mix(seed, mix(bar, full, x), v);
        if !rect.is_positive() {
            return;
        }
        // it is roundest half way, like a drop
        let k = x.clamp(0.0, 1.0);
        let radius = egui::lerp(18.0..=if style::style() == 1 { 20.0 } else { 0.0 }, k) + 34.0 * (std::f32::consts::PI * k).sin() + 16.0 * (1.0 - v.clamp(0.0, 1.0));
        let radius = radius.min(rect.height() / 2.0).min(rect.width() / 2.0);
        let in_bar = 1.0 - motion::smoothstep(0.02, 0.35, x);
        let in_view = motion::smoothstep(0.12, 0.7, x);
        let shown = motion::smoothstep(0.35, 0.95, v);
        egui::Area::new(egui::Id::unique("litewa_call")).fixed_pos(rect.min).constrain(false).fade_in(false).order(egui::Order::Foreground).show(ctx, |ui| {
            let (_, back) = ui.allocate_exact_size(rect.size(), Sense::click());
            ui.set_clip_rect(screen);
            let p = ui.painter().clone();
            if k < 1.0 {
                if style::shadows() && style::style() != 1 {
                    p.add(egui::epaint::Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(100) }.as_shape(rect, CornerRadius::same(radius as u8)));
                }
                p.rect_filled(rect, radius, style::popup_fill());
                p.rect_stroke(rect, radius, Stroke::new(1.0, ACCENT().gamma_multiply(in_bar * shown)), egui::StrokeKind::Inside);
            }
            if x > 0.0 {
                p.rect_filled(rect, radius, VIEW_BG.gamma_multiply(motion::smoothstep(0.0, 0.45, x)));
                // the camera view as it will be, small enough to cover the piece
                if live && in_view > 0.0 {
                    let layer = ui.layer_id();
                    let from = ctx.graphics(|g| g.get(layer).map(|l| l.next_idx().0).unwrap_or(0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| self.call_view(ui, false));
                    let s = (rect.width() / full.width()).max(rect.height() / full.height());
                    let xf = egui::emath::TSTransform::new(rect.center().to_vec2() - full.center().to_vec2() * s, s);
                    ctx.graphics_mut(|g| {
                        let Some(list) = g.get_mut(layer) else { return };
                        for i in from..list.next_idx().0 {
                            list.mutate_shape(egui::layers::ShapeIdx(i), |cs| {
                                cs.transform(xf);
                                cs.clip_rect = cs.clip_rect.intersect(rect.shrink(1.0));
                                flow::fade(&mut cs.shape, in_view);
                            });
                        }
                    });
                }
            }
            if in_bar > 0.0 {
                // laid out at its real size, so nothing is squeezed on the way
                let inner = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + (rect.height() * 0.5).min(size.y / 2.0)), size).shrink2(Vec2::new(16.0, 12.0));
                let used = ui.scope_builder(egui::UiBuilder::new().max_rect(inner.with_max_x(inner.left() + 900.0)), |ui| {
                    ui.set_clip_rect(rect.shrink(1.0));
                    ui.multiply_opacity(in_bar * shown);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                        self.paint_avatar(ui, r.center(), 22.0, &jid, &name, jid.ends_with("@g.us"));
                        ui.vertical(|ui| {
                            ui.set_max_width(240.0);
                            ui.add(egui::Label::new(RichText::new(&name).size(16.0).strong().color(TEXT())).truncate());
                            ui.label(RichText::new(if live { status.as_str() } else { "Call ended" }).color(MUTED()));
                        });
                        if live {
                            ui.add_space(16.0);
                            ON_BAR.with(|b| b.set(true));
                            self.call_buttons(ui);
                            ON_BAR.with(|b| b.set(false));
                            if can_open && icon_btn(ui, icons::ARROW_SQUARE_OUT, 18.0, "Back to the call", false).clicked() {
                                self.call_aside = false;
                            }
                        }
                    })
                    .response
                    .rect
                    .size()
                });
                let want = used.inner + Vec2::new(32.0, 24.0);
                if live {
                    ctx.data_mut(|d| d.insert_temp(id.with("size"), want));
                }
            }
            // put aside: a click anywhere on the bar opens the call again
            if can_open && x == 0.0 && back.clicked() {
                self.call_aside = false;
            }
        });
        if matches!(self.call, CallUi::Active { .. }) {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// Brings the textures of a call up to date and returns the size of each picture. Only
    /// pictures that are really new are copied: cameras send 15 to 30 a second, the screen shows
    /// up to 240.
    fn call_pictures(&mut self, ctx: &egui::Context) -> HashMap<String, Vec2> {
        let video = self.shared.video.clone();
        let mut sizes = HashMap::new();
        let mut take = |app: &mut App, key: String, f: &Rgba| {
            let now = (f.seq, f.w, f.h);
            if app.vid_shown.get(&key) != Some(&now) || !app.textures.contains_key(&key) {
                let img = egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.px);
                match app.textures.get_mut(&key) {
                    Some(t) => t.set(img, TextureOptions::LINEAR),
                    None => {
                        app.textures.insert(key.clone(), ctx.load_texture(&key, img, TextureOptions::LINEAR));
                    }
                }
                app.vid_shown.insert(key.clone(), now);
            }
            sizes.insert(key, Vec2::new(f.w as f32, f.h as f32));
        };
        for (k, f) in video.remote.lock().iter() {
            take(self, format!("vid:r:{k}"), f);
        }
        if let Some(f) = video.local.lock().as_ref() {
            take(self, "vid:local".into(), f);
        }
        // only the pictures of people who are still there
        self.vid_shown.retain(|k, _| sizes.contains_key(k));
        self.textures.retain(|k, _| !k.starts_with("vid:") || sizes.contains_key(k));
        sizes
    }

    /// Video and group calls: everyone's picture, our own in the corner, controls at the bottom.
    pub(super) fn call_screen(&mut self, ui: &mut egui::Ui) {
        self.call_view(ui, true);
    }

    /// `alone`: it fills the main area (on the way there, `call_surface` paints the background).
    fn call_view(&mut self, ui: &mut egui::Ui, alone: bool) {
        let ctx = ui.ctx().clone();
        let Some((jid, name, status)) = self.call_info() else { return };
        let group = jid.ends_with("@g.us");
        let full = ui.max_rect();
        if alone {
            ui.painter().rect_filled(full, 0.0, VIEW_BG);
        }

        let pictures = self.call_pictures(&ctx);
        let ringing: Vec<String> = if group { self.call_people.iter().filter(|p| !p.joined).map(|p| p.name.clone()).collect() } else { vec![] };
        let area = egui::Rect::from_min_max(full.min + Vec2::new(12.0, 48.0), full.max - Vec2::new(12.0, if ringing.is_empty() { 88.0 } else { 110.0 }));
        let local = pictures.get("vid:local").copied();

        // (video key, who, name, sharing, hand)
        let mut tiles: Vec<(String, String, String, bool, bool)> = if group {
            self.call_people.iter().filter(|p| p.joined).map(|p| (p.video_key.clone(), p.jid.clone(), p.name.clone(), p.sharing, p.hand)).collect()
        } else {
            vec![(String::new(), jid.clone(), name.clone(), false, false)]
        };
        // groups: our own picture is one of the tiles, so it never covers anybody
        if group && !tiles.is_empty() && local.is_some() {
            tiles.push((ME.into(), String::new(), "You".into(), false, false));
        }
        // a shared screen comes first and gets most of the room
        tiles.sort_by_key(|t| !t.3);
        let rects = tile_rects(area, tiles.len(), tiles.first().is_some_and(|t| t.3));
        for ((key, who, name, _, hand), r) in tiles.iter().zip(rects) {
            let mine = key == ME;
            let tex = if mine { "vid:local".to_string() } else { format!("vid:r:{key}") };
            let frame = pictures.get(&tex).copied().and_then(|s| self.textures.get(&tex).cloned().map(|t| (t, s)));
            if group {
                ui.painter().rect_filled(r, 12.0, Color32::from_white_alpha(14));
            }
            match frame {
                Some((t, s)) => {
                    let k = (r.width() / s.x).min(r.height() / s.y);
                    egui::Image::new(&t).uv(own_uv(mine && !self.shared.video.local_is_screen.load(Ordering::Relaxed))).corner_radius(if group { 12 } else { 6 }).paint_at(ui, egui::Rect::from_center_size(r.center(), s * k));
                }
                None => {
                    let rad = (r.height() * 0.22).clamp(20.0, 60.0);
                    self.paint_avatar(ui, r.center() - Vec2::new(0.0, if group { 0.0 } else { 40.0 }), rad, who, name, false);
                    if !group {
                        ui.painter().text(r.center() + Vec2::new(0.0, 44.0), Align2::CENTER_CENTER, name, FontId::proportional(22.0), Color32::WHITE);
                        ui.painter().text(r.center() + Vec2::new(0.0, 72.0), Align2::CENTER_CENTER, &status, FontId::proportional(15.0), Color32::from_gray(170));
                    }
                }
            }
            if group {
                let g = one_line(ui.painter(), name, r.width() - 40.0, 13.0, Color32::WHITE);
                let tag = egui::Rect::from_min_size(r.left_bottom() + Vec2::new(8.0, -30.0), g.size() + Vec2::new(16.0, 6.0));
                ui.painter().rect_filled(tag, 8.0, Color32::from_black_alpha(140));
                ui.painter().galley(tag.min + Vec2::new(8.0, 3.0), g, Color32::WHITE);
            }
            if *hand {
                paint_icon(ui.painter(), r.right_top() + Vec2::new(-22.0, 22.0), icons::HAND, 22.0, Color32::from_rgb(0xff, 0xc8, 0x3d), true);
            }
        }
        if group && tiles.is_empty() {
            self.paint_avatar(ui, area.center() - Vec2::new(0.0, 60.0), 60.0, &jid, &name, true);
            ui.painter().text(area.center() + Vec2::new(0.0, 24.0), Align2::CENTER_CENTER, "Waiting for someone to join…", FontId::proportional(16.0), Color32::from_gray(190));
        }
        if !ringing.is_empty() {
            let g = one_line(ui.painter(), &format!("Not in the call yet: {}", ringing.join(", ")), area.width() - 20.0, 12.5, Color32::from_gray(160));
            ui.painter().galley(egui::pos2(area.center().x - g.size().x / 2.0, area.bottom() + 6.0), g, Color32::from_gray(160));
        }

        if local.is_none() {
            self.self_view_since = None;
        }
        if let Some(f) = local.filter(|_| !group || tiles.is_empty())
            && let Some(t) = self.textures.get("vid:local").cloned()
        {
            let w = (full.width() * 0.2).clamp(140.0, 280.0);
            let h = w * f.y / f.x.max(1.0);
            // your own picture pops up when the camera comes on
            let since = *self.self_view_since.get_or_insert_with(Moment::now);
            let k = motion::curve(since.secs(), Tuning::new(0.42, 0.70));
            if since.secs() < 1.5 {
                ctx.request_repaint();
            }
            let r = egui::Rect::from_min_size(full.right_bottom() + Vec2::new(-w - 16.0, -h - 96.0), Vec2::new(w, h));
            let r = egui::Rect::from_min_size(r.max - r.size() * (0.4 + 0.6 * k), r.size() * (0.4 + 0.6 * k));
            let screen = self.shared.video.local_is_screen.load(Ordering::Relaxed);
            let uv = own_uv(!screen);
            egui::Image::new(&t).uv(uv).corner_radius(10).paint_at(ui, r);
            ui.painter().rect_stroke(r, 10.0, Stroke::new(1.0, Color32::from_white_alpha(60)), egui::StrokeKind::Outside);
            if screen {
                ui.painter().text(r.left_top() + Vec2::new(8.0, 6.0), Align2::LEFT_TOP, "You're sharing this", FontId::proportional(11.5), Color32::WHITE);
            }
        }
        let g = one_line(ui.painter(), &format!("{name} · {status}"), full.width() - 80.0, 15.0, Color32::WHITE);
        ui.painter().galley(full.left_top() + Vec2::new(18.0, 14.0), g, Color32::WHITE);
        ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(full.right_top() + Vec2::new(-48.0, 6.0), Vec2::splat(36.0))), |ui| {
            if icon_btn(ui, icons::CARET_DOWN, 18.0, "Put the call aside and go back to your chats", false).clicked() {
                self.call_aside = true;
            }
        });

        // the bar is centred on its real width, measured last frame
        let id = egui::Id::unique("call_bar_w");
        let w = ctx.data(|d| d.get_temp::<f32>(id)).unwrap_or(230.0);
        let bar = egui::Rect::from_min_size(egui::pos2(full.center().x - w / 2.0, full.bottom() - 74.0), Vec2::new(full.width(), 60.0));
        let used = ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
            egui::Frame::new().fill(Color32::from_black_alpha(150)).corner_radius(30).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| ui.horizontal(|ui| self.call_buttons(ui))).response.rect.width()
        });
        if (used.inner - w).abs() > 0.5 {
            ctx.data_mut(|d| d.insert_temp(id, used.inner));
            ctx.request_repaint();
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

/// Key of our own tile in a group call.
const ME: &str = "me";

/// The camera is shown to ourselves mirrored, like in every video call app.
fn own_uv(mirror: bool) -> egui::Rect {
    let (l, r) = if mirror { (1.0, 0.0) } else { (0.0, 1.0) };
    egui::Rect::from_min_max(egui::pos2(l, 0.0), egui::pos2(r, 1.0))
}

/// Where the pictures of `n` people go. `lead`: the first one (a shared screen) gets the most room.
fn tile_rects(area: egui::Rect, n: usize, lead: bool) -> Vec<egui::Rect> {
    const GAP: f32 = 8.0;
    if n == 0 {
        return vec![];
    }
    if lead && n > 1 {
        let strip = (area.height() * 0.24).clamp(70.0, 150.0);
        let mut v = vec![area.with_max_y(area.bottom() - strip - GAP)];
        let row = area.with_min_y(area.bottom() - strip);
        let w = ((row.width() + GAP) / (n - 1) as f32 - GAP).min(strip * 1.6);
        v.extend((0..n - 1).map(|i| egui::Rect::from_min_size(row.min + Vec2::new(i as f32 * (w + GAP), 0.0), Vec2::new(w, strip))));
        return v;
    }
    // the number of columns that gives the biggest pictures
    let size = |cols: usize| {
        let rows = n.div_ceil(cols);
        let (w, h) = ((area.width() + GAP) / cols as f32 - GAP, (area.height() + GAP) / rows as f32 - GAP);
        (w, h, w.min(h * 16.0 / 9.0))
    };
    let cols = (1..=n).max_by(|a, b| size(*a).2.total_cmp(&size(*b).2)).unwrap_or(1);
    let (w, h, _) = size(cols);
    (0..n)
        .map(|i| {
            let (x, y) = (i % cols, i / cols);
            // a last row that isn't full is centred
            let in_row = if y == n / cols { n % cols } else { cols };
            let shift = (cols - in_row) as f32 * (w + GAP) / 2.0;
            egui::Rect::from_min_size(area.min + Vec2::new(shift + x as f32 * (w + GAP), y as f32 * (h + GAP)), Vec2::new(w, h))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fit_and_dont_overlap() {
        let area = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), Vec2::new(900.0, 560.0));
        for lead in [false, true] {
            for n in 0..=32 {
                let v = tile_rects(area, n, lead);
                assert_eq!(v.len(), n);
                for (i, a) in v.iter().enumerate() {
                    assert!(area.expand(0.5).contains_rect(*a), "{n} {lead}: {a:?}");
                    assert!(a.width() > 10.0 && a.height() > 10.0);
                    assert!(v[i + 1..].iter().all(|b| !a.shrink(0.5).intersects(*b)), "{n} {lead}: overlap");
                }
            }
        }
    }
}
