//! UI for the v0.7 features: polls, pinned messages, link previews, view-once, system lines,
//! disappearing messages, new group / add members, the contact & group info panel (with
//! Media / Links / Docs tabs and admin tools), confirmations and chat export.

use super::*;
use crate::backend::{GroupEdit, LinkPreviewData};
use crate::db_extra as dx;

pub(crate) enum Confirm {
    LeaveGroup(String, String),
    Block(String, String),
    RemoveMember(String, String, String),
    RemovePack(i64, String),
    /// ring everyone in a group: jid, name, video
    GroupCall(String, String, bool),
    /// download what voice transcription needs
    GetTranscriber,
    /// throw away photos that are being edited
    DropMedia,
}

#[derive(Default)]
pub(crate) struct NewGroup {
    pub name: String,
    pub search: String,
    pub picked: Vec<String>,
    pub photo: Option<PathBuf>,
    /// Some(group) = "add members to this group" instead of creating one
    pub add_to: Option<String>,
}

pub(crate) const TIMERS: [(u32, &str); 4] = [(0, "Off"), (86400, "24 hours"), (7 * 86400, "7 days"), (90 * 86400, "90 days")];

impl App {
    // ───────────── export ─────────────
    pub(super) fn export_chat(&mut self, jid: &str, name: &str) {
        let file = format!("WhatsApp Chat - {}.txt", name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_"));
        let Some(path) = rfd::FileDialog::new().set_file_name(&file).add_filter("Text", &["txt"]).save_file() else { return };
        match dx::export_lines(&self.db, jid).and_then(|l| Ok(std::fs::write(&path, l.join("\r\n"))?)) {
            Ok(()) => self.toast(format!("Exported to {}", path.display())),
            Err(e) => self.toast(format!("Export failed: {e}")),
        }
    }

    // ───────────── confirmations ─────────────
    pub(super) fn confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirm else { return };
        let (title, body, ok) = match c {
            Confirm::LeaveGroup(_, n) => (format!("Exit \"{n}\"?"), "You won't get messages from this group any more.".to_string(), "Exit group"),
            Confirm::Block(_, n) => (format!("Block {n}?"), "Blocked contacts can't call you or send you messages.".to_string(), "Block"),
            Confirm::RemoveMember(_, _, n) => (format!("Remove {n}?"), "They'll be removed from the group.".to_string(), "Remove"),
            Confirm::RemovePack(_, n) => (format!("Remove \"{n}\"?"), "The sticker pack is removed from LiteWA.".to_string(), "Remove"),
            Confirm::GroupCall(_, n, v) => (format!("{} \"{n}\"?", if *v { "Video call" } else { "Call" }), "This rings everyone in the group.".to_string(), "Call"),
            Confirm::GetTranscriber => ("Turn voice messages into text?".to_string(), "LiteWA downloads a speech recognizer once (200 MB, from GitHub and Hugging Face). It runs on this PC: your voice messages aren't sent anywhere.".to_string(), "Download"),
            Confirm::DropMedia => ("Discard this?".to_string(), "The photos you picked and your edits will be lost.".to_string(), "Discard"),
        };
        let harmless = matches!(c, Confirm::GroupCall(..) | Confirm::GetTranscriber);
        let mut result = None;
        modal(ctx, "confirm", 380.0, |ui| {
            ui.label(RichText::new(&title).font(bold(17.0)).color(TEXT()));
            ui.add_space(6.0);
            ui.label(RichText::new(&body).color(MUTED()));
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(ok).color(Color32::WHITE)).fill(if harmless { ACCENT() } else { DANGER() })).clicked() {
                        result = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        result = Some(false);
                    }
                });
            });
        });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            result = Some(false);
        }
        if let Some(yes) = result {
            let c = self.confirm.take();
            if yes {
                match c {
                    Some(Confirm::LeaveGroup(j, _)) => {
                        let _ = self.cmd.send(Cmd::EditGroup { jid: j, edit: GroupEdit::Leave });
                    }
                    Some(Confirm::Block(j, _)) => {
                        let _ = self.cmd.send(Cmd::Block { jid: j, on: true });
                    }
                    Some(Confirm::RemoveMember(g, m, _)) => {
                        let _ = self.cmd.send(Cmd::EditGroup { jid: g, edit: GroupEdit::Remove(vec![m]) });
                    }
                    Some(Confirm::RemovePack(id, _)) => {
                        let _ = self.cmd.send(Cmd::RemovePack(id));
                    }
                    Some(Confirm::GroupCall(chat, _, video)) => {
                        let _ = self.cmd.send(Cmd::StartCall { chat, video });
                    }
                    Some(Confirm::GetTranscriber) => crate::transcribe::install(self.repaint_fn()),
                    Some(Confirm::DropMedia) => self.media_drop(),
                    None => {}
                }
            }
        }
    }

    // ───────────── new group / add members ─────────────
    pub(super) fn new_group_ui(&mut self, ctx: &egui::Context) {
        let Some(mut ng) = self.new_group.take() else { return };
        let mut open = true;
        let mut done = false;
        let adding = ng.add_to.is_some();
        let contacts = db::contact_list(&self.db).unwrap_or_default();
        modal(ctx, "new_group", 420.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if adding { "Add members" } else { "New group" }).font(bold(18.0)).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, icons::X, 18.0, "Close", false).clicked() {
                        open = false;
                    }
                });
            });
            ui.add_space(8.0);
            if !adding {
                ui.horizontal(|ui| {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::click());
                    match ng.photo.as_ref().and_then(|p| {
                        let p = p.clone();
                        self.texture(ctx, &format!("ngphoto:{}", p.display()), 160, || std::fs::read(p).ok())
                    }) {
                        Some(t) => {
                            egui::Image::new(&t).uv(panels::square_uv(t.size_vec2())).corner_radius(28).paint_at(ui, r);
                        }
                        None => {
                            ui.painter().circle_filled(r.center(), 28.0, CARD());
                            paint_icon(ui.painter(), r.center(), icons::CAMERA, 22.0, MUTED(), false);
                        }
                    }
                    if resp.on_hover_text("Group photo").clicked()
                        && let Some(p) = rfd::FileDialog::new().add_filter("Images", &["jpg", "jpeg", "png", "webp"]).pick_file()
                    {
                        ng.photo = Some(p);
                    }
                    ui.add(egui::TextEdit::singleline(&mut ng.name).hint_text("Group name").desired_width(ui.available_width()).font(FontId::proportional(16.0)));
                });
                ui.add_space(8.0);
            }
            search_pill(ui, &mut ng.search, "ng_search", "Search contacts");
            ui.add_space(4.0);
            if !ng.picked.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    let picked = ng.picked.clone();
                    for j in picked {
                        let n = contacts.iter().find(|c| c.0 == j).map(|c| c.1.clone()).unwrap_or_else(|| j.split('@').next().unwrap_or("").to_string());
                        if chip(ui, &format!("{n}  ×"), true).clicked() {
                            ng.picked.retain(|x| *x != j);
                        }
                    }
                });
            }
            let q = db::fold(ng.search.trim());
            scroller::elastic(ui, "features_145", egui::ScrollArea::vertical().id_salt("features_145").max_height(320.0), |area, ui| area.show(ui, |ui| {
                for (jid, name) in contacts.iter().filter(|(j, n)| q.is_empty() || db::fold(n).contains(&q) || j.contains(&q)) {
                    let on = ng.picked.contains(jid);
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 8.0, SELECTED());
                    }
                    self.paint_avatar(ui, r.left_center() + Vec2::new(22.0, 0.0), 17.0, jid, name, false);
                    ui.painter().text(r.left_center() + Vec2::new(48.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(14.5), TEXT());
                    let cb = r.right_center() - Vec2::new(18.0, 0.0);
                    if on {
                        ui.painter().circle_filled(cb, 10.0, ACCENT());
                        paint_icon(ui.painter(), cb, icons::CHECK, 13.0, Color32::WHITE, false);
                    } else {
                        ui.painter().circle_stroke(cb, 9.0, Stroke::new(1.5, MUTED()));
                    }
                    if resp.clicked() {
                        if on {
                            ng.picked.retain(|x| x != jid);
                        } else {
                            ng.picked.push(jid.clone());
                        }
                    }
                }
            }));
            ui.add_space(10.0);
            let ok = !ng.picked.is_empty() && (adding || !ng.name.trim().is_empty());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if adding { format!("Add {}", ng.picked.len()) } else { "Create group".into() };
                if ui.add_enabled(ok, egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(ACCENT()).min_size(Vec2::new(130.0, 34.0))).clicked() {
                    done = true;
                }
            });
        });
        if done {
            match &ng.add_to {
                Some(g) => {
                    let _ = self.cmd.send(Cmd::EditGroup { jid: g.clone(), edit: GroupEdit::Add(ng.picked.clone()) });
                }
                None => {
                    let _ = self.cmd.send(Cmd::CreateGroup { name: ng.name.trim().to_string(), members: ng.picked.clone(), photo: ng.photo.clone() });
                    self.toast("Creating group…".into());
                }
            }
            return;
        }
        if open && !ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.new_group = Some(ng);
        }
    }

    // ───────────── polls ─────────────
    pub(super) fn poll_ui(&mut self, ui: &mut egui::Ui, m: &MsgRow) {
        let Some(chat) = self.open.clone() else { return };
        let poll = dx::get_poll(&self.db, &chat, &m.id);
        let mut lines = m.text.lines();
        let question = poll.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| lines.next().unwrap_or("").to_string());
        let options: Vec<String> = poll.as_ref().map(|p| p.options.clone()).unwrap_or_else(|| lines.map(str::to_string).collect());
        let multi = poll.as_ref().is_some_and(|p| p.selectable != 1);
        let can_vote = poll.as_ref().is_some_and(|p| p.secret.is_some()) && !m.id.starts_with("pending-");
        if self.polls_tallied.insert(m.id.clone()) {
            let _ = self.cmd.send(Cmd::TallyPoll { chat: chat.clone(), id: m.id.clone() });
        }
        let results = dx::results(&self.db, &chat, &m.id);
        let me = self.me.as_ref().map(|x| x.0.split('@').next().unwrap_or("").to_string()).unwrap_or_default();
        let is_me = |v: &String| !me.is_empty() && v.split('@').next() == Some(me.as_str());
        let mut mine: Vec<String> = results.iter().filter(|(_, v)| v.iter().any(is_me)).map(|(o, _)| o.clone()).collect();
        let total_voters: HashSet<&String> = results.iter().flat_map(|(_, v)| v.iter()).collect();
        let total = total_voters.len().max(1) as f32;
        let w = 280.0f32.min(ui.available_width());
        ui.set_min_width(w);
        ui.label(RichText::new(&question).font(bold(15.5)).color(TEXT()));
        ui.label(RichText::new(if multi { "Select one or more" } else { "Select one" }).size(12.5).color(MUTED()));
        ui.add_space(4.0);
        let mut changed = false;
        for opt in &options {
            let votes = results.iter().find(|(o, _)| o == opt).map(|(_, v)| v.len()).unwrap_or(0);
            let picked = mine.contains(opt);
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), if can_vote { Sense::click() } else { Sense::hover() });
            let p = ui.painter();
            let box_c = r.left_top() + Vec2::new(11.0, 13.0);
            if multi {
                let b = egui::Rect::from_center_size(box_c, Vec2::splat(18.0));
                if picked {
                    p.rect_filled(b, 4.0, ACCENT());
                    paint_icon(p, box_c, icons::CHECK, 13.0, Color32::WHITE, false);
                } else {
                    p.rect_stroke(b, 4.0, Stroke::new(1.5, MUTED()), egui::StrokeKind::Inside);
                }
            } else if picked {
                p.circle_filled(box_c, 9.0, ACCENT());
                paint_icon(p, box_c, icons::CHECK, 12.0, Color32::WHITE, false);
            } else {
                p.circle_stroke(box_c, 8.5, Stroke::new(1.5, MUTED()));
            }
            let g = one_line(p, opt, w - 70.0, 14.5, TEXT());
            p.galley(r.left_top() + Vec2::new(30.0, 4.0), g, TEXT());
            p.text(r.right_top() + Vec2::new(-2.0, 13.0), Align2::RIGHT_CENTER, votes.to_string(), FontId::proportional(13.0), MUTED());
            let bar = egui::Rect::from_min_size(r.left_top() + Vec2::new(30.0, 30.0), Vec2::new(w - 34.0, 5.0));
            p.rect_filled(bar, 3.0, Color32::from_black_alpha(50));
            let k = self.anim_value(ui.ctx(), ("pollbar", &m.id, opt), votes as f32 / total, 0.35);
            if k > 0.0 {
                p.rect_filled(egui::Rect::from_min_size(bar.min, Vec2::new(bar.width() * k, bar.height())), 3.0, ACCENT());
            }
            if resp.clicked() {
                if picked {
                    mine.retain(|o| o != opt);
                } else if multi {
                    mine.push(opt.clone());
                } else {
                    mine = vec![opt.clone()];
                }
                changed = true;
            }
        }
        if changed {
            let _ = self.cmd.send(Cmd::VotePoll { chat: chat.clone(), id: m.id.clone(), options: mine });
        }
        if !can_vote {
            ui.label(RichText::new("Vote on your phone (this poll's key wasn't synced)").size(11.5).color(MUTED()));
        }
        // who voted for what
        let resp = ui.add(egui::Label::new(RichText::new(format!("{} vote{} · View votes", total_voters.len(), if total_voters.len() == 1 { "" } else { "s" })).size(12.5).color(ACCENT())).sense(Sense::click()));
        egui::Popup::menu(&resp).show(|ui| {
            ui.set_min_width(240.0);
            for (opt, voters) in &results {
                ui.label(RichText::new(format!("{opt} · {}", voters.len())).font(bold(13.5)).color(TEXT()));
                for v in voters {
                    let name = if is_me(v) { "You".into() } else { self.rx_names.get(v).cloned().or_else(|| db::contact_name(&self.db, v)).unwrap_or_else(|| format!("+{}", v.split('@').next().unwrap_or(""))) };
                    ui.label(RichText::new(format!("   {name}")).color(MUTED()));
                }
                ui.add_space(4.0);
            }
        });
    }

    // ───────────── pinned messages ─────────────
    pub(super) fn pinned_banner(&mut self, ui: &mut egui::Ui, chat: &str) {
        if self.pins.is_empty() {
            return;
        }
        let idx = self.pin_idx % self.pins.len();
        let id = self.pins[idx].clone();
        // looked up once per pin, not every frame
        let text = match &self.pin_text {
            Some((pid, t)) if *pid == id => t.clone(),
            _ => {
                let t = db::message_ref(&self.db, chat, &id).map(|r| if r.3.is_empty() { format!("[{}]", r.4) } else { r.3 }).unwrap_or_else(|| "Pinned message".into());
                self.pin_text = Some((id.clone(), t.clone()));
                t
            }
        };
        egui::Panel::top("pinned_banner").frame(egui::Frame::new().fill(HEADER()).inner_margin(Margin::symmetric(16, 6)).stroke(Stroke::new(1.0, LINE()))).show(ui, |ui| {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
            let p = ui.painter();
            // stacked bars like WhatsApp when there are several pins
            let n = self.pins.len().min(3);
            for i in 0..n {
                let h = 30.0 / n as f32 - 2.0;
                let br = egui::Rect::from_min_size(egui::pos2(r.left(), r.top() + 2.0 + i as f32 * (h + 2.0)), Vec2::new(3.0, h));
                p.rect_filled(br, 1.5, if i == idx.min(n - 1) { ACCENT() } else { MUTED().gamma_multiply(0.5) });
            }
            paint_icon(p, r.left_center() + Vec2::new(18.0, 0.0), icons::PUSH_PIN, 16.0, MUTED(), true);
            let g = one_line(p, &text, r.width() - 80.0, 14.0, TEXT());
            p.galley(egui::pos2(r.left() + 34.0, r.center().y - g.size().y / 2.0), g, TEXT());
            if resp.on_hover_text("Click to jump to it (next click: next pin)").clicked() {
                self.jump_to(&id);
                self.pin_idx = self.pin_idx.wrapping_add(1);
            }
        });
    }

    // ───────────── link previews ─────────────
    pub(super) fn link_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &MsgRow) {
        let Some(chat) = self.open.clone() else { return };
        let key = format!("{chat}/{}", m.id);
        if !self.preview_cache.contains_key(&key) {
            let p = dx::preview(&self.db, &chat, &m.id);
            self.preview_cache.insert(key.clone(), p);
        }
        let Some(Some(p)) = self.preview_cache.get(&key) else { return };
        let (url, title, descr, thumb) = (p.url.clone(), p.title.clone(), p.descr.clone(), p.thumb.clone());
        let w = 300.0f32.min(ui.available_width());
        let resp = egui::Frame::new()
            .fill(Color32::from_black_alpha(if light() { 14 } else { 50 }))
            .corner_radius(8)
            .inner_margin(Margin::same(0))
            .show(ui, |ui| {
                ui.set_width(w);
                if let Some(t) = thumb.and_then(|b| self.texture(ctx, &format!("lp:{key}"), 320, || Some(b))) {
                    let s = t.size_vec2();
                    let h = (w * s.y / s.x.max(1.0)).min(160.0);
                    let (r, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
                    egui::Image::new(&t).uv(cover_uv(s, r.size())).corner_radius(CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }).paint_at(ui, r);
                }
                egui::Frame::new().inner_margin(Margin::symmetric(10, 7)).show(ui, |ui| {
                    if !title.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&title).font(bold(14.0)).color(TEXT())).wrap());
                    }
                    if !descr.is_empty() {
                        let d: String = descr.chars().take(160).collect();
                        ui.label(RichText::new(d).size(12.5).color(MUTED()));
                    }
                    let host = url.split("://").nth(1).unwrap_or(&url).split('/').next().unwrap_or("").to_string();
                    ui.label(RichText::new(host).size(11.5).color(MUTED()));
                });
            })
            .response;
        if ui.interact(resp.rect, egui::Id::unique(("lp", &key)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            let u = if url.contains("://") { url.clone() } else { format!("https://{url}") };
            let _ = open::that_detached(u);
        }
        ui.add_space(4.0);
    }

    /// The link the composer currently contains (first one), if any.
    fn composer_link(&self) -> Option<String> {
        self.composer.split_whitespace().find_map(picker::link_target).filter(|u| u.starts_with("http"))
    }

    /// Preview card above the message box while you type a link (sent along with the message).
    pub(super) fn composer_link_preview(&mut self, ui: &mut egui::Ui) {
        if !self.link_previews_on {
            return;
        }
        let Some(url) = self.composer_link() else { return };
        if self.preview_dismissed.as_deref() == Some(url.as_str()) {
            return;
        }
        // debounce: only fetch once typing pauses
        if !self.link_previews.contains_key(&url) && self.last_keystroke.elapsed() > Duration::from_millis(600) {
            self.link_previews.insert(url.clone(), None);
            let _ = self.cmd.send(Cmd::FetchPreview(url.clone()));
        }
        let Some(Some(p)) = self.link_previews.get(&url).cloned() else {
            if self.link_previews.contains_key(&url) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Getting link preview…").size(12.5).color(MUTED()));
                });
            }
            return;
        };
        egui::Frame::new().fill(CARD()).corner_radius(10).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(t) = p.thumb.clone().and_then(|b| self.texture(ui.ctx(), &format!("clp:{url}"), 160, || Some(b))) {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                    egui::Image::new(&t).uv(panels::square_uv(t.size_vec2())).corner_radius(6).paint_at(ui, r);
                }
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width() - 40.0);
                    ui.add(egui::Label::new(RichText::new(&p.title).font(bold(13.5)).color(TEXT())).truncate());
                    ui.add(egui::Label::new(RichText::new(&p.descr).size(12.0).color(MUTED())).truncate());
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, icons::X, 15.0, "No preview", false).clicked() {
                        self.preview_dismissed = Some(url.clone());
                    }
                });
            });
        });
        ui.add_space(6.0);
    }

    /// Preview to attach to the message being sent (if one is ready and not dismissed).
    pub(super) fn take_composer_preview(&mut self) -> Option<LinkPreviewData> {
        let url = self.composer_link()?;
        if self.preview_dismissed.as_deref() == Some(url.as_str()) {
            return None;
        }
        self.link_previews.get(&url).cloned().flatten()
    }

    // ───────────── view once ─────────────
    pub(super) fn view_once_ui(&mut self, ui: &mut egui::Ui, m: &MsgRow, actions: &mut Vec<Action>) {
        let Some(chat) = self.open.clone() else { return };
        let video = m.kind == "vo_video";
        let opened = dx::view_once_opened(&self.db, &chat, &m.id);
        let what = if video { "Video" } else { "Photo" };
        let (label, sub, clickable) = if m.from_me {
            (what.to_string(), "View once".to_string(), false)
        } else if opened {
            ("Opened".to_string(), String::new(), false)
        } else if !m.has_media {
            (what.to_string(), "Open it on your phone".into(), false)
        } else {
            (what.to_string(), "View once · click to open".into(), true)
        };
        let (r, resp) = ui.allocate_exact_size(Vec2::new(200.0, 44.0), if clickable { Sense::click() } else { Sense::hover() });
        let p = ui.painter();
        let c = r.left_center() + Vec2::new(20.0, 0.0);
        let col = if opened { MUTED() } else { ACCENT() };
        // the "1" in a dashed circle
        for i in 0..12 {
            let a0 = i as f32 / 12.0 * std::f32::consts::TAU;
            let a1 = a0 + std::f32::consts::TAU / 24.0;
            p.line_segment([c + Vec2::angled(a0) * 13.0, c + Vec2::angled(a1) * 13.0], Stroke::new(2.0, col));
        }
        p.text(c, Align2::CENTER_CENTER, "1", bold(13.0), col);
        p.text(r.left_center() + Vec2::new(44.0, if sub.is_empty() { 0.0 } else { -8.0 }), Align2::LEFT_CENTER, &label, FontId::proportional(14.5), TEXT());
        if !sub.is_empty() {
            p.text(r.left_center() + Vec2::new(44.0, 10.0), Align2::LEFT_CENTER, &sub, FontId::proportional(12.0), MUTED());
        }
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            match &m.media_path {
                Some(path) => {
                    let _ = dx::mark_view_once_opened(&self.db, &chat, &m.id);
                    if video {
                        self.play_video(path, "View once video", 0.0);
                    } else {
                        self.viewer = Some(msgops::Viewer { chat: chat.clone(), items: vec![(m.id.clone(), Some(path.clone()))], idx: 0, zoom: 1.0, pan: Vec2::ZERO, from: None, grow: Spring::new(0.0), at: 0.0, closing: false, rot: 0 });
                    }
                }
                None => actions.push(Action::Download(m.id.clone(), true, true)),
            }
        }
    }

    // ───────────── system lines ─────────────
    pub(super) fn system_row(&mut self, ui: &mut egui::Ui, m: &MsgRow) {
        ui.add_space(4.0);
        let w = ui.available_width();
        let g = ui.painter().layout(m.text.clone(), FontId::proportional(12.5), MUTED(), (w - 120.0).min(520.0));
        let (r, _) = ui.allocate_exact_size(Vec2::new(w, g.size().y + 12.0), Sense::hover());
        let chip = egui::Rect::from_center_size(r.center(), g.size() + Vec2::new(22.0, 10.0));
        ui.painter().rect_filled(chip, 8.0, HEADER());
        ui.painter().galley(chip.center() - g.size() / 2.0, g, MUTED());
        ui.add_space(4.0);
    }

    // ───────────── contact / group info ─────────────
    pub(super) fn info_panel(&mut self, ui: &mut egui::Ui) {
        let Some(chat) = self.open.clone() else { return };
        let info = self.chats.iter().find(|c| c.jid == chat).cloned();
        let name = info.as_ref().map(|c| c.name.clone()).unwrap_or_else(|| chat.clone());
        let is_group = chat.ends_with("@g.us");
        let is_channel = chat.ends_with("@newsletter");
        let ctx = ui.ctx().clone();
        egui::Frame::new().fill(if style::style() == 1 { Color32::TRANSPARENT } else { HEADER() }).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if icon_btn(ui, icons::X, 18.0, "Close", false).clicked() {
                    self.info_open = false;
                }
                ui.label(RichText::new(if is_group { "Group info" } else if is_channel { "Channel info" } else { "Contact info" }).font(bold(16.0)).color(TEXT()));
            });
        });
        let members = self.group_info.as_ref().filter(|g| g.0 == chat).map(|g| g.2.clone());
        let me = self.me.as_ref().map(|m| m.0.clone()).unwrap_or_default();
        let am_admin = members.as_ref().is_some_and(|ms| ms.iter().any(|m| m.jid == me && m.admin));
        scroller::elastic(ui, "features_497", egui::ScrollArea::vertical().id_salt("features_497").auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(140.0), Sense::click());
                self.paint_avatar(ui, r.center(), 68.0, &chat, &name, is_group);
                let has_photo = self.avatars.get(&chat).is_some_and(|p| p.is_some());
                let hov = self.anim_bool(&ctx, "info_photo_h", resp.hovered(), 0.12);
                if hov > 0.0 && (has_photo || is_group) {
                    ui.painter().circle_filled(r.center(), 68.0, Color32::from_black_alpha((120.0 * hov) as u8));
                    let (icon, label) = if is_group { (icons::CAMERA, if has_photo { "View or change" } else { "Add group photo" }) } else { (icons::MAGNIFYING_GLASS, "View photo") };
                    paint_icon(ui.painter(), r.center() - Vec2::new(0.0, 8.0), icon, 24.0, Color32::WHITE.gamma_multiply(hov), false);
                    ui.painter().text(r.center() + Vec2::new(0.0, 16.0), Align2::CENTER_CENTER, label, FontId::proportional(12.0), Color32::WHITE.gamma_multiply(hov));
                }
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                if is_group {
                    // WhatsApp: view / change the group photo (anyone can, unless only admins may edit)
                    egui::Popup::menu(&resp).show(|ui| {
                        if has_photo && menu_item(ui, icons::MAGNIFYING_GLASS, "View photo", false) {
                            self.view_avatar(&ctx, &chat);
                            ui.close();
                        }
                        if menu_item(ui, icons::IMAGE, if has_photo { "Change photo" } else { "Add photo" }, false) {
                            ui.close();
                            if let Some(p) = rfd::FileDialog::new().add_filter("Images", &["jpg", "jpeg", "png", "webp"]).pick_file() {
                                let _ = self.cmd.send(Cmd::EditGroup { jid: chat.clone(), edit: GroupEdit::Photo(p) });
                                self.toast("Updating the group photo…".into());
                            }
                        }
                        let _ = am_admin;
                    });
                } else if resp.clicked() && has_photo {
                    self.view_avatar(&ctx, &chat);
                }
                ui.add_space(8.0);
                // group name: click the pencil to rename (admins / unlocked groups)
                match &mut self.group_name_edit {
                    Some(t) if is_group => {
                        let r = ui.add(egui::TextEdit::singleline(t).desired_width(240.0).font(FontId::proportional(18.0)));
                        if r.lost_focus() {
                            let new = t.trim().to_string();
                            if !new.is_empty() && new != name {
                                let _ = self.cmd.send(Cmd::EditGroup { jid: chat.clone(), edit: GroupEdit::Subject(new) });
                            }
                            self.group_name_edit = None;
                        } else {
                            r.request_focus();
                        }
                    }
                    _ => {
                        // long names wrap inside the panel (they used to push it wider than the window)
                        let full = ui.available_width();
                        let pencil = if is_group { 30.0 } else { 0.0 };
                        let max_w = (full - 32.0 - pencil).max(80.0);
                        let mut job = egui::text::LayoutJob::simple(name.clone(), bold(21.0), TEXT(), max_w);
                        job.halign = Align::Center;
                        job.wrap.max_rows = 3;
                        let g = ui.painter().layout_job(job);
                        let tw = g.size().x.min(max_w);
                        ui.horizontal(|ui| {
                            ui.set_max_width(full);
                            ui.add_space(((full - tw - pencil) / 2.0).max(0.0));
                            let (r, _) = ui.allocate_exact_size(egui::vec2(tw, g.size().y), Sense::hover());
                            ui.painter().galley(egui::pos2(r.center().x, r.top()), g, TEXT());
                            if is_group && icon_btn(ui, icons::PENCIL_SIMPLE, 15.0, "Rename group", false).clicked() {
                                self.group_name_edit = Some(name.clone());
                            }
                        });
                    }
                }
                let sub = if is_group {
                    let n = members.as_ref().map(|m| m.len()).unwrap_or(0);
                    if n > 0 { format!("Group · {n} members") } else { "Group".into() }
                } else if is_channel {
                    "Channel".into()
                } else {
                    format!("+{}", chat.split('@').next().unwrap_or(""))
                };
                ui.label(RichText::new(sub).color(MUTED()));
                ui.add_space(10.0);
                if !is_channel {
                    ui.horizontal(|ui| {
                        let n = if is_group { 2.0 } else { 3.0 };
                        ui.add_space(((ui.available_width() - n * 84.0) / 2.0).max(0.0));
                        let busy = !matches!(self.call, CallUi::Idle);
                        if !is_group {
                            if action_tile(ui, icons::PHONE, "Voice", !busy).clicked() {
                                let _ = self.cmd.send(Cmd::StartCall { chat: chat.clone(), video: false });
                            }
                            if action_tile(ui, icons::VIDEO_CAMERA, "Video", !busy).clicked() {
                                let _ = self.cmd.send(Cmd::StartCall { chat: chat.clone(), video: true });
                            }
                        } else if action_tile(ui, icons::PLUS, "Add", am_admin).clicked() {
                            self.new_group = Some(NewGroup { add_to: Some(chat.clone()), ..Default::default() });
                        }
                        if action_tile(ui, icons::MAGNIFYING_GLASS, "Search", true).clicked() {
                            self.chat_search = Some(msgops::ChatSearch { query: String::new(), ran: String::new(), hits: vec![], idx: 0 });
                        }
                    });
                }
            });
            ui.add_space(12.0);
            let sep = |ui: &mut egui::Ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
                ui.painter().rect_filled(r, 0.0, BG());
            };
            sep(ui);
            // about / description
            egui::Frame::new().inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.info_cache.as_ref().is_none_or(|c| c.0 != chat) {
                    let media = db::chat_media(&self.db, &chat, 30).unwrap_or_default();
                    let count = db::chat_media_count(&self.db, &chat);
                    self.info_cache = Some((chat.clone(), media, count, db::chat_description(&self.db, &chat)));
                }
                let desc = if is_group || is_channel {
                    self.group_info.as_ref().filter(|g| g.0 == chat).and_then(|g| g.1.clone()).or_else(|| self.info_cache.as_ref().and_then(|c| c.3.clone()))
                } else {
                    self.about.get(&chat).cloned().flatten()
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if is_group || is_channel { "Description" } else { "About" }).size(12.5).color(MUTED()));
                    if is_group && self.group_desc_edit.is_none() && icon_btn(ui, icons::PENCIL_SIMPLE, 13.0, "Edit description", false).clicked() {
                        self.group_desc_edit = Some(desc.clone().unwrap_or_default());
                    }
                });
                if let Some(mut t) = self.group_desc_edit.take() {
                    ui.add(egui::TextEdit::multiline(&mut t).desired_rows(3).desired_width(f32::INFINITY));
                    let mut keep = true;
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            let _ = self.cmd.send(Cmd::EditGroup { jid: chat.clone(), edit: GroupEdit::Description(t.clone()) });
                            keep = false;
                        } else if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                    if keep {
                        self.group_desc_edit = Some(t);
                    }
                } else {
                    match desc.filter(|d| !d.is_empty()) {
                        Some(d) => self.rich_text(ui, &d, 14.5),
                        None => {
                            ui.label(RichText::new("—").color(MUTED()));
                        }
                    }
                }
            });
            sep(ui);
            // Media / Links / Docs
            egui::Frame::new().inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(v) = segmented(ui, "info_tabs", &["Media", "Links", "Docs"], self.info_tab as usize) {
                    self.info_tab = v as u8;
                }
                ui.add_space(8.0);
                match self.info_tab {
                    0 => self.info_media(ui, &ctx),
                    1 => {
                        let links = dx_links(&self.db, &chat);
                        if links.is_empty() {
                            ui.label(RichText::new("No links").color(MUTED()));
                        }
                        for (id, url, ts) in links.into_iter().take(60) {
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 8.0, SELECTED());
                            }
                            paint_icon(ui.painter(), r.left_center() + Vec2::new(16.0, 0.0), icons::SHARE_FAT, 16.0, MUTED(), false);
                            let g = one_line(ui.painter(), &url, r.width() - 110.0, 13.5, READ_BLUE());
                            ui.painter().galley(egui::pos2(r.left() + 36.0, r.center().y - g.size().y / 2.0), g, READ_BLUE());
                            ui.painter().text(r.right_center() - Vec2::new(6.0, 0.0), Align2::RIGHT_CENTER, fmt_day(ts), FontId::proportional(11.5), MUTED());
                            if resp.clicked() {
                                let _ = open::that_detached(&url);
                            }
                            if resp.secondary_clicked() {
                                self.jump_to(&id);
                            }
                        }
                    }
                    _ => {
                        let docs = dx_docs(&self.db, &chat);
                        if docs.is_empty() {
                            ui.label(RichText::new("No documents").color(MUTED()));
                        }
                        for (id, name, path, ts) in docs.into_iter().take(60) {
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 8.0, SELECTED());
                            }
                            paint_icon(ui.painter(), r.left_center() + Vec2::new(16.0, 0.0), icons::FILE_TEXT, 18.0, ACCENT(), true);
                            let g = one_line(ui.painter(), &name, r.width() - 110.0, 13.5, TEXT());
                            ui.painter().galley(egui::pos2(r.left() + 36.0, r.center().y - g.size().y / 2.0), g, TEXT());
                            ui.painter().text(r.right_center() - Vec2::new(6.0, 0.0), Align2::RIGHT_CENTER, fmt_day(ts), FontId::proportional(11.5), MUTED());
                            if resp.clicked() {
                                match path {
                                    Some(p) => {
                                        let _ = open::that_detached(p);
                                    }
                                    None => self.jump_to(&id),
                                }
                            }
                        }
                    }
                }
            });
            sep(ui);
            // settings rows
            egui::Frame::new().inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !is_channel {
                    let cur = dx::timer(&self.db, &chat);
                    let label = format!("Disappearing messages · {}", crate::backend::human_secs_pub(cur));
                    let r = info_row(ui, icons::CLOCK, &label);
                    egui::Popup::menu(&r).show(|ui| {
                        for (secs, l) in TIMERS {
                            if menu_item(ui, if secs == cur { icons::CHECK_CIRCLE } else { icons::CIRCLE }, l, false) {
                                let _ = self.cmd.send(Cmd::SetTimer { chat: chat.clone(), secs });
                                ui.close();
                            }
                        }
                    });
                }
                if is_group && am_admin {
                    if info_row(ui, icons::SHARE_FAT, "Invite via link").clicked() {
                        let _ = self.cmd.send(Cmd::EditGroup { jid: chat.clone(), edit: GroupEdit::InviteLink(false) });
                    }
                    let r = info_row(ui, icons::GEAR_SIX, "Group settings");
                    egui::Popup::menu(&r).show(|ui| {
                        if menu_item(ui, icons::CHAT_CIRCLE_TEXT, "Only admins can send messages", false) {
                            let _ = self.cmd.send(Cmd::EditGroup { jid: chat.clone(), edit: GroupEdit::Announce(true) });
                            ui.close();
                        }
                        if menu_item(ui, icons::CHAT_CIRCLE_DOTS, "Everyone can send messages", false) {
                            let _ = self.cmd.send(Cmd::EditGroup { jid: chat.clone(), edit: GroupEdit::Announce(false) });
                            ui.close();
                        }
                        menu_sep(ui);
                        if menu_item(ui, icons::LOCK, "Only admins can edit group info", false) {
                            let _ = self.cmd.send(Cmd::EditGroup { jid: chat.clone(), edit: GroupEdit::Locked(true) });
                            ui.close();
                        }
                        if menu_item(ui, icons::PENCIL_SIMPLE, "Everyone can edit group info", false) {
                            let _ = self.cmd.send(Cmd::EditGroup { jid: chat.clone(), edit: GroupEdit::Locked(false) });
                            ui.close();
                        }
                    });
                }
                if info_row(ui, icons::FILE_TEXT, "Export chat").clicked() {
                    self.export_chat(&chat, &name);
                }
            });
            sep(ui);
            // members
            if is_group {
                egui::Frame::new().inner_margin(Margin::symmetric(8, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match members.clone() {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Loading members…").color(MUTED()));
                            });
                        }
                        Some(ms) => {
                            ui.label(RichText::new(format!("  {} members", ms.len())).size(12.5).color(MUTED()));
                            for m in ms {
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
                                if resp.hovered() {
                                    ui.painter().rect_filled(rect, 8.0, SELECTED());
                                }
                                self.paint_avatar(ui, rect.left_center() + Vec2::new(26.0, 0.0), 18.0, &m.jid, &m.name, false);
                                let mine = m.jid == me;
                                let label = if mine { "You".to_string() } else { m.name.clone() };
                                let g = one_line(ui.painter(), &label, rect.width() - 150.0, 14.5, TEXT());
                                ui.painter().galley(egui::pos2(rect.left() + 54.0, rect.center().y - g.size().y / 2.0), g, TEXT());
                                if m.admin {
                                    let br = egui::Rect::from_min_size(rect.right_center() + Vec2::new(-90.0, -10.0), Vec2::new(82.0, 20.0));
                                    ui.painter().rect_filled(br, 10.0, ACCENT().gamma_multiply(0.18));
                                    ui.painter().text(br.center(), Align2::CENTER_CENTER, "Group admin", FontId::proportional(11.0), ACCENT());
                                }
                                if resp.clicked() && !mine {
                                    self.open_chat(&m.jid, None);
                                }
                                if !mine {
                                    let (gj, mj, mn, adm) = (chat.clone(), m.jid.clone(), m.name.clone(), m.admin);
                                    resp.context_menu(|ui| {
                                        if menu_item(ui, icons::CHAT_CIRCLE_TEXT, &format!("Message {}", mn.trim_start_matches("~ ")), false) {
                                            self.open_chat(&mj, None);
                                            ui.close();
                                        }
                                        if am_admin {
                                            menu_sep(ui);
                                            if menu_item(ui, icons::CROWN, if adm { "Dismiss as admin" } else { "Make group admin" }, false) {
                                                let e = if adm { GroupEdit::Demote(vec![mj.clone()]) } else { GroupEdit::Promote(vec![mj.clone()]) };
                                                let _ = self.cmd.send(Cmd::EditGroup { jid: gj.clone(), edit: e });
                                                ui.close();
                                            }
                                            if menu_item(ui, icons::SIGN_OUT, "Remove from group", true) {
                                                self.confirm = Some(Confirm::RemoveMember(gj.clone(), mj.clone(), mn.clone()));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                            }
                        }
                    }
                });
                sep(ui);
            }
            egui::Frame::new().inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if is_group {
                    if danger_row(ui, icons::SIGN_OUT, "Exit group").clicked() {
                        self.confirm = Some(Confirm::LeaveGroup(chat.clone(), name.clone()));
                    }
                } else if !is_channel {
                    let blocked = self.blocked.contains(&chat);
                    if danger_row(ui, icons::PROHIBIT, &if blocked { format!("Unblock {name}") } else { format!("Block {name}") }).clicked() {
                        if blocked {
                            let _ = self.cmd.send(Cmd::Block { jid: chat.clone(), on: false });
                        } else {
                            self.confirm = Some(Confirm::Block(chat.clone(), name.clone()));
                        }
                    }
                }
            });
            ui.add_space(20.0);
        }));
    }

    fn info_media(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let media = self.info_cache.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        if media.is_empty() {
            ui.label(RichText::new("No photos or videos").color(MUTED()));
            return;
        }
        let cell = ((ui.available_width() - 8.0) / 3.0).floor();
        for row in media.chunks(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (id, kind, thumb, path) in row {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
                    let th = thumb.clone();
                    let tex = match path {
                        Some(p) if kind == "image" => {
                            let p = p.clone();
                            self.texture(ctx, &format!("full:{id}"), 360, || std::fs::read(p).ok())
                        }
                        _ => None,
                    }
                    .or_else(|| self.texture(ctx, &format!("thumb:{id}"), 96, || th));
                    match tex {
                        Some(t) => egui::Image::new(&t).uv(panels::square_uv(t.size_vec2())).corner_radius(6).paint_at(ui, r),
                        None => {
                            // nothing on this device yet: a plain tile that says what it is
                            ui.painter().rect_filled(r, 6.0, SELECTED());
                            if kind != "video" {
                                paint_icon(ui.painter(), r.center(), icons::IMAGE, 22.0, MUTED(), false);
                            }
                        }
                    }
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 6.0, Color32::from_white_alpha(18));
                    }
                    if kind == "video" {
                        ui.painter().circle_filled(r.center(), 14.0, Color32::from_black_alpha(130));
                        paint_icon(ui.painter(), r.center() + Vec2::new(1.0, 0.0), icons::PLAY, 14.0, Color32::WHITE, true);
                    }
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        if kind == "image" {
                            // photos open in the in-app viewer (it downloads what's missing)
                            if let Some(chat) = self.open.clone() {
                                let items = db::chat_images(&self.db, &chat).unwrap_or_default();
                                let idx = items.iter().position(|(i, _)| i == id).unwrap_or(0);
                                self.viewer = Some(msgops::Viewer { chat, items, idx, zoom: 1.0, pan: Vec2::ZERO, from: None, grow: Spring::new(0.0), at: 0.0, closing: false, rot: 0 });
                            }
                        } else {
                            match path {
                                Some(p) => self.open_media(p, "Video"),
                                None => self.jump_to(id),
                            }
                        }
                    }
                }
            });
            ui.add_space(4.0);
        }
    }
}

