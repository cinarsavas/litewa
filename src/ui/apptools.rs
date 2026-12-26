//! App-level tools: app lock (PIN, off by default), global show/hide hotkey, the always-on-top
//! mini chat window, multiple accounts, spell check, privacy / devices / own-photo settings.

use super::*;
use std::sync::atomic::AtomicBool;

// ───────────── app lock ─────────────

pub(super) fn hash_pin(pin: &str) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(b"litewa-app-lock:");
    h.update(pin.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Global hotkey (Ctrl+Alt+W) fired; handled on the next frame.
pub(super) static HOTKEY_HIT: AtomicBool = AtomicBool::new(false);

pub(super) struct Spell {
    en: spellbook::Dictionary,
    tr: Option<spellbook::Dictionary>,
}

impl Spell {
    fn load() -> Option<Spell> {
        let gun = |b: &[u8]| -> Option<String> {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(b), &mut s).ok()?;
            Some(s)
        };
        let en_dic = gun(include_bytes!("../../assets/dict-en.dic.gz"))?;
        let en = spellbook::Dictionary::new(include_str!("../../assets/dict-en.aff"), &en_dic).ok()?;
        let tr = gun(include_bytes!("../../assets/dict-tr.dic.gz")).and_then(|d| spellbook::Dictionary::new(include_str!("../../assets/dict-tr.aff"), &d).ok());
        Some(Spell { en, tr })
    }

    /// A word is fine if either language knows it (Turkish and English get mixed a lot).
    pub fn ok(&self, w: &str) -> bool {
        if w.chars().count() < 2 || w.chars().any(|c| c.is_ascii_digit()) || w.contains('@') || w.contains("://") {
            return true;
        }
        self.en.check(w) || self.tr.as_ref().is_some_and(|t| t.check(w))
    }

    pub fn suggest(&self, w: &str) -> Vec<String> {
        let mut out = vec![];
        if let Some(t) = &self.tr {
            t.suggest(w, &mut out);
        }
        let mut en = vec![];
        self.en.suggest(w, &mut en);
        out.extend(en);
        out.dedup();
        out.truncate(6);
        out
    }
}

/// Spell checker, loaded in the background (the Turkish dictionary takes a moment).
pub(super) fn spell() -> Option<&'static Spell> {
    static S: std::sync::OnceLock<Option<Spell>> = std::sync::OnceLock::new();
    static STARTED: AtomicBool = AtomicBool::new(false);
    if let Some(s) = S.get() {
        return s.as_ref();
    }
    if !STARTED.swap(true, Ordering::Relaxed) {
        std::thread::spawn(|| {
            let _ = S.set(Spell::load());
        });
    }
    None
}

/// Size of emoji in the message box.
const COMPOSER_EMOJI: f32 = 20.0;

/// Layouter for the composer: red squiggles under misspelled words.
pub(super) fn spell_layout(ui: &egui::Ui, text: &str, wrap: f32, enabled: bool) -> Arc<egui::Galley> {
    use egui::text::{LayoutJob, TextFormat};
    let font = msgf(15.5);
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    let normal = TextFormat { font_id: font.clone(), color: TEXT(), ..Default::default() };
    let has_emoji = text.chars().any(|c| (c as u32) >= 0x2190);
    let sp = if enabled { spell() } else { None };
    if sp.is_none() && !has_emoji {
        job.append(text, 0.0, normal);
        return ui.fonts_mut(|f| f.layout_job(job));
    }
    let ok = |w: &str| sp.is_none_or(|sp| sp.ok(w));
    let mut word = String::new();
    let flush = |job: &mut LayoutJob, word: &mut String| {
        if word.is_empty() {
            return;
        }
        let bad = !ok(word);
        let mut f = normal.clone();
        if bad {
            f.underline = Stroke::new(1.5, DANGER());
        }
        job.append(word, 0.0, f);
        word.clear();
    };
    use unicode_segmentation::UnicodeSegmentation;
    for g in text.graphemes(true) {
        if has_emoji && picker::maybe_emoji(g) {
            flush(&mut job, &mut word);
            // room for the colour picture, which paint_composer_emoji draws on top
            picker::append_emoji(ui, &mut job, g, &normal, COMPOSER_EMOJI);
            continue;
        }
        for c in g.chars() {
            if c.is_alphanumeric() || c == '\'' {
                word.push(c);
            } else {
                flush(&mut job, &mut word);
                let mut b = [0u8; 4];
                job.append(c.encode_utf8(&mut b), 0.0, normal.clone());
            }
        }
    }
    flush(&mut job, &mut word);
    ui.fonts_mut(|f| f.layout_job(job))
}

