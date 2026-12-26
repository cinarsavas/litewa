//! Animated stickers (animated WebP / GIF files) and WhatsApp "GIFs" (silent looping MP4s)
//! playing inline. Decoded frames are capped and cached LRU so memory stays small.

use super::*;
use image::AnimationDecoder;
use parking_lot::Mutex;

const MAX_FRAMES: usize = 48;
const MAX_ANIMS: usize = 12;
const MAX_GIF_PLAYERS: usize = 4;

pub(super) enum Anim {
    Loading,
    /// not animated (or failed): draw the normal still texture
    Still,
    Frames { frames: Vec<(TextureHandle, f32)>, total: f32, used: Moment },
}

type Inbox = Arc<Mutex<Vec<(String, Option<Vec<(egui::ColorImage, f32)>>)>>>;

fn inbox() -> &'static Inbox {
    static I: std::sync::OnceLock<Inbox> = std::sync::OnceLock::new();
    I.get_or_init(Default::default)
}

/// Decode an animated WebP/GIF to at most MAX_FRAMES frames (delays merged when skipping).
fn decode(bytes: &[u8], max_px: u32) -> Option<Vec<(egui::ColorImage, f32)>> {
    use image::codecs::{gif::GifDecoder, webp::WebPDecoder};
    let cur = std::io::Cursor::new(bytes);
    let frames: Vec<image::Frame> = if bytes.starts_with(b"GIF8") {
        GifDecoder::new(cur).ok()?.into_frames().take(400).collect::<Result<_, _>>().ok()?
    } else {
        let d = WebPDecoder::new(cur).ok()?;
        if !d.has_animation() {
            return None;
        }
        d.into_frames().take(400).collect::<Result<_, _>>().ok()?
    };
    if frames.len() < 2 {
        return None;
    }
    let step = frames.len().div_ceil(MAX_FRAMES);
    let mut out = Vec::new();
    for chunk in frames.chunks(step) {
        let delay: f32 = chunk
            .iter()
            .map(|f| {
                let (n, d) = f.delay().numer_denom_ms();
                (n as f32 / d.max(1) as f32 / 1000.0).max(0.02)
            })
            .sum();
        let buf = chunk[0].buffer();
        let img = image::DynamicImage::ImageRgba8(buf.clone());
        let img = if img.width() > max_px || img.height() > max_px { img.thumbnail(max_px, max_px) } else { img };
        let rgba = img.to_rgba8();
        out.push((egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba), delay));
    }
    Some(out)
}

pub(super) struct GifPlayer {
    player: crate::player::VideoPlayer,
    tex: Option<TextureHandle>,
    seq: u64,
    drawn: Moment,
}

impl App {
    /// Current frame of an animated sticker, or None (still image / not decoded yet).
    pub(super) fn anim_frame(&mut self, ctx: &egui::Context, key: &str, path: &str, max_px: u32) -> Option<TextureHandle> {
        if self.bg_pause && (!self.visible || ctx.input(|i| i.viewport().minimized.unwrap_or(false))) {
            return None; // window in the background: show the still frame, don't keep redrawing
        }
        // pick up finished decodes
        let done: Vec<_> = std::mem::take(&mut *inbox().lock());
        for (k, frames) in done {
            let a = match frames {
                Some(fr) => {
                    let total = fr.iter().map(|f| f.1).sum::<f32>().max(0.05);
                    let frames = fr.into_iter().enumerate().map(|(i, (img, d))| (ctx.load_texture(format!("{k}#{i}"), img, egui::TextureOptions::LINEAR), d)).collect();
                    Anim::Frames { frames, total, used: Moment::now() }
                }
                None => Anim::Still,
            };
            self.anims.insert(k, a);
        }
        match self.anims.get_mut(key) {
            Some(Anim::Frames { frames, total, used }) => {
                *used = Moment::now();
                let t = (ctx.input(|i| i.time) as f32) % *total;
                let mut acc = 0.0;
                let mut pick = 0;
                for (i, (_, d)) in frames.iter().enumerate() {
                    acc += d;
                    if t < acc {
                        pick = i;
                        break;
                    }
                }
                let wait = (acc - t).clamp(0.016, 0.5);
                ctx.request_repaint_after(Duration::from_secs_f32(wait));
                Some(frames[pick].0.clone())
            }
            Some(_) => None,
            None => {
                // only files that can be animated
                let lower = path.to_lowercase();
                if !(lower.ends_with(".webp") || lower.ends_with(".gif")) {
                    self.anims.insert(key.to_string(), Anim::Still);
                    return None;
                }
                self.evict_anims();
                self.anims.insert(key.to_string(), Anim::Loading);
                let (k, p, ctx2) = (key.to_string(), path.to_string(), ctx.clone());
                std::thread::spawn(move || {
                    let fr = std::fs::read(&p).ok().and_then(|b| decode(&b, max_px));
                    inbox().lock().push((k, fr));
                    ctx2.request_repaint();
                });
                None
            }
        }
    }

    fn evict_anims(&mut self) {
        let n = self.anims.values().filter(|a| matches!(a, Anim::Frames { .. })).count();
        // drop anything not shown for a while, then the oldest if still too many
        self.anims.retain(|_, a| !matches!(a, Anim::Frames { used, .. } if used.elapsed() > Duration::from_secs(30)));
        if n >= MAX_ANIMS
            && let Some(old) = self.anims.iter().filter_map(|(k, a)| if let Anim::Frames { used, .. } = a { Some((k.clone(), *used)) } else { None }).min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal)).map(|x| x.0)
        {
            self.anims.remove(&old);
        }
    }

    /// A WhatsApp GIF (looping silent MP4) playing inline. None until the first frame is ready.
    pub(super) fn gif_frame(&mut self, ctx: &egui::Context, id: &str, path: &str) -> Option<TextureHandle> {
        if self.bg_pause && (!self.visible || ctx.input(|i| i.viewport().minimized.unwrap_or(false))) {
            self.gif_players.clear();
            return None;
        }
        self.gif_players.retain(|_, g| g.drawn.elapsed() < Duration::from_millis(800));
        if !self.gif_players.contains_key(id) {
            if self.gif_players.len() >= MAX_GIF_PLAYERS {
                return None;
            }
            let c2 = ctx.clone();
            let p = crate::player::VideoPlayer::open(PathBuf::from(path), 0.0, Arc::new(move || c2.request_repaint())).ok()?;
            p.set_muted(true);
            self.gif_players.insert(id.to_string(), GifPlayer { player: p, tex: None, seq: 0, drawn: Moment::now() });
        }
        let g = self.gif_players.get_mut(id)?;
        g.drawn = Moment::now();
        if let Some(f) = g.player.take_frame(g.seq) {
            g.seq = f.seq;
            let img = egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.px);
            match &mut g.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => g.tex = Some(ctx.load_texture(format!("gif:{id}"), img, egui::TextureOptions::LINEAR)),
            }
        }
        if g.player.finished() {
            // loop
            let c2 = ctx.clone();
            if let Ok(p) = crate::player::VideoPlayer::open(PathBuf::from(path), 0.0, Arc::new(move || c2.request_repaint())) {
                p.set_muted(true);
                g.player = p;
                g.seq = 0;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(40));
        g.tex.clone()
    }
}