/// (id, url, ts) of links shared in a chat, newest first.
fn dx_links(conn: &Connection, chat: &str) -> Vec<(String, String, i64)> {
    let Ok(mut st) = conn.prepare_cached("SELECT id, text, ts FROM messages WHERE chat = ?1 AND kind = 'text' AND (text LIKE '%http%' OR text LIKE '%www.%') ORDER BY ts DESC LIMIT 200") else { return vec![] };
    let rows: Vec<(String, String, i64)> = st.query_map(rusqlite::params![chat], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default();
    rows.into_iter().flat_map(|(id, text, ts)| text.split_whitespace().filter_map(picker::link_target).filter(|u| u.starts_with("http")).map(move |u| (id.clone(), u, ts)).collect::<Vec<_>>()).collect()
}

/// (id, file name, local path, ts) of documents in a chat.
fn dx_docs(conn: &Connection, chat: &str) -> Vec<(String, String, Option<String>, i64)> {
    let Ok(mut st) = conn.prepare_cached("SELECT id, text, media_path, ts FROM messages WHERE chat = ?1 AND kind = 'document' ORDER BY ts DESC LIMIT 200") else { return vec![] };
    st.query_map(rusqlite::params![chat], |r| Ok((r.get(0)?, r.get::<_, String>(1)?.lines().next().unwrap_or("").to_string(), r.get(2)?, r.get(3)?)))
        .map(|it| it.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
}

/// Centered dialog with a dimmed backdrop.
pub(super) fn modal(ctx: &egui::Context, id: &str, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    let screen = ctx.content_rect();
    flow::backdrop(ctx, egui::Id::unique(("modal_bg", id)));
    flow::dialog(ctx, egui::Id::unique(("modal", id)));
    egui::Area::new(egui::Id::unique(("modal_bg", id))).fixed_pos(screen.min).order(egui::Order::Foreground).show(ctx, |ui| {
        let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(150));
    });
    egui::Area::new(egui::Id::unique(("modal", id))).anchor(Align2::CENTER_CENTER, Vec2::ZERO).order(egui::Order::Tooltip).show(ctx, |ui| {
        let f = super::style::card_frame(ctx.global_style().visuals.window_fill).fill(super::style::popup_fill());
        let f = if super::style::look().hard_shadow > 0.0 { f } else { f.shadow(egui::epaint::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(120) }) };
        // never taller than the window: long content (big groups' read lists…) scrolls inside
        let max_h = (screen.height() - 60.0).max(120.0);
        f.inner_margin(Margin::same(18))
            .show(ui, |ui| {
                ui.set_width(width);
                scroller::elastic(ui, ("modal_scroll", id), egui::ScrollArea::vertical().id_salt(("modal_scroll", id)).max_height(max_h - 36.0).min_scrolled_height(max_h - 36.0).auto_shrink([false, true]), |area, ui| area.show(ui, |ui| {
                    ui.set_width(width);
                    add(ui);
                }));
            });
    });
}

