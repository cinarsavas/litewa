//! Moving stickers: reading GIFs and animated WebPs, writing the animated WebP WhatsApp plays, and
//! the pack name and emoji WhatsApp keeps inside sticker files.

use anyhow::{Result, anyhow, ensure};
use image::{AnimationDecoder, RgbaImage};

const S: u32 = 512;

/// The pictures of a GIF or animated WebP, at most `side` pixels long and `secs` seconds in all,
/// each with how long it's shown (ms).
pub fn decode(bytes: &[u8], side: u32, secs: f32) -> Result<Vec<(RgbaImage, u32)>> {
    use image::codecs::{gif::GifDecoder, webp::WebPDecoder};
    let cur = std::io::Cursor::new(bytes);
    let frames: Box<dyn Iterator<Item = image::ImageResult<image::Frame>>> =
        if bytes.starts_with(b"GIF8") { Box::new(GifDecoder::new(cur)?.into_frames()) } else { Box::new(WebPDecoder::new(cur)?.into_frames()) };
    let mut out: Vec<(RgbaImage, u32)> = vec![];
    let mut total = 0;
    for f in frames {
        let f = f?;
        let (n, d) = f.delay().numer_denom_ms();
        // browsers show "as fast as possible" at ten a second
        let ms = match n / d.max(1) {
            0..=10 => 100,
            ms => ms,
        };
        total += ms;
        // no more than 20 a second: the ones in between only add their time
        if let Some(l) = out.last_mut()
            && l.1 < 45
        {
            l.1 += ms;
        } else {
            let img = f.into_buffer();
            let big = img.width().max(img.height());
            let img = if big > side {
                let k = side as f32 / big as f32;
                image::imageops::resize(&img, ((img.width() as f32 * k) as u32).max(1), ((img.height() as f32 * k) as u32).max(1), image::imageops::FilterType::Triangle)
            } else {
                img
            };
            out.push((img, ms));
        }
        if total as f32 >= secs * 1000.0 {
            break;
        }
    }
    Ok(out)
}

pub fn encode(frames: &[(RgbaImage, u32)], quality: f32) -> Result<Vec<u8>> {
    let mut cfg = webp::WebPConfig::new().map_err(|_| anyhow!("webp config"))?;
    cfg.quality = quality;
    cfg.alpha_quality = 80;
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

/// Puts the pack name, its maker and the emoji it stands for into a sticker file, where every
/// WhatsApp looks for them.
pub fn with_info(webp: Vec<u8>, pack: &str, author: &str, emojis: &str) -> Result<Vec<u8>> {
    use unicode_segmentation::UnicodeSegmentation;
    ensure!(webp.len() > 20 && &webp[..4] == b"RIFF" && &webp[8..12] == b"WEBP", "not a webp");
    let tags: Vec<&str> = emojis.graphemes(true).filter(|g| emojis::get(g).is_some()).take(3).collect();
    let json = serde_json::json!({
        "sticker-pack-id": "app.litewa.made",
        "sticker-pack-name": if pack.trim().is_empty() { "LiteWA" } else { pack.trim() },
        "sticker-pack-publisher": author.trim(),
        "emojis": tags,
    })
    .to_string();
    // a tiny TIFF with one entry, 0x5741 ("WA"), that holds the text
    let mut exif = vec![0x49, 0x49, 0x2A, 0, 8, 0, 0, 0, 1, 0, 0x41, 0x57, 7, 0];
    exif.extend((json.len() as u32).to_le_bytes());
    exif.extend(26u32.to_le_bytes());
    exif.extend([0, 0, 0, 0]);
    exif.extend(json.as_bytes());
    let mut chunks: Vec<([u8; 4], Vec<u8>)> = vec![];
    let mut i = 12;
    while i + 8 <= webp.len() {
        let len = u32::from_le_bytes(webp[i + 4..i + 8].try_into()?) as usize;
        ensure!(i + 8 + len <= webp.len(), "broken webp");
        chunks.push((webp[i..i + 4].try_into()?, webp[i + 8..i + 8 + len].to_vec()));
        i += 8 + len + len % 2;
    }
    const EXIF: u8 = 0x08;
    const ALPHA: u8 = 0x10;
    match chunks.first_mut() {
        Some((id, head)) if id == b"VP8X" => head[0] |= EXIF,
        Some((id, _)) => {
            let alpha = if id == b"VP8L" { ALPHA } else { 0 };
            let side = (S - 1).to_le_bytes();
            chunks.insert(0, (*b"VP8X", vec![EXIF | alpha, 0, 0, 0, side[0], side[1], side[2], side[0], side[1], side[2]]));
        }
        None => return Err(anyhow!("empty webp")),
    }
    chunks.retain(|c| &c.0 != b"EXIF");
    chunks.push((*b"EXIF", exif));
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    for (id, data) in chunks {
        out.extend(id);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(&data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
    }
    let len = (out.len() as u32 - 8).to_le_bytes();
    out[4..8].copy_from_slice(&len);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gif_there_and_back() {
        use image::{Delay, Frame, codecs::gif::GifEncoder};
        let mut buf = vec![];
        {
            let mut enc = GifEncoder::new(&mut buf);
            for i in 0..10u8 {
                let img = RgbaImage::from_fn(200, 120, |x, _| image::Rgba([i * 20, (x % 255) as u8, 80, 255]));
                enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(100, 1))).unwrap();
            }
        }
        let f = decode(&buf, 480, 30.0).unwrap();
        assert_eq!(f.len(), 10);
        assert_eq!(f.iter().map(|f| f.1).sum::<u32>(), 1000);
        // cut off at half a second
        assert_eq!(decode(&buf, 480, 0.5).unwrap().len(), 5);
    }

    #[test]
    fn info_survives_and_the_picture_still_opens() {
        let img = RgbaImage::from_fn(S, S, |x, y| image::Rgba([x as u8, y as u8, 90, if x < 256 { 255 } else { 0 }]));
        let solid = RgbaImage::from_pixel(S, S, image::Rgba([9, 80, 200, 255]));
        let still = webp::Encoder::from_rgba(img.as_raw(), S, S).encode(80.0).to_vec();
        let plain = webp::Encoder::from_rgba(solid.as_raw(), S, S).encode(80.0).to_vec();
        let moving = encode(&[(img.clone(), 100), (solid, 150), (img, 100)], 60.0).unwrap();
        for (w, n) in [(still, 1), (plain, 1), (moving, 3)] {
            let out = with_info(w, "My pack", "me", "😂🔥").unwrap();
            assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()) as usize, out.len() - 8);
            let text = String::from_utf8_lossy(&out).to_string();
            assert!(text.contains("My pack") && text.contains("😂"));
            let i = image::load_from_memory(&out).unwrap();
            assert_eq!((i.width(), i.height()), (S, S));
            if n > 1 {
                assert_eq!(decode(&out, S, 30.0).unwrap().len(), n);
            }
        }
    }
}
