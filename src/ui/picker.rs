//! Emoji & sticker picker, colour emoji rendering (Twemoji), and voice-note record/playback UI.

use super::*;
use unicode_segmentation::UnicodeSegmentation;

const GROUPS: &[(&str, Option<emojis::Group>)] = &[
    ("🕘", None),
    ("😀", Some(emojis::Group::SmileysAndEmotion)),
    ("👋", Some(emojis::Group::PeopleAndBody)),
    ("🐻", Some(emojis::Group::AnimalsAndNature)),
    ("🍔", Some(emojis::Group::FoodAndDrink)),
    ("🚗", Some(emojis::Group::TravelAndPlaces)),
    ("⚽", Some(emojis::Group::Activities)),
    ("💡", Some(emojis::Group::Objects)),
    ("🔣", Some(emojis::Group::Symbols)),
    ("🏁", Some(emojis::Group::Flags)),
];

/// Skin tone for people emoji (0 = default yellow … 5 = dark).
pub(crate) static SKIN_TONE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn tone_variant(e: &str, tone: u8) -> String {
    use emojis::SkinTone::*;
    let t = [Default, Light, MediumLight, Medium, MediumDark, Dark][tone.min(5) as usize];
    emojis::get(e).and_then(|x| x.with_skin_tone(t)).map(|x| x.as_str().to_string()).unwrap_or_else(|| e.to_string())
}

fn group_title(g: emojis::Group) -> String {
    format!("{g:?}")
        .chars()
        .fold(String::new(), |mut acc, c| {
            if c.is_uppercase() && !acc.is_empty() {
                acc.push(' ');
            }
            acc.push(c);
            acc
        })
        .replace(" And ", " & ")
}

/// Emoji set (Settings → Emoji). WhatsApp's and Apple's own artwork can't be shipped; these can.
pub(crate) static EMOJI_STYLE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub(crate) const EMOJI_STYLES: [(&str, &str); 6] = [
    ("Noto", "Google Noto Color Emoji: round and flat-shaded, closest to WhatsApp"),
    ("3D", "Microsoft Fluent 3D: glossy"),
    ("Fluent", "Microsoft Fluent flat: the Windows 11 look"),
    ("Twemoji", "Twitter / X emoji: simple flat"),
    ("OpenMoji", "OpenMoji: outlined, hand-drawn"),
    ("Custom", "Your own emoji images (see below)"),
];

static PACK_NOTO: &[u8] = include_bytes!("../../assets/emoji-noto.bin");
static PACK_3D: &[u8] = include_bytes!("../../assets/emoji3d.bin");
static PACK_FLAT: &[u8] = include_bytes!("../../assets/emoji-flat.bin");
static PACK_OPEN: &[u8] = include_bytes!("../../assets/emoji-open.bin");

/// codepoint-sequence ("1f602", "2764-fe0f") → image bytes
fn pack_index(which: usize) -> &'static HashMap<&'static str, &'static [u8]> {
    static IDX: [std::sync::OnceLock<HashMap<&'static str, &'static [u8]>>; 4] =
        [std::sync::OnceLock::new(), std::sync::OnceLock::new(), std::sync::OnceLock::new(), std::sync::OnceLock::new()];
    IDX[which].get_or_init(|| {
        let b = [PACK_NOTO, PACK_3D, PACK_FLAT, PACK_OPEN][which];
        let mut m = HashMap::new();
        if b.len() < 8 || &b[..4] != b"LWE1" {
            return m;
        }
        let n = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        let mut p = 8;
        let mut entries = Vec::with_capacity(n);
        for _ in 0..n {
            let l = u16::from_le_bytes([b[p], b[p + 1]]) as usize;
            p += 2;
            let name = std::str::from_utf8(&b[p..p + l]).unwrap_or("");
            p += l;
            let len = u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as usize;
            p += 4;
            entries.push((name, len));
        }
        for (name, len) in entries {
            m.insert(name, &b[p..p + len]);
            p += len;
        }
        m
    })
}

fn emoji_keys(e: &str) -> [String; 3] {
    let key = |s: &str| s.chars().map(|c| format!("{:x}", c as u32)).collect::<Vec<_>>().join("-");
    let no_vs: String = e.chars().filter(|&c| c != '\u{fe0f}').collect();
    let k2 = key(&no_vs);
    [key(e), k2.clone(), format!("{k2}-fe0f")]
}

fn from_pack(which: usize, e: &str) -> Option<&'static [u8]> {
    let idx = pack_index(which);
    emoji_keys(e).iter().find_map(|k| idx.get(k.as_str()).copied())
}

/// Folder for the "Custom" emoji set.
pub(super) fn custom_emoji_dir() -> std::path::PathBuf {
    // tests on made-up data keep out of the real folder
    #[cfg(feature = "demo")]
    if let Some(d) = std::env::var_os("LITEWA_SCREENSHOT") {
        return std::path::PathBuf::from(d).join("emoji");
    }
    dirs::data_dir().unwrap_or_default().join("LiteWA").join("emoji")
}

static CUSTOM: parking_lot::Mutex<Option<HashMap<String, std::path::PathBuf>>> = parking_lot::Mutex::new(None);
static CUSTOM_BYTES: parking_lot::Mutex<Option<HashMap<String, Option<&'static [u8]>>>> = parking_lot::Mutex::new(None);

/// Looks through your own emoji and the current set ahead of time (on its own thread): opening
/// Settings used to stop for that.
pub(super) fn index_emoji() {
    std::thread::spawn(|| {
        pack_index((EMOJI_STYLE.load(std::sync::atomic::Ordering::Relaxed) as usize).min(3));
        custom_index(|_| ());
    });
}

/// Forget the folder index (after you add or change files).
pub(super) fn reload_custom_emoji() {
    *CUSTOM.lock() = None;
    *CUSTOM_BYTES.lock() = None;
}

/// The custom images: (file-name code, path), sorted.
pub(super) fn custom_emoji_list() -> Vec<(String, std::path::PathBuf)> {
    let mut v = custom_index(|m| m.iter().map(|(k, p)| (k.clone(), p.clone())).collect::<Vec<_>>());
    v.sort();
    v
}

/// Index of the folder: accepts 1f602.png, 1F602.webp, emoji_u1f602.png (Noto),
/// 1f44d-1f3fb.png / 1f44d_1f3fb.png (skin tones), in subfolders too.
fn custom_index<R>(f: impl FnOnce(&HashMap<String, std::path::PathBuf>) -> R) -> R {
    let mut g = CUSTOM.lock();
    let map = g.get_or_insert_with(|| {
        let mut m = HashMap::new();
        let mut stack = vec![custom_emoji_dir()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let ext = p.extension().and_then(|x| x.to_str()).map(|x| x.to_lowercase());
                if !matches!(ext.as_deref(), Some("png" | "webp" | "jpg" | "jpeg" | "gif")) {
                    continue;
                }
                let stem = p.file_stem().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
                let key = stem.trim_start_matches("emoji_u").trim_start_matches("u+").replace(['_', ' '], "-");
                m.entry(key).or_insert(p);
            }
        }
        m
    });
    f(map)
}

/// User-supplied emoji folder (loaded lazily, kept for the session).
fn from_custom(e: &str) -> Option<&'static [u8]> {
    let mut g = CUSTOM_BYTES.lock();
    let cache = g.get_or_insert_with(HashMap::new);
    if let Some(v) = cache.get(e) {
        return *v;
    }
    let path = custom_index(|m| emoji_keys(e).iter().find_map(|k| m.get(k).cloned()));
    let found = path.and_then(|p| std::fs::read(p).ok()).map(|b| &*Box::leak(b.into_boxed_slice()));
    cache.insert(e.to_string(), found);
    found
}

/// Image bytes (webp or png) for an emoji grapheme in the chosen set, falling back to Noto,
/// then Twemoji, when the set doesn't have it.
pub(super) fn twemoji(e: &str) -> Option<&'static [u8]> {
    emoji_in(EMOJI_STYLE.load(std::sync::atomic::Ordering::Relaxed) as usize, e)
}

