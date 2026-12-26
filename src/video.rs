//! Video call media: webcam → H.264 (OpenH264) for the call engine, and peer H.264 → RGBA frames
//! for the UI. Both run on their own threads; dropping a guard stops its pipeline.

use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use whatsapp_rust::voip::VideoFrame;

pub const FPS: u32 = 20;

/// Picture sizes and bit rates, best first. WhatsApp itself goes up to 1280x720 at 20 fps.
const LEVELS: [(usize, usize, u32); 4] = [(1280, 720, 1_700_000), (960, 540, 1_000_000), (640, 360, 600_000), (480, 270, 300_000)];

/// Pictures the network couldn't take since the encoder last looked (see `note_congestion`).
static DROPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The call engine had to throw outgoing pictures away: the upload is too slow for this quality.
pub fn note_congestion(pictures: u32) {
    DROPPED.fetch_add(pictures, Ordering::Relaxed);
}

/// Outgoing video for the call engine, with its real frame rate (the default assumes 15 fps).
pub struct CameraFeed(pub async_channel::Receiver<Vec<u8>>);

impl whatsapp_rust::voip::VideoSource for CameraFeed {
    fn frames(&self) -> async_channel::Receiver<Vec<u8>> {
        self.0.clone()
    }
    fn rtp_timestamp_stride(&self) -> u32 {
        90_000 / FPS
    }
}

/// Picks the quality: steps down when pictures get stuck, back up after a calm while.
struct Quality {
    level: usize,
    best: usize,
    calm_since: Instant,
    /// how long it must be calm before trying a better level; doubles when that fails
    patience: Duration,
    changed: Instant,
}

impl Quality {
    fn new(best: usize, now: Instant) -> Self {
        // start in the middle and work up: a call that starts smooth beats one that starts sharp
        Self { level: best.max(1), best, calm_since: now, patience: Duration::from_secs(6), changed: now }
    }
    /// Call once per picture; true when the level changed.
    fn update(&mut self, dropped: u32, now: Instant) -> bool {
        if dropped > 0 {
            self.calm_since = now;
            if self.level + 1 < LEVELS.len() && now - self.changed > Duration::from_millis(1500) {
                if now - self.changed < Duration::from_secs(20) {
                    self.patience = (self.patience * 2).min(Duration::from_secs(90));
                }
                self.level += 1;
                self.changed = now;
                return true;
            }
        } else if self.level > self.best && now - self.calm_since > self.patience {
            self.level -= 1;
            self.calm_since = now;
            self.changed = now;
            return true;
        }
        false
    }
}

/// Center-crops `src` (RGB) to 16:9 and scales it to `w`x`h`: averages when shrinking,
/// interpolates when growing (picking single pixels gave jagged, flickering edges).
fn scale(src: &[u8], sw: usize, sh: usize, w: usize, h: usize, out: &mut Vec<u8>) {
    let (cw, ch) = if sw * 9 > sh * 16 { (sh * 16 / 9, sh) } else { (sw, sw * 9 / 16) };
    resize(src, sw, ((sw - cw) / 2, (sh - ch) / 2, cw, ch), w, h, out);
}

/// Largest even size with the shape of `w`x`h` that fits into `max_w`x`max_h`.
fn fit(w: usize, h: usize, max_w: usize, max_h: usize) -> (usize, usize) {
    let k = (max_w as f32 / w.max(1) as f32).min(max_h as f32 / h.max(1) as f32).min(1.0);
    let even = |v: usize| ((v as f32 * k) as usize / 2 * 2).max(16);
    (even(w).min(max_w), even(h).min(max_h))
}

