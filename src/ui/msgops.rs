//! Per-message actions and the overlays they open: hover reaction bar, context menu, reply/edit
//! banners, forward + delete dialogs, in-chat search, image viewer, attachment preview, mentions.

use super::*;
use crate::backend::ChatAct;

pub(super) const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

pub(crate) struct ForwardState {
    pub chat: String,
    pub id: String,
    pub picked: Vec<String>,
    pub search: String,
}

pub(crate) struct Viewer {
    pub chat: String,
    pub items: Vec<(String, Option<String>)>,
    pub idx: usize,
    pub zoom: f32,
    pub pan: Vec2,
    /// where the picture grew out of (its place in the chat), and how far it is
    pub from: Option<egui::Rect>,
    pub grow: Spring,
    pub at: f64,
    pub closing: bool,
    /// quarter turns
    pub rot: u8,
}

pub(crate) struct MsgMenu {
    pub id: String,
    pub at: egui::Pos2,
    pub opened: Moment,
}

pub(crate) struct ChatSearch {
    pub query: String,
    pub ran: String,
    pub hits: Vec<(String, i64)>,
    pub idx: usize,
}

impl App {
    // ───────────── bubble pieces ─────────────

    /// Quoted message shown at the top of a reply bubble (WhatsApp style: a tinted card the
    /// width of the bubble, a coloured bar, the sender's name and one or two lines of text, and
    /// a thumbnail when the quoted message is a photo). Returns true when clicked.
    pub(super) fn quote_block(&mut self, ui: &mut egui::Ui, m: &MsgRow) -> bool {
        let Some(qid) = &m.quote_id else { return false };
        let who = match m.quote_sender.as_str() {
            "me" => "You".to_string(),
            "" => "Message".to_string(),
            j => self.who(j).unwrap_or_default(),
        };
        let who = who.trim_start_matches("~ ").to_string();
        let bub = if m.from_me { BUBBLE_OUT() } else { BUBBLE_IN() }.to_opaque();
        let base = if who == "You" { ACCENT() } else { color_for(&who) };
        let col = if luma(bub) > 0.55 { shade(base, -0.35) } else { base.lerp_to_gamma(Color32::WHITE, 0.3) };
        let text = self.with_mentions(&m.quote_text);
        let text = if text.trim().is_empty() { "Message".to_string() } else { text.replace('\n', " ") };
        // the quoted photo, if we have it
        let thumb = self.quote_thumbs.entry(qid.clone()).or_insert_with(|| {
            self.db
                .query_row("SELECT thumb FROM messages WHERE id = ?1 AND chat = ?2 AND kind IN ('image','video','sticker')", rusqlite::params![qid, m.chat], |r| r.get::<_, Option<Vec<u8>>>(0))
                .ok()
                .flatten()
        }).clone();
        // as wide as the bubble was last frame (the bubble is laid out to its content)
        let full = self.bubble_w.get(&m.id).map(|w| w - 22.0).unwrap_or(0.0);
        let thumb_w = if thumb.is_some() { 46.0 } else { 0.0 };
        let font = FontId::proportional(13.0);
        let name_font = FontId::new(13.0, egui::FontFamily::Name("bold".into()));
        let p = ui.painter().clone();
        let name_w = p.layout_no_wrap(who.clone(), name_font.clone(), col).size().x;
        let text_w = p.layout_no_wrap(text.clone(), font.clone(), MUTED()).size().x;
        let max_w = ui.available_width().min(ui.max_rect().width());
        let w = (name_w.max(text_w.min(max_w - 24.0 - thumb_w)) + 24.0 + thumb_w).max(full).max(140.0).min(max_w);
        let inner_w = w - 20.0 - thumb_w;
        let mut job = LayoutJob::single_section(text.clone(), egui::TextFormat::simple(font.clone(), MUTED()));
        job.wrap.max_width = inner_w;
        job.wrap.max_rows = 2;
        job.wrap.break_anywhere = false;
        let tg = p.layout_job(job);
        let h = (8.0 + 17.0 + tg.size().y + 7.0).max(if thumb.is_some() { 52.0 } else { 0.0 });
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
        let hov = resp.hovered();
        let bg = if light() { Color32::from_black_alpha(if hov { 20 } else { 13 }) } else { Color32::from_black_alpha(if hov { 70 } else { 48 }) };
        let cr = 7.0;
        p.rect_filled(rect, cr, bg);
        // left bar, clipped to the rounded card
        p.rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(4.0, h)), CornerRadius { nw: cr as u8, sw: cr as u8, ne: 0, se: 0 }, col);
        let x = rect.left() + 12.0;
        let g = one_line_font(&p, &who, inner_w, name_font, col);
        p.galley(egui::pos2(x, rect.top() + 6.0), g, col);
        p.galley(egui::pos2(x, rect.top() + 24.0), tg, MUTED());
        if let Some(bytes) = thumb
            && let Some(t) = self.texture(ui.ctx(), &format!("qt:{qid}"), 96, || Some(bytes))
        {
            let tr = egui::Rect::from_min_size(egui::pos2(rect.right() - thumb_w, rect.top()), Vec2::new(thumb_w, h));
            egui::Image::new(&t).corner_radius(CornerRadius { ne: cr as u8, se: cr as u8, nw: 0, sw: 0 }).paint_at(ui, tr);
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
    }

    /// Reaction chips under a bubble.
    /// WhatsApp-style reaction pill: one rounded chip hanging off the bubble's bottom edge,
    /// with up to three emoji and the total. Click it to see who reacted (and remove yours).
    pub(super) fn reactions_row(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &MsgRow, actions: &mut Vec<Action>) {
        let Some(list) = self.reactions.get(&m.id).cloned() else { return };
        if list.is_empty() {
            return;
        }
        let Some(bubble) = self.bubble_rects.get(&m.rowid).copied() else { return };
        let mut kinds: Vec<(String, usize)> = vec![];
        for (e, _) in &list {
            match kinds.iter_mut().find(|c| c.0 == *e) {
                Some(c) => c.1 += 1,
                None => kinds.push((e.clone(), 1)),
            }
        }
        kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
        let mine = list.iter().any(|(_, w)| w == "me");
        let total = list.len();
        let pop = self.pop_in(ctx, ("rx", &m.id, list.len()), 0.3);
        // room under the bubble for the half of the pill that hangs below it
        let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
        let esz = 17.0;
        let shown = kinds.len().min(3);
        let count_txt = if total > 1 { total.to_string() } else { String::new() };
        let count_w = if count_txt.is_empty() { 0.0 } else { ui.painter().layout_no_wrap(count_txt.clone(), FontId::proportional(12.5), MUTED()).size().x + 4.0 };
        let w = 10.0 + shown as f32 * (esz + 1.0) + count_w + 6.0;
        let h = 26.0;
        let y = bubble.bottom() - 4.0 + h / 2.0;
        let x = if m.from_me { bubble.right() - 12.0 - w } else { bubble.left() + 10.0 };
        let pill = egui::Rect::from_min_size(egui::pos2(x, y - h / 2.0), Vec2::new(w, h));
        let pill = egui::Rect::from_center_size(pill.center(), pill.size() * pop.max(0.01));
        let _ = row;
        let resp = ui.interact(pill, egui::Id::unique(("rxp", &m.id)), Sense::click());
        let hov = self.anim_bool(ctx, ("rxh", &m.id), resp.hovered(), 0.1);
        let p = ui.painter();
        p.rect_filled(pill.expand(2.0), h / 2.0 + 2.0, BG());
        p.rect_filled(pill, h / 2.0, if light() { Color32::WHITE } else { CARD() }.lerp_to_gamma(SELECTED(), hov));
        if mine {
            p.rect_stroke(pill, h / 2.0, Stroke::new(1.0, ACCENT().gamma_multiply(0.7)), egui::StrokeKind::Inside);
        }
        let mut cx = pill.left() + 6.0;
        for (e, _) in kinds.iter().take(3) {
            if let Some(t) = picker::twemoji(e).and_then(|png| self.texture(ctx, &format!("em:{e}"), 72, || Some(png.to_vec()))) {
                egui::Image::new(&t).paint_at(ui, egui::Rect::from_min_size(egui::pos2(cx, pill.center().y - esz * pop / 2.0), Vec2::splat(esz * pop)));
            }
            cx += esz + 1.0;
        }
        if !count_txt.is_empty() {
            ui.painter().text(egui::pos2(cx + 2.0, pill.center().y), Align2::LEFT_CENTER, &count_txt, FontId::proportional(12.5), MUTED());
        }
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        egui::Popup::menu(&resp).show(|ui| {
            ui.set_min_width(220.0);
            ui.label(RichText::new(format!("{total} reaction{}", if total == 1 { "" } else { "s" })).font(bold(13.0)).color(MUTED()));
            ui.add_space(4.0);
            for (e, who) in &list {
                let me = who == "me";
                let name = if me { "You".to_string() } else { self.rx_names.get(who).cloned().unwrap_or_else(|| format!("+{}", who.split('@').next().unwrap_or(""))) };
                let (r, row) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), if me { Sense::click() } else { Sense::hover() });
                if row.hovered() && me {
                    ui.painter().rect_filled(r, 8.0, SELECTED());
                }
                self.paint_avatar(ui, r.left_center() + Vec2::new(16.0, 0.0), 13.0, who, &name, false);
                ui.painter().text(r.left_center() + Vec2::new(36.0, if me { -7.0 } else { 0.0 }), Align2::LEFT_CENTER, &name, FontId::proportional(14.0), TEXT());
                if me {
                    ui.painter().text(r.left_center() + Vec2::new(36.0, 8.0), Align2::LEFT_CENTER, "Click to remove", FontId::proportional(11.5), MUTED());
                }
                if let Some(t) = picker::twemoji(e).and_then(|png| self.texture(ctx, &format!("em:{e}"), 72, || Some(png.to_vec()))) {
                    egui::Image::new(&t).paint_at(ui, egui::Rect::from_center_size(r.right_center() - Vec2::new(16.0, 0.0), Vec2::splat(20.0)));
                }
                if me && row.clicked() {
                    actions.push(Action::React(m.id.clone(), String::new(), r.center()));
                    ui.close();
                }
            }
        });
    }

    /// Right-click popup: quick reactions on top, actions below. Only opens on right-click.
    pub(super) fn msg_menu_ui(&mut self, ctx: &egui::Context, msgs: &[MsgRow], actions: &mut Vec<Action>) {
        let Some(menu) = self.msg_menu.as_ref() else { return };
        let Some(m) = msgs.iter().find(|m| m.id == menu.id).cloned() else {
            self.msg_menu = None;
            return;
        };
        let (at, opened) = (menu.at, menu.opened);
        let screen = ctx.content_rect();
        // its real size (measured last frame), so it only moves as far as it must to fit
        let size_id = egui::Id::unique("msg_menu_size");
        let Vec2 { x: w, y: h } = ctx.data(|d| d.get_temp::<Vec2>(size_id)).unwrap_or(Vec2::new(300.0, 380.0));
        let pos = egui::pos2(at.x.min(screen.right() - w - 8.0).max(screen.left() + 8.0), (at.y - 54.0).min(screen.bottom() - h - 8.0).max(screen.top() + 8.0));
        let mut close = false;
        let mut panes: Vec<egui::Rect> = vec![];
        let area = egui::Area::new(egui::Id::unique("msg_menu"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                // reactions pill
                let rx_frame = egui::Frame::new()
                    .fill(style::popup_fill())
                    .stroke(Stroke::new(1.0, LINE()))
                    .corner_radius(24)
                    .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(90) })
                    .inner_margin(Margin::symmetric(8, 5));
                if m.kind != "deleted" {
                    let pill = rx_frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (i, e) in QUICK_REACTIONS.iter().enumerate() {
                                let (r, resp) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::click());
                                // staggered pop-in
                                let since = opened.secs() - 0.05 - i as f32 * 0.028;
                                let k = motion::curve(since, Tuning::new(0.34, 0.52));
                                if since < 1.2 {
                                    ctx.request_repaint();
                                }
                                let hov = self.anim_bool(ctx, ("mmq", e), resp.hovered(), 0.1);
                                let s = (26.0 + hov * 8.0) * k;
                                if hov > 0.0 {
                                    ui.painter().circle_filled(r.center(), 18.0, SELECTED().gamma_multiply(hov));
                                }
                                if let Some(tex) = picker::twemoji(e).and_then(|png| self.texture(ctx, &format!("em:{e}"), 72, || Some(png.to_vec()))) {
                                    egui::Image::new(&tex).paint_at(ui, egui::Rect::from_center_size(r.center() - Vec2::new(0.0, hov * 3.0), Vec2::splat(s)));
                                }
                                if resp.clicked() {
                                    actions.push(Action::React(m.id.clone(), e.to_string(), r.center()));
                                    close = true;
                                }
                            }
                            let (r, resp) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::click());
                            ui.painter().circle_filled(r.center(), 15.0, if resp.hovered() { SELECTED() } else { CARD() });
                            paint_icon(ui.painter(), r.center(), icons::PLUS, 16.0, MUTED(), false);
                            if resp.on_hover_text("More emoji").clicked() {
                                self.react_picker = Some(m.id.clone());
                                self.picker = Some(PickerTab::Emoji);
                                close = true;
                            }
                        });
                    });
                    panes.push(pill.response.rect);
                }
                // actions card
                let card = egui::Frame::new()
                    .fill(style::popup_fill())
                    .stroke(Stroke::new(1.0, LINE()))
                    .corner_radius(14)
                    .shadow(egui::epaint::Shadow { offset: [0, 8], blur: 22, spread: 0, color: Color32::from_black_alpha(100) })
                    .inner_margin(Margin::symmetric(6, 6))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let item = |ui: &mut egui::Ui, glyph: &str, label: &str, danger: bool| menu_item(ui, glyph, label, danger);
                        let deleted = m.kind == "deleted";
                        if !deleted {
                            if item(ui, icons::ARROW_BEND_UP_LEFT, "Reply", false) {
                                actions.push(Action::Reply(m.id.clone()));
                                close = true;
                            }
                            if matches!(m.kind.as_str(), "image" | "sticker")
                                && let Some(p) = &m.media_path
                                && item(ui, icons::IMAGE, "Copy image", false)
                            {
                                actions.push(Action::CopyImage(p.clone()));
                                close = true;
                            }
                            if !m.text.is_empty() && item(ui, icons::COPY, if m.kind == "text" { "Copy" } else { "Copy caption" }, false) {
                                actions.push(Action::Copy(m.text.clone()));
                                close = true;
                            }
                            if self.ai.on && m.kind == "text" && !m.text.is_empty() {
                                let have = self.has_translation(&m.id);
                                if item(ui, icons::TRANSLATE, if have { "Hide translation" } else { "Translate" }, false) {
                                    actions.push(if have { Action::HideTranslation(m.id.clone()) } else { Action::Translate(m.id.clone()) });
                                    close = true;
                                }
                            }
                            if item(ui, icons::SHARE_FAT, "Forward", false) {
                                actions.push(Action::Forward(m.id.clone()));
                                close = true;
                            }
                            if !m.id.starts_with("pending-") && item(ui, icons::BELL, "Remind me…", false) {
                                actions.push(Action::Remind(m.id.clone()));
                                close = true;
                            }
                            if m.from_me && !m.id.starts_with("pending-") && item(ui, icons::INFO, "Info", false) {
                                actions.push(Action::Info(m.id.clone()));
                                close = true;
                            }
                            if !m.id.starts_with("pending-") && !m.id.starts_with("sys-") {
                                let pinned = self.pins.contains(&m.id);
                                if item(ui, icons::PUSH_PIN, if pinned { "Unpin" } else { "Pin" }, false) {
                                    actions.push(Action::Pin(m.id.clone(), !pinned));
                                    close = true;
                                }
                            }
                            if item(ui, icons::STAR, if m.starred { "Unstar" } else { "Star" }, false) {
                                actions.push(Action::Star(m.id.clone(), !m.starred));
                                close = true;
                            }
                            if m.from_me && m.kind == "text" && now() - m.ts < 15 * 60 && !m.id.starts_with("pending-") && item(ui, icons::PENCIL_SIMPLE, "Edit", false) {
                                actions.push(Action::Edit(m.id.clone()));
                                close = true;
                            }
                            if m.kind == "sticker" && m.has_media && item(ui, icons::STICKER, "Add to favourites", false) {
                                actions.push(Action::SaveSticker(m.id.clone()));
                                close = true;
                            }
                            if let Some(p) = &m.media_path {
                                if item(ui, if m.kind == "sticker" { icons::IMAGE } else { icons::FILE }, if m.kind == "sticker" { "Open in Photos app" } else { "Open file" }, false) {
                                    actions.push(Action::Open(p.clone()));
                                    close = true;
                                }
                                if item(ui, icons::DOWNLOAD_SIMPLE, "Save as…", false) {
                                    actions.push(Action::SaveAs(p.clone()));
                                    close = true;
                                }
                            }
                            menu_sep(ui);
                        }
                        if item(ui, icons::TRASH, "Delete", true) {
                            actions.push(Action::Delete(m.id.clone(), m.from_me && now() - m.ts < 2 * 24 * 3600 && !deleted));
                            close = true;
                        }
                    });
                panes.push(card.response.rect);
            });
        ctx.data_mut(|d| d.insert_temp(size_id, area.response.rect.size()));
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !panes.iter().any(|r| r.contains(p))))
            && opened.secs() > 0.05;
        if close || outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.msg_menu = None;
        }
    }

    /// Apply the actions gathered while drawing the message list.
    pub(super) fn run_actions(&mut self, ctx: &egui::Context, chat: &str, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Download(id, open_after, manual) => {
                    self.failed_downloads.remove(&id);
                    if self.downloads.insert(id.clone()) {
                        if open_after {
                            self.open_after_download.insert(id.clone());
                        }
                        let _ = self.cmd.send(Cmd::Download { chat: chat.to_string(), id, manual: open_after || manual });
                    }
                }
                Action::Open(path) => {
                    self.open_media(&path, "Video");
                }
                Action::SaveAs(path) => {
                    let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    if let Some(dest) = rfd::FileDialog::new().set_file_name(name).save_file() {
                        match std::fs::copy(&path, &dest) {
                            Ok(_) => self.toast(format!("Saved to {}", dest.display())),
                            Err(e) => self.toast(format!("Save failed: {e}")),
                        }
                    }
                }
                Action::CopyImage(p) => {
                    // decode off the UI thread, then put the picture on the clipboard
                    let ctx2 = ctx.clone();
                    std::thread::spawn(move || {
                        let ok = image::open(&p).ok().map(|i| i.to_rgba8()).and_then(|i| {
                            let (w, h) = i.dimensions();
                            arboard::Clipboard::new().ok()?.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: i.into_raw().into() }).ok()
                        });
                        super::bg_toast(if ok.is_some() { "Image copied" } else { "Couldn't copy the image" });
                        ctx2.request_repaint();
                    });
                }
                Action::Copy(t) => {
                    ctx.copy_text(t);
                    self.toast("Copied".into());
                }
                Action::Translate(id) => self.translate_message(&id),
                Action::HideTranslation(id) => self.drop_translation(&id),
                Action::Info(id) => self.msg_info = Some((chat.to_string(), id)),
                Action::Remind(id) => {
                    let text = self.msgs.iter().find(|m| m.id == id).map(|m| if m.text.is_empty() { format!("[{}]", m.kind) } else { m.text.clone() }).unwrap_or_default();
                    self.org.remind = Some((chat.to_string(), id, text));
                }
                Action::Pin(id, on) => {
                    let _ = self.cmd.send(Cmd::PinMessage { chat: chat.to_string(), id: id.clone(), on, days: 7 });
                    if on {
                        self.pins.insert(0, id);
                        self.toast("Pinned for 7 days".into());
                    } else {
                        self.pins.retain(|p| *p != id);
                    }
                }
                Action::SaveSticker(id) => {
                    let _ = self.cmd.send(Cmd::SaveSticker { chat: chat.to_string(), id });
                    self.toast("Added to favourite stickers".into());
                }
                Action::Reply(id) => {
                    self.editing = None;
                    self.reply_to = Some(id);
                    ctx.memory_mut(|m| m.request_focus(egui::Id::unique("composer")));
                }
                Action::React(id, emoji, at) => {
                    if !emoji.is_empty() {
                        self.fx_emoji(ctx, at, &emoji);
                    }
                    let _ = self.cmd.send(Cmd::React { chat: chat.to_string(), id, emoji });
                }
                Action::Edit(id) => {
                    if let Some(m) = self.msgs.iter().find(|m| m.id == id) {
                        self.reply_to = None;
                        self.composer = m.text.clone();
                        self.editing = Some(id);
                        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("composer")));
                    }
                }
                Action::Delete(id, can_everyone) => {
                    self.confirm_delete = Some((id, can_everyone));
                    self.delete_opened = Some(Moment::now());
                }
                Action::Forward(id) => self.forward = Some(ForwardState { chat: chat.to_string(), id, picked: vec![], search: String::new() }),
                Action::Star(id, on) => {
                    let _ = self.cmd.send(Cmd::Star { chat: chat.to_string(), id, on });
                }
                Action::JumpTo(id) => self.jump_to(&id),
                Action::Person(jid) => self.open_person(&jid),
                Action::StickerInfo(id) => self.sticker_view = Some((chat.to_string(), id, ctx.input(|i| i.time))),
                Action::ViewImage(id) => {
                    let items = db::chat_images(&self.db, chat).unwrap_or_default();
                    let idx = items.iter().position(|(i, _)| *i == id).unwrap_or(0);
                    self.viewer = Some(Viewer { chat: chat.to_string(), items, idx, zoom: 1.0, pan: Vec2::ZERO, from: self.media_rects.get(&id).copied(), grow: Spring::new(0.0), at: 0.0, closing: false, rot: 0 });
                }
            }
        }
    }

    /// Scroll to (and flash) a message, loading older history if needed.
    pub(super) fn jump_to(&mut self, id: &str) {
        let Some(chat) = self.open.clone() else { return };
        if !self.msgs.iter().any(|m| m.id == id) {
            if let Ok(Some(m)) = db::get_message(&self.db, &chat, id) {
                self.msgs = db::load_messages_since(&self.db, &chat, m.ts - 3600).unwrap_or_default();
                self.has_more = true;
            } else {
                self.toast("That message isn't on this device".into());
                return;
            }
        }
        self.scroll_to = Some((id.to_string(), scroller::Place::Middle));
        self.flash = Some((id.to_string(), Moment::now()));
    }

    // ───────────── composer extras ─────────────

    /// Reply / edit banner above the input.
    pub(super) fn composer_banner(&mut self, ui: &mut egui::Ui) {
        let (title, body, id) = if let Some(id) = &self.editing {
            ("Editing message".to_string(), self.msgs.iter().find(|m| &m.id == id).map(|m| m.text.clone()).unwrap_or_default(), id.clone())
        } else if let Some(id) = &self.reply_to {
            let m = self.msgs.iter().find(|m| &m.id == id).cloned();
            let who = m.as_ref().map(|m| if m.from_me { "You".to_string() } else { m.sender_name.clone() }).unwrap_or_default();
            let body = m.map(|m| if m.text.is_empty() { format!("[{}]", m.kind) } else { m.text }).unwrap_or_default();
            (format!("Replying to {who}"), body, id.clone())
        } else {
            self.banner_since = None;
            return;
        };
        // slides up out of the message box
        let since = match &self.banner_since {
            Some((b, t)) if *b == id => t.secs(),
            _ => {
                self.banner_since = Some((id.clone(), Moment::now()));
                0.0
            }
        };
        let k = motion::curve(since, Tuning::new(0.36, 0.80));
        if since < 1.0 {
            ui.ctx().request_repaint();
        }
        ui.set_opacity(motion::smoothstep(0.0, 0.8, k));
        ui.add_space((1.0 - k) * 14.0);
        egui::Frame::new().fill(SIDEBAR()).corner_radius(8).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::new(4.0, 34.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, ACCENT());
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).small().strong().color(ACCENT()));
                    let b: String = body.lines().next().unwrap_or("").chars().take(120).collect();
                    ui.label(RichText::new(b).small().color(MUTED()));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new("✖").frame(false)).on_hover_text("Cancel (Esc)").clicked() {
                        if self.editing.take().is_some() {
                            self.composer.clear();
                        }
                        self.reply_to = None;
                    }
                });
            });
        });
        ui.add_space(4.0);
    }

    /// "@name" autocomplete for groups. Returns true when it consumed Enter/Tab.
    pub(super) fn mention_popup(&mut self, ui: &mut egui::Ui, chat: &str, anchor: egui::Rect) -> bool {
        if !chat.ends_with("@g.us") {
            return false;
        }
        let Some(at) = self.composer.rfind('@') else { return false };
        let q = &self.composer[at + 1..];
        if q.contains(' ') || (at > 0 && !self.composer[..at].ends_with(char::is_whitespace)) {
            return false;
        }
        let members = match self.group_info.as_ref().filter(|g| g.0 == chat) {
            Some(g) => g.2.clone(),
            None => {
                if self.mention_fetch.as_deref() != Some(chat) {
                    self.mention_fetch = Some(chat.to_string());
                    let _ = self.cmd.send(Cmd::FetchGroupInfo(chat.to_string()));
                }
                return false;
            }
        };
        let ql = db::fold(q);
        let me = self.me.as_ref().map(|m| m.0.clone());
        let list: Vec<_> = members.into_iter().filter(|m| Some(&m.jid) != me.as_ref() && db::fold(&m.name).contains(&ql)).take(6).collect();
        if list.is_empty() {
            return false;
        }
        let mut pick = None;
        let enter = ui.input(|i| i.key_pressed(Key::Tab));
        egui::Area::new(egui::Id::unique("mentions"))
            .fixed_pos(anchor.left_top() - Vec2::new(0.0, list.len() as f32 * 40.0 + 12.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::new().fill(style::popup_fill()).corner_radius(10).inner_margin(Margin::same(6)).stroke(Stroke::new(1.0, SELECTED())).show(ui, |ui| {
                    ui.set_width(260.0);
                    for (i, m) in list.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(250.0, 38.0), Sense::click());
                        if resp.hovered() || (i == 0 && enter) {
                            ui.painter().rect_filled(r, 6.0, SELECTED());
                        }
                        self.paint_avatar(ui, r.left_center() + Vec2::new(18.0, 0.0), 14.0, &m.jid, &m.name, false);
                        ui.painter().text(r.left_center() + Vec2::new(40.0, 0.0), Align2::LEFT_CENTER, &m.name, FontId::proportional(14.0), TEXT());
                        if resp.clicked() || (i == 0 && enter) {
                            pick = Some(m.clone());
                        }
                    }
                });
            });
        if let Some(m) = pick {
            // the box shows "@Name" (like WhatsApp); it becomes "@number" when sent
            let raw = m.name.trim().is_empty() || m.name.starts_with('+') || m.name.contains('@') || m.name.chars().all(|c| c.is_ascii_digit());
            let name = if raw { self.who(&m.jid).unwrap_or_default() } else { m.name.clone() };
            let name = name.trim_start_matches("~ ").trim().to_string();
            let label = if name.is_empty() || name == "Unknown" { m.jid.split('@').next().unwrap_or("").to_string() } else { name };
            self.composer.truncate(at);
            self.composer.push_str(&format!("@{label} "));
            self.mentions.insert(format!("@{label}"), m.jid.clone());
            return true;
        }
        false
    }

    // ───────────── overlays ─────────────

    pub(super) fn forward_dialog(&mut self, ctx: &egui::Context) {
        let Some(fwd) = self.forward.as_mut() else { return };
        let mut open = true;
        let mut send = false;
        let chats: Vec<db::ChatRow> = self.chats.iter().filter(|c| !c.is_channel() && !c.is_community).cloned().collect();
        egui::Window::new("Forward message")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.add(egui::TextEdit::singleline(&mut fwd.search).hint_text("\u{E30C} Search chats").desired_width(f32::INFINITY));
                let q = db::fold(&fwd.search);
                scroller::elastic(ui, "msgops_521", egui::ScrollArea::vertical().id_salt("msgops_521").max_height(360.0), |area, ui| area.show(ui, |ui| {
                    for c in chats.iter().filter(|c| q.is_empty() || db::fold(&c.name).contains(&q)) {
                        let mut on = fwd.picked.contains(&c.jid);
                        if ui.checkbox(&mut on, &c.name).changed() {
                            if on { fwd.picked.push(c.jid.clone()) } else { fwd.picked.retain(|j| j != &c.jid) }
                        }
                    }
                }));
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} selected", fwd.picked.len())).color(MUTED()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(!fwd.picked.is_empty(), egui::Button::new(RichText::new("Forward →").color(Color32::WHITE)).fill(ACCENT())).clicked() {
                            send = true;
                        }
                    });
                });
            });
        if send {
            let f = self.forward.take().unwrap();
            let n = f.picked.len();
            let _ = self.cmd.send(Cmd::Forward { from_chat: f.chat, id: f.id, to: f.picked });
            self.toast(format!("Forwarded to {n} chat{}", if n == 1 { "" } else { "s" }));
        } else if !open {
            self.forward = None;
        }
    }

    /// Keys that act on the message under the mouse (they work alongside the mouse, and never
    /// take plain letters, so typing is never hijacked):
    /// Delete → delete menu, Delete again → delete for everyone (for me if it can't be);
    /// Alt+R reply · Alt+F forward · Alt+E edit · Alt+S star · Alt+P pin · Alt+I info ·
    /// Alt+C copy text · Alt+Enter react ❤️.
    pub(super) fn hover_shortcuts(&mut self, ctx: &egui::Context) {
        let hovered = self.hover_msg.take();
        let Some(chat) = self.open.clone() else { return };
        if self.msg_menu.is_some() || self.viewer.is_some() || self.forward.is_some() {
            return;
        }
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
        // Alt judged per key press (a quick Alt+R can release Alt within the same frame)
        let alt_key = |k: Key| {
            ctx.input(|i| {
                i.events.iter().any(|e| matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. } if *key == k && modifiers.alt && !modifiers.ctrl && !modifiers.command))
            })
        };
        // the delete dialog already open: Delete again confirms
        if let Some((id, everyone)) = self.confirm_delete.clone() {
            if pressed(Key::Escape) {
                self.confirm_delete = None;
                return;
            }
            if pressed(Key::Delete) && self.delete_opened.is_some_and(|t| t.elapsed() > Duration::from_millis(120)) {
                if everyone {
                    let _ = self.cmd.send(Cmd::DeleteForEveryone { chat: chat.clone(), id });
                } else {
                    self.vanish = Some((chat.clone(), id, Moment::now()));
                }
                self.confirm_delete = None;
            }
            return;
        }
        let Some(p) = ctx.pointer_hover_pos() else { return };
        let Some(hid) = hovered else { return };
        let Some(m) = self.msgs.iter().find(|m| m.id == hid).cloned() else { return };
        // with the cursor in a text box that has text, Delete belongs to the text
        let focused = ctx.memory(|mem| mem.focused());
        let composer = egui::Id::unique("composer");
        let typing = match focused {
            None => false,
            Some(f) if f == composer => !self.composer.is_empty(),
            Some(_) => true,
        };
        let real = !m.id.starts_with("pending-") && !m.id.starts_with("sys-");
        let mut acts = vec![];
        if pressed(Key::Delete) && !typing {
            acts.push(Action::Delete(m.id.clone(), m.from_me && now() - m.ts < 2 * 24 * 3600 && m.kind != "deleted"));
        }
        if m.kind != "deleted" {
            if alt_key(Key::R) {
                acts.push(Action::Reply(m.id.clone()));
            }
            if alt_key(Key::F) {
                acts.push(Action::Forward(m.id.clone()));
            }
            if alt_key(Key::E) && m.from_me && m.kind == "text" && now() - m.ts < 15 * 60 && real {
                acts.push(Action::Edit(m.id.clone()));
            }
            if alt_key(Key::S) {
                acts.push(Action::Star(m.id.clone(), !m.starred));
            }
            if alt_key(Key::P) && real {
                acts.push(Action::Pin(m.id.clone(), !self.pins.contains(&m.id)));
            }
            if alt_key(Key::I) && m.from_me && real {
                acts.push(Action::Info(m.id.clone()));
            }
            if alt_key(Key::C) && !m.text.is_empty() {
                acts.push(Action::Copy(m.text.clone()));
            }
            if alt_key(Key::Enter) && real {
                acts.push(Action::React(m.id.clone(), "❤️".into(), p));
            }
        }
        if !acts.is_empty() {
            self.run_actions(ctx, &chat, acts);
        }
    }

    pub(super) fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some((id, everyone)) = self.confirm_delete.clone() else { return };
        let Some(chat) = self.open.clone() else { return };
        let mut close = false;
        egui::Window::new("Delete message?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if everyone && ui.add(egui::Button::new(RichText::new("Delete for everyone").color(Color32::WHITE)).fill(Color32::from_rgb(0xd1, 0x3c, 0x4b))).clicked() {
                        let _ = self.cmd.send(Cmd::DeleteForEveryone { chat: chat.clone(), id: id.clone() });
                        close = true;
                    }
                    if ui.button("Delete for me").clicked() {
                        // fades away first, then it's deleted
                        self.vanish = Some((chat.clone(), id.clone(), Moment::now()));
                        close = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
                ui.add_space(2.0);
                ui.label(RichText::new(if everyone { "Press Delete again to delete for everyone" } else { "Press Delete again to delete for you" }).size(11.5).color(MUTED()));
            });
        if close {
            self.confirm_delete = None;
        }
    }

    /// Ctrl+V image / dropped files: preview with caption before sending.
    pub(super) fn attach_dialog(&mut self, ctx: &egui::Context) {
        if self.attachments.is_empty() {
            return;
        }
        let Some(chat) = self.open.clone() else {
            self.attachments.clear();
            return;
        };
        let mut send = false;
        let mut cancel = false;
        let files = self.attachments.clone();
        egui::Window::new(format!("Send {} file{}", files.len(), if files.len() == 1 { "" } else { "s" }))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for f in &files {
                        let is_img = matches!(f.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref(), Some("png" | "jpg" | "jpeg" | "webp" | "gif"));
                        let key = format!("att:{}", f.display());
                        let tex = if is_img {
                            let p = f.clone();
                            self.texture(ctx, &key, 320, || std::fs::read(p).ok())
                        } else {
                            None
                        };
                        match tex {
                            Some(t) => {
                                let s = t.size_vec2();
                                let k = (if files.len() == 1 { 380.0 } else { 120.0 }) / s.x.max(s.y);
                                ui.add(egui::Image::new(&t).fit_to_exact_size(s * k).corner_radius(8));
                            }
                            None => {
                                ui.label(format!("\u{E23A} {}", f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
                            }
                        }
                    }
                });
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(&mut self.attach_caption).hint_text("Add a caption…").desired_width(f32::INFINITY));
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    send = true;
                }
                r.request_focus();
                let media = self.attachments.iter().any(|p| {
                    let e = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                    matches!(e.as_str(), "jpg" | "jpeg" | "png" | "webp" | "mp4" | "mov")
                });
                if media {
                    switch(ui, &mut self.attach_view_once, "View once (they can open it one time)");
                }
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Send →").color(Color32::WHITE)).fill(ACCENT())).clicked() {
                        send = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        cancel = true;
                    }
                });
            });
        if send {
            let caption = std::mem::take(&mut self.attach_caption);
            for (i, path) in std::mem::take(&mut self.attachments).into_iter().enumerate() {
                let _ = self.cmd.send(Cmd::SendFile { chat: chat.clone(), path, caption: if i == 0 { caption.clone() } else { String::new() }, view_once: self.attach_view_once });
            }
            self.attach_view_once = false;
        } else if cancel {
            self.attach_view_once = false;
            self.attachments.clear();
            self.attach_caption.clear();
        }
    }

    /// Full-screen photo viewer: wheel to zoom, drag to pan, ←/→ to browse, Esc to close.
    pub(super) fn viewer_ui(&mut self, ctx: &egui::Context) {
        let Some(v) = self.viewer.as_mut() else { return };
        let screen = ctx.content_rect();
        // the photo grows out of its place in the chat and goes back into it
        let dt = motion::since(v.at, v.at == 0.0);
        v.at = motion::now();
        let goal = if v.closing { 0.0 } else { 1.0 };
        let moving = match motion::tuned(if v.closing { Tuning::new(0.34, 1.0) } else { Tuning::new(0.42, 0.82) }) {
            Some(t) => v.grow.step(goal, t, dt),
            None => {
                v.grow.set(goal);
                false
            }
        };
        if moving {
            ctx.request_repaint();
        }
        if v.closing && v.grow.value < 0.01 {
            self.viewer = None;
            return;
        }
        let grown = v.grow.value;
        let t = grown.clamp(0.0, 1.0);
        let from = v.from;
        let (id, path) = v.items.get(v.idx).cloned().unwrap_or_default();
        let path = path.filter(|p| std::path::Path::new(p).exists());
        let chat = v.chat.clone();
        let n = v.items.len();
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut go: Option<usize> = None;
        if ctx.input(|i| i.key_pressed(Key::ArrowRight)) && v.idx + 1 < n {
            go = Some(v.idx + 1);
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowLeft)) && v.idx > 0 {
            go = Some(v.idx - 1);
        }
        let (zoom, pan, idx, rot) = (v.zoom, v.pan, v.idx, v.rot);
        let msg = db::get_message(&self.db, &chat, &id).ok().flatten();
        let mut drag = Vec2::ZERO;
        let mut new_zoom: Option<(f32, Vec2)> = None;
        let mut actions = vec![];
        let failed = self.failed_downloads.contains(&id);
        egui::Area::new(egui::Id::unique("viewer")).fade_in(false).fixed_pos(screen.min).order(egui::Order::Foreground).show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
            ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha((240.0 * t) as u8));
            let top = egui::Rect::from_min_size(rect.min, Vec2::new(rect.width(), 60.0));
            let strip_h = if n > 1 { 78.0 } else { 0.0 };
            let stage = egui::Rect::from_min_max(egui::pos2(rect.left() + 70.0, top.bottom() + 8.0), egui::pos2(rect.right() - 70.0, rect.bottom() - strip_h - 12.0));
            // picture
            let tex = match &path {
                Some(p) => {
                    let p = p.clone();
                    let max = ctx.input(|i| i.max_texture_side).min(4096) as u32;
                    self.texture(ctx, &format!("view:{id}"), max, move || std::fs::read(p).ok())
                }
                None => {
                    if !self.downloads.contains(&id) && !failed {
                        actions.push(Action::Download(id.clone(), false, true));
                    }
                    let th = msg.as_ref().and_then(|m| m.thumb.clone());
                    self.texture(ctx, &format!("thumb:{id}"), 96, move || th)
                }
            };
            let full_ready = path.is_some() && tex.is_some();
            let mut img_rect = stage;
            if let Some(tx) = &tex {
                let mut s = tx.size_vec2();
                if rot % 2 == 1 {
                    s = Vec2::new(s.y, s.x);
                }
                let fit = (stage.width() / s.x).min(stage.height() / s.y).min(if full_ready { 1.0 } else { 40.0 });
                img_rect = egui::Rect::from_center_size(stage.center() + pan, s * fit * zoom);
                if grown != 1.0 {
                    let small = match from {
                        // the same picture, as large as its place in the chat
                        Some(f) => egui::Rect::from_center_size(f.center(), img_rect.size() * (f.width() / img_rect.width()).max(f.height() / img_rect.height())),
                        None => egui::Rect::from_center_size(img_rect.center(), img_rect.size() * 0.86),
                    };
                    img_rect = egui::Rect::from_min_max(small.min + (img_rect.min - small.min) * grown, small.max + (img_rect.max - small.max) * grown);
                }
                let mut im = egui::Image::new(tx).corner_radius(if zoom <= 1.01 { 6 } else { 0 });
                if from.is_none() {
                    im = im.tint(Color32::WHITE.gamma_multiply(t));
                }
                if rot != 0 {
                    im = im.rotate(rot as f32 * std::f32::consts::FRAC_PI_2, Vec2::splat(0.5));
                }
                let draw = if rot % 2 == 1 { egui::Rect::from_center_size(img_rect.center(), Vec2::new(img_rect.height(), img_rect.width())) } else { img_rect };
                im.paint_at(ui, draw);
                if !full_ready {
                    // blurry preview while the real photo downloads
                    ui.painter().rect_filled(img_rect, 6.0, Color32::from_black_alpha(60));
                }
            }
            if !full_ready {
                let c = stage.center() + pan;
                if failed {
                    let msg = "This photo couldn't be downloaded. It may be too old: ask the sender to send it again.";
                    let g = ui.painter().layout(msg.to_string(), FontId::proportional(14.0), Color32::WHITE, 340.0);
                    let r = egui::Rect::from_center_size(c, g.size() + Vec2::splat(24.0));
                    ui.painter().rect_filled(r, 10.0, Color32::from_black_alpha(190));
                    ui.painter().galley(r.min + Vec2::splat(12.0), g, Color32::WHITE);
                } else {
                    egui::Spinner::new().size(34.0).color(Color32::WHITE).paint_at(ui, egui::Rect::from_center_size(c, Vec2::splat(34.0)));
                }
            }
            // zoom towards the mouse, pan by dragging, double-click toggles fit / 100%
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0.0 && resp.hovered() {
                let nz = (zoom * (1.0 + wheel * 0.0025)).clamp(1.0, 10.0);
                let m = ui.input(|i| i.pointer.hover_pos()).unwrap_or(stage.center());
                let rel = m - (stage.center() + pan);
                new_zoom = Some((nz, pan - rel * (nz / zoom - 1.0)));
            }
            if resp.double_clicked() {
                new_zoom = Some(if zoom > 1.01 { (1.0, Vec2::ZERO) } else { (2.5, Vec2::ZERO) });
            }
            if zoom > 1.01 {
                drag = resp.drag_delta();
            } else if resp.clicked() && !img_rect.contains(resp.interact_pointer_pos().unwrap_or_default()) && resp.interact_pointer_pos().is_some_and(|p| p.y > top.bottom() && p.y < stage.bottom()) {
                close = true; // click outside the photo
            }
            // top bar: who / when on the left, actions on the right
            ui.painter().rect_filled(top, 0.0, Color32::from_black_alpha((120.0 * t) as u8));
            if let Some(m) = &msg {
                let name = if m.from_me { "You".to_string() } else { self.chats.iter().find(|c| c.jid == chat).filter(|c| !c.is_group).map(|c| c.name.clone()).unwrap_or_else(|| m.sender_name.clone()) };
                ui.painter().text(top.left_center() + Vec2::new(20.0, -9.0), Align2::LEFT_CENTER, name, bold(15.0), Color32::WHITE);
                let when = Local.timestamp_opt(m.ts, 0).single().map(|d| d.format("%d %B %Y · %H:%M").to_string()).unwrap_or_default();
                ui.painter().text(top.left_center() + Vec2::new(20.0, 11.0), Align2::LEFT_CENTER, format!("{when}   ·   {} of {n}", idx + 1), FontId::proportional(12.5), Color32::from_gray(190));
            }
            let mut x = top.right() - 30.0;
            let mut btn = |ui: &mut egui::Ui, glyph: &str, tip: &str, enabled: bool| -> bool {
                let r = egui::Rect::from_center_size(egui::pos2(x, top.center().y), Vec2::splat(40.0));
                x -= 46.0;
                let resp = ui.interact(r, egui::Id::unique(("vbtn", tip)), if enabled { Sense::click() } else { Sense::hover() });
                if resp.hovered() && enabled {
                    ui.painter().circle_filled(r.center(), 20.0, Color32::from_white_alpha(30));
                }
                paint_icon(ui.painter(), r.center(), glyph, 21.0, if enabled { Color32::WHITE } else { Color32::from_gray(110) }, false);
                resp.on_hover_text(tip).clicked() && enabled
            };
            if btn(ui, icons::X, "Close (Esc)", true) {
                close = true;
            }
            let p = path.clone();
            if btn(ui, icons::DOWNLOAD_SIMPLE, "Save as…", p.is_some())
                && let Some(p) = &p
            {
                actions.push(Action::SaveAs(p.clone()));
            }
            if btn(ui, icons::COPY, "Copy image", p.is_some())
                && let Some(p) = &p
            {
                actions.push(Action::CopyImage(p.clone()));
            }
            if btn(ui, icons::SHARE_FAT, "Forward", true) {
                actions.push(Action::Forward(id.clone()));
            }
            if btn(ui, icons::ARROW_CLOCKWISE, "Rotate", p.is_some()) {
                if let Some(v) = self.viewer.as_mut() {
                    v.rot = (v.rot + 1) % 4;
                }
            }
            if btn(ui, icons::CHAT_TEXT, "Show in chat", true) {
                actions.push(Action::JumpTo(id.clone()));
                close = true;
            }
            if zoom > 1.01 {
                ui.painter().text(egui::pos2(x - 4.0, top.center().y), Align2::RIGHT_CENTER, format!("{:.0}%", zoom * 100.0), FontId::proportional(13.0), Color32::from_gray(200));
            }
            // side arrows
            let arrow = |ui: &mut egui::Ui, right: bool, enabled: bool| -> bool {
                if !enabled {
                    return false;
                }
                let c = if right { egui::pos2(rect.right() - 35.0, stage.center().y) } else { egui::pos2(rect.left() + 35.0, stage.center().y) };
                let r = egui::Rect::from_center_size(c, Vec2::splat(46.0));
                let resp = ui.interact(r, egui::Id::unique(("varrow", right)), Sense::click());
                ui.painter().circle_filled(c, 23.0, Color32::from_white_alpha(if resp.hovered() { 50 } else { 22 }));
                paint_icon(ui.painter(), c, if right { icons::CARET_RIGHT } else { icons::CARET_LEFT }, 22.0, Color32::WHITE, true);
                resp.clicked()
            };
            if arrow(ui, false, idx > 0) {
                go = Some(idx - 1);
            }
            if arrow(ui, true, idx + 1 < n) {
                go = Some(idx + 1);
            }
            // thumbnail strip
            if n > 1 {
                let items = self.viewer.as_ref().map(|v| v.items.clone()).unwrap_or_default();
                let th = 58.0;
                let from = idx.saturating_sub(7);
                let to = (from + 15).min(n);
                let count = (to - from) as f32;
                let total = count * (th + 6.0) - 6.0;
                let mut px = rect.center().x - total / 2.0;
                let y = rect.bottom() - strip_h / 2.0 - 4.0;
                for (k, (tid, tpath)) in items[from..to].iter().enumerate() {
                    let r = egui::Rect::from_min_size(egui::pos2(px, y - th / 2.0), Vec2::splat(th));
                    px += th + 6.0;
                    let tex = match tpath {
                        Some(p) => {
                            let p = p.clone();
                            self.texture(ctx, &format!("vth:{tid}"), 128, move || std::fs::read(p).ok())
                        }
                        None => None,
                    };
                    match tex {
                        Some(t2) => {
                            egui::Image::new(&t2).uv(super::features::cover_uv(t2.size_vec2(), r.size())).corner_radius(6).paint_at(ui, r);
                        }
                        None => {
                            ui.painter().rect_filled(r, 6.0, Color32::from_gray(45));
                        }
                    }
                    let i = from + k;
                    if i == idx {
                        ui.painter().rect_stroke(r, 6.0, Stroke::new(2.5, Color32::WHITE), egui::StrokeKind::Outside);
                    } else {
                        ui.painter().rect_filled(r, 6.0, Color32::from_black_alpha(90));
                    }
                    if ui.interact(r, egui::Id::unique(("vstrip", i)), Sense::click()).clicked() {
                        go = Some(i);
                    }
                }
            }
        });
        if let Some(v) = self.viewer.as_mut() {
            if let Some((z, p)) = new_zoom {
                v.zoom = z;
                v.pan = if z <= 1.0 { Vec2::ZERO } else { p };
            }
            v.pan += drag;
            if let Some(i) = go {
                v.idx = i;
                // the next one settles into place from a little smaller
                v.from = None;
                v.grow.set(0.75);
                v.at = 0.0;
                v.zoom = 1.0;
                v.pan = Vec2::ZERO;
                v.rot = 0;
            }
        }
        let close_now = close || actions.iter().any(|a| matches!(a, Action::Forward(_)));
        self.run_actions(ctx, &chat, actions);
        if close_now && let Some(v) = self.viewer.as_mut() {
            // back into the chat only if that picture is still there
            v.from = if v.zoom > 1.01 { None } else { v.items.get(v.idx).and_then(|i| self.media_rects.get(&i.0)).copied().filter(|r| screen.intersects(*r)) };
            v.closing = true;
        }
    }

    /// Search bar under the chat header (Ctrl+F).
    pub(super) fn chat_search_bar(&mut self, ui: &mut egui::Ui, chat: &str) {
        let Some(cs) = self.chat_search.as_mut() else { return };
        let mut close = false;
        let mut go: Option<usize> = None;
        egui::Frame::new().fill(SIDEBAR()).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut cs.query).id(egui::Id::unique("chat_search")).hint_text("\u{E30C} Search in this chat").desired_width(ui.available_width() - 170.0));
                if cs.ran.is_empty() && cs.query.is_empty() {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if cs.query.trim() != cs.ran {
                    cs.ran = cs.query.trim().to_string();
                    self.searcher.ask(&cs.ran, Some(chat));
                }
                // results come back from the search thread
                let ready = match &*self.searcher.out.lock() {
                    Some(super::bgsearch::Found::InChat(q, c, _)) => *q == cs.ran && c == chat,
                    _ => false,
                };
                if ready
                    && let Some(super::bgsearch::Found::InChat(_, _, hits)) = self.searcher.out.lock().take()
                {
                    cs.hits = hits;
                    cs.idx = 0;
                    if !cs.hits.is_empty() {
                        go = Some(0);
                    }
                }
                let n = cs.hits.len();
                ui.label(RichText::new(if n == 0 { "0 results".into() } else { format!("{} of {n}", cs.idx + 1) }).small().color(MUTED()));
                if ui.add_enabled(n > 0, egui::Button::new("▲")).on_hover_text("Older").clicked() || (enter && n > 0) {
                    cs.idx = (cs.idx + 1).min(n - 1);
                    go = Some(cs.idx);
                    if enter {
                        ui.memory_mut(|m| m.request_focus(egui::Id::unique("chat_search")));
                    }
                }
                if ui.add_enabled(n > 0, egui::Button::new("▼")).on_hover_text("Newer").clicked() {
                    cs.idx = cs.idx.saturating_sub(1);
                    go = Some(cs.idx);
                }
                if ui.add(egui::Button::new("✖").frame(false)).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
            });
        });
        if let Some(i) = go
            && let Some((id, _)) = self.chat_search.as_ref().and_then(|c| c.hits.get(i).cloned())
        {
            self.jump_to(&id);
        }
        if close {
            self.chat_search = None;
        }
    }

    // ───────────── chat list menu ─────────────

    pub(super) fn chat_menu(&mut self, ui: &mut egui::Ui, c: &db::ChatRow) {
        let act = |app: &mut App, a: ChatAct| {
            let _ = app.cmd.send(Cmd::ChatAction { chat: c.jid.clone(), action: a });
        };
        if menu_item(ui, icons::PUSH_PIN, if c.pinned { "Unpin chat" } else { "Pin chat" }, false) {
            act(self, ChatAct::Pin(!c.pinned));
            ui.close();
        }
        if c.muted {
            if menu_item(ui, icons::BELL, "Unmute", false) {
                act(self, ChatAct::Mute(None));
                ui.close();
            }
        } else {
            submenu_item(ui, icons::BELL_SLASH, "Mute", |ui| {
                for (label, secs) in [("8 hours", 8 * 3600), ("1 week", 7 * 24 * 3600), ("Always", 0)] {
                    if menu_item(ui, icons::CLOCK, label, false) {
                        act(self, ChatAct::Mute(Some(secs)));
                        ui.close();
                    }
                }
            });
        }
        if menu_item(ui, if c.unread > 0 { icons::CHECKS } else { icons::CHAT_CIRCLE_DOTS }, if c.unread > 0 { "Mark as read" } else { "Mark as unread" }, false) {
            act(self, ChatAct::MarkRead(c.unread > 0));
            ui.close();
        }
        if menu_item(ui, icons::ARCHIVE, if c.archived { "Unarchive" } else { "Archive" }, false) {
            act(self, ChatAct::Archive(!c.archived));
            ui.close();
        }
        let locked = self.locked_chats.contains(&c.jid);
        if menu_item(ui, icons::LOCK, if locked { "Unlock chat" } else { "Lock chat" }, false) {
            self.toggle_lock(&c.jid);
            ui.close();
        }
        menu_sep(ui);
        let jid = c.jid.clone();
        let name = c.name.clone();
        submenu_item(ui, icons::DOTS_THREE_VERTICAL, "More", |ui| {
            self.organize_chat_menu(ui, &jid);
            if menu_item(ui, icons::IMAGE, "Wallpaper…", false) {
                self.wall_dialog = Some(jid.clone());
                ui.close();
            }
            if menu_item(ui, icons::ARROW_SQUARE_OUT, "Pop out", false) {
                self.mini_chat = Some(jid.clone());
                self.mini_msgs = None;
                ui.close();
            }
            if menu_item(ui, icons::FILE_TEXT, "Export chat", false) {
                self.export_chat(&jid, &name);
                ui.close();
            }
        });
        if !c.is_group && !c.is_channel() {
            let blocked = self.blocked.contains(&c.jid);
            if menu_item(ui, icons::PROHIBIT, if blocked { "Unblock" } else { "Block" }, !blocked) {
                let _ = self.cmd.send(Cmd::Block { jid: c.jid.clone(), on: !blocked });
                ui.close();
            }
        }
        if c.is_group && menu_item(ui, icons::SIGN_OUT, "Exit group", true) {
            self.confirm = Some(Confirm::LeaveGroup(c.jid.clone(), c.name.clone()));
            ui.close();
        }
    }
}