/// Settings: your own emoji pictures also go on photos and stickers.
pub(super) static CUSTOM_ON_PHOTOS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The picture of an emoji for putting on a photo or sticker: yours if there is one (whichever
/// set the chats use), or never yours if that's switched off.
pub(super) fn photo_emoji(e: &str) -> Option<&'static [u8]> {
    let set = EMOJI_STYLE.load(std::sync::atomic::Ordering::Relaxed) as usize;
    if CUSTOM_ON_PHOTOS.load(std::sync::atomic::Ordering::Relaxed) {
        from_custom(e).or_else(|| emoji_in(set, e))
    } else {
        emoji_in(if set == 5 { 0 } else { set }, e)
    }
}

fn emoji_in(style: usize, e: &str) -> Option<&'static [u8]> {
    use twemoji_assets::png::PngTwemojiAsset;
    let tw = || PngTwemojiAsset::from_emoji(e).or_else(|| PngTwemojiAsset::from_emoji(&e.replace('\u{fe0f}', ""))).map(|a| a.data.0);
    let pick = match style {
        0 => from_pack(0, e),
        1 => from_pack(1, e),
        2 => from_pack(2, e),
        3 => tw(),
        4 => from_pack(3, e),
        _ => from_custom(e),
    };
    pick.or_else(|| from_pack(0, e)).or_else(tw)
}


/// Is there a picture for this emoji? Cheap: never reads a custom image file.
pub(super) fn has_emoji(e: &str) -> bool {
    use twemoji_assets::png::PngTwemojiAsset;
    if from_pack(0, e).is_some() || PngTwemojiAsset::from_emoji(e).is_some() || PngTwemojiAsset::from_emoji(&e.replace('\u{fe0f}', "")).is_some() {
        return true;
    }
    EMOJI_STYLE.load(std::sync::atomic::Ordering::Relaxed) == 5 && custom_index(|m| emoji_keys(e).iter().any(|k| m.contains_key(k)))
}

/// The fully-qualified form of an emoji ("❤" → "❤️"), so variants count as one.
pub(super) fn canonical_emoji(e: &str) -> String {
    let bare = e.replace('\u{fe0f}', "");
    for cand in [e.to_string(), format!("{e}\u{fe0f}"), bare.clone(), format!("{bare}\u{fe0f}")] {
        if let Some(x) = emojis::get(&cand) {
            return x.as_str().to_string();
        }
    }
    e.to_string()
}

pub(super) fn maybe_emoji(g: &str) -> bool {
    g.chars().any(|c| (c as u32) >= 0x2190) && twemoji(g).is_some()
}

/// Bars of a voice message's wave.
const WAVE_BARS: usize = 44;

impl App {
    pub(super) fn emoji_tex(&mut self, ctx: &egui::Context, e: &str) -> Option<TextureHandle> {
        let png = twemoji(e)?;
        self.texture(ctx, &format!("em:{e}"), 72, || Some(png.to_vec()))
    }

    /// Text with links, *formatting* and colour emoji, as one selectable label. Copying gives
    /// back exactly what's written, emoji included.
    pub(super) fn rich_text(&mut self, ui: &mut egui::Ui, text: &str, size: f32) {
        self.rich_text_tail(ui, text, size, 0.0);
    }

