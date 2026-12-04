//! Animated stickers from a GIF, an animated WebP or a short MP4: frames fitted into a
//! transparent 512×512 square and encoded as an animated WebP under WhatsApp's 500 KB limit.

use anyhow::{Result, anyhow};
use image::{AnimationDecoder, RgbaImage};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const S: u32 = 512;
/// WhatsApp: animated stickers up to 500 KB, up to ~10 s
const MAX_BYTES: usize = 500 * 1024;
const MAX_SECS: f32 = 8.0;

/// (frame, delay ms)
type Frames = Vec<(RgbaImage, u32)>;

fn fit(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let k = S as f32 / w.max(h).max(1) as f32;
    let (nw, nh) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    let small = image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle);
    let mut out = RgbaImage::new(S, S);
    image::imageops::overlay(&mut out, &small, ((S - nw) / 2) as i64, ((S - nh) / 2) as i64);
    out
}

fn decode_anim(bytes: &[u8]) -> Result<Frames> {
    use image::codecs::{gif::GifDecoder, webp::WebPDecoder};
    let cur = std::io::Cursor::new(bytes);
    let frames: Vec<image::Frame> = if bytes.starts_with(b"GIF8") {
        GifDecoder::new(cur)?.into_frames().take(600).collect::<Result<_, _>>()?
    } else {
        WebPDecoder::new(cur)?.into_frames().take(600).collect::<Result<_, _>>()?
    };
    Ok(frames
        .into_iter()
        .map(|f| {
            let (n, d) = f.delay().numer_denom_ms();
            let ms = (n / d.max(1)).max(20);
            (f.into_buffer(), ms)
        })
        .collect())
}

/// Sample a video (played silently in the background) at ~12 fps.
fn sample_video(path: &Path) -> Result<Frames> {
    let p = crate::player::VideoPlayer::open(path.to_path_buf(), 0.0, std::sync::Arc::new(|| {}))?;
    p.set_muted(true);
    let end = p.duration.min(MAX_SECS as f64);
    let mut out: Frames = vec![];
    let mut seen = 0;
    let mut last_pos = 0.0;
    let start = Instant::now();
    while p.position() < end && !p.finished() && start.elapsed() < Duration::from_secs_f64(end + 5.0) {
        if let Some(f) = p.take_frame(seen) {
            seen = f.seq;
            let pos = p.position();
            if out.is_empty() || pos - last_pos >= 1.0 / 12.0 {
                if let Some(img) = RgbaImage::from_raw(f.w as u32, f.h as u32, f.px) {
                    if let Some(l) = out.last_mut() {
                        l.1 = (((pos - last_pos) * 1000.0) as u32).max(20);
                    }
                    out.push((img, 83));
                    last_pos = pos;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    if out.is_empty() {
        return Err(anyhow!("couldn't read any frames from this video"));
    }
    Ok(out)
}

/// Keep at most `max_secs`, then drop frames (merging their time) down to `max_frames`.
fn trim(frames: Frames, max_frames: usize) -> Frames {
    let mut t = 0u32;
    let mut kept: Frames = vec![];
    for (img, d) in frames {
        if t as f32 / 1000.0 >= MAX_SECS {
            break;
        }
        t += d;
        kept.push((img, d));
    }
    if kept.len() <= max_frames {
        return kept;
    }
    let step = kept.len().div_ceil(max_frames);
    kept.chunks(step).map(|c| (c[0].0.clone(), c.iter().map(|x| x.1).sum())).collect()
}

fn encode(frames: &Frames, quality: f32) -> Result<Vec<u8>> {
    let mut cfg = webp::WebPConfig::new().map_err(|_| anyhow!("webp config"))?;
    cfg.quality = quality;
    cfg.method = 4;
    let mut enc = webp::AnimEncoder::new(S, S, &cfg);
    enc.set_bgcolor([0, 0, 0, 0]);
    enc.set_loop_count(0);
    let mut ts = 0i32;
    for (img, d) in frames {
        enc.add_frame(webp::AnimFrame::from_rgba(img.as_raw(), S, S, ts));
        ts += *d as i32;
    }
    Ok(enc.try_encode().map_err(|e| anyhow!("encode: {e:?}"))?.to_vec())
}

/// Make the sticker; returns the .webp path. Slow (seconds): run off the UI thread.
pub fn make(src: &Path, out_dir: &Path) -> Result<PathBuf> {
    let lower = src.to_string_lossy().to_lowercase();
    let frames = if lower.ends_with(".mp4") || lower.ends_with(".mov") || lower.ends_with(".m4v") {
        sample_video(src)?
    } else {
        decode_anim(&std::fs::read(src)?)?
    };
    if frames.len() < 2 {
        return Err(anyhow!("that picture isn't animated"));
    }
    let mut max_frames = 60;
    let mut q = 75.0;
    let bytes = loop {
        let fr: Frames = trim(frames.clone(), max_frames).into_iter().map(|(i, d)| (fit(&i), d)).collect();
        let b = encode(&fr, q)?;
        if b.len() <= MAX_BYTES || (q <= 20.0 && max_frames <= 12) {
            break b;
        }
        if q > 35.0 {
            q -= 15.0;
        } else {
            max_frames = (max_frames * 2 / 3).max(12);
        }
    };
    if bytes.len() > MAX_BYTES {
        return Err(anyhow!("too big even at low quality; try a shorter clip"));
    }
    std::fs::create_dir_all(out_dir)?;
    let path = out_dir.join(format!("made-anim-{}.webp", chrono::Utc::now().timestamp_millis()));
    std::fs::write(&path, bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn gif_to_animated_webp() {
        use image::{Delay, Frame, codecs::gif::GifEncoder};
        let mut buf = vec![];
        {
            let mut enc = GifEncoder::new(&mut buf);
            for i in 0..10u8 {
                let img = image::RgbaImage::from_fn(200, 120, |x, _| image::Rgba([i * 20, (x % 255) as u8, 80, 255]));
                enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(100, 1))).unwrap();
            }
        }
        let dir = std::env::temp_dir().join("litewa-anim-test");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.gif");
        std::fs::write(&src, buf).unwrap();
        let out = super::make(&src, &dir).unwrap();
        let b = std::fs::read(out).unwrap();
        assert!(b.len() < super::MAX_BYTES && b.windows(4).any(|w| w == b"ANIM"));
    }
}