fn action_tile(ui: &mut egui::Ui, glyph: &str, label: &str, enabled: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(78.0, 64.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    p.rect_stroke(r, 12.0, Stroke::new(1.0, LINE()), egui::StrokeKind::Inside);
    if resp.hovered() && enabled {
        p.rect_filled(r, 12.0, SELECTED());
    }
    let col = if enabled { ACCENT() } else { MUTED().gamma_multiply(0.5) };
    paint_icon(p, r.center() - Vec2::new(0.0, 9.0), glyph, 21.0, col, false);
    p.text(r.center() + Vec2::new(0.0, 15.0), Align2::CENTER_CENTER, label, FontId::proportional(12.5), if enabled { TEXT() } else { MUTED() });
    resp
}

fn info_row(ui: &mut egui::Ui, glyph: &str, label: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 8.0, SELECTED());
    }
    paint_icon(ui.painter(), r.left_center() + Vec2::new(18.0, 0.0), glyph, 18.0, MUTED(), false);
    ui.painter().text(r.left_center() + Vec2::new(42.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(14.5), TEXT());
    resp
}

fn danger_row(ui: &mut egui::Ui, glyph: &str, label: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 8.0, DANGER().gamma_multiply(0.12));
    }
    paint_icon(ui.painter(), r.left_center() + Vec2::new(18.0, 0.0), glyph, 18.0, DANGER(), false);
    ui.painter().text(r.left_center() + Vec2::new(42.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(14.5), DANGER());
    resp
}