    /// `tail`: room to leave free after the last line (the time of a message goes there). It is
    /// only space, not characters, so it can't be selected or copied.
    pub(super) fn rich_text_tail(&mut self, ui: &mut egui::Ui, text: &str, size: f32, tail: f32) {
        let wrap = ui.available_width();
        // Emoji-only messages (up to 3) are shown big, like WhatsApp.
        let mut n = 0;
        let big = text.chars().any(|c| (c as u32) >= 0x2190)
            && text.graphemes(true).filter(|g| !g.trim().is_empty()).all(|g| {
                n += 1;
                n <= 3 && maybe_emoji(g)
            })
            && n > 0;
        let esz = if big { 42.0 } else { size * 1.3 };
        let RichJob { job, links, emoji } = rich_job(ui, text, size, esz, TEXT(), wrap);
        let galley = ui.painter().layout_job(job);
        let resp = ui.add(egui::Label::new(galley.clone()).selectable(true).sense(Sense::click_and_drag()));
        let ctx = ui.ctx().clone();
        if !emoji.is_empty() && ui.is_rect_visible(resp.rect) {
            self.paint_emoji(ui.painter(), &ctx, &emoji, &galley, resp.rect.min, esz);
        }
        if tail > 0.0 {
            let last = galley.rows.last().map(|r| r.rect().right()).unwrap_or(0.0);
            if last + tail <= wrap {
                let need = egui::Rect::from_min_max(resp.rect.min, egui::pos2(resp.rect.left() + last + tail, resp.rect.bottom()));
                ui.expand_to_include_rect(need);
            } else {
                // no room beside the last line: the time gets a line of its own
                ui.add_space(13.0);
            }
        }
        if !links.is_empty()
            && let Some(p) = resp.hover_pos()
        {
            let c = galley.cursor_from_pos(p - resp.rect.min).index.0;
            if let Some((_, url)) = links.iter().find(|(r, _)| r.contains(&c)) {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    let _ = open::that_detached(url);
                }
                resp.on_hover_text(url.trim_start_matches("mailto:").trim_start_matches("tel:"));
            }
        }
    }

    /// Colour emoji over the room `append_emoji` kept for them: (char index, emoji).
    pub(super) fn paint_emoji(&mut self, p: &egui::Painter, ctx: &egui::Context, emoji: &[(usize, String)], galley: &egui::Galley, origin: egui::Pos2, esz: f32) {
        for (at, e) in emoji {
            let r = galley.pos_from_cursor(egui::text::CCursor::new(*at));
            let c = origin + Vec2::new(r.left() + esz / 2.0, r.center().y);
            if let Some(t) = self.emoji_tex(ctx, e) {
                p.image(t.id(), egui::Rect::from_center_size(c, Vec2::splat(esz * 0.94)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
        }
    }

    /// One line of text with colour emoji, painted at `left_center`, cut with "…" at `max_w`.
    /// Returns the painted width.
    pub(super) fn paint_line(&mut self, ui: &egui::Ui, left_center: egui::Pos2, text: &str, font: FontId, color: Color32, max_w: f32) -> f32 {
        let line = text.lines().next().unwrap_or("");
        let p = ui.painter().clone();
        let has_emoji = line.chars().any(|c| (c as u32) >= 0x2190);
        if !has_emoji {
            let g = one_line_font(&p, line, max_w, font, color);
            let w = g.size().x;
            p.galley(egui::pos2(left_center.x, left_center.y - g.size().y / 2.0), g, color);
            return w;
        }
        let ctx = ui.ctx().clone();
        let esz = font.size * 1.18;
        let ell = p.layout_no_wrap("…".into(), font.clone(), color).size().x;
        let mut x = left_center.x;
        let end = left_center.x + max_w;
        let mut run = String::new();
        let mut out_of_room = false;
        let flush = |run: &mut String, x: &mut f32, out: &mut bool| {
            if run.is_empty() || *out {
                run.clear();
                return;
            }
            let g = p.layout_no_wrap(std::mem::take(run), font.clone(), color);
            if *x + g.size().x > end {
                let room = (end - *x).max(0.0);
                let g2 = one_line_font(&p, &g.job.text, room, font.clone(), color);
                let w = g2.size().x;
                p.galley(egui::pos2(*x, left_center.y - g2.size().y / 2.0), g2, color);
                *x += w;
                *out = true;
            } else {
                let w = g.size().x;
                p.galley(egui::pos2(*x, left_center.y - g.size().y / 2.0), g, color);
                *x += w;
            }
        };
        for g in line.graphemes(true) {
            if out_of_room {
                break;
            }
            if maybe_emoji(g) {
                flush(&mut run, &mut x, &mut out_of_room);
                if out_of_room {
                    break;
                }
                if x + esz > end - ell {
                    p.text(egui::pos2(x, left_center.y), Align2::LEFT_CENTER, "…", font.clone(), color);
                    x += ell;
                    out_of_room = true;
                    break;
                }
                if let Some(t) = self.emoji_tex(&ctx, g) {
                    egui::Image::new(&t).paint_at(ui, egui::Rect::from_min_size(egui::pos2(x + 1.0, left_center.y - esz / 2.0), Vec2::splat(esz)));
                }
                x += esz + 2.0;
            } else {
                run.push_str(g);
            }
        }
        flush(&mut run, &mut x, &mut out_of_room);
        x - left_center.x
    }

    fn add_recent_emoji(&mut self, e: &str) {
        self.recent_emojis.retain(|x| x != e);
        self.recent_emojis.insert(0, e.to_string());
        self.recent_emojis.truncate(36);
        let _ = db::kv_set(&self.db, "recent_emojis", &self.recent_emojis.join("\u{1f}"));
    }

    /// Emoji & stickers: a card that floats above the message box (closes on Esc or a click
    /// outside), with a search on top and a category bar at the bottom.
    pub(super) fn picker_popup(&mut self, ctx: &egui::Context, chat: &str) {
        let open = self.picker.is_some();
        if !open {
            // closed: next time it opens, "Frequently used" is put in its new order
            self.emoji_shown = None;
            self.emoji_sections = None;
            self.picker_top = None;
            return;
        }
        let tab = self.picker.unwrap_or(self.picker_last);
        let screen = ctx.content_rect();
        let anchor = self.picker_anchor.unwrap_or(egui::Rect::from_min_size(egui::pos2(screen.left() + 20.0, screen.bottom() - 60.0), Vec2::splat(30.0)));
        let size = Vec2::new(430.0f32.min(screen.width() - 24.0), 460.0f32.min(anchor.top() - screen.top() - 24.0).max(240.0));
        let left = (anchor.left() - 10.0).clamp(screen.left() + 8.0, screen.right() - size.x - 8.0);
        // The message box grows upwards as it fills. The picker then gives way at its bottom edge
        // and its top stays put, so the emoji under the mouse doesn't move between two clicks.
        let bottom = anchor.top() - 14.0;
        let mut top = bottom - size.y;
        match self.picker_top {
            Some((y, h)) if h == screen.height() && (240.0..=size.y + 120.0).contains(&(bottom - y)) => top = y,
            _ => self.picker_top = Some((top, screen.height())),
        }
        let size = Vec2::new(size.x, bottom - top);
        let rect = egui::Rect::from_min_size(egui::pos2(left, top), size);
        // pours out of the emoji button
        flow::from(ctx, egui::Id::unique("picker_card"), egui::Rect::from_center_size(egui::pos2(anchor.center().x, rect.bottom() - 10.0), Vec2::splat(19.0)));
        let area = egui::Area::new(egui::Id::unique("picker_card"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let lk = look();
                let radius = (lk.card as f32 + 4.0).min(18.0);
                let p = ui.painter().clone();
                // card: glass in Liquid Glass, the style's surface everywhere else
                if style::style() == 1 {
                    p.rect_filled(rect, radius, style::popup_fill());
                } else {
                    if style::shadows() {
                        p.add(egui::epaint::Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(if light() { 45 } else { 120 }) }.as_shape(rect, CornerRadius::same(radius as u8)));
                    }
                    p.rect_filled(rect, radius, SIDEBAR().to_opaque());
                }
                p.rect_stroke(rect, radius, Stroke::new(1.0, LINE()), egui::StrokeKind::Inside);
                let inner = rect.shrink(10.0);
                ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                    ui.set_clip_rect(inner);
                    // header: Emoji | Stickers
                    ui.horizontal(|ui| {
                        let cur = if tab == PickerTab::Emoji { 0 } else { 1 };
                        if let Some(v) = segmented(ui, "picker_tab", &["Emoji", "Stickers"], cur) {
                            let t = if v == 0 { PickerTab::Emoji } else { PickerTab::Stickers };
                            self.picker = Some(t);
                            self.picker_last = t;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_btn(ui, icons::X, 16.0, "Close (Esc)", false).clicked() {
                                self.picker = None;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    match tab {
                        PickerTab::Emoji => self.emoji_tab(ui, ctx),
                        PickerTab::Stickers => self.sticker_tab(ui, ctx, chat),
                    }
                });
            });
        let card = area.response.rect.union(rect);
        if open {
            let esc = ctx.input(|i| i.key_pressed(Key::Escape));
            let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.press_origin().is_some_and(|p| !card.contains(p) && !anchor.expand(4.0).contains(p)));
            // a sticker maker or confirm dialog opened from the picker counts as inside
            if (esc || outside) && self.sticker_maker.is_none() && self.confirm.is_none() {
                self.picker = None;
            }
        }
    }

    fn emoji_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // header row: search + skin tone
        let tone = SKIN_TONE.load(std::sync::atomic::Ordering::Relaxed);
        ui.horizontal(|ui| {
            let w = ui.available_width() - 40.0;
            ui.allocate_ui(Vec2::new(w, 34.0), |ui| search_pill(ui, &mut self.emoji_search, "emoji_search", "Search emoji"));
            let hand = tone_variant("👋", tone);
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 9.0, SELECTED());
            }
            if let Some(t) = self.emoji_tex(ctx, &hand) {
                egui::Image::new(&t).paint_at(ui, r.shrink(7.0));
            }
            let resp = resp.on_hover_text("Skin tone");
            egui::Popup::menu(&resp).align(egui::RectAlign::BOTTOM_END).show(|ui| {
                ui.horizontal(|ui| {
                    for i in 0..6u8 {
                        let e = tone_variant("👋", i);
                        let (r, rr) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
                        if i == tone || rr.hovered() {
                            ui.painter().rect_filled(r, 8.0, if i == tone { ACCENT().gamma_multiply(0.3) } else { SELECTED() });
                        }
                        if let Some(t) = self.emoji_tex(ctx, &e) {
                            egui::Image::new(&t).paint_at(ui, r.shrink(6.0));
                        }
                        if rr.clicked() {
                            SKIN_TONE.store(i, std::sync::atomic::Ordering::Relaxed);
                            let _ = db::kv_set(&self.db, "skin_tone", &i.to_string());
                            ui.close();
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);
        let q = self.emoji_search.trim().to_lowercase();
        // sections: (title, group index for the bar, emoji) — built once per search/tone/set
        let key = format!("{q}\u{1f}{tone}\u{1f}{}", EMOJI_STYLE.load(std::sync::atomic::Ordering::Relaxed));
        if let Some((k, v)) = &self.emoji_sections
            && *k == key
        {
            let v = v.clone();
            return self.emoji_tab_body(ui, ctx, &q, v);
        }
        let sections: Vec<(String, usize, Vec<String>)> = if !q.is_empty() {
            let hits: Vec<String> = emojis::iter()
                .filter(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
                .filter(|e| e.name().contains(&q) || e.shortcodes().any(|s| s.contains(&q)))
                .map(|e| tone_variant(e.as_str(), tone))
                .filter(|e| has_emoji(e))
                .collect();
            vec![(format!("Results ({})", hits.len()), usize::MAX, hits)]
        } else {
            let mut v = vec![];
            // Frequently used: what you picked here, then what you really use in WhatsApp
            // (your sent messages and reactions from every device, and the phone's list if it sends one)
            if self.emoji_freq.is_none() {
                let me = self.me.as_ref().map(|m| m.0.clone()).unwrap_or_default();
                let conn = &self.db;
                let mut list: Vec<String> = db::kv_get(conn, "wa_recent_emoji").map(|s| s.split('\u{1f}').filter(|x| !x.is_empty()).map(String::from).collect()).unwrap_or_default();
                list.extend(crate::db_extra::emoji_usage(conn, &me, |g| emojis::get(g).is_some()));
                self.emoji_freq = Some(list);
            }
            let mut freq: Vec<String> = vec![];
            // the order it had when the picker opened: picking an emoji must not move it away
            let recent = self.emoji_shown.get_or_insert_with(|| self.recent_emojis.clone());
            for e in recent.iter().chain(self.emoji_freq.iter().flatten()) {
                // kept as you used them (skin tones included), but ❤ and ❤️ are the same heart
                let e = canonical_emoji(e);
                if !freq.contains(&e) && has_emoji(&e) {
                    freq.push(e);
                }
            }
            freq.truncate(27);
            if !freq.is_empty() {
                v.push(("Frequently used".to_string(), 0, freq));
            }
            for (gi, (_, g)) in GROUPS.iter().enumerate() {
                let Some(g) = g else { continue };
                let list = g
                    .emojis()
                    .filter(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
                    .map(|e| tone_variant(e.as_str(), tone))
                    .filter(|e| has_emoji(e))
                    .collect();
                v.push((group_title(*g), gi, list));
            }
            v
        };
        let sections = std::sync::Arc::new(sections);
        self.emoji_sections = Some((key, sections.clone()));
        self.emoji_tab_body(ui, ctx, &q, sections)
    }

    fn emoji_tab_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, q: &str, sections: std::sync::Arc<Vec<(String, usize, Vec<String>)>>) {
        let q = q.to_string();
        let bar_h = 40.0;
        let foot_h = 30.0;
        let body_h = (ui.available_height() - bar_h - foot_h - 6.0).max(60.0);
        let mut picked = None;
        let mut hovered: Option<String> = None;
        let jump = self.emoji_jump.take();
        let mut current = usize::MAX;
        ui.allocate_ui(Vec2::new(ui.available_width(), body_h), |ui| {
            if sections.iter().all(|s| s.2.is_empty()) {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("No emoji found").color(MUTED())));
                ui.allocate_space(ui.available_size());
                return;
            }
            scroller::elastic(ui, ("emoji_all", q.is_empty()), egui::ScrollArea::vertical().id_salt(("emoji_all", q.is_empty())).auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
                let view = ui.clip_rect();
                let cols = ((ui.available_width() / 42.0) as usize).max(1);
                let cell = ui.available_width() / cols as f32;
                for (title, gi, list) in sections.iter() {
                    if list.is_empty() {
                        continue;
                    }
                    let (hr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                    ui.painter().text(hr.left_center() + Vec2::new(4.0, 2.0), Align2::LEFT_CENTER, title, bold(12.5), MUTED());
                    if jump == Some(*gi) {
                        ui.scroll_to_rect(hr, Some(Align::TOP));
                    }
                    if hr.top() <= view.top() + 30.0 || current == usize::MAX {
                        current = *gi;
                    }
                    for row in list.chunks(cols) {
                        let (rr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), cell), Sense::hover());
                        if !ui.is_rect_visible(rr) {
                            continue;
                        }
                        for (i, e) in row.iter().enumerate() {
                            let r = egui::Rect::from_min_size(rr.min + Vec2::new(i as f32 * cell, 0.0), Vec2::splat(cell));
                            let resp = ui.interact(r, egui::Id::unique(("em", title.as_str(), e.as_str())), Sense::click());
                            let hov = self.anim_hover(ctx, ("emh", e.as_str()), resp.hovered());
                            if hov > 0.0 {
                                ui.painter().rect_filled(r.shrink(2.0), 9.0, SELECTED().gamma_multiply(hov));
                            }
                            if let Some(t) = self.emoji_tex(ctx, e) {
                                egui::Image::new(&t).paint_at(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(26.0 + 4.0 * hov)));
                            }
                            if resp.hovered() {
                                hovered = Some(e.clone());
                            }
                            if resp.clicked() {
                                picked = Some(e.clone());
                            }
                        }
                    }
                    ui.add_space(4.0);
                }
            }));
        });
        // footer: what you're pointing at
        let (foot, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), foot_h), Sense::hover());
        if let Some(e) = hovered.as_deref() {
            if let Some(t) = self.emoji_tex(ctx, e) {
                egui::Image::new(&t).paint_at(ui, egui::Rect::from_center_size(foot.left_center() + Vec2::new(14.0, 0.0), Vec2::splat(22.0)));
            }
            let info = emojis::get(e);
            let name = info.map(|i| i.name().to_string()).unwrap_or_default();
            let code = info.and_then(|i| i.shortcode()).map(|c| format!("  :{c}:")).unwrap_or_default();
            ui.painter().text(foot.left_center() + Vec2::new(32.0, 0.0), Align2::LEFT_CENTER, format!("{name}{code}"), FontId::proportional(13.0), TEXT());
        } else {
            ui.painter().text(foot.left_center() + Vec2::new(4.0, 0.0), Align2::LEFT_CENTER, "Point at an emoji to see its name", FontId::proportional(12.0), MUTED());
        }
        // category bar: jumps to a section, follows the scroll
        let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::hover());
        ui.painter().line_segment([bar.left_top(), bar.right_top()], Stroke::new(1.0, LINE()));
        let n = GROUPS.len();
        let w = bar.width() / n as f32;
        if q.is_empty() && current != usize::MAX {
            let hl = egui::Rect::from_center_size(egui::pos2(bar.left() + w * (current as f32 + 0.5), bar.center().y + 2.0), Vec2::new(34.0, 30.0));
            let tint = ACCENT().gamma_multiply(if light() { 0.18 } else { 0.25 });
            let (hl, moving) = flow::travel(ctx, egui::Id::unique("emoji_cat"), bar.min, hl, Tuning::new(0.34, 0.78));
            if style::real_glass() {
                ui.painter().add(style::selection_glass(hl, 9.0, tint, moving));
            } else {
                ui.painter().rect_filled(hl, 9.0, tint);
            }
        }
        for (i, (icon, _)) in GROUPS.iter().enumerate() {
            let r = egui::Rect::from_min_size(egui::pos2(bar.left() + w * i as f32, bar.top() + 2.0), Vec2::new(w, bar_h - 2.0));
            let resp = ui.interact(r, egui::Id::unique(("ecat", i)), Sense::click());
            let sel = current == i && q.is_empty();
            if let Some(t) = self.emoji_tex(ctx, icon) {
                let a = if sel || resp.hovered() { 255 } else { 140 };
                egui::Image::new(&t).tint(Color32::from_white_alpha(a)).paint_at(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(20.0)));
            }
            let tip = if i == 0 { "Frequently used".to_string() } else { GROUPS[i].1.map(group_title).unwrap_or_default() };
            if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.emoji_search.clear();
                self.emoji_jump = Some(i);
            }
        }
        if let Some(e) = picked {
            if let Some(id) = self.react_picker.take() {
                // picking an emoji to react with (from the "+" in the right-click menu)
                if let Some(chat) = self.open.clone() {
                    let _ = self.cmd.send(Cmd::React { chat, id, emoji: e.clone() });
                }
                self.add_recent_emoji(&e);
                self.picker = None;
                return;
            }
            self.insert_at_caret(ctx, &e);
            self.add_recent_emoji(&e);
            ctx.memory_mut(|m| m.request_focus(egui::Id::unique("composer")));
        }
    }

    /// Puts `what` where the caret is in the message box (or over the selected text).
    fn insert_at_caret(&mut self, ctx: &egui::Context, what: &str) {
        let id = egui::Id::unique("composer");
        let n = self.composer.chars().count();
        let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        let (a, b) = match st.cursor.char_range() {
            Some(r) => {
                let (x, y) = (r.primary.index.0.min(n), r.secondary.index.0.min(n));
                (x.min(y), x.max(y))
            }
            None => (n, n),
        };
        let byte = |i: usize| self.composer.char_indices().nth(i).map(|(b, _)| b).unwrap_or(self.composer.len());
        let range = byte(a)..byte(b);
        self.composer.replace_range(range, what);
        #[cfg(feature = "demo")]
        eprintln!("COMPOSER {:?}", self.composer);
        let caret = egui::text::CCursor::new(a + what.chars().count());
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(caret)));
        st.store(ctx, id);
    }

    fn sticker_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, chat: &str) {
        // Favorites, then the stickers *you* sent (newest first), then installed packs.
        // stickers that failed to download or don't decode are left out entirely
        let stickers: Vec<db::StickerRow> = self
            .stickers
            .iter()
            .filter(|s| !self.sticker_failed.contains(&s.sha) && !self.bad_images.contains(&format!("st:{}", s.sha)))
            .filter(|s| s.path.as_ref().is_none_or(|p| std::path::Path::new(p).exists()))
            .cloned()
            .collect();
        let favs: Vec<db::StickerRow> = stickers.iter().filter(|s| s.favorite).cloned().collect();
        let recent: Vec<db::StickerRow> = stickers.into_iter().filter(|s| !s.favorite).collect();
        let packs = self.packs.clone();
        let mut action: Option<Cmd> = None;
        let mut make = false;
        let bar_h = 44.0;
        let body_h = (ui.available_height() - bar_h - 4.0).max(60.0);
        let jump = self.sticker_jump.take();
        let mut in_view: Option<String> = None;
        ui.allocate_ui(Vec2::new(ui.available_width(), body_h), |ui| {
            scroller::elastic(ui, "sticker_grid", egui::ScrollArea::vertical().id_salt("sticker_grid").auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
                let view = ui.clip_rect();
                let mut section = |ui: &mut egui::Ui, key: &str, glyph: &str, title: &str, extra: Option<&mut dyn FnMut(&mut egui::Ui)>| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
                    paint_icon(ui.painter(), r.left_center() + Vec2::new(8.0, 0.0), glyph, 14.0, MUTED(), false);
                    ui.painter().text(r.left_center() + Vec2::new(22.0, 0.0), Align2::LEFT_CENTER, title, bold(12.5), MUTED());
                    if let Some(f) = extra {
                        ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)), |ui| f(ui));
                    }
                    if jump.as_deref() == Some(key) {
                        ui.scroll_to_rect(r, Some(Align::TOP));
                    }
                    if r.top() <= view.top() + 40.0 || in_view.is_none() && r.top() < view.bottom() {
                        in_view = Some(key.to_string());
                    }
                };
                // which comes first is a choice (button on the first header)
                let recent_first = self.recent_first;
                let mut flip = false;
                for which in if recent_first { ["recent", "fav"] } else { ["fav", "recent"] } {
                    let first = which == if recent_first { "recent" } else { "fav" };
                    let mut btn = |ui: &mut egui::Ui| {
                        let other = if recent_first { "Favorites first" } else { "Recent first" };
                        let r = ui.add(egui::Button::new(RichText::new(format!("{}  {other}", icons::ARROWS_CLOCKWISE)).size(11.5).color(MUTED())).frame(false));
                        if r.on_hover_text("Swap the order of Favorites and Recent").clicked() {
                            flip = true;
                        }
                    };
                    let extra: Option<&mut dyn FnMut(&mut egui::Ui)> = if first { Some(&mut btn) } else { None };
                    if which == "fav" {
                        section(ui, "fav", icons::STAR, "Favorites", extra);
                        if favs.is_empty() {
                            ui.label(RichText::new("Right-click a sticker → Add to favourites. To bring in the ones from your phone, press the circular-arrow button at the bottom.").size(12.0).color(MUTED()));
                            ui.add_space(4.0);
                        } else {
                            self.sticker_grid(ui, ctx, &favs, chat, &mut action);
                        }
                    } else {
                        section(ui, "recent", icons::CLOCK, "Recent", extra);
                        if recent.is_empty() {
                            ui.label(RichText::new("Stickers you send show up here.").size(12.0).color(MUTED()));
                        } else {
                            self.sticker_grid(ui, ctx, &recent, chat, &mut action);
                        }
                    }
                }
                if flip {
                    self.recent_first = !self.recent_first;
                    let _ = db::kv_set(&self.db, "stickers_recent_first", if self.recent_first { "1" } else { "0" });
                }
                for (id, name, items) in &packs {
                    let mut remove = false;
                    let mut btn = |ui: &mut egui::Ui| {
                        if icon_btn(ui, icons::TRASH, 13.0, "Remove this pack", false).clicked() {
                            remove = true;
                        }
                    };
                    section(ui, &format!("pack{id}"), icons::STICKER, name, Some(&mut btn));
                    if remove {
                        self.confirm = Some(super::features::Confirm::RemovePack(*id, name.clone()));
                    }
                    self.pack_grid(ui, ctx, items, chat, &mut action);
                }
                ui.add_space(8.0);
            }));
        });
        // bottom bar: jump to a section, make a sticker, import packs
        let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::hover());
        ui.painter().line_segment([bar.left_top(), bar.right_top()], Stroke::new(1.0, LINE()));
        let mut x = bar.left() + 2.0;
        let cy = bar.center().y + 2.0;
        let cur = in_view.unwrap_or_else(|| if self.recent_first { "recent".into() } else { "fav".into() });
        let mut tabs: Vec<(String, Option<String>, &str, String)> = vec![
            ("fav".into(), None, icons::STAR, "Favorites".into()),
            ("recent".into(), None, icons::CLOCK, "Recent".into()),
        ];
        if self.recent_first {
            tabs.swap(0, 1);
        }
        for (id, name, items) in &packs {
            tabs.push((format!("pack{id}"), items.first().cloned(), icons::STICKER, name.clone()));
        }
        let right_w = 3.0 * 38.0;
        for (key, thumb, glyph, tip) in tabs {
            if x + 36.0 > bar.right() - right_w {
                break;
            }
            let r = egui::Rect::from_center_size(egui::pos2(x + 18.0, cy), Vec2::splat(34.0));
            let resp = ui.interact(r, egui::Id::unique(("stab", &key)), Sense::click());
            let sel = cur == key;
            if sel || resp.hovered() {
                ui.painter().rect_filled(r, 9.0, if sel { ACCENT().gamma_multiply(if light() { 0.18 } else { 0.25 }) } else { SELECTED() });
            }
            match thumb {
                Some(p) => {
                    let p2 = p.clone();
                    if let Some(t) = self.texture(ctx, &format!("pk:{p}"), 160, move || std::fs::read(p2).ok()) {
                        egui::Image::new(&t).paint_at(ui, r.shrink(5.0));
                    }
                }
                None => paint_icon(ui.painter(), r.center(), glyph, 18.0, if sel { ACCENT() } else { MUTED() }, sel),
            }
            if resp.on_hover_text(tip).clicked() {
                self.sticker_jump = Some(key);
            }
            x += 38.0;
        }
        let mut rx = bar.right() - 18.0;
        for (glyph, tip, what) in [
            (icons::DOWNLOAD_SIMPLE, "Import a sticker pack (folder, .zip, .wastickers)", 1),
            (icons::ARROW_CLOCKWISE, "Get favourites from my phone", 2),
            (icons::SPARKLE, "Make a moving sticker from a GIF or video", 3),
            (icons::PLUS, "Make a sticker from a photo", 0),
        ] {
            let r = egui::Rect::from_center_size(egui::pos2(rx, cy), Vec2::splat(34.0));
            let resp = ui.interact(r, egui::Id::unique(("sbtn", what)), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 9.0, SELECTED());
            }
            paint_icon(ui.painter(), r.center(), glyph, 18.0, if what == 0 { ACCENT() } else { MUTED() }, false);
            let resp = resp.on_hover_text(tip);
            if resp.clicked() {
                if what == 0 {
                    make = true;
                } else if what == 3 {
                    if let Some(src) = rfd::FileDialog::new().add_filter("GIFs and videos", &media::pictures_and_videos()).pick_file() {
                        let mut sm = sticker_maker::StickerMaker::new();
                        sm.open(src, self.repaint_fn());
                        self.sticker_maker = Some(sm);
                        self.picker = None;
                    }
                } else if what == 2 {
                    self.toast("Asking your phone for your favourite stickers…".into());
                    action = Some(Cmd::ResyncFavorites);
                } else {
                    let mut chosen = None;
                    resp.ctx.memory_mut(|_| {});
                    if let Some(f) = rfd::FileDialog::new().add_filter("Sticker pack", &["zip", "wastickers"]).set_title("Pick a .zip/.wastickers pack (Cancel to pick a folder instead)").pick_file() {
                        chosen = Some(f);
                    } else if let Some(d) = rfd::FileDialog::new().set_title("Pick a folder of stickers").pick_folder() {
                        chosen = Some(d);
                    }
                    if let Some(c) = chosen {
                        action = Some(Cmd::ImportPack(c));
                    }
                }
            }
            rx -= 38.0;
        }
        if make {
            self.sticker_maker = Some(sticker_maker::StickerMaker::new());
        }
        if let Some(c) = action {
            if matches!(c, Cmd::ImportPack(_)) {
                self.toast("Importing pack…".into());
            }
            let refresh = matches!(c, Cmd::StickerRemove(_) | Cmd::StickerFavorite { .. } | Cmd::RemovePack(_));
            let close = matches!(c, Cmd::SendSticker { .. } | Cmd::SendNewSticker { .. });
            let _ = self.cmd.send(c);
            if refresh {
                self.stickers_dirty = true;
            }
            if close && !ctx.input(|i| i.modifiers.shift) {
                // sent: close the card (hold Shift to send several)
                self.picker = None;
            }
        }
    }

    fn pack_grid(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, items: &[String], chat: &str, action: &mut Option<Cmd>) {
        let cols = ((ui.available_width() / 96.0) as usize).max(3);
        let cell = ui.available_width() / cols as f32;
        for row in items.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for p in row {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let hov = self.anim_hover(ctx, ("pk_h", p.as_str()), resp.hovered());
                    if hov > 0.0 {
                        ui.painter().rect_filled(r.shrink(3.0), 12.0, SELECTED().gamma_multiply(hov));
                    }
                    let p2 = p.clone();
                    let tex = if self.autoplay { self.anim_frame(ctx, &format!("panim:{p}"), p, 160) } else { None }
                        .or_else(|| self.texture(ctx, &format!("pk:{p}"), 160, || std::fs::read(p2).ok()));
                    let inner = r.shrink(10.0 - 3.0 * hov);
                    if let Some(t) = tex {
                        if resp.clicked() {
                            self.launch_picture(inner, &t);
                        }
                        let s = t.size_vec2();
                        let k = (inner.width() / s.x).min(inner.height() / s.y);
                        egui::Image::new(&t).paint_at(ui, egui::Rect::from_center_size(inner.center(), s * k));
                    } else {
                        fx::shimmer(ui, r.shrink(16.0), 10.0);
                    }
                    if resp.clicked() {
                        *action = Some(Cmd::SendNewSticker { chat: Some(chat.to_string()), path: PathBuf::from(p), sound: None });
                    }
                }
            });
        }
    }

    fn sticker_grid(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, list: &[db::StickerRow], chat: &str, action: &mut Option<Cmd>) {
        let cols = ((ui.available_width() / 96.0) as usize).max(3);
        let cell = ui.available_width() / cols as f32;
        for row in list.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for st in row {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
                    let visible = ui.is_rect_visible(r);
                    if !visible {
                        continue;
                    }
                    let hov = self.anim_hover(ctx, ("stk_h", &st.sha), resp.hovered());
                    if hov > 0.0 {
                        ui.painter().rect_filled(r.shrink(3.0), 12.0, SELECTED().gamma_multiply(hov));
                    }
                    let tex = match &st.path {
                        Some(p) => {
                            let p = p.clone();
                            self.texture(ctx, &format!("st:{}", st.sha), 160, || std::fs::read(p).ok())
                        }
                        None => {
                            if self.sticker_requested.insert(st.sha.clone()) {
                                let _ = self.cmd.send(Cmd::DownloadSticker(st.sha.clone()));
                            }
                            None
                        }
                    };
                    let inner = r.shrink(10.0 - 3.0 * hov);
                    match tex {
                        Some(t) => {
                            if resp.clicked() {
                                self.launch_picture(inner, &t);
                            }
                            let s = t.size_vec2();
                            let k = (inner.width() / s.x).min(inner.height() / s.y);
                            egui::Image::new(&t).paint_at(ui, egui::Rect::from_center_size(inner.center(), s * k));
                        }
                        None => fx::shimmer(ui, r.shrink(16.0), 10.0),
                    }

                    if resp.clicked() {
                        *action = Some(Cmd::SendSticker { chat: chat.to_string(), sha: st.sha.clone() });
                    }
                    let fav = st.favorite;
                    let sha = st.sha.clone();
                    resp.context_menu(|ui| {
                        if menu_item(ui, icons::STAR, if fav { "Remove from favorites" } else { "Add to favorites" }, false) {
                            *action = Some(Cmd::StickerFavorite { sha: sha.clone(), on: !fav });
                            ui.close();
                        }
                        if !fav && menu_item(ui, icons::TRASH, "Remove from recents", true) {
                            *action = Some(Cmd::StickerRemove(sha.clone()));
                            ui.close();
                        }
                    });
                }
            });
        }
    }

    pub(super) fn recording_bar(&mut self, ui: &mut egui::Ui, chat: &str) {
        let Some(rec) = &self.recorder else { return };
        let secs = rec.elapsed().as_secs();
        let levels = rec.levels.clone();
        let mut action = 0; // 1 cancel, 2 send
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(RichText::new("\u{E4A6}").size(20.0)).frame(false)).on_hover_text("Cancel").clicked() {
                action = 1;
            }
            // breathes like the light of a recorder
            let k = 0.55 + 0.45 * (ui.input(|i| i.time) * 3.2).cos() as f32;
            ui.label(RichText::new("●").color(Color32::from_rgb(0xea, 0x00, 0x38).gamma_multiply(k)));
            ui.label(RichText::new(format!("{}:{:02}", secs / 60, secs % 60)).size(16.0).color(TEXT()));
            let w = (ui.available_width() - 60.0).max(40.0);
            // what the microphone hears, running in from the right
            let (r, _) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::hover());
            let levels = levels.lock();
            const STEP: f32 = 5.0;
            let n = levels.len();
            let run = motion::go(ui.ctx(), egui::Id::unique("rec_run"), n as f32, Tuning::new(0.18, 1.0)).0;
            let p = ui.painter().with_clip_rect(r);
            for i in (n.saturating_sub((w / STEP) as usize + 2))..n {
                let x = r.right() - 2.0 - (run - i as f32) * STEP;
                let fade = ((x - r.left()) / 60.0).clamp(0.0, 1.0);
                let h = 3.0 + levels[i] * (r.height() - 4.0);
                p.rect_filled(egui::Rect::from_center_size(egui::pos2(x, r.center().y), Vec2::new(3.0, h)), 1.5, ACCENT().gamma_multiply(fade));
            }
            drop(levels);
            let (r, b) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
            ui.painter().circle_filled(r.center(), 16.0, ACCENT());
            let o = r.center();
            ui.painter().add(egui::Shape::convex_polygon(
                vec![o + Vec2::new(-6.0, -7.0), o + Vec2::new(8.0, 0.0), o + Vec2::new(-6.0, 7.0), o + Vec2::new(-3.0, 0.0)],
                Color32::WHITE,
                Stroke::NONE,
            ));
            if b.on_hover_text("Send voice message").clicked() {
                action = 2;
            }
        });
        ui.ctx().request_repaint();
        match action {
            1 => self.recorder = None,
            2 => {
                if let Some(rec) = self.recorder.take() {
                    match rec.finish() {
                        Ok(Some(note)) => {
                            let _ = self.cmd.send(Cmd::SendVoice { chat: chat.to_string(), note });
                            self.launch(fx::From::Button, None);
                            self.scroll_bottom = true;
                        }
                        Ok(None) => self.toast("Voice message too short".into()),
                        Err(e) => self.toast(format!("Recording failed: {e:#}")),
                    }
                }
            }
            _ => {}
        }
    }

    /// Plays a voice message from `frac` of the way (read and decoded on a thread of its own:
    /// long ones take a moment).
    fn play_voice(&mut self, ctx: &egui::Context, id: &str, path: &str, frac: f32) {
        if let Some((i, f, _)) = &mut self.voice_load
            && i == id
        {
            *f = frac;
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (p, ctx) = (path.to_string(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::read(p).ok().and_then(|b| voice::decode_ogg(&b).ok()));
            ctx.request_repaint();
        });
        self.voice_load = Some((id.to_string(), frac, rx));
    }

    /// The real sound of voice message `m` as bars; None while it's being worked out.
    fn voice_wave(&mut self, ctx: &egui::Context, m: &MsgRow) -> Option<(Arc<Vec<f32>>, Moment)> {
        while let Ok((id, from_file, wave)) = self.wave_rx.1.try_recv() {
            // the sender's wave never replaces the one from the sound itself
            if from_file || !self.waves.get(&id).is_some_and(|w| w.1.is_some()) {
                self.waves.insert(id, (from_file, Some((Arc::new(wave), Moment::now()))));
            }
        }
        let have = self.waves.get(&m.id);
        if have.is_none_or(|w| !w.0 && m.media_path.is_some()) {
            let shown = have.and_then(|w| w.1.clone());
            let from_file = m.media_path.is_some();
            let sent: Option<Vec<u8>> = self.db.query_row("SELECT media FROM messages WHERE chat = ?1 AND id = ?2", [&m.chat, &m.id], |r| r.get(0)).ok().flatten();
            let (tx, id, path, ctx) = (self.wave_rx.0.clone(), m.id.clone(), m.media_path.clone(), ctx.clone());
            decode_pool(move || {
                let file = path.and_then(|p| std::fs::read(p).ok()).and_then(|b| voice::decode_ogg(&b).ok());
                let wave = match file {
                    Some(pcm) => voice::wave(&pcm, WAVE_BARS),
                    None => voice::wave_from_sender(&sent.and_then(|b| crate::backend::sent_waveform(&b)).unwrap_or_default(), WAVE_BARS),
                };
                let _ = tx.send((id, from_file, wave));
                ctx.request_repaint();
            });
            self.waves.insert(m.id.clone(), (from_file, shown));
        }
        self.waves.get(&m.id).and_then(|w| w.1.clone())
    }

    pub(super) fn voice_player_ui(&mut self, ui: &mut egui::Ui, m: &MsgRow, actions: &mut Vec<Action>) {
        // the one you started has been read
        if self.voice_load.as_ref().is_some_and(|l| l.0 == m.id)
            && let Ok(pcm) = self.voice_load.as_ref().unwrap().2.try_recv()
        {
            let (_, frac, _) = self.voice_load.take().unwrap();
            match (pcm, &m.media_path) {
                (Some(pcm), _) => match voice::Player::start(m.id.clone(), pcm, self.repaint_fn()) {
                    Ok(p) => {
                        p.set_speed(self.voice_speed);
                        if frac > 0.0 {
                            p.seek(frac);
                        }
                        self.sticker_player = None;
                        self.player = Some(p);
                    }
                    Err(e) => self.toast(format!("Playback: {e:#}")),
                },
                (None, Some(path)) => actions.push(Action::Open(path.clone())), // not ogg/opus: system player
                _ => {}
            }
        }
        let playing = self.player.as_ref().filter(|p| p.id == m.id);
        let (progress, label, is_playing) = match playing {
            Some(p) => {
                let pos = p.position();
                let frac = (pos.as_secs_f32() / p.total.as_secs_f32().max(0.1)).min(1.0);
                (frac, format!("{}:{:02}", pos.as_secs() / 60, pos.as_secs() % 60), !p.is_paused())
            }
            None => (0.0, m.text.clone(), false),
        };
        let busy = self.downloads.contains(&m.id);
        let playing_here = self.player.as_ref().is_some_and(|p| p.id == m.id);
        ui.horizontal(|ui| {
            let (r, b) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
            let o = r.center();
            let c = TEXT();
            if busy {
                ui.put(r, egui::Spinner::new());
            } else if is_playing {
                ui.painter().rect_filled(egui::Rect::from_center_size(o - Vec2::new(4.0, 0.0), Vec2::new(4.0, 14.0)), 1.0, c);
                ui.painter().rect_filled(egui::Rect::from_center_size(o + Vec2::new(4.0, 0.0), Vec2::new(4.0, 14.0)), 1.0, c);
            } else {
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![o + Vec2::new(-5.0, -8.0), o + Vec2::new(9.0, 0.0), o + Vec2::new(-5.0, 8.0)],
                    c,
                    Stroke::NONE,
                ));
            }
            if b.clicked() && !busy {
                if let Some(p) = self.player.as_ref().filter(|p| p.id == m.id) {
                    p.toggle_pause();
                } else if let Some(path) = &m.media_path {
                    let ctx = ui.ctx().clone();
                    self.play_voice(&ctx, &m.id, path, 0.0);
                } else if m.has_media {
                    actions.push(Action::Download(m.id.clone(), false, true));
                }
            }
            // waveform: click or drag to jump
            let w = 170.0;
            let (bar, bresp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click_and_drag());
            let bresp = bresp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let mut progress = progress;
            if (bresp.clicked() || bresp.dragged())
                && let Some(pt) = bresp.interact_pointer_pos()
            {
                let frac = ((pt.x - bar.left()) / w).clamp(0.0, 1.0);
                progress = frac;
                if let Some(p) = self.player.as_ref().filter(|p| p.id == m.id) {
                    p.seek(frac);
                } else if let Some(path) = &m.media_path {
                    let ctx = ui.ctx().clone();
                    self.play_voice(&ctx, &m.id, path, frac);
                }
            }
            let ctx = ui.ctx().clone();
            let wave = self.voice_wave(&ctx, m);
            // the sound card reports where it is a few times a second: glide in between
            let progress = if playing_here { motion::go(&ctx, egui::Id::unique(("voice_at", &m.id)), progress, Tuning::new(0.14, 1.0)).0 } else { progress };
            let step = w / WAVE_BARS as f32;
            let head = progress * WAVE_BARS as f32;
            for i in 0..WAVE_BARS {
                let x = bar.left() + (i as f32 + 0.5) * step;
                let mut h = 0.0;
                if let Some((heights, since)) = &wave {
                    // the bars rise one after the other when the wave is known
                    let t = since.secs() - i as f32 * 0.006;
                    h = heights[i] * motion::curve(t, Tuning::new(0.40, 0.70));
                    if since.secs() < 1.4 {
                        ctx.request_repaint();
                    }
                }
                let done = (head - i as f32).clamp(0.0, 1.0);
                // the sound you're hearing right now stands out a little
                let near = if is_playing { (1.0 - (head - i as f32 - 0.5).abs() / 1.8).max(0.0) } else { 0.0 };
                let size = Vec2::new(2.4 + 0.5 * near, 2.6 + h * (bar.height() - 3.0) * (0.92 + 0.16 * near));
                ui.painter().rect_filled(egui::Rect::from_center_size(egui::pos2(x, bar.center().y), size), size.x / 2.0, MUTED().lerp_to_gamma(READ_BLUE(), done));
            }
            ui.label(RichText::new(label).small().color(MUTED()));
            // playback speed (1× → 1.5× → 2×), like WhatsApp
            if is_playing || playing_here {
                let txt = if self.voice_speed == 1.0 { "1×".to_string() } else { format!("{}×", self.voice_speed) };
                let (cr, cresp) = ui.allocate_exact_size(Vec2::new(36.0, 20.0), Sense::click());
                ui.painter().rect_filled(cr, 10.0, Color32::from_black_alpha(if light() { 25 } else { 70 }));
                ui.painter().text(cr.center(), Align2::CENTER_CENTER, txt, FontId::new(11.5, egui::FontFamily::Name("bold".into())), TEXT());
                if cresp.on_hover_text("Playback speed").clicked() {
                    self.voice_speed = match self.voice_speed { s if s < 1.25 => 1.5, s if s < 1.75 => 2.0, _ => 1.0 };
                    let _ = db::kv_set(&self.db, "voice_speed", &self.voice_speed.to_string());
                    if let Some(p) = self.player.as_ref() {
                        p.set_speed(self.voice_speed);
                    }
                }
            }
        });
        self.transcript_ui(ui, m);
        if is_playing {
            ui.ctx().request_repaint();
        }
    }
}

