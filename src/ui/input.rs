//! Raw input tweaks: smooth mouse-wheel scrolling and a paste that understands
//! images and copied files (not just text).

use super::*;

/// Points per wheel notch.
const NOTCH: f32 = 60.0;
/// Stiffness of the scroll spring (1/s): higher follows the wheel more tightly.
const STIFF: f32 = 21.0;

impl App {
    pub(super) fn input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.clock.begin(ctx, raw);
        #[cfg(feature = "demo")]
        demo::drive(ctx, raw);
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
                        self.wheel_vel.y = 0.0;
                    }
                    if d.x * self.wheel_pending.x < 0.0 {
                        self.wheel_pending.x = 0.0;
                        self.wheel_vel.x = 0.0;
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
            // Critically damped spring on the real frame time: speed builds up and dies away
            // smoothly, notches in a row melt into one motion, at any refresh rate.
            let dt = self.wheel_at.secs();
            let dt = if dt > 0.1 { motion::period() } else { dt.clamp(0.0005, 0.05) };
            self.wheel_at = Moment::now();
            let left = self.wheel_pending;
            let k = (left * STIFF - self.wheel_vel) * dt;
            let e = (-STIFF * dt).exp();
            let mut next = (left + k) * e;
            self.wheel_vel = (self.wheel_vel + k * STIFF) * e;
            if next.length() < 0.3 && self.wheel_vel.length() < 20.0 {
                next = Vec2::ZERO;
                self.wheel_vel = Vec2::ZERO;
            }
            let step = left - next;
            self.wheel_pending = next;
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
