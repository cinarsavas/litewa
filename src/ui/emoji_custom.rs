//! Custom emoji, made easy: pick an emoji (search by name), pick an image, done. Shows the
//! ones you have as a grid (right-click to remove) and can import a whole pack folder.

use super::features::modal;
use super::picker::{custom_emoji_dir, custom_emoji_list, reload_custom_emoji};
use super::*;

#[derive(Default, Clone)]
pub(crate) struct EmojiAdd {
    pub emoji: String,
    pub query: String,
    pub image: Option<PathBuf>,
    pub focused: bool,
}

/// File-name code of an emoji: 😂 → "1f602", 👍🏻 → "1f44d-1f3fb" (variation selectors dropped).
fn code_of(e: &str) -> String {
    e.chars().filter(|&c| c != '\u{fe0f}').map(|c| format!("{:x}", c as u32)).collect::<Vec<_>>().join("-")
}

/// The emoji a file-name code stands for ("1f602" → 😂), if it is one.
fn emoji_of(code: &str) -> Option<String> {
    code.split('-').map(|h| u32::from_str_radix(h, 16).ok().and_then(char::from_u32)).collect()
}

impl App {
    /// The "Custom" emoji box in Settings → Appearance.
    pub(super) fn custom_emoji_settings(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let list = custom_emoji_list();
        ui.label(RichText::new(format!("Custom emoji ({})", list.len())).font(bold(13.5)).color(TEXT()));
        if list.is_empty() {
            ui.label(RichText::new("None yet. Add one: pick which emoji to replace, then the image to show instead.").small().color(MUTED()));
        } else {
            ui.label(RichText::new("Right-click one to remove it.").small().color(MUTED()));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                for (code, path) in list.iter().take(240) {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 8.0, SELECTED());
                    }
                    let p2 = path.clone();
                    if let Some(t) = self.texture(&ctx, &format!("cem:{}", path.display()), 64, move || std::fs::read(p2).ok()) {
                        egui::Image::new(&t).paint_at(ui, r.shrink(4.0));
                    }
                    let shown = emoji_of(code).unwrap_or_else(|| code.clone());
                    let resp = resp.on_hover_text(format!("{shown}   ({code})"));
                    let mut remove = false;
                    resp.context_menu(|ui| {
                        if menu_item(ui, icons::TRASH, "Remove", true) {
                            remove = true;
                            ui.close();
                        }
                    });
                    if remove {
                        let _ = std::fs::remove_file(path);
                        self.custom_emoji_changed();
                    }
                }
            });
        }
        let mut on = picker::CUSTOM_ON_PHOTOS.load(Ordering::Relaxed);
        if switch(ui, &mut on, "Use them on photos and stickers too") {
            picker::CUSTOM_ON_PHOTOS.store(on, Ordering::Relaxed);
            let _ = db::kv_set(&self.db, "custom_on_photos", if on { "1" } else { "0" });
            self.textures.retain(|k, _| !k.starts_with("emp:"));
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(labeled(icons::PLUS, "Add emoji…")).clicked() {
                self.emoji_add = Some(EmojiAdd::default());
            }
            if ui.button(labeled(icons::FOLDER_OPEN, "Import a pack folder…")).on_hover_text("A folder of PNG/WebP emoji images from any pack").clicked()
                && let Some(src) = rfd::FileDialog::new().pick_folder()
            {
                let n = import_pack(&src);
                self.custom_emoji_changed();
                self.toast(format!("Imported {n} emoji image{}", if n == 1 { "" } else { "s" }));
            }
            if ui.button(labeled(icons::TEXT_AA, "Import emoji font…")).on_hover_text("A colour emoji font (.ttf), e.g. Apple Color Emoji for Windows").clicked()
                && let Some(f) = rfd::FileDialog::new().add_filter("Emoji font", &["ttf", "otf", "ttc"]).pick_file()
            {
                self.toast("Reading the emoji font… (this can take a minute)".to_string());
                std::thread::spawn(move || {
                    match import_font(&f) {
                        Ok(n) if n > 0 => {
                            picker::EMOJI_STYLE.store(5, Ordering::Relaxed);
                            FONT_IMPORTED.store(true, Ordering::Relaxed);
                            bg_toast(&format!("Imported {n} emoji from the font"));
                        }
                        Ok(_) => bg_toast("That font has no colour emoji images LiteWA can use (it needs PNG emoji, like Apple's or Noto's)"),
                        Err(e) => bg_toast(&format!("Couldn't read that font: {e}")),
                    }
                });
            }
            if ui.button(labeled(icons::FOLDER, "Open folder")).clicked() {
                let dir = custom_emoji_dir();
                let _ = std::fs::create_dir_all(&dir);
                let _ = open::that_detached(&dir);
            }
            if ui.button(labeled(icons::ARROW_CLOCKWISE, "Reload")).on_hover_text("After changing files in the folder yourself").clicked() {
                self.custom_emoji_changed();
            }
        });
    }

    /// Called every frame: picks up a font import that finished in the background.
    pub(super) fn custom_emoji_tick(&mut self) {
        if FONT_IMPORTED.swap(false, Ordering::Relaxed) {
            let _ = db::kv_set(&self.db, "emoji_set", "5");
            self.custom_emoji_changed();
        }
    }

    fn custom_emoji_changed(&mut self) {
        reload_custom_emoji();
        self.textures.retain(|k, _| !k.starts_with("em:") && !k.starts_with("cem:") && !k.starts_with("emp:"));
    }

    /// "Add emoji" dialog: which emoji + which image.
    pub(super) fn emoji_add_ui(&mut self, ctx: &egui::Context) {
        let Some(mut st) = self.emoji_add.clone() else { return };
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut save = false;
        modal(ctx, "emoji_add", 380.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Add a custom emoji").font(bold(17.0)).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, icons::X, 16.0, "Close", false).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(6.0);
            ui.label(RichText::new("1. Which emoji should it replace?").color(TEXT()));
            let te = ui.add(egui::TextEdit::singleline(&mut st.query).hint_text("Search: heart, joy, fire… or paste an emoji").desired_width(f32::INFINITY));
            if !st.focused {
                te.request_focus();
                st.focused = true;
            }
            let q = st.query.trim().to_lowercase();
            // pasting/typing an emoji picks it directly
            if !q.is_empty() && !q.chars().any(|c| c.is_ascii_alphanumeric()) {
                st.emoji = st.query.trim().to_string();
            }
            let hits: Vec<&'static emojis::Emoji> = if q.is_empty() || !q.chars().any(|c| c.is_ascii_alphanumeric()) {
                ["😂", "❤️", "👍", "😭", "🙏", "🔥", "😍", "🥺", "😊", "💀", "😎", "🤔", "😅", "🎉", "👀", "✨", "😡", "🥰", "😴", "🤣"].iter().filter_map(|e| emojis::get(e)).collect()
            } else {
                emojis::iter().filter(|e| e.name().contains(&q) || e.shortcodes().any(|s| s.contains(&q))).take(60).collect()
            };
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("emoji_add_hits").max_height(150.0).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(2.0);
                    for e in hits {
                        let picked = st.emoji == e.as_str();
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
                        if picked || resp.hovered() {
                            ui.painter().rect_filled(r, 8.0, if picked { ACCENT().gamma_multiply(0.35) } else { SELECTED() });
                        }
                        if let Some(t) = self.emoji_texture(ctx, e.as_str()) {
                            egui::Image::new(&t).paint_at(ui, r.shrink(5.0));
                        } else {
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, e.as_str(), FontId::proportional(20.0), TEXT());
                        }
                        if resp.on_hover_text(e.name()).clicked() {
                            st.emoji = e.as_str().to_string();
                        }
                    }
                });
            });
            ui.add_space(8.0);
            ui.label(RichText::new("2. Which image should show instead?").color(TEXT()));
            ui.horizontal(|ui| {
                if ui.button(labeled(icons::IMAGE, "Choose image…")).clicked()
                    && let Some(f) = rfd::FileDialog::new().add_filter("Images", &["png", "webp", "jpg", "jpeg", "gif"]).pick_file()
                {
                    st.image = Some(f);
                }
                if let Some(f) = &st.image {
                    ui.label(RichText::new(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()).small().color(MUTED()));
                }
            });
            ui.add_space(8.0);
            // preview: the emoji → your image
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                if !st.emoji.is_empty() {
                    match self.emoji_texture(ctx, &st.emoji) {
                        Some(t) => egui::Image::new(&t).paint_at(ui, r.shrink(4.0)),
                        None => {
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, &st.emoji, FontId::proportional(28.0), TEXT());
                        }
                    }
                }
                ui.label(RichText::new(icons::ARROW_RIGHT).font(ico(20.0)).color(MUTED()));
                let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                ui.painter().rect_stroke(r, 8.0, Stroke::new(1.0, LINE()), egui::StrokeKind::Inside);
                if let Some(f) = st.image.clone() {
                    let f2 = f.clone();
                    if let Some(t) = self.texture(ctx, &format!("cem_new:{}", f.display()), 96, move || std::fs::read(f2).ok()) {
                        egui::Image::new(&t).paint_at(ui, r.shrink(4.0));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ok = !st.emoji.is_empty() && st.image.is_some();
                    if ui.add_enabled(ok, egui::Button::new(RichText::new("Save").color(Color32::WHITE)).fill(ACCENT())).clicked() {
                        save = true;
                    }
                });
            });
        });
        if save && let Some(src) = &st.image {
            let dir = custom_emoji_dir();
            let _ = std::fs::create_dir_all(&dir);
            let code = code_of(&st.emoji);
            // one image per emoji: drop an older one in another format
            for ext in ["png", "webp", "jpg", "jpeg", "gif"] {
                let _ = std::fs::remove_file(dir.join(format!("{code}.{ext}")));
            }
            let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png").to_lowercase();
            let ok = std::fs::copy(src, dir.join(format!("{code}.{ext}"))).is_ok();
            self.custom_emoji_changed();
            if ok {
                // Custom set on, so you see it right away
                picker::EMOJI_STYLE.store(5, Ordering::Relaxed);
                let _ = db::kv_set(&self.db, "emoji_set", "5");
                self.toast(format!("{} now shows your image", st.emoji));
            } else {
                self.toast("Couldn't copy that image".to_string());
            }
            close = true;
        }
        self.emoji_add = if close { None } else { Some(st) };
    }

    fn emoji_texture(&mut self, ctx: &egui::Context, e: &str) -> Option<TextureHandle> {
        self.emoji_tex(ctx, e)
    }
}