/// What a word links to: web address, e-mail or phone number.
pub(crate) fn link_target(w: &str) -> Option<String> {
    let w = w.trim_end_matches(['.', ',', '!', '?', ')', ']', ';', ':', '"', '\'']).trim_start_matches(['(', '[', '"', '\'']);
    if w.len() < 4 {
        return None;
    }
    let lower = w.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(w.to_string());
    }
    if lower.starts_with("www.") && w.contains('.') && w.len() > 6 {
        return Some(format!("https://{w}"));
    }
    if let Some(at) = w.find('@')
        && at > 0
        && w[at + 1..].contains('.')
        && !w[at + 1..].ends_with('.')
        && w.chars().all(|c| c.is_alphanumeric() || "@._-+".contains(c))
    {
        return Some(format!("mailto:{w}"));
    }
    let digits = w.chars().filter(|c| c.is_ascii_digit()).count();
    if w.starts_with('+') && digits >= 10 && w.chars().skip(1).all(|c| c.is_ascii_digit() || c == '-') {
        return Some(format!("tel:{w}"));
    }
    // bare domains like "github.com/foo" or "youtu.be/x"
    const TLDS: [&str; 14] = [".com", ".net", ".org", ".io", ".dev", ".be", ".co", ".tr", ".me", ".gg", ".app", ".tv", ".edu", ".gov"];
    let host = lower.split('/').next().unwrap_or("");
    if host.contains('.') && !host.starts_with('.') && TLDS.iter().any(|t| host.ends_with(t)) && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return Some(format!("https://{w}"));
    }
    None
}