/// UV rect that fills `target` with an image of size `img` (cropping the overflow).
pub(super) fn cover_uv(img: Vec2, target: Vec2) -> egui::Rect {
    let ia = img.x / img.y.max(1.0);
    let ta = target.x / target.y.max(1.0);
    if ia > ta {
        let w = ta / ia;
        egui::Rect::from_min_max(egui::pos2((1.0 - w) / 2.0, 0.0), egui::pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = ia / ta;
        egui::Rect::from_min_max(egui::pos2(0.0, (1.0 - h) / 2.0), egui::pos2(1.0, (1.0 + h) / 2.0))
    }
}

impl App {
    /// "Message info": who it was delivered to and who read / played it, with times.
    /// Avatar, name and time: one person in Message info (like WhatsApp Web).
    fn info_person_row(&mut self, ui: &mut egui::Ui, jid: &str, name: &str, time: &str) {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(r, 8.0, SELECTED());
        }
        let pj = self.person_jid(jid);
        self.paint_avatar(ui, r.left_center() + Vec2::new(22.0, 0.0), 18.0, &pj, name.trim_start_matches("~ "), false);
        let p = ui.painter();
        let tw = p.text(r.right_center() - Vec2::new(6.0, 0.0), Align2::RIGHT_CENTER, time, FontId::proportional(12.5), MUTED()).width();
        let g = one_line_font(p, name, r.width() - 60.0 - tw - 12.0, namef(14.5), TEXT());
        p.galley(egui::pos2(r.left() + 50.0, r.center().y - g.size().y / 2.0), g, TEXT());
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.msg_info = None;
            self.open_person(jid);
        }
    }

    pub(super) fn msg_info_ui(&mut self, ctx: &egui::Context) {
        let Some((chat, id)) = self.msg_info.clone() else { return };
        let rows = dx::receipts(&self.db, &chat, &id);
        let is_group = chat.ends_with("@g.us");
        let preview = match self.msgs.iter().find(|m| m.id == id).map(|m| (m.kind.clone(), m.text.clone())) {
            Some((k, t)) if k == "text" => self.with_mentions(&t),
            Some((k, t)) => self.msg_summary(&k, &t),
            None => String::new(),
        };
        let status = self.msgs.iter().find(|m| m.id == id).map(|m| m.status).unwrap_or(0);
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        // names + avatars for everyone listed (looked up once, not in the closure below)
        let people: Vec<(String, String)> = rows.iter().map(|r| {
            let n = dx::person_name(&self.db, &chat, &r.0);
            let n = if n.contains('@') || n.starts_with('+') { self.who(&r.0).unwrap_or(n) } else { n };
            (r.0.clone(), n)
        }).collect();
        let name_of = |j: &str| people.iter().find(|p| p.0 == j).map(|p| p.1.clone()).unwrap_or_default();
        let when = |t: i64| {
            Local.timestamp_opt(t, 0).single().map(|d| if d.date_naive() == Local.timestamp_opt(crate::backend::now(), 0).single().map(|d| d.date_naive()).unwrap_or_else(|| Local::now().date_naive()) { d.format("Today %H:%M").to_string() } else { d.format("%d %b %H:%M").to_string() }).unwrap_or_default()
        };
        modal(ctx, "msg_info", 380.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Message info").font(bold(17.0)).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, icons::X, 16.0, "Close", false).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(6.0);
            egui::Frame::new().fill(BUBBLE_OUT()).corner_radius(10).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_max_width(340.0);
                let short: String = preview.chars().take(200).collect();
                ui.add(egui::Label::new(RichText::new(short).color(TEXT())).wrap());
            });
            ui.add_space(10.0);
            let read: Vec<_> = rows.iter().filter(|r| r.2.is_some() || r.3.is_some()).collect();
            let delivered: Vec<_> = rows.iter().filter(|r| r.2.is_none() && r.3.is_none() && r.1.is_some()).collect();
            let section = |ui: &mut egui::Ui, title: &str, col: Color32| {
                ui.add_space(4.0);
                ui.label(RichText::new(title).font(bold(13.0)).color(col));
            };
            if !is_group {
                // one person: just the two times
                let r = rows.first();
                let line = |ui: &mut egui::Ui, label: &str, t: Option<i64>| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(label).color(TEXT()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(t.map(when).unwrap_or_else(|| "—".into())).color(MUTED()));
                        });
                    });
                };
                line(ui, "Read", r.and_then(|r| r.2.or(r.3)));
                if r.and_then(|r| r.3).is_some() {
                    line(ui, "Played", r.and_then(|r| r.3));
                }
                line(ui, "Delivered", r.and_then(|r| r.1.or(r.2)));
                if rows.is_empty() && status >= db::ST_DELIVERED {
                    ui.label(RichText::new("Times weren't recorded for this message (sent before LiteWA kept them).").size(12.0).color(MUTED()));
                }
            } else {
                section(ui, &format!("{}  Read by {}", icons::CHECKS, read.len()), READ_BLUE());
                for r in &read {
                    self.info_person_row(ui, &r.0, &name_of(&r.0), &when(r.2.or(r.3).unwrap_or(0)));
                }
                if read.is_empty() {
                    ui.label(RichText::new("No one yet").color(MUTED()));
                }
                section(ui, &format!("{}  Delivered to {}", icons::CHECKS, delivered.len()), MUTED());
                for r in &delivered {
                    self.info_person_row(ui, &r.0, &name_of(&r.0), &when(r.1.unwrap_or(0)));
                }
                if delivered.is_empty() {
                    ui.label(RichText::new("—").color(MUTED()));
                }
            }
        });
        if close {
            self.msg_info = None;
        }
    }
}

