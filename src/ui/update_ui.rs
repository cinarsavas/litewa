//! Update banner (top of the chat list) and Settings → Updates.

use super::*;
use crate::updater::{self, State};

impl App {
    pub(super) fn check_updates(&mut self, ctx: &egui::Context) {
        let c = ctx.clone();
        updater::check(self.update.clone(), move || c.request_repaint());
    }

    /// Automatic checks: shortly after start, then every 6 hours.
    pub(super) fn auto_update_check(&mut self, ctx: &egui::Context) {
        if !self.auto_update || !cfg!(windows) {
            return;
        }
        let due = match self.update_checked {
            None => self.started.elapsed() > Duration::from_secs(20),
            Some(t) => t.elapsed() > Duration::from_secs(6 * 3600),
        };
        if due {
            self.update_checked = Some(Instant::now());
            self.check_updates(ctx);
        }
    }

    fn update_actions(&mut self, ui: &mut egui::Ui, st: &State) {
        let ctx = ui.ctx().clone();
        match st {
            State::Available { .. } => {
                if ui.add(egui::Button::new(RichText::new("Update now").color(readable(Color32::WHITE, ACCENT()))).fill(ACCENT())).clicked() {
                    updater::install(self.update.clone(), move || ctx.request_repaint());
                }
            }
            State::Ready { .. } => {
                if ui.add(egui::Button::new(RichText::new("Restart LiteWA").color(readable(Color32::WHITE, ACCENT()))).fill(ACCENT())).clicked() {
                    updater::restart();
                }
            }
            _ => {}
        }
    }

    pub(super) fn update_settings(&mut self, ui: &mut egui::Ui) {
        let st = self.update.lock().clone();
        ui.label(RichText::new(format!("You have LiteWA {}", updater::current())).color(TEXT()));
        let line = match &st {
            State::Idle => String::new(),
            State::Checking => "Checking…".into(),
            State::UpToDate => "You're up to date.".into(),
            State::Available { version, size, .. } => format!("LiteWA {version} is out ({:.0} MB).", *size as f32 / 1e6),
            State::Downloading { version, done, total } => format!("Downloading {version}… {:.0}%", *done as f32 * 100.0 / (*total).max(1) as f32),
            State::Ready { version } => format!("LiteWA {version} is installed. Restart to use it."),
            State::Error(e) => e.clone(),
        };
        if !line.is_empty() {
            ui.label(RichText::new(line).size(13.0).color(if matches!(st, State::Error(_)) { DANGER() } else { MUTED() }));
        }
        if let State::Downloading { done, total, .. } = st {
            ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).desired_height(6.0));
        }
        if let State::Available { notes, .. } = &st
            && !notes.trim().is_empty()
        {
            egui::CollapsingHeader::new("What's new").id_salt("upd_notes").show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("upd_notes_scroll").max_height(220.0).show(ui, |ui| {
                    ui.label(RichText::new(notes.replace("**", "").replace("### ", "").replace("## ", "")).size(12.5).color(TEXT()));
                });
            });
        }
        ui.horizontal(|ui| {
            if !matches!(st, State::Checking | State::Downloading { .. } | State::Ready { .. }) && ui.button("Check for updates").clicked() {
                self.check_updates(ui.ctx());
            }
            self.update_actions(ui, &st);
        });
        if switch(ui, &mut self.auto_update, "Check for updates automatically") {
            let _ = db::kv_set(&self.db, "auto_update", if self.auto_update { "1" } else { "0" });
        }
    }

    /// Slim banner at the top of the chat list while an update is waiting.
    pub(super) fn update_banner(&mut self, ui: &mut egui::Ui) {
        let st = self.update.lock().clone();
        let text = match &st {
            State::Available { version, .. } if self.update_dismissed.as_deref() != Some(version.as_str()) => format!("LiteWA {version} is available"),
            State::Downloading { done, total, .. } => format!("Updating… {:.0}%", *done as f32 * 100.0 / (*total).max(1) as f32),
            State::Ready { .. } => "Update installed".to_string(),
            _ => return,
        };
        egui::Frame::new()
            .fill(ACCENT().gamma_multiply(if light() { 0.14 } else { 0.22 }))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(10, 6))
            .outer_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    paint_icon(ui.painter(), ui.cursor().min + Vec2::new(9.0, 11.0), icons::DOWNLOAD_SIMPLE, 16.0, ACCENT(), true);
                    ui.add_space(22.0);
                    ui.label(RichText::new(text).font(bold(13.0)).color(TEXT()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let State::Available { version, .. } = &st
                            && icon_btn(ui, icons::X, 13.0, "Later", false).clicked()
                        {
                            self.update_dismissed = Some(version.clone());
                        }
                        self.update_actions(ui, &st);
                    });
                });
            });
    }
}
