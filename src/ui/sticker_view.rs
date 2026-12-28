//! Sticker info card (click a sticker in a chat), like WhatsApp: the sticker big and playing,
//! its pack and publisher, emoji, who sent it, and what you can do with it.

use super::*;
use super::features::modal;

/// Pack name, publisher and emoji from the JSON WhatsApp puts in a sticker's EXIF.
fn sticker_meta(bytes: &[u8]) -> (Option<String>, Option<String>, Vec<String>) {
    let Some(start) = bytes.windows(2).position(|w| w == b"{\"") else { return (None, None, vec![]) };
    let rest = &bytes[start..];
    let mut depth = 0i32;
    let mut end = None;
    for (i, b) in rest.iter().enumerate().take(4096) {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(end) = end else { return (None, None, vec![]) };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&rest[..end]) else { return (None, None, vec![]) };
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty()).map(String::from);
    let emojis = v.get("emojis").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|e| e.as_str().map(String::from)).collect()).unwrap_or_default();
    (s("sticker-pack-name"), s("sticker-pack-publisher"), emojis)
}

impl App {
    pub(super) fn sticker_view_ui(&mut self, ctx: &egui::Context) {
        let Some((chat, id, opened)) = self.sticker_view.clone() else { return };
        let Some(m) = self.msgs.iter().find(|m| m.id == id).cloned().or_else(|| db::get_message(&self.db, &chat, &id).ok().flatten()) else {
            self.sticker_view = None;
            return;
        };
        let bytes = m.media_path.as_ref().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        let animated = bytes.windows(4).any(|w| w == b"ANMF");
        let (pack, publisher, emojis) = sticker_meta(&bytes);
        let sender = if m.from_me { "You".to_string() } else { self.sender_label(&m).trim_start_matches("~ ").to_string() };
        let when = Local.timestamp_opt(m.ts, 0).single().map(|d| d.format("%d %b %Y, %H:%M").to_string()).unwrap_or_default();
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let _ = opened;
        modal(ctx, "sticker_view", 360.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if animated { "Animated sticker" } else { "Sticker" }).font(bold(17.0)).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, icons::X, 16.0, "Close", false).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(6.0);
            // the sticker, big (and moving)
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 230.0), Sense::hover());
            let tex = match &m.media_path {
                Some(p) => {
                    let a = if self.autoplay { self.anim_frame(ctx, &format!("sv:{}", m.id), p, 320) } else { None };
                    a.or_else(|| {
                        let p = p.clone();
                        self.texture(ctx, &format!("svs:{}", m.id), 320, move || std::fs::read(p).ok())
                    })
                }
                None => {
                    let th = m.thumb.clone();
                    self.texture(ctx, &format!("thumb:{}", m.id), 96, || th)
                }
            };
            match tex {
                Some(t) => {
                    let s = t.size_vec2();
                    let k = 220.0 / s.x.max(s.y);
                    egui::Image::new(&t).paint_at(ui, egui::Rect::from_center_size(r.center(), s * k));
                }
                None => fx::shimmer(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(200.0)), 12.0),
            }
            if let Some((_, t)) = m.text.split_once(crate::backend::SOUND_MARK) {
                self.sticker_speaker(ui, r, &chat, &id, t.trim());
            }
            ui.add_space(6.0);
            let row = |ui: &mut egui::Ui, label: &str, value: &str| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(MUTED()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(value).color(TEXT())).truncate());
                    });
                });
            };
            row(ui, "Pack", pack.as_deref().unwrap_or("—"));
            if let Some(p) = &publisher {
                row(ui, "By", p);
            }
            row(ui, "Sent by", &sender);
            row(ui, "When", &when);
            if !bytes.is_empty() {
                row(ui, "Size", &format!("{:.0} KB · {}", bytes.len() as f32 / 1024.0, if animated { "animated" } else { "still" }));
            }
            if !emojis.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Emoji").color(MUTED()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        for e in emojis.iter().rev().take(6) {
                            if let Some(t) = self.emoji_tex(ctx, e) {
                                ui.add(egui::Image::new(&t).fit_to_exact_size(Vec2::splat(20.0)));
                            }
                        }
                    });
                });
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if m.has_media && ui.button(labeled(icons::STAR, "Add to favourites")).clicked() {
                    let _ = self.cmd.send(Cmd::SaveSticker { chat: chat.clone(), id: id.clone() });
                    self.toast("Added to favourite stickers".into());
                    self.stickers_dirty = true;
                }
                if let Some(p) = &m.media_path
                    && ui.button(labeled(icons::PENCIL_SIMPLE, "Edit")).on_hover_text("Open it in the sticker maker").clicked()
                {
                    let mut sm = sticker_maker::StickerMaker::new();
                    sm.open(PathBuf::from(p), self.repaint_fn());
                    self.sticker_maker = Some(sm);
                    close = true;
                }
                if let Some(p) = &m.media_path
                    && ui.button(labeled(icons::DOWNLOAD_SIMPLE, "Save as…")).clicked()
                    && let Some(to) = rfd::FileDialog::new().set_file_name(format!("sticker-{}.webp", &m.id[..m.id.len().min(8)])).save_file()
                {
                    let _ = std::fs::copy(p, to);
                }
            });
            ui.label(RichText::new("Right-click the sticker in the chat to open it in the Photos app.").size(11.5).color(MUTED()));
        });
        if close {
            self.sticker_view = None;
        }
    }
}
