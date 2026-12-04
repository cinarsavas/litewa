//! Raw input tweaks: smooth mouse-wheel scrolling and a paste that understands
//! images and copied files (not just text).

use super::*;

/// Points per wheel notch.
const NOTCH: f32 = 60.0;
/// Time constant of the scroll easing (seconds).
const EASE: f32 = 0.085;

impl App {
    pub(super) fn input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut events = std::mem::take(&mut raw.events);
        let mut out = Vec::with_capacity(events.len());
        for e in events.drain(..) {
            match e {
                // mouse wheel notches → eased scroll instead of jumps
                egui::Event::MouseWheel { unit, delta, modifiers, .. } if self.smooth_scroll && unit != egui::MouseWheelUnit::Point && !modifiers.command && !modifiers.ctrl => {
                    let mut d = match unit {
                        egui::MouseWheelUnit::Page => delta * 400.0,
                        _ => delta * NOTCH,
                    };
                    if modifiers.shift {
                        d = Vec2::new(d.x + d.y, 0.0);
                    }
                    // changing direction cancels what's left of the old scroll
                    if d.y * self.wheel_pending.y < 0.0 {
                        self.wheel_pending.y = 0.0;
                    }
                    if d.x * self.wheel_pending.x < 0.0 {
                        self.wheel_pending.x = 0.0;
                    }
                    self.wheel_pending += d;
                }
                // clipboard: we handle the shortcuts ourselves (eframe's are turned off)
                egui::Event::Key { key, pressed: true, modifiers, .. } if is_copy(key, modifiers) => {
                    out.push(egui::Event::Copy);
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } if is_cut(key, modifiers) => {
                    out.push(egui::Event::Cut);
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } if is_paste(key, modifiers) => {
                    if let Some(ev) = self.smart_paste() {
                        out.push(ev);
                    }
                }
                other => out.push(other),
            }
        }
        // feed out a slice of the pending scroll every frame
        if self.wheel_pending != Vec2::ZERO {
            let dt = raw.predicted_dt.clamp(1.0 / 240.0, 1.0 / 20.0);
            let k = 1.0 - (-dt / EASE).exp();
            let mut step = self.wheel_pending * k;
            if self.wheel_pending.length() < 1.0 {
                step = self.wheel_pending;
            }
            self.wheel_pending -= step;
            out.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: step,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Trackpad,
                modifiers: Default::default(),
            });
            ctx.request_repaint();
        }
        raw.events = out;
    }

    /// Ctrl+V: copied files → attachments, text → typed, image → attachment.
    fn smart_paste(&mut self) -> Option<egui::Event> {
        let mut cb = arboard::Clipboard::new().ok()?;
        let chat_open = self.open.is_some() && self.sticker_maker.is_none();
        if chat_open
            && let Ok(files) = cb.get().file_list()
            && !files.is_empty()
        {
            let n = files.len();
            self.attachments.extend(files.into_iter().filter(|f| f.is_file()));
            log::info!("pasted {n} file(s)");
            return None;
        }
        if let Ok(t) = cb.get_text() {
            let t = t.replace("\r\n", "\n");
            if !t.is_empty() {
                return Some(egui::Event::Paste(t));
            }
        }
        if chat_open && let Some(p) = paste_image() {
            self.attachments.push(p);
        }
        None
    }
}

fn is_copy(key: Key, m: egui::Modifiers) -> bool {
    key == Key::Copy || (m.command_only() && key == Key::C) || (cfg!(windows) && m.ctrl && key == Key::Insert)
}
fn is_cut(key: Key, m: egui::Modifiers) -> bool {
    key == Key::Cut || (m.command_only() && key == Key::X) || (cfg!(windows) && m.shift && key == Key::Delete)
}
fn is_paste(key: Key, m: egui::Modifiers) -> bool {
    key == Key::Paste || (m.command_only() && key == Key::V) || (cfg!(windows) && m.shift && key == Key::Insert)
}