impl App {
    /// Colour emoji over the composer's placeholder glyphs.
    pub(super) fn paint_composer_emoji(&mut self, ui: &egui::Ui, text: &str, galley: &Arc<egui::Galley>, pos: egui::Pos2, clip: egui::Rect) {
        if !text.chars().any(|c| (c as u32) >= 0x2190) {
            return;
        }
        use unicode_segmentation::UnicodeSegmentation;
        let p = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
        let mut at = 0usize;
        let mut emoji = vec![];
        for g in text.graphemes(true) {
            if picker::maybe_emoji(g) {
                emoji.push((at, g.to_string()));
            }
            at += g.chars().count();
        }
        self.paint_emoji(&p, &ui.ctx().clone(), &emoji, galley, pos, COMPOSER_EMOJI);
    }
}

/// The word around char index `at` in `text`: (start char, end char, word).
pub(super) fn word_at(text: &str, at: usize) -> Option<(usize, usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let at = at.min(chars.len());
    let is_w = |c: char| c.is_alphanumeric() || c == '\'';
    let mut s = at;
    while s > 0 && is_w(chars[s - 1]) {
        s -= 1;
    }
    let mut e = at;
    while e < chars.len() && is_w(chars[e]) {
        e += 1;
    }
    (e > s).then(|| (s, e, chars[s..e].iter().collect()))
}

// ───────────── accounts ─────────────

/// "Main" plus every folder under %APPDATA%\LiteWA\accounts.
pub(super) fn accounts() -> Vec<String> {
    let base = dirs::data_dir().unwrap_or_default().join("LiteWA").join("accounts");
    let mut v = vec!["Main".to_string()];
    if let Ok(rd) = std::fs::read_dir(base) {
        let mut more: Vec<String> = rd.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect();
        more.sort();
        v.extend(more);
    }
    v
}

pub(super) fn current_account() -> String {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == "--account").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "Main".into())
}

/// Start another LiteWA window for that account (each account has its own data folder).
pub(super) fn launch_account(name: &str) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    if name != "Main" {
        cmd.arg("--account").arg(name);
    }
    cmd.spawn()?;
    Ok(())
}

