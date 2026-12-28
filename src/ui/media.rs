//! Photos, videos and files on their way out, the way WhatsApp Web does it: they fill the chat
//! while the message box becomes the caption, and photos can be cropped, drawn on, written on,
//! blurred and coloured before they go.

use super::layers::*;
use super::*;
use image::RgbaImage;
use std::sync::mpsc::Receiver;

/// Photos are edited at this size; sending works on the original.
const EDIT_SIDE: u32 = 1600;
/// What WhatsApp makes of a photo in standard quality, and in HD.
const STANDARD_SIDE: u32 = 1600;
const HD_SIDE: u32 = 4096;

#[derive(Clone)]
pub(crate) struct Edit {
    /// quarter turns to the right
    pub quarter: u8,
    pub flip: bool,
    /// straightening, radians
    pub angle: f32,
    /// what's kept of the turned picture, 0..1
    pub crop: egui::Rect,
    pub tone: Tone,
    pub layers: Vec<Layer>,
}

const WHOLE: egui::Rect = egui::Rect { min: egui::Pos2::ZERO, max: egui::pos2(1.0, 1.0) };

impl Default for Edit {
    fn default() -> Self {
        Self { quarter: 0, flip: false, angle: 0.0, crop: WHOLE, tone: Tone::default(), layers: vec![] }
    }
}

impl Edit {
    pub fn is_plain(&self) -> bool {
        self.quarter == 0 && !self.flip && self.angle == 0.0 && self.crop == WHOLE && self.tone.is_plain() && self.layers.is_empty()
    }

    /// Size of the turned picture, before cropping.
    fn frame(&self, size: Vec2) -> Vec2 {
        if self.quarter % 2 == 1 { size.yx() } else { size }
    }

    fn turned(&self) -> f32 {
        self.quarter as f32 * std::f32::consts::FRAC_PI_2 + self.angle
    }

    /// Picture → turned picture. Straightening zooms in just enough to leave no empty corners.
    fn xf(&self, size: Vec2) -> Xf {
        let f = self.frame(size);
        let a = self.angle.abs();
        let zoom = a.cos() + (f.x / f.y).max(f.y / f.x) * a.sin();
        Xf::shift(-size / 2.0).then(Xf::turn(self.turned())).then(Xf::scale(if self.flip { -zoom } else { zoom }, zoom)).then(Xf::shift(f / 2.0))
    }

    /// A new layer in the middle of what's visible, upright whichever way the picture is turned.
    fn put(&mut self, kind: Kind, size: Vec2, scale: f32) -> u64 {
        let f = self.frame(size);
        let xf = self.xf(size);
        // not right on top of the last one
        let n = self.layers.iter().filter(|l| !matches!(l.kind, Kind::Stroke { .. })).count() % 5;
        let step = [Vec2::ZERO, Vec2::new(0.0, 0.26), Vec2::new(0.0, -0.26), Vec2::new(0.22, 0.13), Vec2::new(-0.22, -0.13)][n];
        let at = xf.back().apply((self.crop.center().to_vec2() + step * self.crop.size()) * f);
        let mut l = Layer::new(kind, at, scale / xf.size());
        l.turn = -self.turned();
        l.flip = self.flip;
        let id = l.id;
        self.layers.push(l);
        id
    }

    /// The finished picture from `src`, at most `side` pixels long. `edited_at`: the size the
    /// editing happened at.
    pub fn render(&self, mut src: RgbaImage, edited_at: Vec2, side: u32) -> RgbaImage {
        let full = Vec2::new(src.width() as f32, src.height() as f32);
        self.tone.apply(&mut src);
        let k = full.x / edited_at.x; // edit units → pixels of `src`
        let f = self.frame(full);
        let kept = egui::Rect::from_min_max((self.crop.min.to_vec2() * f).to_pos2(), (self.crop.max.to_vec2() * f).to_pos2());
        let down = (side as f32 / kept.width().max(kept.height())).min(1.0);
        let (w, h) = (((kept.width() * down).round() as u32).max(1), ((kept.height() * down).round() as u32).max(1));
        let to = self.xf(full).then(Xf::shift(-kept.min.to_vec2())).then(Xf::scale(down, down));
        let whole = self.quarter == 0 && !self.flip && self.angle == 0.0;
        let mut out = if whole {
            let c = image::imageops::crop_imm(&src, kept.left().round() as u32, kept.top().round() as u32, (kept.width().round() as u32).max(1), (kept.height().round() as u32).max(1)).to_image();
            if (c.width(), c.height()) == (w, h) { c } else { image::imageops::resize(&c, w, h, image::imageops::FilterType::Lanczos3) }
        } else {
            // shrink first, so turning doesn't skip pixels
            let small = if down < 0.75 {
                image::imageops::resize(&src, ((full.x * down) as u32).max(1), ((full.y * down) as u32).max(1), image::imageops::FilterType::Triangle)
            } else {
                src.clone()
            };
            let mut o = RgbaImage::new(w, h);
            blit(&mut o, &small, full, Xf::shift(full / 2.0).then(to), 1.0);
            o
        };
        // see-through parts are white, like in every WhatsApp
        for p in out.pixels_mut() {
            if p.0[3] < 255 {
                let a = p.0[3] as f32 / 255.0;
                p.0 = [0, 1, 2].map(|i| (p.0[i] as f32 * a + 255.0 * (1.0 - a)) as u8).iter().copied().chain([255]).collect::<Vec<_>>().try_into().unwrap_or([255; 4]);
            }
        }
        let place = Xf::scale(k, k).then(to);
        for l in &self.layers {
            stamp(&mut out, l, place, None, Some((&src, k)));
        }
        out
    }
}

/// Any picture, upright: our own readers first, then what Windows knows (HEIC, AVIF…).
pub(crate) fn load_picture(bytes: &[u8]) -> Option<RgbaImage> {
    own_picture(bytes).or_else(|| crate::mf::picture(bytes).ok())
}

fn own_picture(bytes: &[u8]) -> Option<RgbaImage> {
    use image::ImageDecoder;
    let mut r = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    r.no_limits();
    let mut d = r.into_decoder().ok()?;
    let o = d.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut i = image::DynamicImage::from_decoder(d).ok()?;
    i.apply_orientation(o);
    Some(i.into_rgba8())
}

/// The file that really gets sent for a photo: edits baked in, sized for WhatsApp, and without
/// what cameras write into it (like where it was taken).
fn prepare(path: &std::path::Path, edit: &Edit, edited_at: Vec2, hd: bool) -> anyhow::Result<PathBuf> {
    let bytes = std::fs::read(path)?;
    let img = load_picture(&bytes).ok_or_else(|| anyhow::anyhow!("can't read this picture"))?;
    let side = if hd { HD_SIDE } else { STANDARD_SIDE };
    let png = bytes.starts_with(b"\x89PNG");
    if png && hd && edit.is_plain() && img.width().max(img.height()) <= side {
        return Ok(path.to_path_buf()); // screenshots stay pixel-perfect
    }
    let out = edit.render(img, edited_at, side);
    let dir = std::env::temp_dir().join("LiteWA").join("sending");
    std::fs::create_dir_all(&dir)?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().chars().take(60).collect::<String>()).unwrap_or_else(|| "photo".into());
    let to = dir.join(format!("{stem}-{}-{}.jpg", chrono::Utc::now().timestamp_millis(), new_id()));
    let rgb = image::DynamicImage::ImageRgba8(out).to_rgb8();
    let mut f = std::io::BufWriter::new(std::fs::File::create(&to)?);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, if hd { 93 } else { 82 }).encode_image(&rgb)?;
    Ok(to)
}

/// Files that are photos; the later ones are read by Windows.
const PHOTOS: [&str; 12] = ["jpg", "jpeg", "jfif", "png", "webp", "bmp", "heic", "heif", "hif", "avif", "tif", "tiff"];

/// For "open file" windows: everything LiteWA can show.
pub(crate) fn pictures_and_videos() -> Vec<&'static str> {
    PHOTOS.iter().chain([&"gif"]).chain(&crate::player::VIDEOS).copied().collect()
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Photo,
    Video,
    File,
}

fn what_is(p: &std::path::Path) -> What {
    if crate::player::ends_in(p, &PHOTOS) {
        What::Photo
    } else if crate::player::ends_in(p, &crate::player::VIDEOS) {
        What::Video
    } else {
        What::File
    }
}

/// (picture, seconds of a video)
type Loaded = Option<(RgbaImage, f64)>;

struct Item {
    id: u64,
    path: PathBuf,
    what: What,
    bytes: u64,
    caption: String,
    edit: Edit,
    past: History<Edit>,
    load: Option<Receiver<Loaded>>,
    pic: Option<Arc<RgbaImage>>,
    secs: f64,
    /// the picture with its light and colours, and what they were
    toned: Option<(Tone, Arc<RgbaImage>)>,
    tex: Option<TextureHandle>,
    samples: Vec<TextureHandle>,
    tiles: Tiles,
    hands: Hands,
}