/// Message text → layout job with WhatsApp formatting and blue, underlined links.
/// Returns the char ranges of links (for hit-testing) and their targets.
pub(crate) struct RichJob {
    pub job: egui::text::LayoutJob,
    /// char range → address
    pub links: Vec<(std::ops::Range<usize>, String)>,
    /// char index → emoji, to be painted in colour with `App::paint_emoji`
    pub emoji: Vec<(usize, String)>,
}

/// Adds an emoji that takes up exactly `esz` points of width, whatever the font has for it (some
/// have a narrow glyph, a box, or several glyphs for one emoji: pictures then overlapped).
/// The real characters stay in the text, invisible, so selecting and copying works.
pub(super) fn append_emoji(ui: &egui::Ui, job: &mut egui::text::LayoutJob, e: &str, base: &egui::text::TextFormat, esz: f32) {
    // measured as it will be laid out, all its characters together, then scaled to fit
    let size = |text: &str| ui.painter().layout_no_wrap(text.to_string(), base.font_id.clone(), Color32::TRANSPARENT).size();
    let adv = size(e).x;
    let mut f = egui::text::TextFormat { color: Color32::TRANSPARENT, line_height: Some(size("x").y.max(esz)), ..base.clone() };
    f.underline = Stroke::NONE;
    f.italics = false;
    if adv > 0.5 {
        f.font_id.size = base.font_id.size * esz / adv;
    }
    job.append(e, 0.0, f);
}

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const STRIKE: u8 = 4;
const MONO: u8 = 8;
/// a formatting sign itself: not shown
const HIDDEN: u8 = 16;

