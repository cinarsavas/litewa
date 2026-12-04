//! Video call media: webcam → H.264 (OpenH264) for the call engine, and peer H.264 → RGBA frames
//! for the UI. Both run on their own threads; dropping a guard stops its pipeline.

use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use whatsapp_rust::voip::VideoFrame;

pub const FPS: u32 = 15;
const W: usize = 640;
const H: usize = 360;

#[derive(Clone)]
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    pub seq: u64,
}

/// Latest local preview and remote picture, read by the UI.
#[derive(Default)]
pub struct Frames {
    pub local: Mutex<Option<Rgba>>,
    pub remote: Mutex<Option<Rgba>>,
}

pub struct Guard {
    stop: Arc<AtomicBool>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Webcam source. Returns the channel of Annex-B access units the call engine reads.
pub fn start_camera(frames: Arc<Frames>, repaint: Arc<dyn Fn() + Send + Sync>) -> Result<(Guard, async_channel::Receiver<Vec<u8>>)> {
    let (tx, rx) = async_channel::bounded::<Vec<u8>>(4);
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    let stop2 = stop.clone();
    std::thread::Builder::new().name("camera".into()).spawn(move || {
        if let Err(e) = camera_loop(&frames, Some(&tx), &stop2, &ready_tx, &*repaint) {
            log::warn!("camera: {e:#}");
            let _ = ready_tx.send(Err(e));
        }
        *frames.local.lock() = None;
        repaint();
    })?;
    ready_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| anyhow!("camera didn't start in time"))??;
    Ok((Guard { stop }, rx))
}

/// Camera preview only (taking a photo): frames go to `frames.local`, nothing is encoded.
pub fn start_preview(frames: Arc<Frames>, repaint: Arc<dyn Fn() + Send + Sync>) -> Result<Guard> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    let stop2 = stop.clone();
    std::thread::Builder::new().name("camera-preview".into()).spawn(move || {
        if let Err(e) = camera_loop(&frames, None, &stop2, &ready_tx, &*repaint) {
            let _ = ready_tx.send(Err(e));
        }
        *frames.local.lock() = None;
        repaint();
    })?;
    ready_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| anyhow!("camera didn't start in time"))??;
    Ok(Guard { stop })
}

fn camera_loop(
    frames: &Frames,
    tx: Option<&async_channel::Sender<Vec<u8>>>,
    stop: &AtomicBool,
    ready: &std::sync::mpsc::Sender<Result<()>>,
    repaint: &(dyn Fn() + Send + Sync),
) -> Result<()> {
    use nokhwa::Camera;
    use nokhwa::pixel_format::RgbFormat;
    use nokhwa::utils::{CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution};
    use openh264::formats::{RgbSliceU8, YUVBuffer};

    let want = CameraFormat::new(Resolution::new(640, 480), FrameFormat::MJPEG, 30);
    let mut cam = Camera::new(CameraIndex::Index(CAMERA.load(std::sync::atomic::Ordering::Relaxed)), RequestedFormat::new::<RgbFormat>(RequestedFormatType::Closest(want)))
        .or_else(|_| Camera::new(CameraIndex::Index(CAMERA.load(std::sync::atomic::Ordering::Relaxed)), RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate)))
        .map_err(|e| anyhow!("no camera: {e}"))?;
    cam.open_stream().map_err(|e| anyhow!("open camera: {e}"))?;

    let mut enc = make_encoder()?;
    let _ = ready.send(Ok(()));

    let period = Duration::from_millis(1000 / FPS as u64);
    let mut next = Instant::now();
    let mut seq = 0u64;
    let mut scaled = vec![0u8; W * H * 3];
    while !stop.load(Ordering::Relaxed) {
        let buf = match cam.frame() {
            Ok(b) => b,
            Err(e) => {
                log::warn!("camera frame: {e}");
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        let now = Instant::now();
        if now < next {
            continue; // camera faster than our send rate: drop
        }
        next = now + period;
        let img = match buf.decode_image::<RgbFormat>() {
            Ok(i) => i,
            Err(e) => {
                log::warn!("decode camera frame: {e}");
                continue;
            }
        };
        // Center-crop to 16:9 and scale to 640x360 (nearest; cheap and fine for a call).
        let (sw, sh) = (img.width() as usize, img.height() as usize);
        let (cw, ch) = if sw * 9 > sh * 16 { (sh * 16 / 9, sh) } else { (sw, sw * 9 / 16) };
        let (ox, oy) = ((sw - cw) / 2, (sh - ch) / 2);
        let src = img.as_raw();
        for y in 0..H {
            let sy = oy + y * ch / H;
            for x in 0..W {
                let sx = ox + x * cw / W;
                let si = (sy * sw + sx) * 3;
                let di = (y * W + x) * 3;
                scaled[di..di + 3].copy_from_slice(&src[si..si + 3]);
            }
        }
        if let Some(tx) = tx {
            let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&scaled, (W, H)));
            match enc.encode(&yuv) {
                Ok(bits) => {
                    let au = bits.to_vec();
                    if !au.is_empty() {
                        let _ = tx.try_send(au);
                    }
                }
                Err(e) => log::warn!("encode: {e}"),
            }
        }
        seq += 1;
        let mut px = Vec::with_capacity(W * H * 4);
        for p in scaled.chunks(3) {
            px.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        *frames.local.lock() = Some(Rgba { w: W, h: H, px, seq });
        repaint();
    }
    let _ = cam.stop_stream();
    Ok(())
}