/// Scales the part (x, y, width, height) of `src`, which is `sw` pixels wide, to `w`x`h`.
fn resize(src: &[u8], sw: usize, (ox, oy, cw, ch): (usize, usize, usize, usize), w: usize, h: usize, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(w * h * 3);
    if (cw, ch) == (w, h) {
        for y in 0..h {
            let i = ((oy + y) * sw + ox) * 3;
            out.extend_from_slice(&src[i..i + w * 3]);
        }
        return;
    }
    // each output pixel covers `span` source pixels; at least 1, which is plain bilinear
    let axis = |n: usize, len: usize, off: usize, max: usize| -> Vec<(usize, u32, usize, u32)> {
        let k = len as f32 / n as f32;
        (0..n)
            .map(|i| {
                let c = (i as f32 + 0.5) * k - 0.5;
                let reach = (k * 0.5).max(0.5);
                let (a, b) = ((c - reach + 0.5).max(0.0), c + reach - 0.5);
                let (a, b) = if k <= 1.0 { (c.max(0.0), c.max(0.0)) } else { (a, b.max(a)) };
                let clampi = |v: f32| (off + v as usize).min(max - 1);
                if k <= 1.0 {
                    let f = a.fract();
                    (clampi(a), ((1.0 - f) * 256.0) as u32, clampi(a + 1.0), 256 - ((1.0 - f) * 256.0) as u32)
                } else {
                    (clampi(a.round()), 128, clampi(b.round()), 128)
                }
            })
            .collect()
    };
    let xs = axis(w, cw, ox, ox + cw);
    let ys = axis(h, ch, oy, oy + ch);
    for (y0, wy0, y1, wy1) in ys {
        let (r0, r1) = (&src[y0 * sw * 3..(y0 + 1) * sw * 3], &src[y1 * sw * 3..(y1 + 1) * sw * 3]);
        for &(x0, wx0, x1, wx1) in &xs {
            for c in 0..3 {
                let top = r0[x0 * 3 + c] as u32 * wx0 + r0[x1 * 3 + c] as u32 * wx1;
                let bot = r1[x0 * 3 + c] as u32 * wx0 + r1[x1 * 3 + c] as u32 * wx1;
                out.push(((top * wy0 + bot * wy1) >> 16) as u8);
            }
        }
    }
}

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
    /// our picture is the shared screen (shown as it is), not the camera (shown mirrored)
    pub local_is_screen: AtomicBool,
    /// the shared window was closed: sharing should end
    pub screen_closed: AtomicBool,
    /// the others, by sender (group calls); 1:1 calls have one, under ""
    pub remote: Mutex<std::collections::BTreeMap<String, Rgba>>,
}

impl Frames {
    pub fn clear(&self) {
        *self.local.lock() = None;
        self.remote.lock().clear();
    }
}

pub struct Guard {
    stop: Arc<AtomicBool>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Where encoded pictures go. Camera and screen both write here, so switching between them
/// doesn't interrupt the call's video.
pub type Feed = async_channel::Sender<Vec<u8>>;

pub fn feed() -> (Feed, CameraFeed) {
    let (tx, rx) = async_channel::bounded::<Vec<u8>>(4);
    (tx, CameraFeed(rx))
}

type Repaint = Arc<dyn Fn() + Send + Sync>;

/// Runs a picture source on its own thread and waits until it has started (or failed to).
fn start_source(name: &str, frames: Arc<Frames>, repaint: Repaint, run: impl FnOnce(&Frames, &AtomicBool, &Ready, &(dyn Fn() + Send + Sync)) -> Result<()> + Send + 'static) -> Result<Guard> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    let stop2 = stop.clone();
    std::thread::Builder::new().name(name.into()).spawn(move || {
        if let Err(e) = run(&frames, &stop2, &ready_tx, &*repaint) {
            log::warn!("video source: {e:#}");
            let _ = ready_tx.send(Err(e));
        }
        *frames.local.lock() = None;
        repaint();
    })?;
    ready_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| anyhow!("it didn't start in time"))??;
    Ok(Guard { stop })
}

type Ready = std::sync::mpsc::Sender<Result<()>>;

/// Webcam → `feed`.
pub fn start_camera(frames: Arc<Frames>, repaint: Repaint, feed: Feed) -> Result<Guard> {
    frames.local_is_screen.store(false, Ordering::Relaxed);
    start_source("camera", frames, repaint, move |f, stop, ready, rp| camera_loop(f, Some(&feed), stop, ready, rp))
}

/// A screen or window → `feed`.
#[cfg(windows)]
pub fn start_screen(frames: Arc<Frames>, repaint: Repaint, feed: Feed, what: ScreenSource) -> Result<Guard> {
    frames.local_is_screen.store(true, Ordering::Relaxed);
    frames.screen_closed.store(false, Ordering::Relaxed);
    start_source("screen-share", frames, repaint, move |f, stop, ready, rp| screen::run(f, &feed, stop, ready, rp, what))
}
#[cfg(not(windows))]
pub fn start_screen(_: Arc<Frames>, _: Repaint, _: Feed, _: ScreenSource) -> Result<Guard> {
    Err(anyhow!("screen sharing is only available on Windows"))
}