impl Item {
    fn new(path: PathBuf, ctx: &egui::Context) -> Self {
        let what = what_is(&path);
        let (tx, rx) = std::sync::mpsc::channel();
        let (p, c) = (path.clone(), ctx.clone());
        decode_pool(move || {
            let r = match what {
                What::Video => crate::player::video_info(&p).ok().and_then(|i| Some((crate::player::frames(&p, 0.0, 0.1, 10.0, EDIT_SIDE).ok()?.into_iter().next()?.0, i.0))),
                _ => std::fs::read(&p).ok().and_then(|b| load_picture(&b)).map(|i| {
                    let big = i.width().max(i.height());
                    let i = if big > EDIT_SIDE { image::DynamicImage::ImageRgba8(i).resize(EDIT_SIDE, EDIT_SIDE, image::imageops::FilterType::Triangle).into_rgba8() } else { i };
                    (i, 0.0)
                }),
            };
            let _ = tx.send(r);
            c.request_repaint();
        });
        let edit = Edit::default();
        Self {
            id: new_id(),
            what,
            bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
            path,
            caption: String::new(),
            past: History::new(&edit),
            edit,
            load: Some(rx),
            pic: None,
            secs: 0.0,
            toned: None,
            tex: None,
            samples: vec![],
            tiles: Tiles::default(),
            hands: Hands::default(),
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.load
            && let Ok(r) = rx.try_recv()
        {
            self.load = None;
            if let Some((img, secs)) = r {
                self.secs = secs;
                self.pic = Some(Arc::new(img));
            } else if self.what == What::Photo {
                self.what = What::File; // can't be shown: goes as a file
            }
        }
        let Some(pic) = &self.pic else { return };
        if self.toned.as_ref().is_none_or(|t| t.0 != self.edit.tone) {
            let img = if self.edit.tone.is_plain() {
                pic.clone()
            } else {
                let mut i = (**pic).clone();
                self.edit.tone.apply(&mut i);
                Arc::new(i)
            };
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            match &mut self.tex {
                Some(t) => t.set(ci, TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture(format!("send{}", self.id), ci, TextureOptions::LINEAR)),
            }
            self.toned = Some((self.edit.tone, img));
        }
    }

    fn size(&self) -> Vec2 {
        self.pic.as_ref().map(|p| Vec2::new(p.width() as f32, p.height() as f32)).unwrap_or(Vec2::new(4.0, 3.0))
    }

    fn editable(&self) -> bool {
        self.what == What::Photo && self.pic.is_some()
    }

    fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    None,
    Crop,
    Tone,
    Draw,
    Shape,
    Text,
    Decor,
}

const TOOLS: [(Tool, &str, &str); 6] = [
    (Tool::Crop, icons::CROP, "Crop and rotate"),
    (Tool::Tone, icons::MAGIC_WAND, "Filters and light"),
    (Tool::Draw, icons::PEN, "Draw and blur"),
    (Tool::Shape, icons::SQUARE, "Shapes and arrows"),
    (Tool::Text, icons::TEXT_T, "Text"),
    (Tool::Decor, icons::STICKER, "Emoji and stickers"),
];

const RATIOS: [(&str, f32); 8] = [("Free", 0.0), ("Original", -1.0), ("1:1", 1.0), ("4:5", 0.8), ("4:3", 4.0 / 3.0), ("3:4", 0.75), ("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0)];

pub(crate) struct Draft {
    items: Vec<Item>,
    at: usize,
    tool: Tool,
    /// what was in the message box before
    before: String,
    opened: Moment,
    switched: (Moment, f32),
    pub once: bool,
    // drawing
    pen: Pen,
    rub: bool,
    width: f32,
    color: Rgb,
    line: Vec<Vec2>,
    // shapes
    filled: bool,
    ratio: f32,
    crop_grab: Option<(u8, egui::Rect, egui::Pos2)>,
    zoom: f32,
    pan: Vec2,
    query: String,
    write: bool,
    lift: Option<usize>,
    /// where the picture is on the screen (it flies off from there)
    shown: egui::Rect,
    /// what was painted there last
    pose: Vec<egui::epaint::ClippedShape>,
}

impl Draft {
    fn item(&mut self) -> &mut Item {
        let i = self.at.min(self.items.len() - 1);
        &mut self.items[i]
    }
    fn edited(&self) -> bool {
        self.items.iter().any(|i| !i.edit.is_plain())
    }
    fn has_media(&self) -> bool {
        self.items.iter().any(|i| i.what != What::File)
    }
}

/// `inner` as large as possible in `outer`.
fn fit(size: Vec2, outer: egui::Rect) -> egui::Rect {
    let k = (outer.width() / size.x).min(outer.height() / size.y);
    egui::Rect::from_center_size(outer.center(), size * k)
}

impl App {
    /// The open chat is showing photos to send instead of its messages.
    pub(super) fn media_open(&self) -> bool {
        self.open.as_ref().is_some_and(|c| self.media.contains_key(c))
    }

    /// Files that were picked, pasted or dropped go into the draft of the open chat.
    pub(super) fn media_take_in(&mut self, ctx: &egui::Context) {
        let notes = std::mem::take(&mut *self.media_errors.lock());
        for e in notes {
            self.toast(e);
        }
        if self.attachments.is_empty() {
            return;
        }
        let files = std::mem::take(&mut self.attachments);
        let Some(chat) = self.open.clone() else { return };
        if chat.ends_with("@newsletter") {
            return;
        }
        let new: Vec<Item> = files.into_iter().filter(|f| f.is_file()).map(|f| Item::new(f, ctx)).collect();
        if new.is_empty() {
            return;
        }
        if self.editing.take().is_some() {
            self.composer.clear();
        }
        match self.media.get_mut(&chat) {
            Some(d) => {
                let i = d.at.min(d.items.len() - 1);
                d.items[i].caption = std::mem::take(&mut self.composer);
                d.at = d.items.len();
                d.items.extend(new);
                (d.tool, d.zoom, d.pan) = (Tool::None, 1.0, Vec2::ZERO);
                d.switched = (Moment::now(), 1.0);
            }
            None => {
                // what was typed becomes the caption
                let before = self.composer.clone();
                self.media.insert(
                    chat,
                    Draft {
                        items: new,
                        at: 0,
                        tool: Tool::None,
                        before,
                        opened: Moment::now(),
                        switched: (Moment::past(), 0.0),
                        once: false,
                        pen: Pen::Pen,
                        rub: false,
                        width: 10.0,
                        color: [255, 59, 48],
                        line: vec![],
                        filled: false,
                        ratio: 0.0,
                        crop_grab: None,
                        zoom: 1.0,
                        pan: Vec2::ZERO,
                        query: String::new(),
                        write: false,
                        lift: None,
                        shown: egui::Rect::NOTHING,
                        pose: vec![],
                    },
                );
            }
        }
        self.picker = None;
        self.attach_open = false;
        self.focus_composer = true;
    }

    /// Leaving the chat: its caption goes back to the photo, the typed text to the message box.
    pub(super) fn media_park(&mut self) {
        if let Some(d) = self.open.as_ref().and_then(|c| self.media.get_mut(c)) {
            let c = std::mem::replace(&mut self.composer, d.before.clone());
            d.item().caption = c;
        }
    }

    pub(super) fn media_resume(&mut self, chat: &str) {
        if let Some(d) = self.media.get_mut(chat) {
            d.before = std::mem::take(&mut self.composer);
            self.composer = d.item().caption.clone();
        }
    }

    pub(super) fn media_drop(&mut self) {
        if let Some(d) = self.open.as_ref().and_then(|c| self.media.remove(c)) {
            self.composer = d.before;
            self.focus_composer = true;
        }
    }

    fn media_close(&mut self) {
        let Some(d) = self.open.as_ref().and_then(|c| self.media.get(c)) else { return };
        if d.edited() || d.items.len() > 1 {
            self.confirm = Some(Confirm::DropMedia);
        } else {
            self.media_drop();
        }
    }

    fn media_go(&mut self, chat: &str, to: usize) {
        let Some(d) = self.media.get_mut(chat) else { return };
        if to >= d.items.len() || to == d.at {
            return;
        }
        d.item().caption = std::mem::take(&mut self.composer);
        d.item().hands.sel = None;
        d.switched = (Moment::now(), if to > d.at { 1.0 } else { -1.0 });
        d.at = to;
        (d.zoom, d.pan, d.crop_grab, d.ratio) = (1.0, Vec2::ZERO, None, 0.0);
        d.line.clear();
        if !d.item().editable() && d.item().load.is_none() {
            d.tool = Tool::None;
        }
        self.composer = d.item().caption.clone();
    }

    /// Send everything. The pictures are finished in the background, in order.
    pub(super) fn media_send(&mut self, chat: &str) {
        let Some(mut d) = self.media.remove(chat) else { return };
        d.item().caption = std::mem::take(&mut self.composer);
        let once = d.once && d.has_media();
        let hd = self.media_hd;
        let mut reply = self.reply_to.take();
        // what's on screen flies into the chat; it keeps its textures until it has landed
        let shapes = std::mem::take(&mut d.pose);
        let jobs: Vec<_> = d
            .items
            .iter()
            .map(|i| {
                let (caption, mentions) = self.mentions_out(i.caption.trim());
                (i.path.clone(), i.what, i.edit.clone(), i.size(), caption, mentions, reply.take(), i.name())
            })
            .collect();
        let ghost = (!shapes.is_empty()).then(|| fx::Ghost { shapes, _keep: vec![Box::new(d.items)] });
        self.mentions.clear();
        self.composer = d.before;
        if !self.composer.trim().is_empty() && jobs.iter().any(|j| j.4 == self.composer.trim()) {
            self.composer.clear(); // it went out as the caption
        }
        let (cmd, chat2, errors, repaint) = (self.cmd.clone(), chat.to_string(), self.media_errors.clone(), self.repaint_fn());
        let _ = cmd.send(Cmd::OpenedChat(chat2.clone()));
        std::thread::spawn(move || {
            for (path, what, edit, size, caption, mentions, reply_to, name) in jobs {
                let path = if what == What::Photo {
                    match prepare(&path, &edit, size, hd) {
                        Ok(p) => p,
                        Err(e) => {
                            // never the untouched original: something may have been blurred on purpose
                            errors.lock().push(format!("{name} wasn't sent: {e:#}"));
                            repaint();
                            continue;
                        }
                    }
                } else {
                    path
                };
                let _ = cmd.send(Cmd::SendFile { chat: chat2.clone(), path, caption, view_once: once && what != What::File, reply_to, mentions });
            }
        });
        let from = if d.shown.is_positive() { fx::From::Picture(d.shown) } else { fx::From::Button };
        self.launch(from, ghost);
        self.unread_marker = None;
        self.scroll_bottom = true;
        self.focus_composer = true;
        if self.bump_on_send && !self.chats.first().is_some_and(|c| c.jid == chat) {
            self.list_to_top = true;
        }
    }

    /// How many go out, on the send button.
    pub(super) fn media_count(&self, ui: &egui::Ui, at: egui::Pos2, chat: &str) {
        let n = self.media.get(chat).map_or(0, |d| d.items.len());
        if n > 1 {
            badge(ui.painter(), at, &n.to_string(), Color32::from_rgb(0xe5, 0x39, 0x35), BG());
        }
    }

    /// The small pictures over the message box.
    pub(super) fn media_strip(&mut self, ui: &mut egui::Ui, chat: &str) {
        let Some(mut d) = self.media.remove(chat) else { return };
        let ctx = ui.ctx().clone();
        let (mut go, mut gone, mut more) = (None, None, false);
        const T: f32 = 54.0;
        let n = d.items.len();
        ui.vertical_centered(|ui| {
            let w = ((n + 1) as f32 * (T + 8.0) + 8.0).min(ui.available_width());
            ui.allocate_ui_with_layout(Vec2::new(w, T + 10.0), Layout::left_to_right(Align::Center), |ui| {
                egui::ScrollArea::horizontal().id_salt("media_strip").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add_space(4.0);
                    let left = ui.cursor().left();
                    let mut swap = None;
                    for i in 0..n {
                        let at = i == d.at;
                        let it = &mut d.items[i];
                        it.poll(&ctx);
                        let (slot, resp) = ui.allocate_exact_size(Vec2::splat(T), Sense::click_and_drag());
                        let id = egui::Id::unique(("thumb", it.id));
                        // they make room for the one being dragged
                        let x = motion::go(&ctx, id, slot.left() - left, Tuning::new(0.32, 0.8)).0;
                        let mut r = slot.translate(Vec2::new(x - (slot.left() - left), 0.0));
                        let lifted = d.lift == Some(i);
                        if resp.drag_started() {
                            d.lift = Some(i);
                        }
                        if lifted && let Some(m) = ctx.pointer_interact_pos() {
                            r = egui::Rect::from_center_size(egui::pos2(m.x, r.center().y - 3.0), r.size());
                            let to = (((m.x - left) / (T + 8.0)).floor().max(0.0) as usize).min(n - 1);
                            if to != i {
                                swap = Some((i, to));
                            }
                        }
                        let born = motion::curve(d.opened.secs().min(d.switched.0.secs()) + 0.05, Tuning::new(0.34, 0.7));
                        let sel = flow::on(&ctx, id.with("sel"), at, 0.18);
                        let hov = flow::on(&ctx, id.with("hov"), resp.hovered(), 0.12);
                        let press = flow::press(&ctx, id, resp.is_pointer_button_down_on());
                        let r = egui::Rect::from_center_size(r.center(), r.size() * ((0.90 + 0.10 * sel + 0.03 * hov - 0.07 * press) * if i + 1 == n { 0.6 + 0.4 * born } else { 1.0 }));
                        let p = if lifted { ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, id)) } else { ui.painter().clone() };
                        match &it.tex {
                            Some(t) => {
                                p.add(egui::epaint::RectShape::filled(r, 10.0, Color32::WHITE.gamma_multiply(0.65 + 0.35 * sel.max(hov))).with_texture(t.id(), features::cover_uv(t.size_vec2(), r.size())));
                            }
                            None => {
                                p.rect_filled(r, 10.0, CARD());
                                paint_icon(&p, r.center(), icons::FILE_TEXT, 22.0, MUTED(), true);
                            }
                        }
                        if sel > 0.01 {
                            p.rect_stroke(r.expand(1.5), 11.5, Stroke::new(2.5 * sel, ACCENT()), egui::StrokeKind::Middle);
                        }
                        if it.what == What::Video {
                            paint_icon(&p, r.center(), icons::PLAY, 16.0, Color32::WHITE, true);
                        }
                        if !it.edit.is_plain() {
                            p.circle_filled(r.left_bottom() + Vec2::new(10.0, -10.0), 8.0, Color32::from_black_alpha(160));
                            paint_icon(&p, r.left_bottom() + Vec2::new(10.0, -10.0), icons::PENCIL_SIMPLE, 10.0, Color32::WHITE, true);
                        }
                        let xr = egui::Rect::from_center_size(r.right_top() + Vec2::new(-7.0, 7.0), Vec2::splat(18.0));
                        let over_x = resp.hover_pos().is_some_and(|m| xr.expand(2.0).contains(m));
                        if hov > 0.01 && !lifted {
                            p.circle_filled(xr.center(), 9.0 * hov, if over_x { Color32::from_rgb(0xe5, 0x39, 0x35) } else { Color32::from_black_alpha(190) });
                            paint_icon(&p, xr.center(), icons::X, 10.0 * hov, Color32::WHITE, false);
                        }
                        if resp.drag_stopped() {
                            d.lift = None;
                        }
                        if resp.clicked() {
                            if over_x {
                                gone = Some(i);
                            } else {
                                go = Some(i);
                            }
                        }
                        let tip = d.items[i].name();
                        if d.lift.is_none() {
                            resp.on_hover_text(tip);
                        }
                    }
                    if let Some((a, b)) = swap {
                        let sel = d.items[d.at.min(n - 1)].id;
                        let it = d.items.remove(a);
                        d.items.insert(b, it);
                        d.lift = Some(b);
                        d.at = d.items.iter().position(|i| i.id == sel).unwrap_or(0);
                    }
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(T), Sense::click());
                    let hov = flow::on(&ctx, resp.id, resp.hovered(), 0.12);
                    let press = flow::press(&ctx, resp.id, resp.is_pointer_button_down_on());
                    let r = r.shrink(3.0 - 1.5 * hov + 3.0 * press);
                    ui.painter().rect_filled(r, 10.0, CARD().lerp_to_gamma(SELECTED(), hov));
                    ui.painter().rect_stroke(r, 10.0, Stroke::new(1.5, MUTED().gamma_multiply(0.5)), egui::StrokeKind::Inside);
                    paint_icon(ui.painter(), r.center(), icons::PLUS, 20.0, TEXT(), false);
                    more = resp.on_hover_text("Add more").clicked();
                });
            });
        });
        ui.add_space(4.0);
        let empty = if let Some(i) = gone {
            // the caption in the box belongs to the photo that's shown
            let cur = d.at.min(d.items.len() - 1);
            d.items[cur].caption = std::mem::take(&mut self.composer);
            d.items.remove(i);
            if d.at > i || d.at >= d.items.len() {
                d.at = d.at.saturating_sub(1);
            }
            if i == cur {
                d.switched = (Moment::now(), -1.0);
                (d.zoom, d.pan) = (1.0, Vec2::ZERO);
            }
            self.composer = if d.items.is_empty() { d.before.clone() } else { d.item().caption.clone() };
            d.items.is_empty()
        } else {
            false
        };
        if !empty {
            self.media.insert(chat.to_string(), d);
        }
        if let Some(i) = go {
            self.media_go(chat, i);
        }
        if more {
            self.pick_media();
        }
    }

    pub(super) fn pick_media(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .add_filter("Photos & videos", &pictures_and_videos())
            .add_filter("All files", &["*"])
            .pick_files()
        {
            self.attachments.extend(files);
        }
    }

    /// The bar over the picture: close, tools, undo, and what else can be done with it.
    pub(super) fn media_bar(&mut self, ui: &mut egui::Ui, chat: &str) {
        let mut close = false;
        let (mut save, mut sticker) = (false, false);
        let Some(d) = self.media.get_mut(chat) else { return };
        let i = d.at.min(d.items.len() - 1);
        let ok = d.items[i].editable();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if icon_btn(ui, icons::X, 20.0, "Close (Esc)", false).clicked() {
                close = true;
            }
            let wide = ui.available_width();
            let tools = TOOLS.len() as f32 * 41.0 + 2.0 * 38.0 + 14.0;
            ui.add_space(((wide - tools) / 2.0 - 40.0).max(6.0));
            ui.add_enabled_ui(ok, |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if !ok {
                    ui.set_opacity(0.4);
                }
                for (t, icon, tip) in TOOLS {
                    if icon_btn(ui, icon, 20.0, tip, d.tool == t && ok).clicked() {
                        d.tool = if d.tool == t { Tool::None } else { t };
                        (d.zoom, d.pan) = (1.0, Vec2::ZERO);
                        let it = &mut d.items[i];
                        if matches!(d.tool, Tool::Crop | Tool::Draw | Tool::Tone) {
                            it.hands.sel = None;
                        }
                        // the text tool starts with a text to write in
                        if d.tool == Tool::Text && !it.edit.layers.iter().any(|l| Some(l.id) == it.hands.sel && matches!(l.kind, Kind::Text(_))) {
                            add_text(it, d.color);
                            d.write = true;
                        }
                    }
                }
                ui.add_space(8.0);
                let it = &mut d.items[i];
                for (on, icon, tip, back) in [(it.past.can_undo(), icons::ARROW_COUNTER_CLOCKWISE, "Undo (Ctrl+Z)", true), (it.past.can_redo(), icons::ARROW_CLOCKWISE, "Redo (Ctrl+Y)", false)] {
                    ui.scope(|ui| {
                        if !on {
                            ui.set_opacity(0.35);
                        }
                        if icon_btn(ui, icon, 19.0, tip, false).clicked() {
                            if back { it.past.undo(&mut it.edit) } else { it.past.redo(&mut it.edit) };
                        }
                    });
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if ok && ui.available_width() > 80.0 {
                    save = icon_btn(ui, icons::DOWNLOAD_SIMPLE, 19.0, "Save a copy", false).clicked();
                    sticker = icon_btn(ui, icons::SMILEY_STICKER, 19.0, "Make a sticker of it", false).clicked();
                }
            });
        });
        if (save || sticker)
            && let Some(img) = d.items[i].pic.clone()
        {
            let (edit, size, path, name) = (d.items[i].edit.clone(), d.items[i].size(), d.items[i].path.clone(), d.items[i].path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
            if sticker {
                let mut sm = sticker_maker::StickerMaker::new();
                sm.load(image::DynamicImage::ImageRgba8(edit.render((*img).clone(), size, 1024)));
                self.sticker_maker = Some(sm);
            } else if let Some(to) = rfd::FileDialog::new().add_filter("Picture", &["png", "jpg"]).set_file_name(format!("{name}-edited.png")).save_file() {
                let errors = self.media_errors.clone();
                let repaint = self.repaint_fn();
                std::thread::spawn(move || {
                    let r = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| load_picture(&b).ok_or("can't read the picture".into())).and_then(|i| {
                        let out = image::DynamicImage::ImageRgba8(edit.render(i, size, 16_000));
                        out.to_rgb8().save(&to).map_err(|e| e.to_string())
                    });
                    errors.lock().push(match r {
                        Ok(()) => "Copy saved".into(),
                        Err(e) => format!("Couldn't save the copy: {e}"),
                    });
                    repaint();
                });
            }
        }
        if close {
            self.media_close();
        }
    }

    /// The picture with everything on it, and the options of the tool in use.
    pub(super) fn media_stage(&mut self, ui: &mut egui::Ui, chat: &str) {
        let Some(mut d) = self.media.remove(chat) else { return };
        let ctx = ui.ctx().clone();
        let stage = ui.available_rect_before_wrap();
        let k_open = motion::curve(d.opened.secs(), Tuning::new(0.38, 0.86));
        if d.opened.secs() < 1.0 || d.switched.0.secs() < 1.0 {
            ctx.request_repaint();
        }
        let typing = ctx.egui_wants_keyboard_input();
        let (esc, undo, redo, left, right, down) = ctx.input(|i| {
            let z = i.modifiers.command && i.key_pressed(Key::Z);
            (
                i.key_pressed(Key::Escape),
                z && !i.modifiers.shift,
                (z && i.modifiers.shift) || (i.modifiers.command && i.key_pressed(Key::Y)),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.pointer.any_down(),
            )
        });
        let other_window = self.sticker_maker.is_some() || self.confirm.is_some() || self.picker.is_some() || self.attach_open;
        let mut close = false;
        let mut go = None;
        if esc && !other_window {
            // used up: a question that opens now must not take it as its answer
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if d.item().hands.sel.is_some() {
                d.item().hands.sel = None;
            } else if d.tool != Tool::None {
                d.tool = Tool::None;
            } else {
                close = true;
            }
        }
        if !other_window && (undo || redo) && (!typing || self.composer.is_empty()) {
            let it = d.item();
            if undo { it.past.undo(&mut it.edit) } else { it.past.redo(&mut it.edit) };
        }
        if (left || right) && !other_window && d.item().hands.sel.is_none() && (!typing || self.composer.is_empty()) {
            go = if right { Some(d.at + 1) } else { d.at.checked_sub(1) };
        }
        for it in &mut d.items {
            it.poll(&ctx);
        }
        if !d.item().editable() {
            d.tool = Tool::None;
        }

        // ── the options, beside the picture or (narrow window) under it ──
        let side = stage.width() >= 640.0;
        let open = motion::go(&ctx, egui::Id::unique("media_panel"), if d.tool == Tool::None { 0.0 } else { 1.0 }, Tuning::new(0.36, 0.9)).0;
        let (pw, ph) = (292.0, 210.0f32.min(stage.height() * 0.45));
        let mut room = stage.shrink(14.0);
        if side {
            room.max.x -= (pw + 4.0) * open;
        } else {
            room.max.y -= (ph + 4.0) * open;
        }

        ui.painter().rect_filled(stage, 0.0, if style::style() == 1 { Color32::from_black_alpha((70.0 * k_open.min(1.0)) as u8) } else if light() { Color32::from_gray(233) } else { Color32::from_rgb(11, 14, 17) });
        let resp = ui.interact(room, egui::Id::unique("media_stage"), Sense::click_and_drag());
        let since = d.switched.0.secs();
        let arrive = motion::curve(since, Tuning::new(0.36, 0.86));
        let fade = (motion::smoothstep(0.0, 0.7, k_open) * motion::smoothstep(0.0, 0.7, arrive)).clamp(0.0, 1.0);
        let off = Vec2::new((1.0 - arrive) * 70.0 * d.switched.1, 0.0);
        let i = d.at.min(d.items.len() - 1);
        let mut painter = ui.painter().with_clip_rect(stage);
        painter.set_opacity(fade);

        if d.items[i].tex.is_some() && d.items[i].pic.is_some() {
            self.media_canvas(ui, &painter, &mut d, i, &resp, room, k_open, off, down);
        } else {
            let it = &d.items[i];
            let c = room.center() + off;
            let card = egui::Rect::from_center_size(c, Vec2::new(300.0f32.min(room.width()), 200.0f32.min(room.height())) * (0.9 + 0.1 * k_open));
            d.shown = card;
            painter.rect_filled(card, 18.0, CARD());
            if it.load.is_some() {
                egui::Spinner::new().size(30.0).paint_at(ui, egui::Rect::from_center_size(c, Vec2::splat(30.0)));
            } else {
                paint_icon(&painter, c - Vec2::new(0.0, 30.0), if it.what == What::Video { icons::VIDEO } else { icons::FILE_TEXT }, 58.0, ACCENT(), true);
                let g = one_line_font(&painter, &it.name(), card.width() - 30.0, bold(15.0), TEXT());
                painter.galley(egui::pos2(c.x - g.size().x / 2.0, c.y + 24.0), g, TEXT());
                painter.text(c + Vec2::new(0.0, 58.0), Align2::CENTER_CENTER, fmt_size(it.bytes), FontId::proportional(13.0), MUTED());
            }
        }

        if open > 0.02 {
            let r = if side {
                egui::Rect::from_min_size(egui::pos2(stage.right() - (pw + 10.0) * open, stage.top() + 12.0), Vec2::new(pw, stage.height() - 24.0))
            } else {
                egui::Rect::from_min_size(egui::pos2(stage.left() + 10.0, stage.bottom() - (ph + 6.0) * open), Vec2::new(stage.width() - 20.0, ph))
            };
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)));
            child.set_clip_rect(stage);
            child.set_opacity(motion::smoothstep(0.2, 0.9, open));
            egui::Frame::new().fill(style::popup_fill()).corner_radius(18).stroke(Stroke::new(1.0, LINE())).inner_margin(Margin::same(13)).show(&mut child, |ui| {
                ui.set_width(r.width() - 26.0);
                egui::ScrollArea::vertical().id_salt("media_tools").max_height(r.height() - 28.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    clear_sliders(ui);
                    self.media_tools(ui, &mut d, i);
                });
            });
        }
        let it = &mut d.items[i];
        it.past.tick(&it.edit, !down && !(ctx.egui_wants_keyboard_input() && matches!(d.tool, Tool::Text)));
        self.media.insert(chat.to_string(), d);
        ui.allocate_rect(stage, Sense::hover());
        if let Some(to) = go {
            self.media_go(chat, to);
        }
        if close {
            self.media_close();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn media_canvas(&mut self, ui: &egui::Ui, p: &egui::Painter, d: &mut Draft, i: usize, resp: &egui::Response, room: egui::Rect, k_open: f32, off: Vec2, down: bool) {
        let ctx = ui.ctx().clone();
        let cropping = d.tool == Tool::Crop;
        let size = d.items[i].size();
        let id = d.items[i].id;
        let f = d.items[i].edit.frame(size);
        // the window onto the turned picture: all of it while cropping, else what's kept
        let want = if cropping { WHOLE } else { d.items[i].edit.crop };
        let g = |n: &str, v: f32| motion::go(&ctx, egui::Id::unique(("media_win", id, n)), v, Tuning::new(0.38, 0.9)).0;
        let win = egui::Rect::from_min_max(egui::pos2(g("l", want.min.x) * f.x, g("t", want.min.y) * f.y), egui::pos2(g("r", want.max.x) * f.x, g("b", want.max.y) * f.y));
        let around = if cropping { room.shrink(14.0) } else { room };
        let base = fit(win.size().max(Vec2::splat(1.0)), around);
        // small pictures aren't blown up beyond twice their size
        let base = if base.width() > win.width() * 2.0 { egui::Rect::from_center_size(base.center(), win.size() * 2.0) } else { base };
        // zoom with the wheel, drag to look around
        if !cropping && resp.hovered() && d.items[i].hands.sel.is_none() {
            let (dy, z, m) = ctx.input(|x| (x.smooth_scroll_delta.y, x.zoom_delta(), x.pointer.hover_pos()));
            let k = (dy * 0.0025).exp() * z;
            if (k - 1.0).abs() > 1e-4
                && let Some(m) = m
            {
                let new = (d.zoom * k).clamp(1.0, 8.0);
                let c = base.center() + d.pan;
                d.pan -= (m - c) * (new / d.zoom - 1.0);
                d.zoom = new;
            }
        }
        if d.tool == Tool::None && resp.dragged() && !d.items[i].hands.holding() {
            d.pan += resp.drag_delta();
        }
        let zoom = motion::go(&ctx, egui::Id::unique(("media_zoom", id)), d.zoom, Tuning::new(0.20, 1.0)).0;
        let lim = (base.size() * d.zoom - around.size()).max(Vec2::ZERO) / 2.0;
        if !resp.dragged() {
            d.pan = d.pan.clamp(-lim, lim);
        }
        let pan = Vec2::new(motion::go(&ctx, egui::Id::unique(("media_px", id)), d.pan.x, Tuning::new(0.18, 1.0)).0, motion::go(&ctx, egui::Id::unique(("media_py", id)), d.pan.y, Tuning::new(0.18, 1.0)).0);
        let shown = egui::Rect::from_center_size(base.center() + pan + off + Vec2::new(0.0, (1.0 - k_open) * 40.0), base.size() * zoom * (0.88 + 0.12 * k_open));
        d.shown = shown.intersect(room.expand(14.0));
        let k = shown.width() / win.width().max(1.0);
        let edit = d.items[i].edit.clone();
        let frame_to = Xf::shift(-win.min.to_vec2()).then(Xf::scale(k, k)).then(Xf::shift(shown.min.to_vec2()));
        let view = edit.xf(size).then(frame_to);
        let clip = shown.intersect(p.clip_rect());
        let inside = p.with_clip_rect(clip);

        // ── hands on ──
        let it = &mut d.items[i];
        let mut changed = false;
        if it.what == What::Photo {
            match d.tool {
                Tool::Crop => changed |= crop_hands(ui, resp, &mut it.edit, f, frame_to, d.ratio, &mut d.crop_grab, down),
                Tool::Draw => {
                    let back = view.back();
                    let at = resp.interact_pointer_pos().or(resp.hover_pos());
                    // the brush is as big on every photo, however large the photo is
                    let w = d.width / view.size() * if matches!(d.pen, Pen::Blur | Pen::Pixel) { 3.0 } else if d.pen == Pen::Marker { 2.2 } else { 1.0 };
                    if d.rub {
                        if resp.is_pointer_button_down_on()
                            && let Some(m) = at
                        {
                            let q = back.apply(m.to_vec2());
                            let reach = 10.0 / view.size();
                            let n = it.edit.layers.len();
                            it.edit.layers.retain(|l| match &l.kind {
                                Kind::Stroke { pts, width, .. } => !pts.iter().any(|x| (l.place().apply(*x) - q).length() < width * l.scale / 2.0 + reach),
                                _ => true,
                            });
                            changed |= n != it.edit.layers.len();
                        }
                    } else if resp.is_pointer_button_down_on() && ctx.input(|i| i.pointer.primary_down()) {
                        if let Some(m) = at {
                            let q = back.apply(m.to_vec2());
                            if d.line.last().is_none_or(|l| (*l - q).length() * view.size() > 2.0) {
                                d.line.push(q);
                            }
                        }
                    } else if !d.line.is_empty() {
                        it.edit.layers.push(Layer::stroke(d.pen, &std::mem::take(&mut d.line), w, d.color));
                        changed = true;
                    }
                }
                _ => {
                    let t = it.hands.run(ui, resp, &mut it.edit.layers, &it.tiles, view, size, true);
                    changed |= t.changed;
                    // clicked a text: its tools open
                    if let Some(l) = it.hands.sel.and_then(|s| it.edit.layers.iter().find(|l| l.id == s))
                        && t.busy
                    {
                        let want = match l.kind {
                            Kind::Text(_) => Tool::Text,
                            Kind::Figure { .. } => Tool::Shape,
                            Kind::Picture(_) => Tool::Decor,
                            Kind::Stroke { .. } => d.tool,
                        };
                        d.tool = want;
                    }
                    d.write |= std::mem::take(&mut it.hands.write);
                    if resp.double_clicked() && it.hands.sel.is_none() {
                        (d.zoom, d.pan) = (1.0, Vec2::ZERO);
                    }
                }
            }
        }
        if changed {
            it.past.touched = true;
        }

        // ── the picture ──
        let mark = |ctx: &egui::Context| ctx.graphics(|g| g.get(p.layer_id()).map(|l| l.next_idx().0).unwrap_or(0));
        let first = mark(&ctx);
        let view = it.edit.xf(size).then(frame_to);
        if let Some(t) = &it.tex {
            if style::shadows() || !cropping {
                p.add(egui::epaint::Shadow { offset: [0, 6], blur: 26, spread: 0, color: Color32::from_black_alpha(90) }.as_shape(clip, 4.0));
            }
            quad(&inside, t.id(), size, Xf::shift(size / 2.0).then(view), 1.0);
        }
        let under = it.toned.as_ref().map(|t| (&*t.1, 1.0));
        let live = (!d.line.is_empty()).then(|| {
            let w = d.width / view.size() * if matches!(d.pen, Pen::Blur | Pen::Pixel) { 3.0 } else if d.pen == Pen::Marker { 2.2 } else { 1.0 };
            let mut l = Layer::stroke(d.pen, &d.line, w, d.color);
            l.id = u64::MAX;
            l
        });
        match live {
            Some(l) => {
                let all: Vec<Layer> = it.edit.layers.iter().cloned().chain([l]).collect();
                it.tiles.paint(&inside, &all, view, false, None, under);
            }
            None => it.tiles.paint(&inside, &it.edit.layers, view, !down, None, under),
        }
        let last = mark(&ctx);
        d.pose = ctx.graphics(|g| g.get(p.layer_id()).map(|l| l.all_entries().skip(first).take(last - first).cloned().collect()).unwrap_or_default());
        let it = &mut d.items[i];
        if it.what == What::Video {
            let c = shown.center();
            p.circle_filled(c, 30.0, Color32::from_black_alpha(150));
            paint_icon(p, c + Vec2::new(2.0, 0.0), icons::PLAY, 28.0, Color32::WHITE, true);
            p.text(shown.left_bottom() + Vec2::new(12.0, -12.0), Align2::LEFT_BOTTOM, format!("{}:{:02} · {}", it.secs as u64 / 60, it.secs as u64 % 60, fmt_size(it.bytes)), bold(13.0), Color32::WHITE);
            if resp.clicked() {
                let path = it.path.to_string_lossy().to_string();
                self.play_video(&path, "", 0.0);
            }
        }
        if cropping {
            paint_crop(p, &it.edit, f, frame_to, shown, d.crop_grab.is_some() || it.edit.angle != 0.0);
        } else if d.tool == Tool::Draw {
            if let Some(m) = resp.hover_pos() {
                ctx.set_cursor_icon(egui::CursorIcon::None);
                let r = if d.rub { 10.0 } else { d.width / 2.0 * if matches!(d.pen, Pen::Blur | Pen::Pixel) { 3.0 } else if d.pen == Pen::Marker { 2.2 } else { 1.0 } };
                p.circle_stroke(m, r.max(2.0), Stroke::new(2.6, Color32::from_black_alpha(120)));
                p.circle_stroke(m, r.max(2.0), Stroke::new(1.3, Color32::WHITE));
            }
        } else {
            it.hands.paint(p, &it.edit.layers, &it.tiles, view, size);
        }
    }

    fn media_tools(&mut self, ui: &mut egui::Ui, d: &mut Draft, i: usize) {
        let ctx = ui.ctx().clone();
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.label(RichText::new(t).font(bold(15.0)).color(TEXT()));
        };
        let size = d.items[i].size();
        // how big new things are: a good part of what's visible
        let see = (d.items[i].edit.frame(size) * d.items[i].edit.crop.size()).min_elem();
        let mut ch = false;
        match d.tool {
            Tool::None => {}
            Tool::Crop => {
                let it = &mut d.items[i];
                let e = &mut it.edit;
                head(ui, "Crop and rotate");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(5.0);
                    for (name, r) in RATIOS {
                        let f = e.frame(size);
                        let want = if r < 0.0 { f.x / f.y } else { r };
                        if chip(ui, name, d.ratio == r).clicked() {
                            d.ratio = r;
                            if want > 0.0 {
                                // the largest frame of that shape around the same middle
                                let h = (f.x / want).min(f.y);
                                let s = Vec2::new(h * want, h) / f;
                                let c = e.crop.center();
                                let c = egui::pos2(c.x.clamp(s.x / 2.0, 1.0 - s.x / 2.0), c.y.clamp(s.y / 2.0, 1.0 - s.y / 2.0));
                                e.crop = egui::Rect::from_center_size(c, s);
                                ch = true;
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    for (icon, tip, what) in [(icons::ARROW_COUNTER_CLOCKWISE, "Turn left", 0), (icons::ARROW_CLOCKWISE, "Turn right", 1), (icons::FLIP_HORIZONTAL, "Mirror", 2)] {
                        if icon_btn(ui, icon, 21.0, tip, what == 2 && e.flip).clicked() {
                            let c = e.crop;
                            if what == 2 {
                                e.flip = !e.flip;
                                e.crop = egui::Rect::from_min_max(egui::pos2(1.0 - c.max.x, c.min.y), egui::pos2(1.0 - c.min.x, c.max.y));
                            } else {
                                // a mirrored picture turns the other way inside
                                let right = (what == 1) != e.flip;
                                e.quarter = (e.quarter + if right { 1 } else { 3 }) % 4;
                                e.crop = if what == 1 {
                                    egui::Rect::from_min_max(egui::pos2(1.0 - c.max.y, c.min.x), egui::pos2(1.0 - c.min.y, c.max.x))
                                } else {
                                    egui::Rect::from_min_max(egui::pos2(c.min.y, 1.0 - c.max.x), egui::pos2(c.max.y, 1.0 - c.min.x))
                                };
                            }
                            ch = true;
                        }
                    }
                });
                ui.label(RichText::new("Straighten").size(12.5).color(MUTED()));
                let mut deg = e.angle.to_degrees() * if e.flip { -1.0 } else { 1.0 };
                ui.spacing_mut().slider_width = ui.available_width() - 60.0;
                if ui.add(egui::Slider::new(&mut deg, -45.0..=45.0).suffix("°").max_decimals(1)).changed() {
                    e.angle = if deg.abs() < 0.4 { 0.0 } else { deg.to_radians() * if e.flip { -1.0 } else { 1.0 } };
                    ch = true;
                }
                ui.horizontal(|ui| {
                    if ui.button("Reset").clicked() {
                        (e.crop, e.angle, e.quarter, e.flip) = (WHOLE, 0.0, 0, false);
                        d.ratio = 0.0;
                        ch = true;
                    }
                    if ui.add(egui::Button::new(RichText::new("Done").color(Color32::WHITE)).fill(ACCENT())).clicked() {
                        d.tool = Tool::None;
                    }
                });
            }
            Tool::Tone => {
                let it = &mut d.items[i];
                head(ui, "Filters");
                if it.samples.is_empty()
                    && let Some(p) = &it.pic
                {
                    let small = image::imageops::thumbnail(&**p, 150, (150.0 * size.y / size.x).max(1.0) as u32);
                    it.samples = (0..FILTERS.len())
                        .map(|n| {
                            let mut s = small.clone();
                            Tone { filter: n as u8, ..Default::default() }.apply(&mut s);
                            ctx.load_texture(format!("filter{}-{n}", it.id), egui::ColorImage::from_rgba_unmultiplied([s.width() as usize, s.height() as usize], s.as_raw()), TextureOptions::LINEAR)
                        })
                        .collect();
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(7.0);
                    for (n, (name, _)) in FILTERS.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(59.0, 78.0), Sense::click());
                        let on = flow::on(&ctx, resp.id, it.edit.tone.filter == n as u8, 0.16);
                        let hov = flow::on(&ctx, resp.id.with("h"), resp.hovered(), 0.12);
                        let b = egui::Rect::from_min_size(r.min, Vec2::splat(59.0)).shrink(2.5 - 1.5 * hov);
                        if let Some(t) = it.samples.get(n) {
                            ui.painter().add(egui::epaint::RectShape::filled(b, 10.0, Color32::WHITE).with_texture(t.id(), features::cover_uv(t.size_vec2(), b.size())));
                        }
                        if on > 0.01 {
                            ui.painter().rect_stroke(b.expand(1.0), 11.0, Stroke::new(2.5 * on, ACCENT()), egui::StrokeKind::Middle);
                        }
                        ui.painter().text(egui::pos2(r.center().x, r.bottom() - 8.0), Align2::CENTER_CENTER, *name, FontId::proportional(11.5), MUTED().lerp_to_gamma(TEXT(), on));
                        if resp.clicked() {
                            it.edit.tone.filter = n as u8;
                            ch = true;
                        }
                    }
                });
                head(ui, "Light and colour");
                let t = &mut it.edit.tone;
                ui.spacing_mut().slider_width = 130.0;
                for (name, v) in [("Brightness", &mut t.light), ("Contrast", &mut t.contrast), ("Colour", &mut t.color), ("Warmth", &mut t.warmth)] {
                    let r = ui.add(egui::Slider::new(v, -1.0..=1.0).show_value(false).text(name));
                    if r.double_clicked() {
                        *v = 0.0;
                    }
                    ch |= r.changed() || r.double_clicked();
                }
                if !t.is_plain() && ui.button("Reset").clicked() {
                    *t = Tone::default();
                    ch = true;
                }
            }
            Tool::Draw => {
                head(ui, "Draw");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(5.0);
                    for (p, name) in [(Pen::Pen, "Pen"), (Pen::Marker, "Highlighter"), (Pen::Neon, "Neon"), (Pen::Blur, "Blur"), (Pen::Pixel, "Pixelate")] {
                        if chip(ui, name, !d.rub && d.pen == p).clicked() {
                            (d.pen, d.rub) = (p, false);
                        }
                    }
                    if chip(ui, "Eraser", d.rub).clicked() {
                        d.rub = true;
                    }
                });
                if d.rub {
                    ui.label(RichText::new("Touch a line to remove it.").size(12.5).color(MUTED()));
                } else {
                    ui.spacing_mut().slider_width = 170.0;
                    ui.add(egui::Slider::new(&mut d.width, 2.0..=50.0).show_value(false).text("Size"));
                    if matches!(d.pen, Pen::Blur | Pen::Pixel) {
                        ui.label(RichText::new("Paint over faces, numbers or anything private. It's really gone from what you send.").size(12.5).color(MUTED()));
                    } else {
                        ui.horizontal_wrapped(|ui| colors(ui, &mut d.color));
                    }
                }
            }
            Tool::Shape => {
                head(ui, "Shapes");
                let mut new = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(5.0);
                    for (f, name) in FIGURES {
                        if chip(ui, name, false).clicked() {
                            new = Some(f);
                        }
                    }
                });
                if let Some(what) = new {
                    let thin = matches!(what, Figure::Arrow | Figure::Line);
                    let it = &mut d.items[i];
                    let s = if what == Figure::Bubble { Vec2::new(150.0, 110.0) } else if thin { Vec2::new(150.0, 20.0) } else { Vec2::splat(120.0) };
                    let kind = Kind::Figure { what, size: s, color: d.color, line: if thin { 9.0 } else if d.filled { 0.0 } else { 7.0 } };
                    it.hands.sel = Some(it.edit.put(kind, size, see * 0.4 / 120.0));
                    ch = true;
                }
                let it = &mut d.items[i];
                let sel = it.hands.sel;
                if ui.horizontal_wrapped(|ui| colors(ui, &mut d.color)).inner {
                    for l in it.edit.layers.iter_mut().filter(|l| Some(l.id) == sel) {
                        if let Kind::Figure { color, .. } = &mut l.kind {
                            *color = d.color;
                            ch = true;
                        }
                    }
                }
                if switch(ui, &mut d.filled, "Filled") {
                    for l in it.edit.layers.iter_mut().filter(|l| Some(l.id) == sel) {
                        if let Kind::Figure { line, what, .. } = &mut l.kind
                            && !matches!(what, Figure::Arrow | Figure::Line)
                        {
                            *line = if d.filled { 0.0 } else { 7.0 };
                            ch = true;
                        }
                    }
                }
                if let Some(Kind::Figure { line, size, what, .. }) = it.edit.layers.iter_mut().find(|l| Some(l.id) == sel).map(|l| &mut l.kind) {
                    ui.spacing_mut().slider_width = 140.0;
                    if *line > 0.0 {
                        ch |= ui.add(egui::Slider::new(line, 2.0..=30.0).show_value(false).text("Thickness")).changed();
                    }
                    ch |= ui.add(egui::Slider::new(&mut size.x, 30.0..=400.0).show_value(false).text("Width")).changed();
                    if !matches!(what, Figure::Arrow | Figure::Line) {
                        ch |= ui.add(egui::Slider::new(&mut size.y, 30.0..=400.0).show_value(false).text("Height")).changed();
                    }
                }
            }
            Tool::Text => {
                head(ui, "Text");
                let write = std::mem::take(&mut d.write);
                let it = &mut d.items[i];
                let sel = it.hands.sel;
                let mut has = false;
                if let Some(Kind::Text(t)) = it.edit.layers.iter_mut().find(|l| Some(l.id) == sel).map(|l| &mut l.kind) {
                    ch |= text_controls(ui, t, write);
                    d.color = t.color;
                    has = true;
                }
                if ui.button(labeled(icons::PLUS, if has { "Another text" } else { "Add text" })).clicked() {
                    add_text(it, d.color);
                    d.write = true;
                    ch = true;
                }
            }
            Tool::Decor => {
                head(ui, "Emoji and stickers");
                if let Some(kind) = self.decor_picker(ui, &mut d.query, (ui.available_height() - 60.0).max(220.0)) {
                    let it = &mut d.items[i];
                    it.hands.sel = Some(it.edit.put(kind, size, see * 0.28 / 100.0));
                    ch = true;
                }
            }
        }
        // what every layer can do
        let it = &mut d.items[i];
        if let Some(id) = it.hands.sel
            && let Some(l) = it.edit.layers.iter_mut().find(|l| l.id == id)
        {
            ui.separator();
            ui.spacing_mut().slider_width = 130.0;
            ch |= ui.add(egui::Slider::new(&mut l.opacity, 0.1..=1.0).show_value(false).text("Opacity")).changed();
            if matches!(l.kind, Kind::Picture(_)) {
                let most = see * 0.03;
                ch |= ui.add(egui::Slider::new(&mut l.outline, 0.0..=most).show_value(false).text("Outline")).changed();
            }
            let mut act = 0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (n, icon, tip) in [(1, icons::FLIP_HORIZONTAL, "Mirror"), (2, icons::CARET_DOWN, "Further back (Ctrl+Down)"), (3, icons::STACK, "Further front (Ctrl+Up)"), (4, icons::COPY, "Copy (Ctrl+D)"), (5, icons::TRASH, "Delete (Del)")] {
                    if icon_btn(ui, icon, 18.0, tip, false).clicked() {
                        act = n;
                    }
                }
            });
            match act {
                1 => l.flip = !l.flip,
                2 | 3 => {
                    raise(&mut it.edit.layers, id, act == 3);
                }
                4 => it.hands.copy(&mut it.edit.layers, id, see * 0.04),
                5 => it.edit.layers.retain(|l| l.id != id),
                _ => {}
            }
            ch |= act > 0;
        }
        if ch {
            d.items[i].past.touched = true;
        }
    }

    /// "@Name" picked from the list → "@number" for WhatsApp (longest names first).
    pub(super) fn mentions_out(&self, text: &str) -> (String, Vec<String>) {
        let mut text = text.to_string();
        let mut picked: Vec<(&String, &String)> = self.mentions.iter().map(|(l, j)| (l, j)).collect();
        picked.sort_by_key(|(l, _)| std::cmp::Reverse(l.len()));
        let mut out = vec![];
        for (label, jid) in picked {
            if text.contains(label.as_str()) {
                text = text.replace(label.as_str(), &format!("@{}", jid.split('@').next().unwrap_or("")));
                out.push(jid.clone());
            }
        }
        (text, out)
    }
}

