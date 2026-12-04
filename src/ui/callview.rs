//! Call banner (ringing / voice calls) and the full call screen for video calls.

use super::*;
use crate::video::Rgba;

/// Video calls take over the main area; voice calls use the small banner.
pub(super) fn wants_call_screen(call: &CallUi, _shared: &Shared) -> bool {
    matches!(call, CallUi::Active { video: true, .. } | CallUi::Outgoing { video: true, .. })
}

const RED: Color32 = Color32::from_rgb(0xea, 0x00, 0x38);

impl App {
    fn call_info(&self) -> Option<(String, String, String)> {
        let status = match &self.call {
            CallUi::Incoming { video: true, .. } => "Incoming video call".to_string(),
            CallUi::Incoming { .. } => "Incoming voice call".to_string(),
            CallUi::Outgoing { .. } => "Calling…".to_string(),
            CallUi::Active { since, .. } => {
                let d = (now() - since).max(0);
                format!("{:02}:{:02}", d / 60, d % 60)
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
                    if ui.button(if self.muted { "\u{E326} Unmute" } else { "\u{E326} Mute" }).clicked() {
                        self.muted = !self.muted;
                        let _ = self.cmd.send(Cmd::SetMuted(self.muted));
                    }
                    if self.video_upgrade && !self.camera_on {
                        if ui.add(egui::Button::new(RichText::new("\u{E4DA} Switch to video").color(Color32::WHITE)).fill(ACCENT())).clicked() {
                            self.video_upgrade = false;
                            let _ = self.cmd.send(Cmd::AcceptVideoUpgrade);
                        }
                    } else if ui.button(if self.camera_on { "\u{E10E} Camera off" } else { "\u{E4DA} Camera on" }).clicked() {
                        let _ = self.cmd.send(Cmd::SetCamera(!self.camera_on));
                    }
                }
                if ui.add(egui::Button::new(RichText::new("Hang up").color(Color32::WHITE)).fill(RED)).clicked() {
                    let _ = self.cmd.send(Cmd::Hangup);
                }
            }
        }
    }

    /// Floating banner for ringing and voice calls.
    pub(super) fn call_banner(&mut self, ctx: &egui::Context) {
        if wants_call_screen(&self.call, &self.shared) {
            return;
        }
        let Some((jid, name, status)) = self.call_info() else { return };
        egui::Area::new(egui::Id::unique("litewa_call"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 12.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x1f, 0x2c, 0x34))
                    .stroke(Stroke::new(1.0, ACCENT()))
                    .corner_radius(12)
                    .inner_margin(Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                            self.paint_avatar(ui, r.center(), 22.0, &jid, &name, false);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&name).size(16.0).strong().color(TEXT()));
                                ui.label(RichText::new(&status).color(MUTED()));
                            });
                            ui.add_space(16.0);
                            self.call_buttons(ui);
                        });
                    });
            });
        if matches!(self.call, CallUi::Active { .. }) {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn frame_texture(&mut self, ctx: &egui::Context, key: &str, f: &Rgba) -> TextureHandle {
        let img = egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.px);
        match self.textures.get_mut(key) {
            Some(t) => {
                t.set(img, TextureOptions::LINEAR);
                t.clone()
            }
            None => {
                let t = ctx.load_texture(key, img, TextureOptions::LINEAR);
                self.textures.insert(key.to_string(), t.clone());
                t
            }
        }
    }

    /// Full-screen video call: peer picture, self-view in the corner, controls at the bottom.
    pub(super) fn call_screen(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let Some((jid, name, status)) = self.call_info() else { return };
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, Color32::BLACK);

        let remote = self.shared.video.remote.lock().clone();
        let local = self.shared.video.local.lock().clone();
        match remote {
            Some(f) => {
                let t = self.frame_texture(&ctx, "vid:remote", &f);
                let s = Vec2::new(f.w as f32, f.h as f32);
                let scale = (full.width() / s.x).min((full.height() - 90.0) / s.y);
                let r = egui::Rect::from_center_size(full.center() - Vec2::new(0.0, 40.0), s * scale);
                egui::Image::new(&t).paint_at(ui, r);
            }
            None => {
                self.paint_avatar(ui, full.center() - Vec2::new(0.0, 80.0), 60.0, &jid, &name, false);
                ui.painter().text(full.center() + Vec2::new(0.0, 4.0), Align2::CENTER_CENTER, &name, FontId::proportional(22.0), TEXT());
                ui.painter().text(full.center() + Vec2::new(0.0, 32.0), Align2::CENTER_CENTER, &status, FontId::proportional(15.0), MUTED());
            }
        }
        if let Some(f) = local {
            let t = self.frame_texture(&ctx, "vid:local", &f);
            let w = (full.width() * 0.22).clamp(160.0, 320.0);
            let h = w * f.h as f32 / f.w as f32;
            let r = egui::Rect::from_min_size(full.right_top() + Vec2::new(-w - 16.0, 16.0), Vec2::new(w, h));
            // mirrored self-view, like every video call app
            egui::Image::new(&t).uv(egui::Rect::from_min_max(egui::pos2(1.0, 0.0), egui::pos2(0.0, 1.0))).corner_radius(8).paint_at(ui, r);
        }
        ui.painter().text(full.left_top() + Vec2::new(18.0, 16.0), Align2::LEFT_TOP, format!("{name} · {status}"), FontId::proportional(15.0), TEXT());

        let bar = egui::Rect::from_center_size(egui::pos2(full.center().x, full.bottom() - 44.0), Vec2::new(520.0, 56.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(Align::Center)), |ui| {
            egui::Frame::new().fill(Color32::from_black_alpha(170)).corner_radius(14).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.horizontal(|ui| self.call_buttons(ui));
            });
        });
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}