/// What to share.
#[derive(Clone, Debug, PartialEq)]
pub enum ScreenSource {
    /// 1 = first monitor
    Monitor(usize),
    /// window handle
    Window(isize),
}

/// Everything that can be shared: (name, what).
pub fn list_screens() -> Vec<(String, ScreenSource)> {
    #[cfg(windows)]
    return screen::list();
    #[cfg(not(windows))]
    vec![]
}

#[cfg(windows)]
mod screen {
    use super::*;
    use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
    use windows_capture::frame::Frame;
    use windows_capture::graphics_capture_api::InternalCaptureControl;
    use windows_capture::monitor::Monitor;
    use windows_capture::settings::*;
    use windows_capture::window::Window;

    /// Newest picture (RGBA, width, height), and whether the source has gone away.
    #[derive(Default)]
    pub struct Latest {
        pic: Mutex<Option<(Vec<u8>, usize, usize)>>,
        closed: AtomicBool,
    }

    struct Grab {
        out: Arc<Latest>,
        buf: Vec<u8>,
        last: Option<Instant>,
    }

    impl GraphicsCaptureApiHandler for Grab {
        type Flags = Arc<Latest>;
        type Error = anyhow::Error;

        fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
            Ok(Self { out: ctx.flags, buf: vec![], last: None })
        }
        fn on_frame_arrived(&mut self, frame: &mut Frame, _: InternalCaptureControl) -> Result<(), Self::Error> {
            // screens update up to 144 times a second, we send 20
            if self.last.is_some_and(|t| t.elapsed() < Duration::from_millis(25)) {
                return Ok(());
            }
            self.last = Some(Instant::now());
            let (w, h) = (frame.width() as usize, frame.height() as usize);
            let b = frame.buffer().map_err(|e| anyhow!("{e}"))?;
            let px = b.as_nopadding_buffer(&mut self.buf);
            if px.len() >= w * h * 4 {
                *self.out.pic.lock() = Some((px[..w * h * 4].to_vec(), w, h));
            }
            Ok(())
        }
        fn on_closed(&mut self) -> Result<(), Self::Error> {
            self.out.closed.store(true, Ordering::Relaxed);
            Ok(())
        }
    }

    /// Store apps keep invisible ("cloaked") windows around while they're suspended.
    fn hidden(w: &Window) -> bool {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
        let mut cloaked = 0u32;
        let ok = unsafe { DwmGetWindowAttribute(w.as_raw_hwnd() as _, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4) };
        ok == 0 && cloaked != 0
    }

    pub fn list() -> Vec<(String, ScreenSource)> {
        let mons = Monitor::enumerate().unwrap_or_default();
        let many = mons.len() > 1;
        let mut v: Vec<(String, ScreenSource)> = (0..mons.len()).map(|i| (if many { format!("Screen {}", i + 1) } else { "Entire screen".into() }, ScreenSource::Monitor(i + 1))).collect();
        let me = std::process::id();
        let mut wins: Vec<(String, ScreenSource)> = Window::enumerate()
            .unwrap_or_default()
            .into_iter()
            .filter(|w| w.process_id().is_ok_and(|p| p != me) && !hidden(w))
            .filter_map(|w| Some((w.title().ok().filter(|t| !t.trim().is_empty())?, ScreenSource::Window(w.as_raw_hwnd() as isize))))
            .collect();
        wins.sort_by_key(|w| w.0.to_lowercase());
        v.extend(wins);
        v
    }

    pub fn run(frames: &Frames, feed: &Feed, stop: &AtomicBool, ready: &Ready, repaint: &(dyn Fn() + Send + Sync), what: ScreenSource) -> Result<()> {
        let latest = Arc::new(Latest::default());
        macro_rules! go {
            ($item:expr, $border:expr) => {
                Grab::start_free_threaded(Settings::new(
                    $item,
                    CursorCaptureSettings::WithCursor,
                    $border,
                    SecondaryWindowSettings::Default,
                    MinimumUpdateIntervalSettings::Default,
                    DirtyRegionSettings::Default,
                    ColorFormat::Rgba8,
                    latest.clone(),
                ))
                .map_err(|e| anyhow!("couldn't capture it: {e}"))?
            };
        }
        // Windows' own coloured border stays on: you can see what is being shared
        let control = match what {
            ScreenSource::Monitor(i) => go!(Monitor::from_index(i).map_err(|e| anyhow!("{e}"))?, DrawBorderSettings::Default),
            ScreenSource::Window(h) => go!(Window::from_raw_hwnd(h as *mut _), DrawBorderSettings::Default),
        };
        // the first picture proves that it works
        let t0 = Instant::now();
        while latest.pic.lock().is_none() {
            if t0.elapsed() > Duration::from_secs(5) || control.is_finished() {
                let _ = control.stop();
                return Err(anyhow!("Windows didn't deliver a picture of it (is the window minimised?)"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut enc = Encoder::new(0, true)?;
        let _ = ready.send(Ok(()));
        let period = Duration::from_millis(1000 / FPS as u64);
        let mut next = Instant::now();
        let mut rgb = Vec::new();
        while !stop.load(Ordering::Relaxed) && !latest.closed.load(Ordering::Relaxed) {
            if let Some(d) = next.checked_duration_since(Instant::now()) {
                std::thread::sleep(d);
            }
            next = (next + period).max(Instant::now() - period);
            // a still screen sends no news: the last picture goes out again (it costs almost nothing)
            let dims = {
                let g = latest.pic.lock();
                let Some((px, w, h)) = g.as_ref() else { continue };
                rgb.clear();
                rgb.extend(px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
                (*w, *h)
            };
            enc.send(frames, Some(feed), &rgb, dims.0, dims.1)?;
            repaint();
        }
        if latest.closed.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
            frames.screen_closed.store(true, Ordering::Relaxed);
            repaint();
        }
        let _ = control.stop();
        Ok(())
    }
}

/// Camera preview only (taking a photo): frames go to `frames.local`, nothing is encoded.
pub fn start_preview(frames: Arc<Frames>, repaint: Repaint) -> Result<Guard> {
    frames.local_is_screen.store(false, Ordering::Relaxed);
    start_source("camera-preview", frames, repaint, |f, stop, ready, rp| camera_loop(f, None, stop, ready, rp))
}

/// Scales, encodes and sends pictures, and shows them as our own preview.
struct Encoder {
    enc: openh264::encoder::Encoder,
    quality: Quality,
    best: usize,
    screen: bool,
    started: Instant,
    seq: u64,
    scaled: Vec<u8>,
}

impl Encoder {
    fn new(best: usize, screen: bool) -> Result<Self> {
        let mut quality = Quality::new(best, Instant::now());
        if screen {
            quality.level = best; // small text needs all the pixels right away
        }
        DROPPED.store(0, Ordering::Relaxed);
        Ok(Self { enc: make_encoder(LEVELS[quality.level].2, screen)?, quality, best, screen, started: Instant::now(), seq: 0, scaled: vec![] })
    }

    /// `src`: RGB, `sw`x`sh`.
    fn send(&mut self, frames: &Frames, feed: Option<&Feed>, src: &[u8], sw: usize, sh: usize) -> Result<()> {
        use openh264::formats::{RgbSliceU8, YUVBuffer};
        if feed.is_some() && self.quality.update(DROPPED.swap(0, Ordering::Relaxed), Instant::now()) {
            let (w, h, bps) = LEVELS[self.quality.level];
            log::info!("call video: {w}x{h} at {} kbit/s", bps / 1000);
            self.enc = make_encoder(bps, self.screen)?;
        }
        let (lw, lh, _) = LEVELS[if feed.is_some() { self.quality.level } else { self.best }];
        let (w, h) = if self.screen { fit(sw, sh, lw, lh) } else { (lw, lh) };
        if self.screen {
            resize(src, sw, (0, 0, sw, sh), w, h, &mut self.scaled);
        } else {
            scale(src, sw, sh, w, h, &mut self.scaled);
        }
        if let Some(feed) = feed {
            let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&self.scaled, (w, h)));
            // with real timestamps the encoder can hold its bit rate
            let at = openh264::Timestamp::from_millis(self.started.elapsed().as_millis() as u64);
            match self.enc.encode_at(&yuv, at) {
                Ok(bits) => {
                    let au = bits.to_vec();
                    if !au.is_empty() && feed.try_send(au).is_err() {
                        // a missing picture breaks the ones after it: start fresh with a full one
                        note_congestion(1);
                        self.enc.force_intra_frame();
                    }
                }
                Err(e) => log::warn!("encode: {e}"),
            }
        }
        self.seq += 1;
        let px = self.scaled.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        *frames.local.lock() = Some(Rgba { w, h, px, seq: self.seq });
        Ok(())
    }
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

    let want = CameraFormat::new(Resolution::new(1280, 720), FrameFormat::MJPEG, 30);
    let mut cam = Camera::new(CameraIndex::Index(CAMERA.load(std::sync::atomic::Ordering::Relaxed)), RequestedFormat::new::<RgbFormat>(RequestedFormatType::Closest(want)))
        .or_else(|_| Camera::new(CameraIndex::Index(CAMERA.load(std::sync::atomic::Ordering::Relaxed)), RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate)))
        .map_err(|e| anyhow!("no camera: {e}"))?;
    cam.open_stream().map_err(|e| anyhow!("open camera: {e}"))?;

    // no point in sending more pixels than the camera has
    let cam_h = cam.resolution().height() as usize;
    let best = LEVELS.iter().position(|l| l.1 <= cam_h.max(LEVELS[LEVELS.len() - 1].1)).unwrap_or(0);
    let mut enc = Encoder::new(best, false)?;
    let _ = ready.send(Ok(()));

    let period = Duration::from_millis(1000 / FPS as u64);
    let mut next = Instant::now();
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
        // keep the beat (adding to "now" would drift to a lower rate), unless far behind
        next = if now - next > period { now + period } else { next + period };
        let img = match buf.decode_image::<RgbFormat>() {
            Ok(i) => i,
            Err(e) => {
                log::warn!("decode camera frame: {e}");
                continue;
            }
        };
        enc.send(frames, tx, img.as_raw(), img.width() as usize, img.height() as usize)?;
        repaint();
    }
    let _ = cam.stop_stream();
    Ok(())
}