/// WhatsApp expects H.264 Constrained Baseline with SPS/PPS repeated on keyframes.
fn make_encoder() -> Result<openh264::encoder::Encoder> {
    use openh264::OpenH264API;
    use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Profile, UsageType};
    let cfg = EncoderConfig::new()
        .usage_type(UsageType::CameraVideoRealTime)
        .profile(Profile::Baseline)
        .bitrate(BitRate::from_bps(700_000))
        .max_frame_rate(FrameRate::from_hz(FPS as f32))
        .intra_frame_period(IntraFramePeriod::from_num_frames(FPS * 2))
        .skip_frames(true);
    Encoder::with_api_config(OpenH264API::from_source(), cfg).map_err(|e| anyhow!("h264 encoder: {e}"))
}

/// Decodes the peer's access units into `frames.remote`.
pub fn start_decoder(frames: Arc<Frames>, repaint: Arc<dyn Fn() + Send + Sync>) -> Result<(Guard, async_channel::Sender<VideoFrame>)> {
    use openh264::OpenH264API;
    use openh264::decoder::{Decoder, DecoderConfig};
    use openh264::formats::YUVSource;

    let (tx, rx) = async_channel::bounded::<VideoFrame>(8);
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    std::thread::Builder::new().name("video-decode".into()).spawn(move || {
        let mut dec = match Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new()) {
            Ok(d) => d,
            Err(e) => {
                log::warn!("h264 decoder: {e}");
                return;
            }
        };
        let mut seq = 0u64;
        let mut waiting_key = true;
        while !stop2.load(Ordering::Relaxed) {
            let Ok(f) = rx.recv_blocking() else { break };
            if waiting_key && !f.keyframe {
                continue;
            }
            waiting_key = false;
            match dec.decode(&f.data) {
                Ok(Some(yuv)) => {
                    let (w, h) = yuv.dimensions();
                    let mut px = vec![0u8; w * h * 4];
                    yuv.write_rgba8(&mut px);
                    let img = rotate(Rgba { w, h, px, seq }, f.orientation);
                    seq += 1;
                    *frames.remote.lock() = Some(img);
                    repaint();
                }
                Ok(None) => {}
                Err(e) => {
                    log::debug!("decode: {e}");
                    waiting_key = true;
                }
            }
        }
        *frames.remote.lock() = None;
        repaint();
    })?;
    Ok((Guard { stop }, tx))
}

/// Peer orientation is in 90° steps; rotate so the picture is upright.
fn rotate(img: Rgba, quarter_turns: u8) -> Rgba {
    let q = quarter_turns % 4;
    if q == 0 {
        return img;
    }
    let (w, h) = (img.w, img.h);
    let (nw, nh) = if q % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = match q {
                1 => (h - 1 - y, x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (y, w - 1 - x),
            };
            let s = (y * w + x) * 4;
            let d = (ny * nw + nx) * 4;
            out[d..d + 4].copy_from_slice(&img.px[s..s + 4]);
        }
    }
    Rgba { w: nw, h: nh, px: out, seq: img.seq }
}

#[cfg(test)]
mod tests {
    use openh264::formats::{RgbSliceU8, YUVBuffer, YUVSource};

    #[test]
    fn h264_roundtrip_annexb() {
        let mut enc = super::make_encoder().unwrap();
        let mut dec = openh264::decoder::Decoder::new().unwrap();
        let mut decoded = 0;
        for f in 0..10u8 {
            let rgb: Vec<u8> = (0..super::W * super::H).flat_map(|i| [(i % 255) as u8, f * 20, 128]).collect();
            let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&rgb, (super::W, super::H)));
            let au = enc.encode(&yuv).unwrap().to_vec();
            if f == 0 {
                // first AU must be a keyframe carrying SPS (NAL type 7) behind an Annex-B start code
                assert!(au.starts_with(&[0, 0, 0, 1]));
                assert!(au.windows(5).any(|w| w[..4] == [0, 0, 0, 1] && w[4] & 0x1f == 7), "no SPS in first AU");
            }
            if au.is_empty() {
                continue;
            }
            if let Some(img) = dec.decode(&au).unwrap() {
                assert_eq!(img.dimensions(), (super::W, super::H));
                decoded += 1;
            }
        }
        assert!(decoded >= 8, "only decoded {decoded} frames");
    }

    #[test]
    fn rotate_quarter() {
        let img = super::Rgba { w: 2, h: 1, px: vec![1, 1, 1, 1, 2, 2, 2, 2], seq: 0 };
        let r = super::rotate(img, 1);
        assert_eq!((r.w, r.h), (1, 2));
    }
}

/// Camera chosen in Settings (index into the system's camera list).
pub static CAMERA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Camera names in index order, for Settings.
pub fn list_cameras() -> Vec<String> {
    nokhwa::query(nokhwa::utils::ApiBackend::Auto).map(|v| v.into_iter().map(|c| c.human_name()).collect()).unwrap_or_default()
}
