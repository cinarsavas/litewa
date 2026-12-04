//! Wallpapers: one for the whole app (behind every chat, and the Glass backdrop) and an
//! optional one per chat, each with its own blur. Images are copied into the data folder,
//! scaled down and blurred on a background thread.

use super::*;
use super::features::{cover_uv, modal};

#[derive(Clone, PartialEq)]
pub(crate) struct Wall {
    pub path: String,
    pub blur: f32,
    pub dim: f32,
    /// 0 Fill (crop), 1 Fit (whole picture), 2 Stretch, 3 Center, 4 Tile
    pub fit: u8,
}

/// Names of the fit modes, in `Wall::fit` order.
pub(crate) const FITS: [&str; 5] = ["Fill", "Fit", "Stretch", "Center", "Tile"];

fn dir() -> PathBuf {
    let d = crate::DATA_DIR.get().cloned().unwrap_or_default().join("wallpapers");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Copy a picked image into our folder (so moving/deleting the original doesn't break it).
fn import(src: &std::path::Path, name: &str) -> Option<String> {
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_lowercase();
    let dst = dir().join(format!("{name}-{}.{ext}", now()));
    std::fs::copy(src, &dst).ok()?;
    Some(dst.to_string_lossy().to_string())
}

impl App {
    pub(super) fn global_wall(&self) -> Option<Wall> {
        let path = db::kv_get(&self.db, "wp_global").filter(|p| !p.is_empty())?;
        let blur = db::kv_get(&self.db, "wp_blur").and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let dim = db::kv_get(&self.db, "wp_dim").and_then(|v| v.parse().ok()).unwrap_or(0.25);
        let fit = db::kv_get(&self.db, "wp_fit").and_then(|v| v.parse().ok()).unwrap_or(0);
        Some(Wall { path, blur, dim, fit })
    }

    pub(super) fn chat_wall(&self, chat: &str) -> Option<Wall> {
        let path = db::kv_get(&self.db, &format!("wp:{chat}")).filter(|p| !p.is_empty())?;
        let blur = db::kv_get(&self.db, &format!("wpblur:{chat}")).and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let dim = db::kv_get(&self.db, "wp_dim").and_then(|v| v.parse().ok()).unwrap_or(0.25);
        let fit = db::kv_get(&self.db, &format!("wpfit:{chat}")).and_then(|v| v.parse().ok()).unwrap_or(0);
        Some(Wall { path, blur, dim, fit })
    }

    /// The (blurred) wallpaper texture, decoded off the UI thread.
    pub(super) fn wall_texture(&mut self, ctx: &egui::Context, w: &Wall) -> Option<TextureHandle> {
        let key = format!("wall:{}:{}", w.path, w.blur.round() as i32);
        if let Some(t) = self.textures.get(&key) {
            return Some(t.clone());
        }
        // while a new blur level is being made, keep showing the same picture at the old one
        let older = format!("wall:{}:", w.path);
        let fallback = self.textures.iter().find(|(k, _)| k.starts_with(&older)).map(|(_, t)| t.clone());
        if self.img_loading.contains(&key) || self.bad_images.contains(&key) {
            return fallback;
        }
        self.img_loading.insert(key.clone());
        let (tx, ctx2, path, blur) = (self.img_tx.clone(), ctx.clone(), w.path.clone(), w.blur);
        decode_pool(move || {
            let img = image::open(&path).ok().map(|i| {
                let i = i.thumbnail(1920, 1920);
                // blur at a reduced size: much faster and smoother for big radii
                let i = if blur >= 1.0 {
                    let small = i.thumbnail((i.width() / 2).max(1), (i.height() / 2).max(1));
                    image::DynamicImage::ImageRgba8(image::imageops::blur(&small.to_rgba8(), blur / 2.0))
                } else {
                    i
                };
                let rgba = i.to_rgba8();
                egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba)
            });
            let _ = tx.send(ImgDone { key, img });
            ctx2.request_repaint();
        });
        fallback
    }

    /// Paint a wallpaper image covering `rect` (cropped, never stretched). False if not ready.
    pub(super) fn paint_wall(&mut self, ctx: &egui::Context, p: &egui::Painter, rect: egui::Rect, w: &Wall) -> bool {
        let Some(t) = self.wall_texture(ctx, w) else { return false };
        let full = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        // blurred copies are made at half size: show them at the picture's real size
        let img = t.size_vec2() / ctx.pixels_per_point() * if w.blur >= 1.0 { 2.0 } else { 1.0 };
        match w.fit {
            // whole picture, centred, the rest filled with the background colour
            1 => {
                p.rect_filled(rect, 0.0, BG().to_opaque());
                let s = (rect.width() / img.x).min(rect.height() / img.y);
                p.image(t.id(), egui::Rect::from_center_size(rect.center(), img * s), full, Color32::WHITE);
            }
            2 => {
                p.image(t.id(), rect, full, Color32::WHITE);
            }
            // actual size in the middle
            3 => {
                p.rect_filled(rect, 0.0, BG().to_opaque());
                p.image(t.id(), egui::Rect::from_center_size(rect.center(), img), full, Color32::WHITE);
            }
            // repeated at actual size, from the top-left corner
            4 => {
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(rect.width() / img.x, rect.height() / img.y));
                p.image(t.id(), rect, uv, Color32::WHITE);
            }
            _ => {
                let uv = cover_uv(t.size_vec2(), rect.size());
                p.image(t.id(), rect, uv, Color32::WHITE);
            }
        }
        // a little dimming keeps text readable on busy photos
        if w.dim > 0.0 {
            p.rect_filled(rect, 0.0, if light() { Color32::from_white_alpha((w.dim * 160.0) as u8) } else { Color32::from_black_alpha((w.dim * 200.0) as u8) });
        }
        true
    }

    /// Chat area background: this chat's wallpaper, else the app wallpaper, else the style's.
    pub(super) fn chat_background(&mut self, ctx: &egui::Context, p: &egui::Painter, rect: egui::Rect, chat: Option<&str>) {
        let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
        if let Some(w) = chat.and_then(|c| self.chat_wall(c))
            && self.paint_wall(ctx, &p, rect, &w)
        {
            return;
        }
        // Glass already shows the app wallpaper (or its glow) behind everything
        if style::style() != 1
            && let Some(w) = self.global_wall()
            && self.paint_wall(ctx, &p, rect, &w)
        {
            return;
        }
        paint_wallpaper(ctx, &p, rect, self.wallpaper);
    }

    /// Glass: the app wallpaper fills the whole window behind the glass panels.
    pub(super) fn glass_backdrop(&mut self, ctx: &egui::Context) {
        if style::style() != 1 {
            return;
        }
        style::paint_backdrop(ctx);
        if let Some(w) = self.global_wall() {
            let screen = ctx.content_rect();
            let p = ctx.layer_painter(egui::LayerId::background());
            self.paint_wall(ctx, &p, screen, &w);
        }
    }

    /// Settings → Appearance → Wallpaper.
    pub(super) fn wallpaper_settings(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let g = self.global_wall();
        ui.horizontal(|ui| {
            // preview
            let (r, _) = ui.allocate_exact_size(Vec2::new(120.0, 76.0), Sense::hover());
            let p = ui.painter().with_clip_rect(r);
            match &g {
                Some(w) if self.paint_wall(&ctx, &p, r, w) => {}
                _ if style::style() == 1 => style::paint_backdrop_in(&ctx, &p, r),
                _ => paint_wallpaper(&ctx, &p, r, self.wallpaper),
            }
            ui.painter().rect_stroke(r, 8.0, Stroke::new(1.0, LINE()), egui::StrokeKind::Inside);
            ui.vertical(|ui| {
                if ui.button(format!("{}  Choose image…", icons::IMAGE)).clicked()
                    && let Some(f) = rfd::FileDialog::new().add_filter("Images", &["jpg", "jpeg", "png", "webp"]).pick_file()
                    && let Some(p) = import(&f, "app")
                {
                    let _ = db::kv_set(&self.db, "wp_global", &p);
                }
                if g.is_some() && ui.button(format!("{}  Remove", icons::TRASH)).clicked() {
                    let _ = db::kv_set(&self.db, "wp_global", "");
                }
                if g.is_none() {
                    ui.horizontal(|ui| {
                        if chip(ui, "Doodles", self.wallpaper == 0).clicked() {
                            self.wallpaper = 0;
                            let _ = db::kv_set(&self.db, "wallpaper", "0");
                        }
                        if chip(ui, "Plain", self.wallpaper != 0).clicked() {
                            self.wallpaper = 2;
                            let _ = db::kv_set(&self.db, "wallpaper", "1");
                        }
                    });
                }
            });
        });
        if let Some(w) = g {
            ui.label(RichText::new("Fit").color(TEXT()));
            {
                if let Some(v) = segmented(ui, "wp_fit", &FITS, w.fit as usize) {
                    let _ = db::kv_set(&self.db, "wp_fit", &v.to_string());
                }
            }
            self.kv_slider(ui, "Blur", "wp_blur", w.blur, 0.0..=40.0);
            self.kv_slider(ui, "Dim", "wp_dim", w.dim, 0.0..=0.8);
            ui.label(RichText::new("Each chat can have its own: chat menu → Wallpaper.").size(12.0).color(MUTED()));
        }
    }

    /// Per-chat wallpaper dialog.
    pub(super) fn chat_wallpaper_ui(&mut self, ctx: &egui::Context) {
        let Some(chat) = self.wall_dialog.clone() else { return };
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let cur = self.chat_wall(&chat);
        let name = self.chats.iter().find(|c| c.jid == chat).map(|c| c.name.clone()).unwrap_or_default();
        modal(ctx, "chat_wall", 360.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Wallpaper").font(bold(17.0)).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, icons::X, 16.0, "Close", false).clicked() {
                        close = true;
                    }
                });
            });
            ui.label(RichText::new(format!("Only for {name}")).size(12.5).color(MUTED()));
            ui.add_space(8.0);
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 150.0), Sense::hover());
            let p = ui.painter().with_clip_rect(r);
            self.chat_background(ctx, &p, r, Some(&chat));
            // two sample bubbles so you can judge readability
            let b1 = egui::Rect::from_min_size(r.min + Vec2::new(12.0, 20.0), Vec2::new(150.0, 30.0));
            let b2 = egui::Rect::from_min_size(egui::pos2(r.right() - 142.0, r.top() + 70.0), Vec2::new(130.0, 30.0));
            style::surface(&p, b1, 12.0, BUBBLE_IN());
            style::surface(&p, b2, 12.0, BUBBLE_OUT());
            p.text(b1.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, "How does this look?", FontId::proportional(13.0), TEXT());
            p.text(b2.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, "Looks good", FontId::proportional(13.0), TEXT());
            ui.painter().rect_stroke(r, 10.0, Stroke::new(1.0, LINE()), egui::StrokeKind::Inside);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(format!("{}  Choose image…", icons::IMAGE)).clicked()
                    && let Some(f) = rfd::FileDialog::new().add_filter("Images", &["jpg", "jpeg", "png", "webp"]).pick_file()
                    && let Some(p) = import(&f, "chat")
                {
                    let _ = db::kv_set(&self.db, &format!("wp:{chat}"), &p);
                }
                if cur.is_some() && ui.button("Use the app wallpaper").clicked() {
                    let _ = db::kv_set(&self.db, &format!("wp:{chat}"), "");
                }
            });
            if let Some(w) = &cur {
                ui.label(RichText::new("Fit").color(TEXT()));
                {
                    if let Some(v) = segmented(ui, "wpfit_chat", &FITS, w.fit as usize) {
                        let _ = db::kv_set(&self.db, &format!("wpfit:{chat}"), &v.to_string());
                    }
                }
                self.kv_slider(ui, "Blur", &format!("wpblur:{chat}"), w.blur, 0.0..=40.0);
            }
        });
        if close {
            self.wall_dialog = None;
        }
    }
}

impl App {
    /// A labelled slider stored in kv; the value is only saved when you let go.
    pub(super) fn kv_slider(&mut self, ui: &mut egui::Ui, label: &str, key: &str, saved: f32, range: std::ops::RangeInclusive<f32>) {
        let mut v = self.slider_tmp.get(key).copied().unwrap_or(saved);
        ui.horizontal(|ui| {
            ui.add_sized(Vec2::new(44.0, 20.0), egui::Label::new(RichText::new(label).color(TEXT())));
            let r = ui.add(egui::Slider::new(&mut v, range).show_value(false));
            if r.changed() {
                self.slider_tmp.insert(key.to_string(), v);
            }
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                let _ = db::kv_set(&self.db, key, &format!("{v:.2}"));
                self.slider_tmp.remove(key);
            }
        });
    }
}
