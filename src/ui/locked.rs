//! Locked chats (like WhatsApp): kept out of the chat list and search, behind a "Locked chats"
//! row that asks for your chat-lock PIN; notifications don't say who wrote.

use super::*;

pub(crate) struct LockPrompt {
    pub input: String,
    /// creating the PIN (asked twice)
    pub setting: Option<String>,
    /// lock this chat once the PIN exists
    pub then_lock: Option<String>,
    pub error: bool,
}

impl App {
    pub(super) fn load_locked(db: &Connection) -> HashSet<String> {
        db::kv_get(db, "locked_chats").map(|s| s.split('\n').filter(|x| !x.is_empty()).map(String::from).collect()).unwrap_or_default()
    }

    fn save_locked(&self) {
        let v: Vec<&str> = self.locked_chats.iter().map(String::as_str).collect();
        let _ = db::kv_set(&self.db, "locked_chats", &v.join("\n"));
    }

    pub(super) fn toggle_lock(&mut self, jid: &str) {
        if self.locked_chats.remove(jid) {
            self.save_locked();
            self.toast("Chat unlocked".into());
            return;
        }
        if db::kv_get(&self.db, "chat_lock_pin").is_none_or(|p| p.is_empty()) {
            self.lock_prompt = Some(LockPrompt { input: String::new(), setting: Some(String::new()), then_lock: Some(jid.to_string()), error: false });
            return;
        }
        self.lock_now(jid);
    }

    fn lock_now(&mut self, jid: &str) {
        self.locked_chats.insert(jid.to_string());
        self.save_locked();
        if !self.show_locked && self.open.as_deref() == Some(jid) {
            self.open = None;
            *self.shared.open_chat.lock() = None;
        }
        self.toast("Chat locked. Find it under Locked chats at the top of the list.".into());
    }

    /// "Locked chats" row clicked.
    pub(super) fn open_locked(&mut self) {
        if self.show_locked {
            self.leave_locked();
        } else if db::kv_get(&self.db, "chat_lock_pin").is_none_or(|p| p.is_empty()) {
            self.show_locked = true;
        } else {
            self.lock_prompt = Some(LockPrompt { input: String::new(), setting: None, then_lock: None, error: false });
        }
    }

    pub(super) fn leave_locked(&mut self) {
        self.show_locked = false;
        // a locked chat doesn't stay on screen once you leave
        if self.open.as_ref().is_some_and(|o| self.locked_chats.contains(o)) {
            self.open = None;
            *self.shared.open_chat.lock() = None;
        }
    }

    pub(super) fn lock_prompt_ui(&mut self, ctx: &egui::Context) {
        let Some(mut lp) = self.lock_prompt.take() else { return };
        let mut keep = true;
        let mut done: Option<String> = None;
        let title = match &lp.setting {
            Some(first) if first.is_empty() => "Create a chat lock PIN",
            Some(_) => "Type the PIN again",
            None => "Locked chats",
        };
        super::features::modal(ctx, "lock_prompt", 320.0, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(4.0);
                paint_icon(ui.painter(), ui.cursor().min + Vec2::new(ui.available_width() / 2.0, 16.0), icons::LOCK, 28.0, ACCENT(), true);
                ui.add_space(36.0);
                ui.label(RichText::new(title).font(bold(17.0)).color(TEXT()));
                ui.label(RichText::new(if lp.setting.is_some() { "4 or more digits. You'll need it to see locked chats." } else { "Enter your chat lock PIN" }).size(12.5).color(MUTED()));
                ui.add_space(8.0);
                let r = ui.add(egui::TextEdit::singleline(&mut lp.input).password(true).desired_width(160.0).font(FontId::proportional(20.0)));
                r.request_focus();
                lp.input.retain(|c| c.is_ascii_digit());
                if lp.error {
                    ui.label(RichText::new(if lp.setting.is_some() { "The PINs don't match" } else { "Wrong PIN" }).size(12.5).color(DANGER()));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 150.0).max(0.0) / 2.0);
                    if ui.button("Cancel").clicked() {
                        keep = false;
                    }
                    let ok = ui.add_enabled(lp.input.len() >= 4, egui::Button::new("OK")).clicked() || (ui.input(|i| i.key_pressed(Key::Enter)) && lp.input.len() >= 4);
                    if ok {
                        done = Some(std::mem::take(&mut lp.input));
                    }
                });
            });
        });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            keep = false;
        }
        if let Some(pin) = done {
            match lp.setting.clone() {
                Some(first) if first.is_empty() => {
                    lp.setting = Some(pin);
                    lp.error = false;
                }
                Some(first) => {
                    if first == pin {
                        let _ = db::kv_set(&self.db, "chat_lock_pin", &apptools::hash_pin(&pin));
                        if let Some(j) = lp.then_lock.take() {
                            self.lock_now(&j);
                        }
                        keep = false;
                    } else {
                        lp.setting = Some(String::new());
                        lp.error = true;
                    }
                }
                None => {
                    if db::kv_get(&self.db, "chat_lock_pin").as_deref() == Some(apptools::hash_pin(&pin).as_str()) {
                        self.show_locked = true;
                        keep = false;
                    } else {
                        lp.error = true;
                    }
                }
            }
        }
        if keep {
            self.lock_prompt = Some(lp);
        }
    }
}