/// WhatsApp expects H.264 Constrained Baseline with SPS/PPS repeated on keyframes.
fn make_encoder(bps: u32, screen: bool) -> Result<openh264::encoder::Encoder> {
    use openh264::OpenH264API;
    use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Profile, UsageType};
    let cfg = EncoderConfig::new()
        .usage_type(if screen { UsageType::ScreenContentRealTime } else { UsageType::CameraVideoRealTime })
        .profile(Profile::Baseline)
        .bitrate(BitRate::from_bps(bps))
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

    let (tx, rx) = async_channel::bounded::<VideoFrame>(32);
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    std::thread::Builder::new().name("video-decode".into()).spawn(move || {
        struct Peer {
            dec: Decoder,
            waiting_key: bool,
            seen: Instant,
        }
        // every participant's stream needs a decoder of its own
        let mut peers: std::collections::HashMap<String, Peer> = Default::default();
        let mut seq = 0u64;
        while !stop2.load(Ordering::Relaxed) {
            let Ok(f) = rx.recv_blocking() else { break };
            // whoever stopped sending: take their last picture down
            peers.retain(|k, p| {
                let keep = k.is_empty() || p.seen.elapsed() < Duration::from_secs(4);
                if !keep {
                    frames.remote.lock().remove(k);
                }
                keep
            });
            let who = f.sender.as_ref().map(|j| j.to_non_ad().to_string()).unwrap_or_default();
            if !peers.contains_key(&who) {
                match Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new()) {
                    Ok(dec) => peers.insert(who.clone(), Peer { dec, waiting_key: true, seen: Instant::now() }),
                    Err(e) => {
                        log::warn!("h264 decoder: {e}");
                        continue;
                    }
                };
            }
            let Some(p) = peers.get_mut(&who) else { continue };
            p.seen = Instant::now();
            if p.waiting_key && !f.keyframe {
                continue;
            }
            p.waiting_key = false;
            match p.dec.decode(&f.data) {
                Ok(Some(yuv)) => {
                    let (w, h) = yuv.dimensions();
                    let mut px = vec![0u8; w * h * 4];
                    yuv.write_rgba8(&mut px);
                    let img = rotate(Rgba { w, h, px, seq }, f.orientation);
                    seq += 1;
                    frames.remote.lock().insert(who, img);
                    repaint();
                }
                Ok(None) => {}
                Err(e) => {
                    log::debug!("decode: {e}");
                    p.waiting_key = true;
                }
            }
        }
        frames.remote.lock().clear();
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
        const W: usize = 640;
        const H: usize = 360;
        let mut enc = super::make_encoder(700_000, false).unwrap();
        let mut dec = openh264::decoder::Decoder::new().unwrap();
        let (mut decoded, mut sent) = (0, 0);
        for f in 0..10u8 {
            let rgb: Vec<u8> = (0..W * H).flat_map(|i| [(i % 255) as u8, f * 20, 128]).collect();
            let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&rgb, (W, H)));
            let au = enc.encode_at(&yuv, openh264::Timestamp::from_millis(f as u64 * 1000 / super::FPS as u64)).unwrap().to_vec();
            if f == 0 {
                // first AU must be a keyframe carrying SPS (NAL type 7) behind an Annex-B start code
                assert!(au.starts_with(&[0, 0, 0, 1]));
                assert!(au.windows(5).any(|w| w[..4] == [0, 0, 0, 1] && w[4] & 0x1f == 7), "no SPS in first AU");
            }
            if au.is_empty() {
                continue; // skipped to stay within the bit rate
            }
            sent += 1;
            if let Some(img) = dec.decode(&au).unwrap() {
                assert_eq!(img.dimensions(), (W, H));
                decoded += 1;
            }
        }
        assert!(sent >= 5 && decoded + 1 >= sent, "decoded {decoded} of {sent} frames");
    }

    #[test]
    fn scale_crops_and_averages() {
        // 4:3 camera, left half black, right half white
        let (sw, sh) = (1280, 960);
        let src: Vec<u8> = (0..sw * sh).flat_map(|i| [if i % sw < sw / 2 { 0u8 } else { 255 }; 3]).collect();
        for (w, h, _) in super::LEVELS {
            let mut out = vec![];
            super::scale(&src, sw, sh, w, h, &mut out);
            assert_eq!(out.len(), w * h * 3);
            assert_eq!((out[(h / 2 * w + 10) * 3], out[(h / 2 * w + w - 10) * 3]), (0, 255));
        }
        let mut out = vec![];
        super::scale(&vec![200; 320 * 240 * 3], 320, 240, 1280, 720, &mut out);
        assert!(out.iter().all(|v| (199..=200).contains(v)));
    }

    /// Needs a desktop session: `cargo test -- --ignored screen_capture`. Nothing is saved.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn screen_capture_reaches_the_other_side() {
        use std::sync::Arc;
        let list = super::list_screens();
        assert!(matches!(list[0].1, super::ScreenSource::Monitor(1)));
        let frames = Arc::new(super::Frames::default());
        let (tx, rx) = super::feed();
        let guard = super::start_screen(frames.clone(), Arc::new(|| {}), tx, list[0].1.clone()).unwrap();
        let mut dec = openh264::decoder::Decoder::new().unwrap();
        let (t0, mut n, mut size) = (std::time::Instant::now(), 0, (0, 0));
        while t0.elapsed().as_secs() < 3 {
            let Ok(au) = rx.0.try_recv() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            if let Some(img) = dec.decode(&au).unwrap() {
                n += 1;
                size = img.dimensions();
            }
        }
        drop(guard);
        println!("{n} pictures of {size:?} in 3 s; {} things to share", list.len());
        assert!(n >= 30 && size.0 <= 1280 && size.1 <= 720 && size.0 > 600);
    }

    #[test]
    fn screens_keep_their_shape() {
        assert_eq!(super::fit(1920, 1080, 1280, 720), (1280, 720));
        assert_eq!(super::fit(3440, 1440, 1280, 720), (1280, 534));
        assert_eq!(super::fit(1080, 1920, 1280, 720), (404, 720));
        assert_eq!(super::fit(801, 601, 1280, 720), (800, 600)); // never blown up
        let src = vec![90u8; 3440 * 1440 * 3];
        let mut out = vec![];
        super::resize(&src, 3440, (0, 0, 3440, 1440), 1280, 534, &mut out);
        assert!(out.len() == 1280 * 534 * 3 && out.iter().all(|v| *v == 90 || *v == 89));
    }

    #[test]
    fn quality_backs_off_and_recovers() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut q = super::Quality::new(0, t0);
        assert_eq!(q.level, 1);
        assert!(!q.update(0, at(1000)));
        assert!(q.update(0, at(6100)) && q.level == 0);
        assert!(!q.update(3, at(6200)), "one hiccup right after a change is ignored");
        assert!(q.update(3, at(8000)) && q.level == 1);
        assert!(!q.update(0, at(15_000)), "waits longer after a failed try");
        assert!(q.update(0, at(20_100)) && q.level == 0);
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