impl App {
    /// How many messages starting at `i` form a photo album (4+ captionless photos, same sender,
    /// sent within two minutes of each other). 0 = not an album.
    pub(super) fn album_len(msgs: &[MsgRow], i: usize) -> usize {
        let is_photo = |m: &MsgRow| m.kind == "image" && m.text.is_empty() && !m.id.starts_with("pending-");
        let first = &msgs[i];
        if !is_photo(first) {
            return 0;
        }
        let mut n = 1;
        while i + n < msgs.len() {
            let (p, m) = (&msgs[i + n - 1], &msgs[i + n]);
            if !is_photo(m) || m.from_me != first.from_me || m.sender != first.sender || m.ts - p.ts > 120 {
                break;
            }
            n += 1;
        }
        if n >= 4 { n } else { 0 }
    }

    /// 2×2 grid bubble for an album; "+N" on the last tile.
    pub(super) fn album_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, group: &[MsgRow], is_group: bool, actions: &mut Vec<Action>) {
        let first = &group[0];
        let tile = 132.0;
        let gap = 3.0;
        let size = Vec2::splat(tile * 2.0 + gap + 8.0);
        ui.horizontal(|ui| {
            let gutter = if is_group && !first.from_me { 38.0 } else { 0.0 };
            if first.from_me {
                ui.add_space((ui.available_width() - size.x - 18.0).max(16.0));
            } else {
                ui.add_space(14.0 + gutter);
            }
            let (r, _) = ui.allocate_exact_size(size + Vec2::new(0.0, 18.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(r, 10.0, if first.from_me { BUBBLE_OUT() } else { BUBBLE_IN() });
            for (k, m) in group.iter().take(4).enumerate() {
                let tr = egui::Rect::from_min_size(r.min + Vec2::new(4.0 + (k % 2) as f32 * (tile + gap), 4.0 + (k / 2) as f32 * (tile + gap)), Vec2::splat(tile));
                let tex = match &m.media_path {
                    Some(pth) => {
                        let pth = pth.clone();
                        self.texture(ctx, &format!("alb:{}", m.id), 300, || std::fs::read(pth).ok())
                    }
                    None => {
                        if m.has_media && self.auto_dl_for(&m.chat) && ui.is_rect_visible(tr) && !self.downloads.contains(&m.id) && !self.failed_downloads.contains(&m.id) {
                            actions.push(Action::Download(m.id.clone(), false, false));
                        }
                        let th = m.thumb.clone();
                        self.texture(ctx, &format!("blur:{}", m.id), 160, move || super::blurred(th?))
                    }
                };
                let resp = ui.interact(tr, egui::Id::unique(("alb", &m.id)), Sense::click());
                self.media_rects.insert(m.id.clone(), tr);
                match tex {
                    Some(t) => {
                        egui::Image::new(&t).uv(cover_uv(t.size_vec2(), tr.size())).corner_radius(7).paint_at(ui, tr);
                    }
                    None => fx::shimmer(ui, tr, 7.0),
                }
                // not downloaded: tap to download (like single photos)
                let waiting = m.media_path.is_none() && m.has_media && !self.downloads.contains(&m.id) && !(k == 3 && group.len() > 4);
                if waiting {
                    let c = tr.center();
                    ui.painter().circle_filled(c, 18.0, Color32::from_black_alpha(if resp.hovered() { 170 } else { 130 }));
                    paint_icon(ui.painter(), c, icons::DOWNLOAD_SIMPLE, 18.0, Color32::WHITE, true);
                }
                if self.downloads.contains(&m.id) {
                    ui.put(egui::Rect::from_center_size(tr.center(), Vec2::splat(22.0)), egui::Spinner::new());
                }
                if k == 3 && group.len() > 4 {
                    ui.painter().rect_filled(tr, 7.0, Color32::from_black_alpha(140));
                    ui.painter().text(tr.center(), Align2::CENTER_CENTER, format!("+{}", group.len() - 4), bold(28.0), Color32::WHITE);
                }
                if resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    match &m.media_path {
                        Some(_) => actions.push(Action::ViewImage(m.id.clone())),
                        // "+N" tile: download them all; others download just that photo
                        None if m.has_media && k == 3 && group.len() > 4 => {
                            for g in group.iter().skip(3).filter(|g| g.media_path.is_none() && g.has_media) {
                                actions.push(Action::Download(g.id.clone(), false, true));
                            }
                        }
                        None if m.has_media => actions.push(Action::Download(m.id.clone(), false, true)),
                        None => {}
                    }
                }
                if resp.secondary_clicked() {
                    let at = ctx.pointer_latest_pos().unwrap_or(tr.center());
                    self.msg_menu = Some(super::msgops::MsgMenu { id: m.id.clone(), at, opened: Moment::now() });
                }
            }
            let last = group.last().unwrap();
            let footer = fmt_time(last.ts);
            ui.painter().text(r.right_bottom() - Vec2::new(if last.from_me { 28.0 } else { 9.0 }, 4.0), Align2::RIGHT_BOTTOM, footer, FontId::proportional(11.0), MUTED());
        });
    }
}
