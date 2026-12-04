//! The 📎 menu (Document, Photos & Videos, Camera, Audio, Contact, Poll, Event, New sticker)
//! and its small dialogs.

use super::*;

#[derive(Default)]
pub(crate) struct PollDraft {
    pub question: String,
    pub options: Vec<String>,
    pub multi: bool,
}

pub(crate) struct EventDraft {
    pub name: String,
    pub description: String,
    pub date: String,
    pub time: String,
}

pub(crate) struct CameraShot {
    _guard: crate::video::Guard,
}

#[derive(Default)]
pub(crate) enum AttachDialog {
    #[default]
    None,
    Contact(String),
    Poll(PollDraft),
    Event(EventDraft),
    Camera(Option<CameraShot>, Option<String>),
}

const ITEMS: [(&str, &str, Color32); 8] = [
    ("\u{E23A}", "Document", Color32::from_rgb(0x7f, 0x66, 0xff)),
    ("\u{E836}", "Photos & videos", Color32::from_rgb(0x00, 0x7b, 0xfc)),
    ("\u{E10E}", "Camera", Color32::from_rgb(0xff, 0x2e, 0x74)),
    ("\u{E2A6}", "Audio", Color32::from_rgb(0xff, 0x7a, 0x2f)),
    ("\u{E4C2}", "Contact", Color32::from_rgb(0x00, 0x9d, 0xe2)),
    ("\u{E150}", "Poll", Color32::from_rgb(0xff, 0xbc, 0x38)),
    ("\u{E10A}", "Event", Color32::from_rgb(0xff, 0x2e, 0x74)),
    ("\u{E5AC}", "New sticker", Color32::from_rgb(0x02, 0xa6, 0x98)),
];