impl App {
    /// Full-window lock screen. Returns true while locked (nothing else is drawn).
    pub(super) fn lock_screen(&mut self, ui: &mut egui::Ui) -> bool {
        // auto-lock after being idle
        let ctx = ui.ctx().clone();
        if ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving()) {
            self.last_input = Moment::now();
        }
        if self.app_lock.is_some() && self.lock_minutes > 0 && !self.locked && self.last_input.elapsed() > Duration::from_secs(self.lock_minutes as u64 * 60) {
            self.locked = true;
        }
        if !self.locked || self.app_lock.is_none() {
            return false;
        }
        let r = ui.max_rect();
        ui.painter().rect_filled(r, 0.0, BG());
        paint_wallpaper(&ctx, ui.painter(), r, self.wallpaper);
        let mut unlock = false;
        egui::Area::new(egui::Id::unique("lock")).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(&ctx, |ui| {
            egui::Frame::new().fill(style::popup_fill()).corner_radius(18).stroke(Stroke::new(1.0, LINE())).inner_margin(Margin::same(28)).show(ui, |ui| {
                ui.set_width(300.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(icons::LOCK).font(icof(40.0)).color(ACCENT()));
                    ui.add_space(6.0);
                    ui.label(RichText::new("LiteWA is locked").font(bold(19.0)).color(TEXT()));
                    ui.add_space(12.0);
                    let r = ui.add(egui::TextEdit::singleline(&mut self.lock_input).password(true).hint_text("PIN").desired_width(200.0).align(Align2::CENTER_CENTER).font(FontId::proportional(20.0)));
                    r.request_focus();
                    if !self.lock_error.is_empty() {
                        ui.label(RichText::new(&self.lock_error).color(DANGER()).size(12.5));
                    }
                    ui.add_space(8.0);
                    let enter = ui.input(|i| i.key_pressed(Key::Enter));
                    if ui.add(egui::Button::new(RichText::new("Unlock").color(Color32::WHITE)).fill(ACCENT()).min_size(Vec2::new(200.0, 36.0))).clicked() || enter {
                        unlock = true;
                    }
                });
            });
        });
        if unlock {
            if self.app_lock.as_deref() == Some(hash_pin(self.lock_input.trim()).as_str()) {
                self.locked = false;
                self.lock_error.clear();
                self.last_input = Moment::now();
            } else {
                self.lock_error = "Wrong PIN".into();
            }
            self.lock_input.clear();
        }
        true
    }

    /// Ctrl+Alt+W shows / hides LiteWA from anywhere (Windows).
    pub(super) fn setup_hotkey(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        {
            use global_hotkey::hotkey::{Code, HotKey, Modifiers};
            use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
            if !self.hotkey_on {
                self.hotkey = None;
                return;
            }
            if self.hotkey.is_some() {
                return;
            }
            match GlobalHotKeyManager::new() {
                Ok(m) => {
                    if let Err(e) = m.register(HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyW)) {
                        log::warn!("hotkey: {e}");
                    }
                    let c2 = ctx.clone();
                    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                        if e.state == HotKeyState::Pressed {
                            HOTKEY_HIT.store(true, Ordering::Relaxed);
                            c2.request_repaint();
                        }
                    }));
                    self.hotkey = Some(Box::new(m));
                }
                Err(e) => log::warn!("hotkey manager: {e}"),
            }
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }

    pub(super) fn handle_hotkey(&mut self, ctx: &egui::Context) {
        if !HOTKEY_HIT.swap(false, Ordering::Relaxed) {
            return;
        }
        let focused = ctx.input(|i| i.focused);
        if self.visible && focused {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.visible = false;
        } else {
            self.visible = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.focus_composer = true;
        }
    }

    /// Small always-on-top window with one chat.
    pub(super) fn mini_window(&mut self, ctx: &egui::Context) {
        let Some(chat) = self.mini_chat.clone() else { return };
        let title = self.chats.iter().find(|c| c.jid == chat).map(|c| c.name.clone()).unwrap_or_else(|| chat.clone());
        let vid = egui::ViewportId::from_hash_of("litewa_mini");
        let builder = egui::ViewportBuilder::default()
            .with_title(format!("{title} · LiteWA"))
            .with_inner_size([340.0, 500.0])
            .with_min_inner_size([260.0, 300.0])
            .with_window_level(egui::WindowLevel::AlwaysOnTop);
        let mut close = false;
        ctx.show_viewport_immediate(vid, builder, |ctx, _class| {
            if ctx.input(|i| i.viewport().close_requested()) {
                close = true;
            }
            if self.mini_msgs.as_ref().is_none_or(|(c, t, _)| *c != chat || t.elapsed() > Duration::from_millis(700)) {
                let msgs = db::load_messages(&self.db, &chat, None, 40).unwrap_or_default();
                self.mini_msgs = Some((chat.clone(), Moment::now(), msgs));
            }
            egui::CentralPanel::default().frame(egui::Frame::new().fill(BG()).inner_margin(Margin::same(0))).show(ctx, |ui| {
                egui::Panel::top("mini_hdr").frame(egui::Frame::new().fill(HEADER()).inner_margin(Margin::symmetric(10, 6))).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                        self.paint_avatar(ui, r.center(), 15.0, &chat, &title, chat.ends_with("@g.us"));
                        ui.label(RichText::new(&title).font(bold(14.5)).color(TEXT()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_btn(ui, icons::X, 15.0, "Close mini window", false).clicked() {
                                close = true;
                            }
                        });
                    });
                });
                egui::Panel::bottom("mini_compose").frame(egui::Frame::new().fill(BG()).inner_margin(Margin::same(8))).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(&mut self.mini_text).hint_text("Message").desired_width(ui.available_width() - 44.0));
                        let send = (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) | icon_btn(ui, icons::PAPER_PLANE_RIGHT, 18.0, "Send", true).clicked();
                        if send && !self.mini_text.trim().is_empty() {
                            let text = std::mem::take(&mut self.mini_text).trim().to_string();
                            let _ = self.cmd.send(Cmd::SendText { chat: chat.clone(), text, reply_to: None, mentions: vec![], preview: None });
                            self.mini_msgs = None;
                            r.request_focus();
                        }
                    });
                });
                let msgs = self.mini_msgs.as_ref().map(|m| m.2.clone()).unwrap_or_default();
                egui::ScrollArea::vertical().id_salt("apptools_310").stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                    ui.add_space(6.0);
                    for m in &msgs {
                        let text = if m.text.is_empty() { format!("[{}]", m.kind) } else { m.text.clone() };
                        ui.horizontal(|ui| {
                            if m.from_me {
                                ui.add_space((ui.available_width() * 0.25).max(10.0));
                            }
                            ui.with_layout(if m.from_me { Layout::right_to_left(Align::Min) } else { Layout::left_to_right(Align::Min) }, |ui| {
                                egui::Frame::new().fill(if m.from_me { BUBBLE_OUT() } else { BUBBLE_IN() }).corner_radius(10).inner_margin(Margin::symmetric(9, 5)).outer_margin(Margin::symmetric(8, 2)).show(ui, |ui| {
                                    ui.set_max_width(240.0);
                                    if !m.from_me && chat.ends_with("@g.us") {
                                        ui.label(RichText::new(&m.sender_name).size(11.5).color(ACCENT()));
                                    }
                                    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(TEXT())).wrap());
                                    ui.label(RichText::new(fmt_time(m.ts)).size(10.5).color(MUTED()));
                                });
                            });
                        });
                    }
                });
            });
        });
        if close {
            self.mini_chat = None;
            self.mini_msgs = None;
        }
    }

    // ───────────── settings sections ─────────────

    pub(super) fn settings_privacy(&mut self, ui: &mut egui::Ui) {
        if self.privacy.is_empty() && !self.privacy_requested {
            self.privacy_requested = true;
            let _ = self.cmd.send(Cmd::FetchPrivacy);
        }
        let rows: [(&str, &str, &[(&str, &str)]); 6] = [
            ("Last", "Last seen", &[("All", "Everyone"), ("Contacts", "My contacts"), ("None", "Nobody")]),
            ("Online", "Online", &[("All", "Everyone"), ("MatchLastSeen", "Same as last seen")]),
            ("Profile", "Profile photo", &[("All", "Everyone"), ("Contacts", "My contacts"), ("None", "Nobody")]),
            ("Status", "About", &[("All", "Everyone"), ("Contacts", "My contacts"), ("None", "Nobody")]),
            ("GroupAdd", "Groups", &[("All", "Everyone"), ("Contacts", "My contacts")]),
            ("ReadReceipts", "Read receipts", &[("All", "On"), ("None", "Off")]),
        ];
        if self.privacy.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Loading your privacy settings…").color(MUTED()));
            });
            return;
        }
        fn nice(v: &str) -> String {
            match v {
            "All" => "Everyone",
            "Contacts" => "My contacts",
            "None" => "Nobody",
            "ContactBlacklist" => "My contacts except…",
            "MatchLastSeen" => "Same as last seen",
            "Known" => "Known contacts",
            "Off" => "Off",
            other => other,
        }
        .to_string()
        }
        for (cat, label, values) in rows {
            let cur = self.privacy.iter().find(|(c, _)| c == cat).map(|(_, v)| v.clone()).unwrap_or_default();
            let cur_label = values.iter().find(|(v, _)| *v == cur).map(|(_, l)| *l).map(str::to_string).unwrap_or_else(|| nice(&cur));
            // the whole row is one button: label on the left, current value in a bordered pill
            let (row, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
            let p = ui.painter();
            if resp.hovered() {
                p.rect_filled(row, 8.0, SELECTED().gamma_multiply(0.6));
            }
            p.text(egui::pos2(row.left() + 6.0, row.center().y), Align2::LEFT_CENTER, label, FontId::proportional(14.5), TEXT());
            let g = p.layout_no_wrap(cur_label.clone(), FontId::proportional(13.5), TEXT());
            let pill = egui::Rect::from_min_max(egui::pos2(row.right() - g.size().x - 40.0, row.center().y - 13.0), egui::pos2(row.right() - 4.0, row.center().y + 13.0));
            p.rect_filled(pill, 13.0, CARD());
            p.rect_stroke(pill, 13.0, Stroke::new(1.0, if resp.hovered() { ACCENT() } else { LINE() }), egui::StrokeKind::Inside);
            p.galley(egui::pos2(pill.left() + 12.0, pill.center().y - g.size().y / 2.0), g, TEXT());
            paint_icon(p, egui::pos2(pill.right() - 14.0, pill.center().y), icons::CARET_DOWN, 12.0, MUTED(), false);
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            egui::Popup::menu(&resp).show(|ui| {
                for (v, l) in values {
                    if menu_item(ui, if cur == *v { icons::CHECK_CIRCLE } else { icons::CIRCLE }, l, false) {
                        let _ = self.cmd.send(Cmd::SetPrivacy { category: cat.into(), value: (*v).into() });
                        ui.close();
                    }
                }
            });
        }
        ui.add_space(4.0);
        let n = self.blocked.len();
        ui.label(RichText::new(format!("Blocked contacts: {n}")).color(MUTED()));
        if n > 0 {
            let list: Vec<String> = self.blocked.iter().cloned().collect();
            for j in list {
                ui.horizontal(|ui| {
                    let name = db::contact_name(&self.db, &j).unwrap_or_else(|| format!("+{}", j.split('@').next().unwrap_or("")));
                    ui.label(RichText::new(name).color(TEXT()));
                    if ui.small_button("Unblock").clicked() {
                        let _ = self.cmd.send(Cmd::Block { jid: j.clone(), on: false });
                    }
                });
            }
        }
    }

    pub(super) fn settings_devices(&mut self, ui: &mut egui::Ui) {
        // (asking Windows for them takes up to half a second)
        let (mics, speakers, cams) = self
            .devices
            .get(ui.ctx(), || {
                let (mics, speakers) = crate::audio::list_devices();
                (mics, speakers, crate::video::list_cameras())
            })
            .cloned()
            .unwrap_or_default();
        let pick = |ui: &mut egui::Ui, label: &str, key: &str, list: &[String], cur: String| -> Option<String> {
            let mut out = None;
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.label(RichText::new(label).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let shown = if cur.is_empty() { "System default".to_string() } else { cur.clone() };
                    egui::ComboBox::from_id_salt(key).width(190.0).selected_text(shown).show_ui(ui, |ui| {
                        if ui.selectable_label(cur.is_empty(), "System default").clicked() {
                            out = Some(String::new());
                        }
                        for d in list {
                            if ui.selectable_label(*d == cur, d).clicked() {
                                out = Some(d.clone());
                            }
                        }
                    });
                });
            });
            out
        };
        let cur_mic = crate::audio::MIC.lock().clone();
        if let Some(v) = pick(ui, "Microphone", "dev_mic", &mics, cur_mic) {
            *crate::audio::MIC.lock() = v.clone();
            let _ = db::kv_set(&self.db, "dev_mic", &v);
        }
        let cur_spk = crate::audio::SPEAKER.lock().clone();
        if let Some(v) = pick(ui, "Speaker", "dev_spk", &speakers, cur_spk) {
            *crate::audio::SPEAKER.lock() = v.clone();
            let _ = db::kv_set(&self.db, "dev_spk", &v);
        }
        let ci = crate::video::CAMERA.load(Ordering::Relaxed) as usize;
        let cur_cam = cams.get(ci).cloned().unwrap_or_default();
        if let Some(v) = pick(ui, "Camera", "dev_cam", &cams, if ci == 0 { String::new() } else { cur_cam }) {
            let idx = cams.iter().position(|c| *c == v).unwrap_or(0);
            crate::video::CAMERA.store(idx as u32, Ordering::Relaxed);
            let _ = db::kv_set(&self.db, "dev_cam", &idx.to_string());
        }
        let mut echo = crate::audio::ECHO_CANCELLATION.load(Ordering::Relaxed);
        if switch(ui, &mut echo, "Cancel echo from your speakers in calls") {
            crate::audio::ECHO_CANCELLATION.store(echo, Ordering::Relaxed);
            let _ = db::kv_set(&self.db, "echo_cancellation", if echo { "1" } else { "0" });
        }
        let mut ns = crate::audio::NOISE_SUPPRESSION.load(Ordering::Relaxed);
        if switch(ui, &mut ns, "Remove background noise in calls") {
            crate::audio::NOISE_SUPPRESSION.store(ns, Ordering::Relaxed);
            let _ = db::kv_set(&self.db, "noise_suppression", if ns { "1" } else { "0" });
        }
        if ui.small_button("Refresh device list").clicked() {
            self.devices = Default::default();
        }
    }

    pub(super) fn settings_security(&mut self, ui: &mut egui::Ui) {
        let mut on = self.app_lock.is_some();
        if switch(ui, &mut on, "App lock (ask for a PIN to open LiteWA)") {
            if on {
                self.pin_setup = Some((String::new(), String::new()));
            } else {
                self.app_lock = None;
                let _ = db::kv_set(&self.db, "app_lock", "");
            }
        }
        if let Some((a, b)) = &mut self.pin_setup {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(a).password(true).hint_text("New PIN").desired_width(110.0));
                ui.add(egui::TextEdit::singleline(b).password(true).hint_text("Repeat").desired_width(110.0));
            });
            let ok = a.trim().len() >= 4 && a == b;
            let mut done = None;
            ui.horizontal(|ui| {
                if ui.add_enabled(ok, egui::Button::new("Set PIN")).clicked() {
                    done = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    done = Some(false);
                }
                if !ok {
                    ui.label(RichText::new("at least 4 digits, both the same").size(12.0).color(MUTED()));
                }
            });
            if let Some(set) = done {
                if set {
                    let h = hash_pin(a.trim());
                    let _ = db::kv_set(&self.db, "app_lock", &h);
                    self.app_lock = Some(h);
                    self.toast("App lock on".into());
                }
                self.pin_setup = None;
            }
        }
        if self.app_lock.is_some() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Lock after").color(TEXT()));
                let opts = [(0u32, "Never (only at start)"), (1, "1 minute"), (5, "5 minutes"), (15, "15 minutes"), (60, "1 hour")];
                let cur = opts.iter().find(|o| o.0 == self.lock_minutes).map(|o| o.1).unwrap_or("Never");
                egui::ComboBox::from_id_salt("lock_after").selected_text(cur).show_ui(ui, |ui| {
                    for (m, l) in opts {
                        if ui.selectable_label(self.lock_minutes == m, l).clicked() {
                            self.lock_minutes = m;
                            let _ = db::kv_set(&self.db, "lock_minutes", &m.to_string());
                        }
                    }
                });
            });
        }
        if switch(ui, &mut self.hotkey_on, "Ctrl+Alt+W shows / hides LiteWA from anywhere") {
            let _ = db::kv_set(&self.db, "hotkey", if self.hotkey_on { "1" } else { "0" });
            let ctx = ui.ctx().clone();
            self.setup_hotkey(&ctx);
        }
        if switch(ui, &mut self.spellcheck, "Spell check while typing (Turkish + English)") {
            let _ = db::kv_set(&self.db, "spellcheck", if self.spellcheck { "1" } else { "0" });
        }
    }

    pub(super) fn settings_accounts(&mut self, ui: &mut egui::Ui) {
        let cur = current_account();
        ui.label(RichText::new("Each account opens in its own window with its own data.").size(12.5).color(MUTED()));
        for a in accounts() {
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                ui.label(RichText::new(icons::USER_CIRCLE).font(ico(18.0)).color(MUTED()));
                ui.label(RichText::new(&a).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if a == cur {
                        ui.label(RichText::new("this window").size(12.0).color(ACCENT()));
                    } else if ui.small_button("Open").clicked()
                        && let Err(e) = launch_account(&a)
                    {
                        self.toast(format!("Couldn't open: {e}"));
                    }
                });
            });
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_account).hint_text("New account name").desired_width(170.0));
            let name: String = self.new_account.trim().chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
            if ui.add_enabled(!name.is_empty() && name != "Main", egui::Button::new("Add & open")).clicked() {
                let dir = dirs::data_dir().unwrap_or_default().join("LiteWA").join("accounts").join(&name);
                let _ = std::fs::create_dir_all(&dir);
                match launch_account(&name) {
                    Ok(()) => self.toast(format!("Opening {name}: link it with your other phone")),
                    Err(e) => self.toast(format!("Couldn't open: {e}")),
                }
                self.new_account.clear();
            }
        });
    }

    /// Right-click a red-underlined word in the composer → suggestions.
    pub(super) fn spell_menu(&mut self, resp: &egui::Response, galley: &Arc<egui::Galley>, galley_pos: egui::Pos2) {
        if !self.spellcheck {
            return;
        }
        if resp.secondary_clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let at = galley.cursor_from_pos(p - galley_pos).index.0;
            self.spell_word = word_at(&self.composer, at).filter(|(_, _, w)| spell().is_some_and(|s| !s.ok(w)));
        }
        let Some((s, e, w)) = self.spell_word.clone() else { return };
        let mut pick: Option<String> = None;
        let mut close = false;
        egui::Popup::context_menu(resp).show(|ui| {
            let sugg = spell().map(|sp| sp.suggest(&w)).unwrap_or_default();
            if sugg.is_empty() {
                ui.label(RichText::new("No suggestions").color(MUTED()));
            }
            for g in sugg {
                if menu_item(ui, icons::TEXT_AA, &g, false) {
                    pick = Some(g);
                    ui.close();
                }
            }
            menu_sep(ui);
            if menu_item(ui, icons::X, "Ignore", false) {
                close = true;
                ui.close();
            }
        });
        if let Some(g) = pick {
            let chars: Vec<char> = self.composer.chars().collect();
            if e <= chars.len() {
                self.composer = chars[..s].iter().collect::<String>() + &g + &chars[e..].iter().collect::<String>();
            }
            self.spell_word = None;
        }
        if close {
            self.spell_word = None;
        }
    }

    pub(super) fn change_my_photo(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("Images", &["jpg", "jpeg", "png", "webp"]).pick_file() {
            let _ = self.cmd.send(Cmd::SetMyPhoto(Some(p)));
            self.toast("Updating your photo…".into());
        }
    }
}