fn add_text(it: &mut Item, color: Rgb) {
    let size = it.size();
    let see = (it.edit.frame(size) * it.edit.crop.size()).min_elem();
    let kind = Kind::Text(TextLayer { text: "Text".into(), font: 1, style: TextStyle::Outline, color: if color == [255, 59, 48] { [255, 255, 255] } else { color }, second: None, align: 1, bend: 0.0 });
    it.hands.sel = Some(it.edit.put(kind, size, see * 0.13 / 64.0));
    it.past.touched = true;
}

/// Drag the corners, the edges or the whole frame. `to`: turned picture → screen.
#[allow(clippy::too_many_arguments)]
fn crop_hands(ui: &egui::Ui, resp: &egui::Response, e: &mut Edit, f: Vec2, to: Xf, ratio: f32, grab: &mut Option<(u8, egui::Rect, egui::Pos2)>, down: bool) -> bool {
    let on = |c: egui::Rect| egui::Rect::from_min_max(to.pos(c.min.to_vec2() * f), to.pos(c.max.to_vec2() * f));
    let r = on(e.crop);
    // bits: 1 left, 2 right, 4 top, 8 bottom, 16 all of it
    let spot = |m: egui::Pos2| -> u8 {
        if !r.expand(16.0).contains(m) {
            return 0;
        }
        let near = |a: f32, b: f32| (a - b).abs() < 16.0;
        let b = (near(m.x, r.left()) as u8) | ((near(m.x, r.right()) as u8) << 1) | ((near(m.y, r.top()) as u8) << 2) | ((near(m.y, r.bottom()) as u8) << 3);
        if b == 0 { 16 } else { b }
    };
    let mouse = ui.input(|i| i.pointer.interact_pos());
    if !down {
        *grab = None;
    }
    if grab.is_none()
        && let Some(m) = resp.hover_pos().or(mouse)
        && (resp.contains_pointer() || resp.is_pointer_button_down_on())
    {
        let s = spot(m);
        ui.ctx().set_cursor_icon(match s {
            0 => egui::CursorIcon::Default,
            16 => egui::CursorIcon::Grab,
            5 | 10 => egui::CursorIcon::ResizeNwSe,
            6 | 9 => egui::CursorIcon::ResizeNeSw,
            1 | 2 => egui::CursorIcon::ResizeHorizontal,
            _ => egui::CursorIcon::ResizeVertical,
        });
        if s != 0 && ui.input(|i| i.pointer.primary_pressed()) {
            *grab = Some((s, e.crop, m));
        }
    }
    let (Some((s, was, from)), Some(m)) = (*grab, mouse) else { return false };
    let d = (m - from) / to.size() / f;
    let mut c = was;
    let min = Vec2::splat(24.0) / f;
    if s == 16 {
        let d = d.clamp(-was.min.to_vec2(), Vec2::splat(1.0) - was.max.to_vec2());
        c = was.translate(d);
    } else {
        if s & 1 != 0 {
            c.min.x = (was.min.x + d.x).clamp(0.0, was.max.x - min.x);
        }
        if s & 2 != 0 {
            c.max.x = (was.max.x + d.x).clamp(was.min.x + min.x, 1.0);
        }
        if s & 4 != 0 {
            c.min.y = (was.min.y + d.y).clamp(0.0, was.max.y - min.y);
        }
        if s & 8 != 0 {
            c.max.y = (was.max.y + d.y).clamp(was.min.y + min.y, 1.0);
        }
        let want = if ratio < 0.0 { f.x / f.y } else { ratio };
        if want > 0.0 {
            // width over height, in parts of the picture
            let q = want * f.y / f.x;
            let (mut w, mut h) = (c.width(), c.height());
            if s & 3 == 0 {
                w = h * q;
            } else if s & 12 == 0 {
                h = w / q;
            } else if w / h > q {
                w = h * q;
            } else {
                h = w / q;
            }
            // the opposite corner (or the middle of the opposite edge) stays
            let ax = if s & 1 != 0 { 1.0 } else if s & 2 != 0 { 0.0 } else { 0.5 };
            let ay = if s & 4 != 0 { 1.0 } else if s & 8 != 0 { 0.0 } else { 0.5 };
            let hold = egui::pos2(was.min.x + was.width() * ax, was.min.y + was.height() * ay);
            let room = Vec2::new(
                if ax == 0.0 { 1.0 - hold.x } else if ax == 1.0 { hold.x } else { hold.x.min(1.0 - hold.x) * 2.0 },
                if ay == 0.0 { 1.0 - hold.y } else if ay == 1.0 { hold.y } else { hold.y.min(1.0 - hold.y) * 2.0 },
            );
            let k = (room.x / w).min(room.y / h).min(1.0);
            (w, h) = (w * k, h * k);
            c = egui::Rect::from_min_size(hold - Vec2::new(w * ax, h * ay), Vec2::new(w, h));
        }
    }
    let moved = c != e.crop;
    e.crop = c;
    moved
}

