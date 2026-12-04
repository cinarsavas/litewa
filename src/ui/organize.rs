//! Chat folders, scheduled messages, reminders, quick replies, per-chat bubble colours and
//! compact mode.

use super::features::modal;
use super::*;
use crate::db_extra as dx;

/// Bubble colours you can give a chat (your own bubbles in that chat).
pub(crate) const CHAT_COLORS: [(&str, Color32); 8] = [
    ("Teal", Color32::from_rgb(0x00, 0x80, 0x69)),
    ("Blue", Color32::from_rgb(0x1f, 0x6f, 0xd1)),
    ("Purple", Color32::from_rgb(0x7a, 0x4c, 0xd9)),
    ("Pink", Color32::from_rgb(0xc8, 0x3f, 0x8c)),
    ("Red", Color32::from_rgb(0xc9, 0x3c, 0x3c)),
    ("Orange", Color32::from_rgb(0xd9, 0x7a, 0x1c)),
    ("Olive", Color32::from_rgb(0x6f, 0x8a, 0x2a)),
    ("Graphite", Color32::from_rgb(0x55, 0x5f, 0x6b)),
];

thread_local! {
    /// Your bubble colour in the chat being drawn (None = the style's).
    static CHAT_OUT: std::cell::Cell<Option<Color32>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn chat_out_color() -> Option<Color32> {
    CHAT_OUT.with(|c| c.get())
}

pub(crate) struct Organize {
    pub folders: Vec<String>,
    pub chat_folders: HashMap<String, Vec<String>>,
    pub quick: Vec<(String, String)>,
    pub new_folder: Option<String>,
    pub rename: Option<(String, String)>,
    pub schedule: Option<(String, String, String, u8)>, // chat, text, "HH:MM", day (0 today, 1 tomorrow)
    pub scheduled_open: bool,
    pub remind: Option<(String, String, String)>, // chat, msg id, text
    pub due: Vec<(String, String, String)>,
    pub last_tick: Instant,
    pub qr_key: String,
    pub qr_text: String,
}

impl Organize {
    pub fn load(db: &Connection) -> Organize {
        Organize {
            folders: dx::folders(db),
            chat_folders: dx::chat_folders(db),
            quick: dx::quick_replies(db),
            new_folder: None,
            rename: None,
            schedule: None,
            scheduled_open: false,
            remind: None,
            due: vec![],
            last_tick: Instant::now(),
            qr_key: String::new(),
            qr_text: String::new(),
        }
    }
}

fn at_today(hm: &str, day: u8) -> Option<i64> {
    let (h, m) = hm.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    let date = Local::now().date_naive() + chrono::Days::new(day as u64);
    let t = date.and_hms_opt(h, m, 0)?;
    Local.from_local_datetime(&t).single().map(|d| d.timestamp())
}

fn when(t: i64) -> String {
    Local
        .timestamp_opt(t, 0)
        .single()
        .map(|d| if d.date_naive() == Local::now().date_naive() { d.format("today %H:%M").to_string() } else { d.format("%a %d %b %H:%M").to_string() })
        .unwrap_or_default()
}

impl App {
    /// Once a second: send scheduled messages that are due, fire reminders.
    pub(super) fn organize_tick(&mut self, ctx: &egui::Context) {
        if self.org.last_tick.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.org.last_tick = Instant::now();
        let t = now();
        for (id, chat, text, at) in dx::scheduled(&self.db, None) {
            if at <= t {
                dx::unschedule(&self.db, id);
                let _ = self.cmd.send(Cmd::SendText { chat, text, reply_to: None, mentions: vec![], preview: None });
            }
        }
        let due = dx::take_due_reminders(&self.db, t);
        if !due.is_empty() {
            if self.settings.sound {
                crate::sound::message();
            }
            for (chat, _, text) in &due {
                let name = self.chats.iter().find(|c| c.jid == *chat).map(|c| c.name.clone()).unwrap_or_default();
                let body = text.chars().take(120).collect::<String>();
                std::thread::spawn(move || {
                    let _ = notify_rust::Notification::new().summary(&format!("Reminder · {name}")).body(&body).appname("LiteWA").show();
                });
            }
            self.org.due.extend(due);
        }
        // keep ticking (once a second) only while something is waiting
        let waiting: i64 = self.db.query_row("SELECT (SELECT COUNT(*) FROM scheduled) + (SELECT COUNT(*) FROM reminders)", [], |r| r.get(0)).unwrap_or(0);
        ctx.request_repaint_after(Duration::from_secs(if waiting > 0 { 1 } else { 60 }));
    }

    /// Folder chips after All / Unread / Groups. Filter ids 10.. are folders.
    pub(super) fn folder_chips(&mut self, ui: &mut egui::Ui) {
        let folders = self.org.folders.clone();
        for (i, f) in folders.iter().enumerate() {
            let id = 10 + i as u8;
            let r = chip(ui, f, self.chat_filter == id && !self.show_archived);
            if r.clicked() {
                self.chat_filter = id;
                self.show_archived = false;
            }
            r.context_menu(|ui| {
                ui.set_min_width(180.0);
                if menu_item(ui, icons::PENCIL_SIMPLE, "Rename", false) {
                    self.org.rename = Some((f.clone(), f.clone()));
                    ui.close();
                }
                if menu_item(ui, icons::TRASH, "Delete folder", true) {
                    dx::delete_folder(&self.db, f);
                    self.org = Organize::load(&self.db);
                    self.chat_filter = 0;
                    ui.close();
                }
            });
        }
        if chip(ui, "+", false).on_hover_text("New folder").clicked() {
            self.org.new_folder = Some(String::new());
        }
    }

    pub(super) fn in_filter(&self, jid: &str, filter: u8) -> Option<bool> {
        let i = filter.checked_sub(10)? as usize;
        let f = self.org.folders.get(i)?;
        Some(self.org.chat_folders.get(jid).is_some_and(|v| v.contains(f)))
    }

    /// Chat menu entries: folders + bubble colour.
    pub(super) fn organize_chat_menu(&mut self, ui: &mut egui::Ui, jid: &str) {
        ui.menu_button(format!("{}  Folders", icons::FOLDER), |ui| {
            ui.set_min_width(180.0);
            let mine = self.org.chat_folders.get(jid).cloned().unwrap_or_default();
            for f in self.org.folders.clone() {
                let on = mine.contains(&f);
                if menu_item(ui, if on { icons::CHECK_SQUARE } else { icons::SQUARE }, &f, false) {
                    dx::set_chat_folder(&self.db, jid, &f, !on);
                    self.org.chat_folders = dx::chat_folders(&self.db);
                }
            }
            menu_sep(ui);
            if menu_item(ui, icons::PLUS, "New folder…", false) {
                self.org.new_folder = Some(String::new());
                self.pending_folder_chat = Some(jid.to_string());
                ui.close();
            }
        });
        ui.menu_button(format!("{}  Bubble colour", icons::PALETTE), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(190.0);
                let cur = db::kv_get(&self.db, &format!("chatcol:{jid}"));
                for (name, col) in CHAT_COLORS {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
                    ui.painter().circle_filled(r.center(), 11.0, col);
                    if cur.as_deref() == Some(name) {
                        ui.painter().circle_stroke(r.center(), 13.5, Stroke::new(2.0, TEXT()));
                    }
                    if resp.on_hover_text(name).clicked() {
                        let _ = db::kv_set(&self.db, &format!("chatcol:{jid}"), name);
                        self.chat_col = None;
                        ui.close();
                    }
                }
            });
            if ui.button("Use the style's colour").clicked() {
                let _ = db::kv_set(&self.db, &format!("chatcol:{jid}"), "");
                self.chat_col = None;
                ui.close();
            }
        });
    }

    /// Set the open chat's bubble colour for this frame.
    pub(super) fn apply_chat_color(&mut self, chat: &str) {
        if self.chat_col.as_ref().is_none_or(|(c, _)| c != chat) {
            let name = db::kv_get(&self.db, &format!("chatcol:{chat}")).unwrap_or_default();
            let col = CHAT_COLORS.iter().find(|(n, _)| *n == name).map(|(_, c)| *c);
            self.chat_col = Some((chat.to_string(), col));
        }
        let base = self.chat_col.as_ref().and_then(|(_, c)| *c).map(|c| if light() { c.lerp_to_gamma(Color32::WHITE, 0.72) } else { c.lerp_to_gamma(Color32::BLACK, 0.3) });
        CHAT_OUT.with(|c| c.set(base));
    }

    pub(super) fn clear_chat_color(&self) {
        CHAT_OUT.with(|c| c.set(None));
    }

    /// Composer: "/shortcut" suggestions. Returns the expansion if one was picked.
    pub(super) fn quick_reply_popup(&mut self, ui: &mut egui::Ui, anchor: egui::Rect) -> Option<String> {
        let t = self.composer.trim_start();
        if !t.starts_with('/') || t.contains(' ') || self.org.quick.is_empty() {
            return None;
        }
        let q = t.to_lowercase();
        let hits: Vec<(String, String)> = self.org.quick.iter().filter(|(k, _)| k.to_lowercase().starts_with(&q)).cloned().collect();
        if hits.is_empty() {
            return None;
        }
        let mut out = None;
        let tab = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
        if tab {
            out = Some(hits[0].1.clone());
        }
        egui::Area::new(egui::Id::unique("quick_replies")).order(egui::Order::Foreground).fixed_pos(anchor.left_top() - Vec2::new(0.0, 8.0 + 40.0 * hits.len().min(6) as f32)).show(ui.ctx(), |ui| {
            super::style::card_frame(ui.global_style().visuals.window_fill).inner_margin(Margin::same(6)).show(ui, |ui| {
                ui.set_width(anchor.width().min(420.0));
                for (k, v) in hits.iter().take(6) {
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 8.0, SELECTED());
                    }
                    ui.painter().text(r.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, k, bold(13.5), ACCENT());
                    let g = one_line_font(ui.painter(), v, r.width() - 120.0, FontId::proportional(13.5), TEXT());
                    ui.painter().galley(egui::pos2(r.left() + 100.0, r.center().y - g.size().y / 2.0), g, TEXT());
                    if resp.clicked() {
                        out = Some(v.clone());
                    }
                }
                ui.label(RichText::new("Tab to insert the first one").size(11.5).color(MUTED()));
            });
        });
        out
    }

    /// The exact "/shortcut" typed → its text (Enter expands instead of sending).
    pub(super) fn quick_reply_exact(&self) -> Option<String> {
        let t = self.composer.trim();
        self.org.quick.iter().find(|(k, _)| k.eq_ignore_ascii_case(t)).map(|(_, v)| v.clone())
    }

    /// Small bar above the composer: "2 scheduled" → list with cancel.
    pub(super) fn scheduled_bar(&mut self, ui: &mut egui::Ui, chat: &str) {
        let list = dx::scheduled(&self.db, Some(chat));
        if list.is_empty() {
            return;
        }
        let label = format!("{}  {} scheduled · next {}", icons::CLOCK, list.len(), when(list[0].3));
        let r = ui.add(egui::Button::new(RichText::new(label).size(12.5).color(MUTED())).frame(false));
        if r.clicked() {
            self.org.scheduled_open = !self.org.scheduled_open;
        }
        if self.org.scheduled_open {
            for (id, _, text, at) in list {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(when(at)).size(12.5).color(ACCENT()));
                    let g = text.chars().take(60).collect::<String>();
                    ui.label(RichText::new(g).size(12.5).color(TEXT()));
                    if ui.small_button("Cancel").clicked() {
                        dx::unschedule(&self.db, id);
                    }
                    if ui.small_button("Send now").clicked() {
                        dx::unschedule(&self.db, id);
                        let _ = self.cmd.send(Cmd::SendText { chat: chat.to_string(), text: text.clone(), reply_to: None, mentions: vec![], preview: None });
                    }
                });
            }
        }
    }

    /// Dialogs: new / rename folder, schedule message, remind me, due reminders.
    pub(super) fn organize_dialogs(&mut self, ctx: &egui::Context) {
        // new folder
        if let Some(mut name) = self.org.new_folder.take() {
            let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
            let mut ok = false;
            modal(ctx, "new_folder", 320.0, |ui| {
                ui.label(RichText::new("New folder").font(bold(17.0)).color(TEXT()));
                ui.label(RichText::new("Like Work, Family or School. Add chats from their right-click menu.").size(12.5).color(MUTED()));
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text("Folder name").desired_width(f32::INFINITY));
                r.request_focus();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ok = ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Create")).clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !name.trim().is_empty());
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if ok {
                let n = name.trim().to_string();
                dx::add_folder(&self.db, &n);
                if let Some(c) = self.pending_folder_chat.take() {
                    dx::set_chat_folder(&self.db, &c, &n, true);
                }
                self.org = Organize::load(&self.db);
            } else if !close {
                self.org.new_folder = Some(name);
            }
        }
        // rename folder
        if let Some((old, mut name)) = self.org.rename.take() {
            let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
            let mut ok = false;
            modal(ctx, "rename_folder", 320.0, |ui| {
                ui.label(RichText::new("Rename folder").font(bold(17.0)).color(TEXT()));
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
                ui.horizontal(|ui| {
                    ok = ui.button("Save").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if ok && !name.trim().is_empty() {
                dx::rename_folder(&self.db, &old, name.trim());
                self.org = Organize::load(&self.db);
            } else if !close && !ok {
                self.org.rename = Some((old, name));
            }
        }
        // schedule a message
        if let Some((chat, text, mut hm, mut day)) = self.org.schedule.take() {
            let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
            let mut at: Option<i64> = None;
            modal(ctx, "schedule", 340.0, |ui| {
                ui.label(RichText::new("Schedule message").font(bold(17.0)).color(TEXT()));
                let preview: String = text.chars().take(90).collect();
                ui.label(RichText::new(preview).size(13.0).color(MUTED()));
                ui.add_space(8.0);
                let n = now();
                let presets = [("In 1 hour", n + 3600), ("In 3 hours", n + 3 * 3600), ("Tonight 21:00", at_today("21:00", 0).unwrap_or(n)), ("Tomorrow 09:00", at_today("09:00", 1).unwrap_or(n))];
                ui.horizontal_wrapped(|ui| {
                    for (l, t) in presets {
                        if t > n && ui.button(l).clicked() {
                            at = Some(t);
                        }
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if let Some(v) = segmented(ui, "sched_day", &["Today", "Tomorrow"], day as usize) {
                        day = v as u8;
                    }
                    ui.add(egui::TextEdit::singleline(&mut hm).hint_text("HH:MM").desired_width(64.0));
                    let t = at_today(&hm, day).filter(|t| *t > now());
                    if ui.add_enabled(t.is_some(), egui::Button::new("Schedule")).clicked() {
                        at = t;
                    }
                });
                ui.label(RichText::new("LiteWA has to be running (it can be in the tray) when it's time.").size(12.0).color(MUTED()));
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
            if let Some(t) = at {
                dx::schedule(&self.db, &chat, &text, t);
                self.toast(format!("Scheduled for {}", when(t)));
                if self.open.as_deref() == Some(chat.as_str()) {
                    self.composer.clear();
                }
            } else if !close {
                self.org.schedule = Some((chat, text, hm, day));
            }
        }
        // remind me about a message
        if let Some((chat, id, text)) = self.org.remind.take() {
            let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
            let mut at: Option<i64> = None;
            modal(ctx, "remind", 300.0, |ui| {
                ui.label(RichText::new("Remind me").font(bold(17.0)).color(TEXT()));
                let n = now();
                for (l, t) in [("In 20 minutes", n + 1200), ("In 1 hour", n + 3600), ("Tonight 20:00", at_today("20:00", 0).unwrap_or(0)), ("Tomorrow 09:00", at_today("09:00", 1).unwrap_or(0))] {
                    if t > n && menu_item(ui, icons::BELL, l, false) {
                        at = Some(t);
                    }
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
            if let Some(t) = at {
                dx::add_reminder(&self.db, &chat, &id, &text, t);
                self.toast(format!("I'll remind you {}", when(t)));
            } else if !close {
                self.org.remind = Some((chat, id, text));
            }
        }
        // due reminders
        if let Some((chat, id, text)) = self.org.due.first().cloned() {
            let name = self.chats.iter().find(|c| c.jid == chat).map(|c| c.name.clone()).unwrap_or_default();
            let mut done = false;
            modal(ctx, "due", 340.0, |ui| {
                ui.label(RichText::new(format!("Reminder · {name}")).font(bold(17.0)).color(TEXT()));
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(text.chars().take(300).collect::<String>()).color(TEXT())).wrap());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Open the message").clicked() {
                        let ts = db::get_message(&self.db, &chat, &id).ok().flatten().map(|m| m.ts).unwrap_or(0);
                        self.open_chat(&chat, Some((id.clone(), ts)));
                        done = true;
                    }
                    if ui.button("In 10 minutes").clicked() {
                        dx::add_reminder(&self.db, &chat, &id, &text, now() + 600);
                        done = true;
                    }
                    if ui.button("Done").clicked() {
                        done = true;
                    }
                });
            });
            if done {
                self.org.due.remove(0);
            }
        }
    }

    /// Settings → Quick replies.
    pub(super) fn quick_reply_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Type the shortcut in a chat (it starts with /) and press Tab or Enter to put the text in.").size(12.5).color(MUTED()));
        for (k, v) in self.org.quick.clone() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&k).font(bold(13.5)).color(ACCENT()));
                let g: String = v.chars().take(48).collect();
                ui.label(RichText::new(g).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, icons::TRASH, 15.0, "Remove", false).clicked() {
                        dx::set_quick_reply(&self.db, &k, None);
                        self.org.quick = dx::quick_replies(&self.db);
                    }
                });
            });
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.org.qr_key).hint_text("/thanks").desired_width(90.0));
            ui.add(egui::TextEdit::singleline(&mut self.org.qr_text).hint_text("Thank you so much!").desired_width((ui.available_width() - 60.0).max(80.0)));
            let key = {
                let k = self.org.qr_key.trim().replace(' ', "");
                if k.is_empty() || k.starts_with('/') { k } else { format!("/{k}") }
            };
            if ui.add_enabled(key.len() > 1 && !self.org.qr_text.trim().is_empty(), egui::Button::new("Add")).clicked() {
                dx::set_quick_reply(&self.db, &key, Some(self.org.qr_text.trim()));
                self.org.quick = dx::quick_replies(&self.db);
                self.org.qr_key.clear();
                self.org.qr_text.clear();
            }
        });
    }
}