/// WhatsApp's formatting, for every byte of the text: *bold*, _italic_, ~strike~, `mono` and
/// ```blocks```. A pair works on one line, around any number of words, when it hugs them and
/// doesn't sit inside a word (so 2*3*4, snake_case and web addresses stay as they are).
fn marks(text: &str) -> Vec<u8> {
    let mut m = vec![0u8; text.len()];
    if !text.contains(['*', '_', '~', '`']) {
        return m;
    }
    // code first: signs inside it mean nothing
    let mut code = vec![false; text.len()];
    let mut at = 0;
    while let Some(o) = text[at..].find("```").map(|x| x + at) {
        let Some(c) = text[o + 3..].find("```").map(|x| x + o + 3) else { break };
        if !text[o + 3..c].trim().is_empty() {
            m[o..c + 3].fill(MONO);
            m[o..o + 3].fill(HIDDEN);
            m[c..c + 3].fill(HIDDEN);
            code[o..c + 3].fill(true);
        }
        at = c + 3;
    }
    // signs in web addresses belong to them
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                if link_target(&text[s..i]).is_some() {
                    code[s..i].fill(true);
                }
                start = None;
            }
            _ => {}
        }
    }
    for (sign, style) in [('`', MONO), ('*', BOLD), ('_', ITALIC), ('~', STRIKE)] {
        let mut open: Option<usize> = None;
        for (i, c) in text.char_indices() {
            if c == '\n' {
                open = None;
            }
            if c != sign || code[i] {
                continue;
            }
            let before = text[..i].chars().next_back();
            let after = text[i + 1..].chars().next();
            let outside = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            let hugs = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace() && c != sign);
            match open {
                Some(o) if hugs(before) && outside(after) && text[o + 1..i].chars().any(|c| c != sign) => {
                    m[o + 1..i].iter_mut().for_each(|b| *b |= style);
                    m[o] = HIDDEN;
                    m[i] = HIDDEN;
                    if style == MONO {
                        code[o..=i].fill(true);
                    }
                    open = None;
                }
                None if outside(before) && hugs(after) => open = Some(i),
                _ => {}
            }
        }
    }
    m
}