/// Copy every PNG/WebP under `src` into the custom folder (keeping the pack's file names).
fn import_pack(src: &std::path::Path) -> usize {
    let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "pack".into());
    let dst = custom_emoji_dir().join(name);
    let _ = std::fs::create_dir_all(&dst);
    let mut n = 0;
    let mut stack = vec![src.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if matches!(p.extension().and_then(|x| x.to_str()).map(|x| x.to_lowercase()).as_deref(), Some("png" | "webp"))
                && let Some(f) = p.file_name()
                && std::fs::copy(&p, dst.join(f)).is_ok()
            {
                n += 1;
            }
        }
    }
    n
}

static FONT_IMPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Pull the PNG emoji out of a colour emoji font (CBDT/sbix): every emoji the font has,
/// including skin tones, flags and families (found through the font's own ligatures).
fn import_font(path: &std::path::Path) -> Result<usize, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let face = rustybuzz::Face::from_slice(&data, 0).ok_or("not a font file")?;
    let name = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "font".into());
    let dst = custom_emoji_dir().join(name);
    std::fs::create_dir_all(&dst).map_err(|e| e.to_string())?;
    let mut n = 0;
    let mut all: Vec<&str> = vec![];
    for e in emojis::iter() {
        all.push(e.as_str());
        if let Some(tones) = e.skin_tones() {
            all.extend(tones.map(|t| t.as_str()));
        }
    }
    for e in all {
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(e);
        let out = rustybuzz::shape(&face, &[], buf);
        let glyphs = out.glyph_infos();
        // one emoji = one glyph (otherwise the font doesn't have it as a single picture)
        let ids: Vec<u32> = glyphs.iter().map(|g| g.glyph_id).filter(|&g| g != 0).collect();
        if ids.len() != 1 {
            continue;
        }
        let gid = ttf_parser::GlyphId(ids[0] as u16);
        let Some(img) = face.glyph_raster_image(gid, 160) else { continue };
        if img.format != ttf_parser::RasterImageFormat::PNG {
            continue;
        }
        if std::fs::write(dst.join(format!("{}.png", code_of(e))), img.data).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod font_tests {
    #[test]
    fn noto_color_emoji_imports() {
        let p = std::path::Path::new("/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf");
        if !p.exists() {
            return;
        }
        let n = super::import_font(p).unwrap();
        eprintln!("imported {n}");
        assert!(n > 1000);
    }
}