impl App {
    /// Popup menu above the 📎 button.
    pub(super) fn attach_menu(&mut self, ctx: &egui::Context, anchor: egui::Rect, chat: &str) {
        if !self.attach_open {
            return;
        }
        let t = self.anim_bool(ctx, "attach_menu_t", true, 0.16);
        let h = ITEMS.len() as f32 * 42.0 + 16.0;
        // width fits the longest label; the icon column sits right above the 📎 button
        let label_w = ITEMS.iter().map(|(_, l, _)| ctx.fonts_mut(|f| f.layout_no_wrap(l.to_string(), FontId::proportional(14.5), TEXT()).size().x)).fold(0.0, f32::max);
        let row_w = 52.0 + label_w + 22.0;
        let pos = egui::pos2(anchor.center().x - 8.0 - 22.0, anchor.top() - h - 10.0);
        let mut picked = None;
        let area = egui::Area::new(egui::Id::unique("attach_menu")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
            ui.set_opacity(t);
            egui::Frame::new()
                .fill(HEADER())
                .corner_radius(14)
                .stroke(Stroke::new(1.0, LINE()))
                .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(90) })
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    for (i, (icon, label, col)) in ITEMS.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(row_w, 42.0), Sense::click());
                        let hov = self.anim_bool(ctx, ("att_h", i), resp.hovered(), 0.1);
                        if hov > 0.0 {
                            ui.painter().rect_filled(r, 10.0, SELECTED().gamma_multiply(hov));
                        }
                        let c = r.left_center() + Vec2::new(22.0, 0.0);
                        ui.painter().circle_filled(c, 15.0, *col);
                        ui.painter().text(c, Align2::CENTER_CENTER, *icon, icof(16.0), Color32::WHITE);
                        ui.painter().text(r.left_center() + Vec2::new(52.0, 0.0), Align2::LEFT_CENTER, *label, FontId::proportional(14.5), TEXT());
                        if resp.clicked() {
                            picked = Some(i);
                        }
                    }
                });
        });
        // grow out of the 📎 button
        if t < 1.0 {
            let k = fx::ease(t);
            let s = 0.9 + 0.1 * k;
            let origin = area.response.rect.left_bottom();
            ctx.set_transform_layer(area.response.layer_id, egui::emath::TSTransform::new(origin.to_vec2() * (1.0 - s) + Vec2::new(0.0, (1.0 - k) * 8.0), s));
        }
        let clicked_outside = ctx.input(|i| i.pointer.any_click())
            && !area.response.rect.contains(ctx.input(|i| i.pointer.interact_pos()).unwrap_or_default())
            && !anchor.contains(ctx.input(|i| i.pointer.interact_pos()).unwrap_or_default());
        if clicked_outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.attach_open = false;
        }
        let Some(i) = picked else { return };
        self.attach_open = false;
        match i {
            0 => {
                if let Some(files) = rfd::FileDialog::new().pick_files() {
                    for path in files {
                        let _ = self.cmd.send(Cmd::SendDocument { chat: chat.to_string(), path });
                    }
                }
            }
            1 => {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Photos & videos", &["jpg", "jpeg", "png", "webp", "gif", "mp4", "mov", "3gp", "mkv", "webm"])
                    .pick_files()
                {
                    self.attachments.extend(files);
                }
            }
            2 => self.attach_dialog_state = AttachDialog::Camera(None, None),
            3 => {
                if let Some(files) = rfd::FileDialog::new().add_filter("Audio", &["mp3", "m4a", "aac", "ogg", "opus", "wav", "flac"]).pick_files() {
                    for path in files {
                        let _ = self.cmd.send(Cmd::SendFile { chat: chat.to_string(), path, caption: String::new(), view_once: false });
                    }
                }
            }
            4 => self.attach_dialog_state = AttachDialog::Contact(String::new()),
            5 => self.attach_dialog_state = AttachDialog::Poll(PollDraft { question: String::new(), options: vec![String::new(), String::new()], multi: false }),
            6 => {
                let now = Local::now() + chrono::Duration::hours(1);
                self.attach_dialog_state = AttachDialog::Event(EventDraft {
                    name: String::new(),
                    description: String::new(),
                    date: now.format("%d.%m.%Y").to_string(),
                    time: now.format("%H:00").to_string(),
                });
            }
            _ => self.sticker_maker = Some(sticker_maker::StickerMaker::new()),
        }
    }

    pub(super) fn attach_dialogs(&mut self, ctx: &egui::Context) {
        let Some(chat) = self.open.clone() else { return };
        let mut state = std::mem::take(&mut self.attach_dialog_state);
        let mut keep = true;
        match &mut state {
            AttachDialog::None => keep = false,
            AttachDialog::Contact(search) => {
                let list = db::contact_list(&self.db).unwrap_or_default();
                egui::Window::new("Send contact").open(&mut keep).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
                    ui.add(egui::TextEdit::singleline(search).hint_text("\u{E30C} Search").desired_width(320.0));
                    let q = db::fold(search);
                    egui::ScrollArea::vertical().id_salt("attach_148").max_height(380.0).show(ui, |ui| {
                        for (jid, name) in list.iter().filter(|(_, n)| q.is_empty() || db::fold(n).contains(&q)).take(300) {
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(320.0, 44.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 6.0, SELECTED());
                            }
                            self.paint_avatar(ui, r.left_center() + Vec2::new(20.0, 0.0), 16.0, jid, name, false);
                            ui.painter().text(r.left_center() + Vec2::new(44.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(14.5), TEXT());
                            if resp.clicked() {
                                let _ = self.cmd.send(Cmd::SendContact { chat: chat.clone(), contact: jid.clone() });
                                self.attach_dialog_state = AttachDialog::None;
                            }
                        }
                    });
                });
                if matches!(self.attach_dialog_state, AttachDialog::None) && keep {
                    // a contact was picked this frame
                    let picked = ctx.input(|i| i.pointer.any_click());
                    if picked {
                        keep = false;
                    }
                }
            }
            AttachDialog::Poll(p) => {
                let mut send = false;
                egui::Window::new("Create poll").open(&mut keep).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
                    ui.label(RichText::new("Question").small().color(ACCENT()));
                    ui.add(egui::TextEdit::singleline(&mut p.question).hint_text("Ask a question").desired_width(340.0));
                    ui.add_space(6.0);
                    ui.label(RichText::new("Options").small().color(ACCENT()));
                    let mut remove = None;
                    for (i, o) in p.options.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(o).hint_text(format!("Option {}", i + 1)).desired_width(300.0));
                            if ui.small_button("✖").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove
                        && p.options.len() > 2
                    {
                        p.options.remove(i);
                    }
                    // auto-add an empty option as you fill the last one (like the phone app)
                    if p.options.last().is_some_and(|o| !o.trim().is_empty()) && p.options.len() < 12 {
                        p.options.push(String::new());
                    }
                    ui.checkbox(&mut p.multi, "Allow multiple answers");
                    let valid = !p.question.trim().is_empty() && p.options.iter().filter(|o| !o.trim().is_empty()).count() >= 2;
                    if ui.add_enabled(valid, egui::Button::new(RichText::new("Send poll →").color(Color32::WHITE)).fill(ACCENT())).clicked() {
                        send = true;
                    }
                });
                if send {
                    let options: Vec<String> = p.options.iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect();
                    let _ = self.cmd.send(Cmd::SendPoll { chat: chat.clone(), question: p.question.trim().to_string(), options, multi: p.multi });
                    keep = false;
                }
            }
            AttachDialog::Event(e) => {
                let mut send = false;
                let mut err = None;
                egui::Window::new("Create event").open(&mut keep).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut e.name).hint_text("Event name").desired_width(340.0));
                    ui.add(egui::TextEdit::multiline(&mut e.description).hint_text("Description (optional)").desired_rows(2).desired_width(340.0));
                    ui.horizontal(|ui| {
                        ui.label("Date");
                        ui.add(egui::TextEdit::singleline(&mut e.date).hint_text("dd.mm.yyyy").desired_width(110.0));
                        ui.label("Time");
                        ui.add(egui::TextEdit::singleline(&mut e.time).hint_text("hh:mm").desired_width(70.0));
                    });
                    if ui.add_enabled(!e.name.trim().is_empty(), egui::Button::new(RichText::new("Send event →").color(Color32::WHITE)).fill(ACCENT())).clicked() {
                        send = true;
                    }
                });
                if send {
                    match chrono::NaiveDateTime::parse_from_str(&format!("{} {}", e.date.trim(), e.time.trim()), "%d.%m.%Y %H:%M")
                        .ok()
                        .and_then(|d| d.and_local_timezone(Local).single())
                    {
                        Some(dt) => {
                            let _ = self.cmd.send(Cmd::SendEvent { chat: chat.clone(), name: e.name.trim().into(), description: e.description.trim().into(), start: dt.timestamp() });
                            keep = false;
                        }
                        None => err = Some("Date/time format: 28.11.2026 and 18:30"),
                    }
                }
                if let Some(m) = err {
                    self.toast(m.into());
                }
            }
            AttachDialog::Camera(guard, err) => {
                if guard.is_none() && err.is_none() {
                    match crate::video::start_preview(self.shared.video.clone(), self.repaint_fn()) {
                        Ok(g) => *guard = Some(CameraShot { _guard: g }),
                        Err(e) => *err = Some(format!("{e:#}")),
                    }
                }
                let mut shot = false;
                egui::Window::new("Camera").open(&mut keep).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
                    if let Some(e) = err {
                        ui.label(RichText::new(e.as_str()).color(Color32::from_rgb(0xf1, 0x5c, 0x6d)));
                        return;
                    }
                    let frame = self.shared.video.local.lock().clone();
                    match frame {
                        Some(f) => {
                            let img = egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.px);
                            let t = match self.textures.get_mut("cam:shot") {
                                Some(t) => {
                                    t.set(img, TextureOptions::LINEAR);
                                    t.clone()
                                }
                                None => {
                                    let t = ctx.load_texture("cam:shot", img, TextureOptions::LINEAR);
                                    self.textures.insert("cam:shot".into(), t.clone());
                                    t
                                }
                            };
                            ui.add(egui::Image::new(&t).fit_to_exact_size(Vec2::new(560.0, 315.0)).uv(egui::Rect::from_min_max(egui::pos2(1.0, 0.0), egui::pos2(0.0, 1.0))).corner_radius(8));
                        }
                        None => {
                            let (r, _) = ui.allocate_exact_size(Vec2::new(560.0, 315.0), Sense::hover());
                            fx::shimmer(ui, r, 8.0);
                        }
                    }
                    ui.vertical_centered(|ui| {
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::click());
                        let hov = if resp.hovered() { 1.0 } else { 0.0 };
                        ui.painter().circle_stroke(r.center(), 25.0, Stroke::new(3.0, Color32::WHITE));
                        ui.painter().circle_filled(r.center(), 19.0 + hov * 2.0, Color32::WHITE);
                        if resp.on_hover_text("Take photo").clicked() {
                            shot = true;
                        }
                    });
                });
                let frame = if shot { self.shared.video.local.lock().clone() } else { None };
                if let Some(f) = frame {
                    let dir = dirs::data_dir().unwrap_or_default().join("LiteWA").join("media");
                    let path = dir.join(format!("camera-{}.jpg", chrono::Utc::now().timestamp_millis()));
                    // flip horizontally back (preview is mirrored, the photo isn't)
                    if let Some(img) = image::RgbaImage::from_raw(f.w as u32, f.h as u32, f.px) {
                        let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
                        if rgb.save(&path).is_ok() {
                            self.attachments.push(path);
                            let c = Color32::WHITE;
                            let _ = c;
                        }
                    }
                    keep = false;
                }
            }
        }
        if keep && !matches!(state, AttachDialog::None) && matches!(self.attach_dialog_state, AttachDialog::None) {
            self.attach_dialog_state = state;
        }
    }
}