pub(crate) fn rich_job(ui: &egui::Ui, text: &str, size: f32, esz: f32, color: Color32, wrap: f32) -> RichJob {
    use egui::text::{LayoutJob, TextFormat};
    let mut emoji: Vec<(usize, String)> = vec![];
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    let mut links = vec![];
    let base = TextFormat { font_id: msgf(size), color, ..Default::default() };
    let bold = FontId::new(size, egui::FontFamily::Name("bold".into()));
    let marks = marks(text);
    let styled = |m: u8| {
        let mut f = base.clone();
        if m & BOLD != 0 {
            f.font_id = bold.clone();
        }
        if m & MONO != 0 {
            f.font_id = FontId::monospace(size * 0.92);
        }
        f.italics = m & ITALIC != 0;
        if m & STRIKE != 0 {
            f.strikethrough = Stroke::new(1.0, color);
        }
        f
    };
    let mut chars_so_far = 0usize;
    // tokens: whitespace-separated, keeping the whitespace
    let mut i = 0;
    while i < text.len() {
        if marks[i] & HIDDEN != 0 {
            i += 1; // (the signs are one byte each)
            continue;
        }
        let rest = &text[i..];
        let ws_len = rest.len() - rest.trim_start().len();
        if ws_len > 0 {
            let ws = &rest[..ws_len];
            job.append(ws, 0.0, styled(marks[i]));
            chars_so_far += ws.chars().count();
            i += ws_len;
            continue;
        }
        let mention = rest.starts_with('@') && rest.len() > 2;
        let end = if mention {
            // a mention keeps its non-breaking spaces ("@Ali Kayar"), but not trailing ones
            let e = rest.find(|c: char| c.is_whitespace() && c != '\u{a0}').unwrap_or(rest.len());
            rest[..e].trim_end_matches('\u{a0}').len()
        } else {
            rest.find(char::is_whitespace).unwrap_or(rest.len())
        };
        // what's shown of it, in pieces of one style each
        let mut pieces: Vec<(u8, String)> = vec![];
        for (k, c) in rest[..end].char_indices() {
            let m = marks[i + k];
            if m & HIDDEN != 0 {
                continue;
            }
            match pieces.last_mut() {
                Some(p) if p.0 == m => p.1.push(c),
                _ => pieces.push((m, c.to_string())),
            }
        }
        i += end;
        let word: String = pieces.iter().map(|p| p.1.as_str()).collect();
        let named = mention && !word[1..].contains('@');
        let url = if named { None } else { link_target(&word) };
        if let Some(url) = &url {
            links.push((chars_so_far..chars_so_far + word.chars().count(), url.clone()));
        }
        for (m, shown) in pieces {
            let mut fmt = styled(m);
            if named {
                fmt.color = READ_BLUE();
                fmt.font_id = bold.clone();
            } else if url.is_some() {
                fmt.color = READ_BLUE();
                fmt.underline = Stroke::new(1.0, READ_BLUE());
            }
            if shown.chars().any(|c| (c as u32) >= 0x2190) {
                let mut run = String::new();
                for g in shown.graphemes(true) {
                    if maybe_emoji(g) {
                        if !run.is_empty() {
                            job.append(&std::mem::take(&mut run), 0.0, fmt.clone());
                        }
                        emoji.push((chars_so_far, g.to_string()));
                        append_emoji(ui, &mut job, g, &fmt, esz);
                    } else {
                        run.push_str(g);
                    }
                    chars_so_far += g.chars().count();
                }
                if !run.is_empty() {
                    job.append(&run, 0.0, fmt);
                }
            } else {
                job.append(&shown, 0.0, fmt);
                chars_so_far += shown.chars().count();
            }
        }
    }
    RichJob { job, links, emoji }
}

