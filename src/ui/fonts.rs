//! Custom fonts, picked separately for the app's own text, message text and names.

use super::*;

static PICKED: parking_lot::Mutex<[Option<String>; 3]> = parking_lot::Mutex::new([None, None, None]);
const KEYS: [&str; 3] = ["font_ui", "font_msg", "font_name"];
const LABELS: [&str; 3] = ["App text", "Messages", "Names"];
const HINTS: [&str; 3] = ["menus, chat list, buttons", "the text inside bubbles and the message box", "contact and group names, titles"];

/// [app, messages, names] font file paths (None = default).
pub(crate) fn picked() -> [Option<String>; 3] {
    PICKED.lock().clone()
}

pub(crate) fn load(db: &Connection) {
    let mut p = PICKED.lock();
    for (i, k) in KEYS.iter().enumerate() {
        p[i] = db::kv_get(db, k).filter(|v| !v.is_empty() && std::path::Path::new(v).exists());
    }
}

/// Installed fonts: (family name, file), regular styles only, sorted. Scanned in the
/// background on first use (empty until then).
fn installed() -> &'static [(String, String)] {
    static L: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if let Some(v) = L.get() {
        return v;
    }
    if !STARTED.swap(true, Ordering::Relaxed) {
        std::thread::spawn(|| {
            let _ = L.set(scan());
        });
    }
    &[]
}

fn scan() -> Vec<(String, String)> {
    {
        let mut dirs = vec![];
        if cfg!(windows) {
            dirs.push(PathBuf::from("C:\\Windows\\Fonts"));
            if let Some(l) = dirs::data_local_dir() {
                dirs.push(l.join("Microsoft").join("Windows").join("Fonts"));
            }
        } else {
            dirs.extend(["/usr/share/fonts", "/usr/local/share/fonts"].map(PathBuf::from));
            if let Some(h) = dirs::home_dir() {
                dirs.push(h.join(".local/share/fonts"));
            }
        }
        let mut out: Vec<(String, String)> = vec![];
        let mut stack = dirs;
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
                if ext != "ttf" && ext != "otf" {
                    continue;
                }
                if let Some(name) = family_name(&p) {
                    out.push((name, p.to_string_lossy().to_string()));
                }
            }
        }
        out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        out.dedup_by(|a, b| a.0 == b.0);
        out
    }
}

/// Family name of a regular-weight font file (None for bold/italic/symbol faces).
fn family_name(p: &std::path::Path) -> Option<String> {
    let data = std::fs::read(p).ok()?;
    let face = ttf_parser::Face::parse(&data, 0).ok()?;
    if face.is_bold() || face.is_italic() {
        return None;
    }
    let name = face
        .names()
        .into_iter()
        .filter(|n| n.name_id == ttf_parser::name_id::TYPOGRAPHIC_FAMILY || n.name_id == ttf_parser::name_id::FAMILY)
        .find_map(|n| n.to_string())?;
    // icon / symbol fonts aren't useful for text
    let low = name.to_lowercase();
    if low.contains("symbol") || low.contains("emoji") || low.contains("icons") || low.contains("marlett") || low.contains("wingding") || low.contains("webding") {
        return None;
    }
    Some(name)
}

impl App {
    /// Settings → Fonts: one picker each for app text, messages and names, with a live sample.
    pub(super) fn font_settings(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let cur = picked();
        ui.label(RichText::new("Each part can use its own font. Pick one from your computer or a .ttf/.otf file.").size(12.5).color(MUTED()));
        for i in 0..3 {
            let shown = cur[i]
                .as_ref()
                .map(|p| installed().iter().find(|(_, f)| f == p).map(|(n, _)| n.clone()).unwrap_or_else(|| std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()))
                .unwrap_or_else(|| "Default".into());
            ui.horizontal(|ui| {
                ui.set_min_height(36.0);
                ui.add_sized(Vec2::new(86.0, 30.0), egui::Label::new(RichText::new(LABELS[i]).color(TEXT())).truncate()).on_hover_text(HINTS[i]);
                let w = (ui.available_width() - 44.0).max(120.0);
                egui::ComboBox::from_id_salt(("font", i)).width(w).height(360.0).selected_text(RichText::new(shown).color(TEXT())).show_ui(ui, |ui| {
                    if ui.selectable_label(cur[i].is_none(), "Default").clicked() {
                        let _ = db::kv_set(&self.db, KEYS[i], "");
                        changed = true;
                    }
                    if installed().is_empty() {
                        ui.label(RichText::new("Looking for your fonts…").color(MUTED()));
                        ui.ctx().request_repaint_after(Duration::from_millis(300));
                    }
                    for (name, file) in installed() {
                        if ui.selectable_label(cur[i].as_deref() == Some(file), name).clicked() {
                            let _ = db::kv_set(&self.db, KEYS[i], file);
                            changed = true;
                        }
                    }
                });
                if icon_btn(ui, icons::FOLDER_OPEN, 18.0, "Use a .ttf / .otf file", false).clicked()
                    && let Some(f) = rfd::FileDialog::new().add_filter("Fonts", &["ttf", "otf"]).pick_file()
                {
                    let _ = db::kv_set(&self.db, KEYS[i], &f.to_string_lossy());
                    changed = true;
                }
            });
        }
        // sample: a name over a message, like in a group chat
        ui.add_space(4.0);
        egui::Frame::new().fill(BUBBLE_IN()).corner_radius(12).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.label(RichText::new("Deniz").font(namef(13.5)).color(ACCENT()));
            ui.label(RichText::new("The quick brown fox jumps over the lazy dog. Çğıöşü").font(msgf(15.0)).color(TEXT()));
        });
        if changed {
            load(&self.db);
            setup_fonts(ui.ctx(), FONT_SCALE);
        }
    }
}
