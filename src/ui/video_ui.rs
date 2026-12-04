//! In-app video playback overlay (chat videos) and the shared frame painter (also used by Status).

use super::*;
use crate::player::VideoPlayer;

pub(super) fn is_video(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.ends_with(".mp4") || p.ends_with(".m4v") || p.ends_with(".mov") || p.ends_with(".3gp")
}

impl App {
    /// Videos play inside LiteWA; everything else opens with the system's app.
    pub(super) fn open_media(&mut self, path: &str, title: &str) {
        if is_video(path) {
            self.play_video(path, title, 0.0);
        } else {
            let _ = open::that_detached(path);
        }
    }

    /// Opening a video reads its header and starts decoders: do it off the UI thread.
    pub(super) fn play_video(&mut self, path: &str, title: &str, at: f64) {
        let (path, title, repaint) = (path.to_string(), title.to_string(), self.repaint_fn());
        self.toast("Opening video…".into());
        std::thread::spawn(move || {
            let r = VideoPlayer::open(PathBuf::from(&path), at, repaint.clone()).map_err(|e| format!("{e}"));
            *VIDEO_OPENED.lock() = Some((r, path, title));
            repaint();
        });
    }

    /// Pick up a video that finished opening.
    pub(super) fn take_opened_video(&mut self) {
        let Some((r, path, title)) = VIDEO_OPENED.lock().take() else { return };
        match r {
            Ok(p) => self.video = Some((p, None, 0, title)),
            Err(e) => {
                // codec we can't decode → hand it to the system player
                log::warn!("video {path}: {e}");
                self.toast(format!("{e}. Opening it in your video player."));
                let _ = open::that_detached(&path);
            }
        }
    }