#[cfg(test)]
mod format_tests {
    use super::*;

    /// The text as shown, with b i s m around the styled parts.
    fn shown(t: &str) -> String {
        let m = marks(t);
        let mut out = String::new();
        let mut on = 0;
        for (i, c) in t.char_indices() {
            if m[i] & HIDDEN != 0 {
                continue;
            }
            if m[i] != on {
                out += &format!("<{}>", [(BOLD, "b"), (ITALIC, "i"), (STRIKE, "s"), (MONO, "m")].iter().filter(|x| m[i] & x.0 != 0).map(|x| x.1).collect::<String>());
                on = m[i];
            }
            out.push(c);
        }
        out
    }

    #[test]
    fn formatting_like_whatsapp() {
        for (t, want) in [
            ("*two words* here", "<b>two words<> here"),
            ("wow, *that view*!", "wow, <b>that view<>!"),
            ("*one*", "<b>one"),
            ("_a b_ ~c d~ `e *f*`", "<i>a b<> <s>c d<> <m>e *f*"),
            ("*bold _both_*", "<b>bold <bi>both"),
            ("(*çok güzel* 😍)", "(<b>çok güzel<> 😍)"),
            ("*😍 wow*", "<b>😍 wow"),
            ("```let a = *b*;\nx```", "<m>let a = *b*;\nx"),
            // not formatting
            ("2*3*4 and 5 * 6 * 7", "2*3*4 and 5 * 6 * 7"),
            ("snake_case_name", "snake_case_name"),
            ("* a list\n* of things", "* a list\n* of things"),
            ("*open\nline*", "*open\nline*"),
            ("** *** ____", "** *** ____"),
            ("https://x.com/_a_/*b*", "https://x.com/_a_/*b*"),
            ("*not closed", "*not closed"),
        ] {
            assert_eq!(shown(t), want, "{t}");
        }
    }
}