fn paint_crop(p: &egui::Painter, e: &Edit, f: Vec2, to: Xf, all: egui::Rect, grid: bool) {
    let r = egui::Rect::from_min_max(to.pos(e.crop.min.to_vec2() * f), to.pos(e.crop.max.to_vec2() * f));
    let dim = Color32::from_black_alpha(150);
    for part in [
        egui::Rect::from_min_max(all.min, egui::pos2(all.right(), r.top())),
        egui::Rect::from_min_max(egui::pos2(all.left(), r.bottom()), all.max),
        egui::Rect::from_min_max(egui::pos2(all.left(), r.top()), r.left_bottom()),
        egui::Rect::from_min_max(r.right_top(), egui::pos2(all.right(), r.bottom())),
    ] {
        if part.is_positive() {
            p.rect_filled(part, 0.0, dim);
        }
    }
    let k = flow::on(p.ctx(), egui::Id::unique("crop_grid"), grid, 0.2);
    let thin = Stroke::new(1.0, Color32::from_white_alpha((60.0 + 80.0 * k) as u8));
    for i in 1..3 {
        let t = i as f32 / 3.0;
        p.line_segment([egui::pos2(r.left() + r.width() * t, r.top()), egui::pos2(r.left() + r.width() * t, r.bottom())], thin);
        p.line_segment([egui::pos2(r.left(), r.top() + r.height() * t), egui::pos2(r.right(), r.top() + r.height() * t)], thin);
    }
    p.rect_stroke(r, 0.0, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Middle);
    let l = 20.0f32.min(r.width() / 3.0).min(r.height() / 3.0);
    let fat = Stroke::new(4.0, Color32::WHITE);
    for (c, x, y) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.left_bottom(), 1.0, -1.0), (r.right_bottom(), -1.0, -1.0)] {
        p.line_segment([c - Vec2::new(2.0 * x, 0.0), c + Vec2::new(l * x, 0.0)], fat);
        p.line_segment([c, c + Vec2::new(0.0, l * y)], fat);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// red | green
    /// blue | white
    fn four(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba(match (x < w / 2, y < h / 2) { (true, true) => [255, 0, 0, 255], (false, true) => [0, 255, 0, 255], (true, false) => [0, 0, 255, 255], _ => [255, 255, 255, 255] }))
    }

    #[test]
    fn turning_and_mirroring() {
        let img = four(200, 100);
        let size = Vec2::new(200.0, 100.0);
        let at = |i: &RgbaImage, x: f32, y: f32| i.get_pixel((i.width() as f32 * x) as u32, (i.height() as f32 * y) as u32).0;
        let e = Edit { quarter: 1, ..Default::default() };
        let r = e.render(img.clone(), size, 4000);
        assert_eq!(r.dimensions(), (100, 200));
        // to the right: what was bottom left is top left now
        assert_eq!(at(&r, 0.25, 0.25), [0, 0, 255, 255]);
        assert_eq!(at(&r, 0.75, 0.25), [255, 0, 0, 255]);
        let e = Edit { flip: true, ..Default::default() };
        assert_eq!(at(&e.render(img, size, 4000), 0.25, 0.25), [0, 255, 0, 255]);
    }

    #[test]
    fn straightening_leaves_no_empty_corners() {
        let img = RgbaImage::from_pixel(300, 200, Rgba([10, 20, 30, 255]));
        for deg in [-45.0f32, -12.0, 5.0, 45.0] {
            for quarter in 0..4 {
                let e = Edit { angle: deg.to_radians(), quarter, ..Default::default() };
                let r = e.render(img.clone(), Vec2::new(300.0, 200.0), 4000);
                assert!(r.pixels().all(|p| p.0[0] < 40), "{deg} {quarter}");
            }
        }
    }

    #[test]
    fn cropped_and_scaled_layers_stay_in_place() {
        // edited at half the size of the original
        let img = four(400, 400);
        let mut e = Edit { crop: egui::Rect::from_min_max(egui::pos2(0.5, 0.5), egui::pos2(1.0, 1.0)), ..Default::default() };
        let dot = Arc::new(RgbaImage::from_pixel(20, 20, Rgba([0, 0, 0, 255])));
        e.put(Kind::Picture(dot), Vec2::splat(200.0), 0.2); // 20 units wide, in the middle of the crop
        let r = e.render(img, Vec2::splat(200.0), 100);
        assert_eq!(r.dimensions(), (100, 100));
        assert_eq!(r.get_pixel(50, 50).0, [0, 0, 0, 255]);
        assert_eq!(r.get_pixel(20, 50).0, [255, 255, 255, 255]);
    }

    #[test]
    fn a_new_layer_is_upright_on_a_turned_picture() {
        for (quarter, flip) in [(1, false), (2, true), (3, true), (0, true)] {
            let mut e = Edit { quarter, flip, ..Default::default() };
            let id = e.put(Kind::Picture(Arc::new(RgbaImage::new(4, 4))), Vec2::new(300.0, 200.0), 1.0);
            let l = e.layers.iter().find(|l| l.id == id).unwrap();
            let v = l.place().then(e.xf(Vec2::new(300.0, 200.0)));
            let (o, x, y) = (v.apply(Vec2::ZERO), v.apply(Vec2::new(10.0, 0.0)), v.apply(Vec2::new(0.0, 10.0)));
            assert!((x - o - Vec2::new(10.0, 0.0)).length() < 0.01 && (y - o - Vec2::new(0.0, 10.0)).length() < 0.01, "{quarter} {flip}");
        }
    }

    #[test]
    fn what_is_sent_has_no_camera_data_and_the_right_size() {
        let dir = std::env::temp_dir().join("litewa-media-test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.jpg");
        image::DynamicImage::ImageRgba8(four(3000, 1500)).to_rgb8().save(&p).unwrap();
        for (hd, w) in [(false, 1600), (true, 3000)] {
            let out = prepare(&p, &Edit::default(), Vec2::new(1600.0, 800.0), hd).unwrap();
            assert_ne!(out, p);
            let i = image::open(&out).unwrap();
            assert_eq!((i.width(), i.height()), (w, w / 2));
            let _ = std::fs::remove_file(out);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