impl App {
    /// List of sounds with a play button each, the picked one ticked, and "your own" at the end.
    pub(super) fn sound_list(&mut self, ui: &mut egui::Ui, ring: bool) {
        use crate::sound;
        let (names, atom, key, file_key): (&[&str], &std::sync::atomic::AtomicU8, &str, &str) = if ring {
            (&sound::RINGTONES, &sound::RINGTONE, "ringtone", "ring_file")
        } else {
            (&sound::MESSAGE_SOUNDS, &sound::MESSAGE_SOUND, "msg_sound", "msg_sound_file")
        };
        let cur = atom.load(Ordering::Relaxed);
        let custom = db::kv_get(&self.db, file_key).filter(|p| !p.is_empty());
        let play = |i: u8| if ring { sound::preview_ring(i) } else { sound::preview_message(i) };
        let mut pick: Option<u8> = None;
        // two columns of rows
        let w = ((ui.available_width() - 8.0) / 2.0).max(120.0);
        let rows: Vec<(u8, String)> = names.iter().enumerate().map(|(i, n)| (i as u8, n.to_string())).chain(custom.iter().map(|p| {
            let n = std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            (sound::CUSTOM, n.split_once('-').map(|x| x.1.to_string()).unwrap_or(n))
        })).collect();
        for pair in rows.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (i, name) in pair {
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 38.0), Sense::click());
                    let sel = *i == cur;
                    let hov = resp.hovered();
                    let p = ui.painter();
                    if sel || hov {
                        p.rect_filled(r, 10.0, if sel { ACCENT().gamma_multiply(0.16) } else { SELECTED().gamma_multiply(0.6) });
                    }
                    if sel {
                        p.rect_stroke(r, 10.0, Stroke::new(1.0, ACCENT().gamma_multiply(0.6)), egui::StrokeKind::Inside);
                    }
                    // play button
                    let pc = egui::pos2(r.left() + 20.0, r.center().y);
                    let pr = egui::Rect::from_center_size(pc, Vec2::splat(26.0));
                    let presp = ui.interact(pr, egui::Id::unique(("snd_play", ring, *i)), Sense::click());
                    let p = ui.painter();
                    p.circle_filled(pc, 13.0, if presp.hovered() { ACCENT() } else { SELECTED() });
                    paint_icon(p, pc + Vec2::new(1.0, 0.0), icons::PLAY, 12.0, if presp.hovered() { Color32::WHITE } else { TEXT() }, true);
                    let label = if *i == sound::CUSTOM { format!("{name}  (yours)") } else { name.clone() };
                    p.text(egui::pos2(r.left() + 42.0, r.center().y), Align2::LEFT_CENTER, label, FontId::proportional(14.0), TEXT());
                    if sel {
                        paint_icon(p, egui::pos2(r.right() - 16.0, r.center().y), icons::CHECK, 15.0, ACCENT(), false);
                    }
                    if presp.clicked() {
                        play(*i);
                    } else if resp.clicked() {
                        pick = Some(*i);
                    }
                }
            });
            ui.add_space(4.0);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let exts = ["mp3", "wav", "ogg", "flac", "m4a", "opus"];
            if ui.button(format!("{}  {}", icons::FOLDER_OPEN, if custom.is_some() { "Replace your sound…" } else { "Use your own sound…" })).clicked()
                && let Some(f) = rfd::FileDialog::new().add_filter("Audio", &exts).pick_file()
            {
                let dir = crate::DATA_DIR.get().cloned().unwrap_or_default().join("sounds");
                let _ = std::fs::create_dir_all(&dir);
                let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "sound".into());
                let dst = dir.join(format!("{}-{name}", if ring { "ring" } else { "msg" }));
                match std::fs::copy(&f, &dst).map_err(anyhow::Error::from).and_then(|_| sound::set_custom(ring, Some(&dst))) {
                    Ok(()) => {
                        let _ = db::kv_set(&self.db, file_key, &dst.to_string_lossy());
                        pick = Some(sound::CUSTOM);
                    }
                    Err(e) => self.toast(format!("Couldn't use that file: {e}")),
                }
            }
            if custom.is_some() && ui.button(format!("{}  Remove yours", icons::TRASH)).clicked() {
                let _ = db::kv_set(&self.db, file_key, "");
                let _ = sound::set_custom(ring, None);
                if cur == sound::CUSTOM {
                    pick = Some(0);
                }
            }
            ui.label(RichText::new(if ring { "up to 30 s" } else { "up to 4 s" }).size(12.0).color(MUTED()));
        });
        if let Some(i) = pick {
            atom.store(i, Ordering::Relaxed);
            let _ = db::kv_set(&self.db, key, &i.to_string());
            play(i);
        }
    }
}