    /// Paint the current frame of `self.video` fitted into `rect`; returns the drawn rect.
    pub(super) fn paint_video_frame(&mut self, ui: &egui::Ui, rect: egui::Rect) -> egui::Rect {
        let ctx = ui.ctx().clone();
        let Some((player, tex, seen, _)) = self.video.as_mut() else { return rect };
        if let Some(f) = player.take_frame(*seen) {
            *seen = f.seq;
            let img = egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.px);
            match tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => *tex = Some(ctx.load_texture("video_frame", img, TextureOptions::LINEAR)),
            }
        }
        let (w, h) = player.size;
        let s = (rect.width() / w.max(1) as f32).min(rect.height() / h.max(1) as f32);
        let r = egui::Rect::from_center_size(rect.center(), Vec2::new(w as f32 * s, h as f32 * s));
        match tex {
            Some(t) => {
                egui::Image::new((t.id(), r.size())).corner_radius(8).paint_at(ui, r);
            }
            None => {
                ui.painter().rect_filled(r, 8.0, Color32::from_gray(20));
                egui::Spinner::new().size(36.0).color(Color32::WHITE).paint_at(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(36.0)));
            }
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        r
    }

    /// Progress bar + play/pause; returns Some(seek seconds) when the user scrubs.
    pub(super) fn video_controls(&mut self, ui: &mut egui::Ui, area: egui::Rect) -> Option<f64> {
        let Some((player, ..)) = self.video.as_ref() else { return None };
        let (pos, dur, paused) = (player.position().min(player.duration), player.duration.max(0.01), player.is_paused());
        let p = ui.painter();
        let bar = egui::Rect::from_min_max(egui::pos2(area.left() + 60.0, area.center().y - 3.0), egui::pos2(area.right() - 110.0, area.center().y + 3.0));
        // play / pause
        let pb = egui::Rect::from_center_size(egui::pos2(area.left() + 28.0, area.center().y), Vec2::splat(40.0));
        let pr = ui.interact(pb, egui::Id::unique("vid_play"), Sense::click());
        p.circle_filled(pb.center(), 19.0, if pr.hovered() { Color32::from_white_alpha(60) } else { Color32::from_white_alpha(30) });
        paint_icon(p, pb.center(), if paused { icons::PLAY } else { icons::PAUSE }, 20.0, Color32::WHITE, true);
        if pr.clicked() || ui.input(|i| i.key_pressed(Key::Space)) {
            player.toggle_pause();
        }
        p.rect_filled(bar, 3.0, Color32::from_white_alpha(50));
        let k = (pos / dur) as f32;
        p.rect_filled(egui::Rect::from_min_max(bar.min, egui::pos2(bar.left() + bar.width() * k, bar.bottom())), 3.0, ACCENT());
        p.circle_filled(egui::pos2(bar.left() + bar.width() * k, bar.center().y), 7.0, Color32::WHITE);
        let fmt = |s: f64| format!("{}:{:02}", (s as u64) / 60, (s as u64) % 60);
        p.text(egui::pos2(area.right() - 100.0, area.center().y), Align2::LEFT_CENTER, format!("{} / {}", fmt(pos), fmt(dur)), FontId::proportional(13.0), Color32::WHITE);
        let br = ui.interact(bar.expand2(Vec2::new(0.0, 10.0)), egui::Id::unique("vid_bar"), Sense::click_and_drag());
        if (br.clicked() || br.drag_stopped())
            && let Some(pt) = br.interact_pointer_pos()
        {
            let f = ((pt.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64;
            return Some(f * dur);
        }
        None
    }

    /// Full-window player for chat videos.
    pub(super) fn video_overlay(&mut self, ctx: &egui::Context) {
        if self.video.is_none() || self.status_view.is_some() {
            return;
        }
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut seek = None;
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::unique("video_overlay")).fixed_pos(screen.min).order(egui::Order::Foreground).show(ctx, |ui| {
            let (r, bg) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(235));
            let title = self.video.as_ref().map(|v| v.3.clone()).unwrap_or_default();
            ui.painter().text(r.left_top() + Vec2::new(24.0, 26.0), Align2::LEFT_CENTER, title, bold(16.0), Color32::WHITE);
            let xb = egui::Rect::from_center_size(r.right_top() + Vec2::new(-30.0, 26.0), Vec2::splat(36.0));
            let xr = ui.interact(xb, egui::Id::unique("vid_close"), Sense::click());
            paint_icon(ui.painter(), xb.center(), icons::X, 22.0, if xr.hovered() { Color32::WHITE } else { Color32::from_gray(190) }, false);
            if xr.clicked() {
                close = true;
            }
            let ob = egui::Rect::from_center_size(r.right_top() + Vec2::new(-70.0, 26.0), Vec2::splat(36.0));
            let or = ui.interact(ob, egui::Id::unique("vid_ext"), Sense::click()).on_hover_text("Open in your video player");
            paint_icon(ui.painter(), ob.center(), icons::SHARE_FAT, 20.0, if or.hovered() { Color32::WHITE } else { Color32::from_gray(190) }, false);
            if or.clicked()
                && let Some((p, ..)) = &self.video
            {
                let _ = open::that_detached(&p.path);
                close = true;
            }
            let vid = egui::Rect::from_min_max(r.min + Vec2::new(40.0, 56.0), r.max - Vec2::new(40.0, 84.0));
            let drawn = self.paint_video_frame(ui, vid);
            let vr = ui.interact(drawn, egui::Id::unique("vid_click"), Sense::click());
            if vr.clicked()
                && let Some((p, ..)) = &self.video
            {
                p.toggle_pause();
            }
            let ctrl = egui::Rect::from_min_max(egui::pos2(vid.left().max(r.center().x - 380.0), r.bottom() - 70.0), egui::pos2(vid.right().min(r.center().x + 380.0), r.bottom() - 26.0));
            seek = self.video_controls(ui, ctrl);
            if bg.clicked() && !drawn.contains(bg.interact_pointer_pos().unwrap_or_default()) && !ctrl.contains(bg.interact_pointer_pos().unwrap_or_default()) {
                close = true;
            }
        });
        if let Some(t) = seek
            && let Some((p, _, _, title)) = self.video.take()
        {
            let path = p.path.to_string_lossy().to_string();
            drop(p);
            self.play_video(&path, &title, t);
        }
        if close {
            self.video = None;
        }
    }
}

static VIDEO_OPENED: parking_lot::Mutex<Option<(Result<VideoPlayer, String>, String, String)>> = parking_lot::Mutex::new(None);