/// Decode the imported sounds at startup (off the UI thread).
pub(super) fn load_custom_sounds(msg: Option<String>, ring: Option<String>) {
    std::thread::spawn(move || {
        if let Some(p) = msg.filter(|p| !p.is_empty()) {
            let _ = crate::sound::set_custom(false, Some(std::path::Path::new(&p)));
        }
        if let Some(p) = ring.filter(|p| !p.is_empty()) {
            let _ = crate::sound::set_custom(true, Some(std::path::Path::new(&p)));
        }
    });
}

impl App {
    /// Settings → Performance: everything that trades looks for smoothness, in one place.
    pub(super) fn performance_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Turn things off here if LiteWA feels slow on your PC.").size(12.5).color(MUTED()));
        super::panels::row(ui, "Animations", |ui| {
            let cur = match self.anim { AnimLevel::Full => 0, AnimLevel::Reduced => 1, AnimLevel::Off => 2 };
            if let Some(v) = segmented(ui, "anim", &["Full", "Reduced", "Off"], cur) {
                self.anim = [AnimLevel::Full, AnimLevel::Reduced, AnimLevel::Off][v];
                let _ = db::kv_set(&self.db, "anim", &self.anim.as_u8().to_string());
            }
        });
        let flag = |ui: &mut egui::Ui, db: &Connection, on: &mut bool, key: &str, label: &str| -> bool {
            let c = switch(ui, on, label);
            if c {
                let _ = db::kv_set(db, key, if *on { "1" } else { "0" });
            }
            c
        };
        flag(ui, &self.db, &mut self.smooth_scroll, "smooth_scroll", "Smooth scrolling");
        if flag(ui, &self.db, &mut self.autoplay, "autoplay", "Play animated stickers and GIFs") {
            self.anims.clear();
            self.gif_players.clear();
        }
        flag(ui, &self.db, &mut self.bg_pause, "bg_pause", "Pause animations while LiteWA is minimised");
        let mut glass = style::REAL_GLASS.load(Ordering::Relaxed);
        if flag(ui, &self.db, &mut glass, "real_glass", "Real glass in Liquid Glass (uses the graphics card)") {
            style::REAL_GLASS.store(glass, Ordering::Relaxed);
        }
        let mut sh = style::shadows();
        if flag(ui, &self.db, &mut sh, "shadows", "Shadows") {
            style::SHADOWS.store(sh, Ordering::Relaxed);
            apply_visuals(ui.ctx());
        }
        flag(ui, &self.db, &mut self.link_previews_on, "link_previews", "Link previews (fetches the page)");
    }
}

#[cfg(test)]
mod spell_tests {
    #[test]
    fn turkish_words() {
        let s = super::Spell::load().unwrap();
        eprintln!("tr loaded: {}", s.tr.is_some());
        assert!(s.tr.is_some(), "Turkish dictionary must load");
        for w in ["maçım", "şu", "Keşke", "İyi", "Iğdır", "Çıktı", "Gizmo", "kanka", "olcak", "maçm"] {
            eprintln!("{w}: en={} tr={}", s.en.check(w), s.tr.as_ref().map(|t| t.check(w)).unwrap_or(false));
        }
    }
}
