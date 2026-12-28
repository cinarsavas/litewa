//! Left navigation rail and its panels (calls, status, channels, communities, settings),
//! plus the right-hand contact/group info panel.

use super::*;

impl App {
    pub(super) fn rail(&mut self, ui: &mut egui::Ui) {
        let unread_chats = self.chats.iter().filter(|c| c.unread > 0 && !c.muted && !c.is_channel()).count();
        let unseen_status = self.statuses.iter().any(|s| !s.viewed);
        let has_channels = self.chats.iter().any(|c| c.named_channel());
        let unread_channels = self.chats.iter().any(|c| c.named_channel() && c.unread > 0);
        ui.add_space(14.0);
        ui.vertical_centered(|ui| {
            let mut items: Vec<(Tab, &str, &str, Option<String>, bool)> = vec![
                (Tab::Chats, icons::CHAT_CIRCLE_TEXT, "Chats", (unread_chats > 0).then(|| if unread_chats > 99 { "99+".into() } else { unread_chats.to_string() }), false),
                (Tab::Calls, icons::PHONE, "Calls", (self.missed_calls > 0).then(|| self.missed_calls.min(99).to_string()), false),
                (Tab::Status, icons::CIRCLE_DASHED, "Status", None, unseen_status),
            ];
            // channels only when WhatsApp actually tells us their names
            if has_channels {
                items.push((Tab::Channels, icons::MEGAPHONE, "Channels", None, unread_channels));
            }
            items.push((Tab::Communities, icons::USERS_THREE, "Communities", None, false));
            for (tab, icon, tip, badge, dot) in items {
                self.rail_button(ui, tab, icon, tip, badge, dot);
            }
        });
        if !has_channels && self.tab == Tab::Channels {
            self.tab = Tab::Chats;
        }
        // bottom: starred, settings + own avatar
        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            ui.add_space(14.0);
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::click());
            let (jid, name) = self.me.clone().unwrap_or_default();
            let hov = self.anim_bool(ui.ctx(), "rail_me", resp.hovered() || self.tab == Tab::Settings, 0.15);
            ui.painter().circle_stroke(r.center(), 20.0, Stroke::new(2.0, ACCENT().gamma_multiply(hov)));
            if !jid.is_empty() {
                self.paint_avatar(ui, r.center(), 17.0, &jid, &name, false);
            } else {
                ui.painter().circle_filled(r.center(), 17.0, SELECTED());
            }
            if resp.on_hover_text("Profile & settings").clicked() {
                self.tab = Tab::Settings;
                self.tab_changed = Moment::now();
            }
            ui.add_space(6.0);
            self.rail_button(ui, Tab::Settings, icons::GEAR_SIX, "Settings", None, false);
            if self.rail_button_click(ui, Tab::Starred, icons::STAR, "Starred messages") {
                self.starred = db::starred_messages(&self.db).unwrap_or_default();
            }
        });
    }

    fn rail_button_click(&mut self, ui: &mut egui::Ui, tab: Tab, icon: &str, tip: &str) -> bool {
        let before = self.tab;
        self.rail_button(ui, tab, icon, tip, None, false);
        before != tab && self.tab == tab
    }

    fn rail_button(&mut self, ui: &mut egui::Ui, tab: Tab, icon: &str, tip: &str, badge: Option<String>, dot: bool) {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(68.0), 52.0), Sense::click());
        let c = r.center();
        let ctx = ui.ctx().clone();
        let is_sel = self.tab == tab;
        let sel = self.anim_bool(&ctx, ("rail_sel", tip), is_sel, 0.22);
        let hov = self.anim_bool(&ctx, ("rail_hov", tip), resp.hovered(), 0.12);
        let press = flow::press(&ctx, egui::Id::unique(("rail", tip)), resp.is_pointer_button_down_on());
        let p = ui.painter();
        let pill = egui::Rect::from_center_size(c, Vec2::new(46.0, 40.0) * (1.0 - 0.06 * press));
        if hov > 0.0 && !is_sel {
            p.rect_filled(pill, super::style::rail_radius(), SELECTED().gamma_multiply(hov * 0.8));
        }
        let _ = sel;
        if is_sel {
            // one drop that travels to the new tab
            let (drawn, moving) = flow::travel(&ctx, egui::Id::unique("rail_pill"), egui::Pos2::ZERO, pill, Tuning::new(0.38, 0.76));
            super::style::selected_rail(ui.painter(), drawn.expand2(Vec2::new(3.0, 2.0) * moving), 1.0, moving);
        }
        let p = ui.painter();
        let col = MUTED().lerp_to_gamma(TEXT(), hov.max(sel));
        paint_icon(p, c, icon, 24.0 * (1.0 - 0.14 * press), col, is_sel);
        if let Some(b) = badge {
            badge_at(p, c + Vec2::new(14.0, -12.0), &b);
        } else if dot {
            p.circle_filled(c + Vec2::new(12.0, -11.0), 6.0, RAIL());
            p.circle_filled(c + Vec2::new(12.0, -11.0), 4.5, ACCENT());
        }
        if resp.on_hover_text(tip).clicked() {
            if self.tab != tab {
                self.tab_changed = Moment::now();
            }
            self.tab = tab;
            if tab == Tab::Calls && self.missed_calls > 0 {
                let _ = self.cmd.send(Cmd::MarkCallsSeen);
            }
        }
    }

    fn panel_header(&mut self, ui: &mut egui::Ui, title: &str) {
        egui::Frame::new().inner_margin(Margin { left: 18, right: 12, top: 14, bottom: 10 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).font(bold(24.0)).color(TEXT()));
        });
    }

    // ───────────── calls ─────────────

    pub(super) fn calls_panel(&mut self, ui: &mut egui::Ui) {
        self.panel_header(ui, "Calls");
        if self.calls_list.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("No calls yet").color(MUTED())));
            return;
        }
        let calls = self.calls_list.clone();
        let mut call_back = None;
        scroller::elastic(ui, "panels_131", egui::ScrollArea::vertical().id_salt("panels_131").auto_shrink([false, false]), |area, ui| area.show_rows(ui, 64.0, calls.len(), |ui, range| {
            for c in &calls[range] {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 0.0, HEADER());
                }
                self.paint_avatar(ui, rect.left_center() + Vec2::new(34.0, 0.0), 22.0, &c.chat, &c.name, false);
                let p = ui.painter();
                let missed = c.incoming && matches!(c.result.as_str(), "missed" | "declined");
                let name_col = if missed { Color32::from_rgb(0xf1, 0x5c, 0x6d) } else { TEXT() };
                let g = one_line(p, &c.name, rect.width() - 140.0, 16.0, name_col);
                p.galley(rect.left_top() + Vec2::new(68.0, 12.0), g, name_col);
                let arrow = if c.incoming { "↙" } else { "↗" };
                let what = match c.result.as_str() {
                    "answered" if c.duration > 0 => format!("{arrow} {} · {}:{:02}", fmt_day(c.ts), c.duration / 60, c.duration % 60),
                    "missed" => format!("{arrow} Missed · {}", fmt_day(c.ts)),
                    "declined" => format!("{arrow} Declined · {}", fmt_day(c.ts)),
                    "unanswered" => format!("{arrow} No answer · {}", fmt_day(c.ts)),
                    _ => format!("{arrow} {}", fmt_day(c.ts)),
                };
                p.text(rect.left_top() + Vec2::new(68.0, 38.0), Align2::LEFT_TOP, what, FontId::proportional(13.0), if missed { name_col } else { MUTED() });
                let icon_r = egui::Rect::from_center_size(rect.right_center() - Vec2::new(30.0, 0.0), Vec2::splat(32.0));
                let ir = ui.interact(icon_r, egui::Id::unique(("callback", &c.id)), Sense::click());
                ui.painter().text(icon_r.center(), Align2::CENTER_CENTER, if c.video { "\u{E4DA}" } else { "\u{E3B8}" }, FontId::proportional(18.0), if ir.hovered() { ACCENT() } else { MUTED() });
                if ir.on_hover_text("Call back").clicked() {
                    call_back = Some((c.chat.clone(), c.video));
                } else if resp.clicked() {
                    self.open_chat(&c.chat.clone(), None);
                    self.tab = Tab::Chats;
                }
            }
        }));
        if let Some((chat, video)) = call_back
            && matches!(self.call, CallUi::Idle)
        {
            let _ = self.cmd.send(Cmd::StartCall { chat, video });
        }
    }

    // ───────────── status ─────────────

    pub(super) fn status_panel(&mut self, ui: &mut egui::Ui) {
        self.panel_header(ui, "Status");
        egui::Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            settings_card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                    let (jid, name) = self.me.clone().unwrap_or_default();
                    if !jid.is_empty() {
                        self.paint_avatar(ui, r.center(), 22.0, &jid, &name, false);
                    }
                    let b = r.center() + Vec2::new(16.0, 16.0);
                    ui.painter().circle_filled(b, 9.0, HEADER());
                    ui.painter().circle_filled(b, 7.5, ACCENT());
                    paint_icon(ui.painter(), b, icons::PLUS, 10.0, Color32::WHITE, false);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("My status").font(bold(15.0)).color(TEXT()));
                        ui.label(RichText::new("Share a text update").color(MUTED()).size(12.5));
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.status_compose).hint_text("What's on your mind?").desired_width(ui.available_width() - 64.0));
                    if ui.add_enabled(!self.status_compose.trim().is_empty(), egui::Button::new("Post")).clicked() {
                        let _ = self.cmd.send(Cmd::PostTextStatus(self.status_compose.trim().to_string()));
                        self.status_compose.clear();
                        self.toast("Status posted".into());
                    }
                });
            });
        });
        // group by sender: (jid, name, latest ts, all viewed, count, viewed count)
        let mut senders: Vec<(String, String, i64, bool, usize, usize)> = vec![];
        for s in &self.statuses {
            match senders.iter_mut().find(|x| x.0 == s.sender) {
                Some(x) => {
                    x.2 = x.2.max(s.ts);
                    x.3 &= s.viewed;
                    x.4 += 1;
                    x.5 += s.viewed as usize;
                }
                None => senders.push((s.sender.clone(), s.name.clone(), s.ts, s.viewed, 1, s.viewed as usize)),
            }
        }
        senders.sort_by_key(|s| -s.2);
        if senders.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(icons::CIRCLE_DASHED).font(ico(44.0)).color(MUTED()));
                ui.label(RichText::new("No status updates in the last 24 hours").color(MUTED()));
            });
            return;
        }
        let (recent, viewed): (Vec<_>, Vec<_>) = senders.into_iter().partition(|s| !s.3);
        scroller::elastic(ui, "panels_225", egui::ScrollArea::vertical().id_salt("panels_225").auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
            for (title, list) in [("Recent updates", recent), ("Viewed", viewed)] {
                if list.is_empty() {
                    continue;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.label(RichText::new(title).font(bold(13.0)).color(MUTED()));
                });
                for (jid, name, ts, all_viewed, n, seen) in list {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 70.0), Sense::click());
                    let hov = self.anim_bool(ui.ctx(), ("st_h", &jid), resp.hovered(), 0.12);
                    if hov > 0.0 {
                        ui.painter().rect_filled(rect.shrink2(Vec2::new(8.0, 2.0)), 12.0, SELECTED().gamma_multiply(hov));
                    }
                    let c = rect.left_center() + Vec2::new(40.0, 0.0);
                    // segmented ring: one arc per update, unseen ones in accent
                    let segs = n.max(1);
                    let gap = if segs > 1 { 0.18 } else { 0.0 };
                    for i in 0..segs {
                        let a0 = -std::f32::consts::FRAC_PI_2 + i as f32 / segs as f32 * std::f32::consts::TAU + gap / 2.0;
                        let a1 = a0 + std::f32::consts::TAU / segs as f32 - gap;
                        let pts: Vec<egui::Pos2> = (0..=24).map(|k| {
                            let a = a0 + (a1 - a0) * k as f32 / 24.0;
                            c + Vec2::new(a.cos(), a.sin()) * 26.0
                        }).collect();
                        let col = if all_viewed || i < seen { MUTED().gamma_multiply(0.7) } else { ACCENT() };
                        ui.painter().add(egui::Shape::line(pts, Stroke::new(2.6, col)));
                    }
                    self.paint_avatar(ui, c, 22.0, &jid, &name, false);
                    let p = ui.painter();
                    p.text(rect.left_top() + Vec2::new(78.0, 16.0), Align2::LEFT_TOP, &name, bold(15.5), TEXT());
                    p.text(rect.left_top() + Vec2::new(78.0, 40.0), Align2::LEFT_TOP, format!("{} · {n} update{}", fmt_day(ts), if n == 1 { "" } else { "s" }), FontId::proportional(13.0), MUTED());
                    if resp.clicked() {
                        // start at the first unviewed item
                        let first = self.statuses.iter().filter(|s| s.sender == jid).position(|s| !s.viewed).unwrap_or(0);
                        self.status_view = Some((jid.clone(), first, Moment::now()));
                    }
                }
            }
        }));
    }

    pub(super) fn status_viewer(&mut self, ui: &mut egui::Ui) {
        let Some((sender, idx, shown_at)) = self.status_view.clone() else { return };
        let items: Vec<db::StatusRow> = self.statuses.iter().filter(|s| s.sender == sender).cloned().collect();
        let Some(item) = items.get(idx).cloned() else {
            self.status_view = None;
            self.video = None;
            return;
        };
        let ctx = ui.ctx().clone();
        if !item.viewed {
            let _ = db::mark_status_viewed(&self.db, &item.id);
            self.statuses_dirty = true;
        }
        let full = ui.available_rect_before_wrap();
        let (full, bg_resp) = ui.allocate_exact_size(full.size(), Sense::click_and_drag());
        let p = ui.painter().with_clip_rect(full);
        let bg = match (item.kind.as_str(), item.bg) {
            ("text", Some(argb)) => Color32::from_rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8),
            ("text", None) => Color32::from_rgb(0x1f, 0x7a, 0x8c),
            _ => Color32::from_gray(8),
        };
        p.rect_filled(full, 0.0, bg);
        // ambient backdrop: the thumbnail stretched behind, darkened
        if item.kind != "text"
            && let Some(t) = { let th = item.thumb.clone(); self.texture(&ctx, &format!("sthumb:{}", item.id), 96, || th) }
        {
            let s = t.size_vec2();
            let k = (full.width() / s.x).max(full.height() / s.y);
            egui::Image::new(&t).tint(Color32::from_gray(70)).paint_at(ui, egui::Rect::from_center_size(full.center(), s * k));
        }
        let body = egui::Rect::from_min_max(full.min + Vec2::new(70.0, 80.0), full.max - Vec2::new(70.0, 90.0));
        // hold the mouse down to pause (like the phone)
        let held = bg_resp.is_pointer_button_down_on();
        let is_video = item.kind == "video";
        let mut progress;
        let mut done;
        if is_video {
            match &item.media_path {
                Some(path) => {
                    let playing_this = self.video.as_ref().is_some_and(|v| v.0.path.to_string_lossy() == *path);
                    if !playing_this {
                        self.play_video(path, &item.name, 0.0);
                    }
                    let drawn = self.paint_video_frame(ui, body);
                    let _ = drawn;
                    let (pos, dur, fin) = self.video.as_ref().map(|v| (v.0.position(), v.0.duration.max(0.1), v.0.finished())).unwrap_or((0.0, 1.0, true));
                    if let Some((v, ..)) = &self.video
                        && held != v.is_paused()
                    {
                        v.toggle_pause();
                    }
                    progress = (pos / dur) as f32;
                    done = fin;
                }
                None => {
                    if item.has_media && self.status_requested.insert(item.id.clone()) {
                        let _ = self.cmd.send(Cmd::DownloadStatus(item.id.clone()));
                    }
                    egui::Spinner::new().size(42.0).color(Color32::WHITE).paint_at(ui, egui::Rect::from_center_size(body.center(), Vec2::splat(42.0)));
                    progress = 0.0;
                    done = false;
                    self.status_view = Some((sender.clone(), idx, Moment::now()));
                }
            }
        } else {
            if held {
                // freeze the timer while held
                let dt = ctx.input(|i| i.unstable_dt).min(0.1);
                self.status_view = Some((sender.clone(), idx, shown_at + Duration::from_secs_f32(dt)));
            }
            let dur = if item.kind == "text" { 6.0 } else { 7.0 };
            let elapsed = shown_at.elapsed().as_secs_f32();
            progress = (elapsed / dur).min(1.0);
            done = elapsed >= dur;
            match item.kind.as_str() {
                "text" => {
                    let text = item.text.clone();
                    let size = if text.chars().count() < 40 { 36.0 } else if text.chars().count() < 120 { 28.0 } else { 22.0 };
                    let area = egui::Rect::from_center_size(body.center(), Vec2::new(body.width().min(700.0), body.height()));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(Layout::centered_and_justified(egui::Direction::TopDown)), |ui| {
                        ui.style_mut().override_text_style = None;
                        self.rich_text(ui, &text, size);
                    });
                }
                _ => {
                    let full_tex = match &item.media_path {
                        Some(pth) => {
                            let pth = pth.clone();
                            self.texture(&ctx, &format!("sfull:{}", item.id), 1600, || std::fs::read(pth).ok())
                        }
                        None => {
                            if item.has_media && self.status_requested.insert(item.id.clone()) {
                                let _ = self.cmd.send(Cmd::DownloadStatus(item.id.clone()));
                            }
                            None
                        }
                    };
                    match full_tex {
                        Some(t) => {
                            let s = t.size_vec2();
                            let scale = (body.width() / s.x).min(body.height() / s.y);
                            egui::Image::new(&t).corner_radius(10).paint_at(ui, egui::Rect::from_center_size(body.center(), s * scale));
                        }
                        None => {
                            // keep the clock still until the photo is here
                            self.status_view = Some((sender.clone(), idx, Moment::now()));
                            progress = 0.0;
                            done = false;
                            egui::Spinner::new().size(42.0).color(Color32::WHITE).paint_at(ui, egui::Rect::from_center_size(body.center(), Vec2::splat(42.0)));
                        }
                    }
                }
            }
        }
        if !item.text.is_empty() && item.kind != "text" {
            let g = p.layout(item.text.clone(), FontId::proportional(16.0), Color32::WHITE, body.width().min(640.0));
            let r = egui::Rect::from_center_size(egui::pos2(full.center().x, full.bottom() - 56.0), g.size() + Vec2::new(24.0, 14.0));
            p.rect_filled(r, 10.0, Color32::from_black_alpha(140));
            p.galley(r.center() - g.size() / 2.0, g, Color32::WHITE);
        }
        // top gradient for readability + progress segments
        let top = egui::Rect::from_min_size(full.min, Vec2::new(full.width(), 110.0));
        p.add(gradient_shape(&ctx, top, CornerRadius::ZERO, Color32::from_black_alpha(150), Color32::TRANSPARENT));
        let n = items.len().max(1);
        let seg_w = (full.width() - 40.0) / n as f32;
        for i in 0..n {
            let r = egui::Rect::from_min_size(full.left_top() + Vec2::new(20.0 + i as f32 * seg_w, 14.0), Vec2::new(seg_w - 5.0, 3.5));
            p.rect_filled(r, 2.0, Color32::from_white_alpha(70));
            let f = if i < idx { 1.0 } else if i == idx { progress } else { 0.0 };
            p.rect_filled(egui::Rect::from_min_size(r.min, Vec2::new(r.width() * f, r.height())), 2.0, Color32::WHITE);
        }
        self.paint_avatar(ui, full.left_top() + Vec2::new(42.0, 50.0), 19.0, &sender, &item.name, false);
        p.text(full.left_top() + Vec2::new(70.0, 40.0), Align2::LEFT_TOP, &item.name, bold(15.5), Color32::WHITE);
        p.text(full.left_top() + Vec2::new(70.0, 60.0), Align2::LEFT_TOP, fmt_day(item.ts), FontId::proportional(12.5), Color32::from_gray(210));

        // controls: close, prev/next arrows
        let mut next = done;
        let mut prev = false;
        let mut close = ui.input(|i| i.key_pressed(Key::Escape));
        let cb = egui::Rect::from_center_size(full.right_top() + Vec2::new(-32.0, 50.0), Vec2::splat(38.0));
        let cr = ui.interact(cb, egui::Id::unique("st_close"), Sense::click());
        p.circle_filled(cb.center(), 18.0, Color32::from_black_alpha(if cr.hovered() { 150 } else { 80 }));
        paint_icon(&p, cb.center(), icons::X, 20.0, Color32::WHITE, false);
        if cr.clicked() {
            close = true;
        }
        for (left, glyph) in [(true, icons::CARET_LEFT), (false, icons::CARET_RIGHT)] {
            if left && idx == 0 {
                continue;
            }
            let c = if left { egui::pos2(full.left() + 34.0, full.center().y) } else { egui::pos2(full.right() - 34.0, full.center().y) };
            let r = egui::Rect::from_center_size(c, Vec2::splat(44.0));
            let resp = ui.interact(r, egui::Id::unique(("st_arrow", left)), Sense::click());
            p.circle_filled(c, 21.0, Color32::from_black_alpha(if resp.hovered() { 160 } else { 90 }));
            paint_icon(&p, c, glyph, 22.0, Color32::WHITE, true);
            if resp.clicked() {
                if left { prev = true } else { next = true }
            }
        }
        if bg_resp.clicked()
            && let Some(pt) = bg_resp.interact_pointer_pos()
            && bg_resp.drag_delta().length() < 4.0
        {
            if pt.x < full.left() + full.width() * 0.3 { prev = true } else if pt.x > full.left() + full.width() * 0.7 { next = true }
        }
        if ui.input(|i| i.key_pressed(Key::ArrowRight)) {
            next = true;
        }
        if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
            prev = true;
        }
        if close {
            self.status_view = None;
            self.video = None;
            return;
        }
        if prev {
            self.video = None;
            self.status_view = Some((sender, idx.saturating_sub(1), Moment::now()));
        } else if next {
            self.video = None;
            if idx + 1 < items.len() {
                self.status_view = Some((sender, idx + 1, Moment::now()));
            } else {
                // on to the next person with unseen updates, like the phone
                let mut order: Vec<String> = vec![];
                for s in &self.statuses {
                    if !s.viewed && s.sender != sender && !order.contains(&s.sender) {
                        order.push(s.sender.clone());
                    }
                }
                self.status_view = order.first().map(|j| {
                    let first = self.statuses.iter().filter(|s| s.sender == *j).position(|s| !s.viewed).unwrap_or(0);
                    (j.clone(), first, Moment::now())
                });
            }
        }
        ctx.request_repaint();
    }

    // ───────────── channels & communities ─────────────

    pub(super) fn channels_panel(&mut self, ui: &mut egui::Ui) {
        self.panel_header(ui, "Channels");
        let idx: Vec<usize> = self.chats.iter().enumerate().filter(|(_, c)| c.named_channel()).map(|(i, _)| i).collect();
        if idx.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("You don't follow any channels.\nFollow some on your phone and they'll show up here.").color(MUTED())));
            return;
        }
        let mut open = None;
        scroller::elastic(ui, "panels_480", egui::ScrollArea::vertical().id_salt("panels_480").auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
            for i in idx {
                if self.chat_row(ui, i) {
                    open = Some(self.chats[i].jid.clone());
                }
            }
        }));
        if let Some(j) = open {
            self.open_chat(&j, None);
        }
    }

    pub(super) fn communities_panel(&mut self, ui: &mut egui::Ui) {
        self.panel_header(ui, "Communities");
        let communities: Vec<db::ChatRow> = self.chats.iter().filter(|c| c.is_community).cloned().collect();
        if communities.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("You're not in any communities").color(MUTED())));
            return;
        }
        let mut open = None;
        scroller::elastic(ui, "panels_501", egui::ScrollArea::vertical().id_salt("panels_501").auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
            for com in communities {
                ui.add_space(6.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
                self.paint_avatar(ui, rect.left_center() + Vec2::new(34.0, 0.0), 22.0, &com.jid, &com.name, true);
                ui.painter().text(rect.left_center() + Vec2::new(68.0, 0.0), Align2::LEFT_CENTER, &com.name, FontId::proportional(17.0), TEXT());
                let subs: Vec<usize> = self.chats.iter().enumerate().filter(|(_, c)| c.parent.as_deref() == Some(com.jid.as_str())).map(|(i, _)| i).collect();
                for i in subs {
                    if self.chat_row(ui, i) {
                        open = Some(self.chats[i].jid.clone());
                    }
                }
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
                ui.painter().rect_filled(r, 0.0, BG());
            }
        }));
        if let Some(j) = open {
            self.open_chat(&j, None);
            self.tab = Tab::Chats;
        }
    }

    // ───────────── settings ─────────────

    pub(super) fn settings_panel(&mut self, ui: &mut egui::Ui) {
        self.panel_header(ui, "Settings");
        settings_jump_bar(ui);
        let (jid, _name) = self.me.clone().unwrap_or_default();
        scroller::elastic(ui, "panels_529", egui::ScrollArea::vertical().id_salt("panels_529").auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                // profile card
                settings_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(76.0), Sense::click());
                        if jid.is_empty() {
                            ui.painter().circle_filled(r.center(), 34.0, SELECTED());
                            paint_icon(ui.painter(), r.center(), icons::USER, 30.0, MUTED(), true);
                        } else {
                            ui.painter().circle_filled(r.center(), 37.0, ACCENT().gamma_multiply(0.35));
                            self.paint_avatar(ui, r.center(), 34.0, &jid, &self.name_edit.clone(), false);
                            if resp.hovered() {
                                ui.painter().circle_filled(r.center(), 34.0, Color32::from_black_alpha(120));
                                paint_icon(ui.painter(), r.center(), icons::CAMERA, 24.0, Color32::WHITE, true);
                            }
                        }
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Change profile photo");
                        if resp.clicked() {
                            self.change_my_photo();
                        }
                        egui::Popup::context_menu(&resp).show(|ui| {
                            if menu_item(ui, icons::CAMERA, "Change photo", false) {
                                self.change_my_photo();
                                ui.close();
                            }
                            if menu_item(ui, icons::TRASH, "Remove photo", true) {
                                let _ = self.cmd.send(Cmd::SetMyPhoto(None));
                                ui.close();
                            }
                        });
                        ui.vertical(|ui| {
                            ui.add_space(6.0);
                            ui.label(RichText::new(if self.name_edit.is_empty() { "You" } else { self.name_edit.as_str() }).font(bold(19.0)).color(TEXT()));
                            if !jid.is_empty() {
                                ui.label(RichText::new(format!("+{}", jid.split('@').next().unwrap_or(""))).color(MUTED()));
                            }
                        });
                    });
                    ui.add_space(8.0);
                    field_label(ui, "Name");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.name_edit).desired_width(ui.available_width() - 70.0));
                        if ui.button("Save").clicked() && !self.name_edit.trim().is_empty() {
                            let _ = self.cmd.send(Cmd::SetPushName(self.name_edit.trim().to_string()));
                            self.toast("Name saved".into());
                        }
                    });
                    field_label(ui, "About");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.about_edit).hint_text("Hey there! I am using WhatsApp.").desired_width(ui.available_width() - 70.0));
                        if ui.button("Save").clicked() {
                            let _ = self.cmd.send(Cmd::SetAbout(self.about_edit.trim().to_string()));
                            self.toast("About saved".into());
                        }
                    });
                });

                section_title(ui, icons::PALETTE, "Appearance");
                settings_card(ui, |ui| {
                    ui.label(RichText::new("Style").color(TEXT()));
                    ui.add_space(4.0);
                    if let Some(s) = self.style_picker(ui) {
                        self.change_look(ui.ctx(), Some(s), None);
                    }
                    ui.add_space(6.0);
                    row(ui, "Theme", |ui| {
                        if let Some(v) = segmented(ui, "theme", &["Dark", "Light"], light() as usize) {
                            self.change_look(ui.ctx(), None, Some(v as u8));
                        }
                    });
                    row(ui, "Accent", |ui| {
                        let cur = ACCENT_IX.load(Ordering::Relaxed);
                        let presets = super::style::accent_presets();
                        let mut pick: Option<u8> = None;
                        for i in 0..=5u8 {
                            let (name, col) = if i == 0 {
                                ("Style default", super::style::style_accent(Color32::from_rgb(0x00, 0xa8, 0x84), true))
                            } else {
                                presets[i as usize - 1]
                            };
                            let (r, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                            let k = flow::on(ui.ctx(), resp.id, cur == i, 0.2);
                            ui.painter().circle_filled(r.center(), 9.0 + 2.0 * k, col);
                            if k > 0.0 {
                                ui.painter().circle_stroke(r.center(), 12.5, Stroke::new(2.0 * k, TEXT()));
                            }
                            if resp.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                pick = Some(i);
                            }
                        }
                        // your own colour: a rainbow ring (or your colour) that opens a picker
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                        let on = cur == ACCENT_CUSTOM;
                        let k = flow::on(ui.ctx(), resp.id, on, 0.2);
                        let v = ACCENT_RGB.load(Ordering::Relaxed);
                        let mine = Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
                        let p = ui.painter();
                        for s in 0..24 {
                            let a0 = s as f32 / 24.0 * std::f32::consts::TAU;
                            let a1 = (s + 1) as f32 / 24.0 * std::f32::consts::TAU;
                            let hue = egui::ecolor::Hsva::new(s as f32 / 24.0, 0.85, 0.95, 1.0);
                            let pt = |a: f32, rr: f32| r.center() + Vec2::new(a.cos(), a.sin()) * rr;
                            p.add(egui::Shape::convex_polygon(vec![pt(a0, 7.0), pt(a0, 11.0 + 2.0 * k), pt(a1, 11.0 + 2.0 * k), pt(a1, 7.0)], Color32::from(hue), Stroke::NONE));
                        }
                        p.circle_filled(r.center(), 6.0, if on { mine } else { CARD() });
                        if !on {
                            paint_icon(p, r.center(), icons::PLUS, 10.0, TEXT(), true);
                        }
                        let resp = resp.on_hover_text("Your own colour").on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.clicked() {
                            pick = Some(ACCENT_CUSTOM);
                        }
                        egui::Popup::from_toggle_button_response(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                            ui.label(RichText::new("Your accent colour").font(bold(13.5)).color(TEXT()));
                            ui.add_space(4.0);
                            let mut c = mine;
                            if egui::widgets::color_picker::color_picker_color32(ui, &mut c, egui::widgets::color_picker::Alpha::Opaque) {
                                let v = ((c.r() as u32) << 16) | ((c.g() as u32) << 8) | c.b() as u32;
                                ACCENT_RGB.store(v, Ordering::Relaxed);
                                ACCENT_IX.store(ACCENT_CUSTOM, Ordering::Relaxed);
                                let _ = db::kv_set(&self.db, "accent_rgb", &format!("{v:06x}"));
                                let _ = db::kv_set(&self.db, "accent", &ACCENT_CUSTOM.to_string());
                                apply_visuals(ui.ctx());
                            }
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Hex").color(MUTED()));
                                let mut hex = format!("#{:06x}", ACCENT_RGB.load(Ordering::Relaxed));
                                let te = ui.add(egui::TextEdit::singleline(&mut hex).desired_width(90.0));
                                if te.changed()
                                    && let Ok(v) = u32::from_str_radix(hex.trim().trim_start_matches('#'), 16)
                                    && hex.trim().trim_start_matches('#').len() == 6
                                {
                                    ACCENT_RGB.store(v, Ordering::Relaxed);
                                    ACCENT_IX.store(ACCENT_CUSTOM, Ordering::Relaxed);
                                    let _ = db::kv_set(&self.db, "accent_rgb", &format!("{v:06x}"));
                                    let _ = db::kv_set(&self.db, "accent", &ACCENT_CUSTOM.to_string());
                                    apply_visuals(ui.ctx());
                                }
                            });
                        });
                        if let Some(i) = pick {
                            ACCENT_IX.store(i, Ordering::Relaxed);
                            let _ = db::kv_set(&self.db, "accent", &i.to_string());
                            apply_visuals(ui.ctx());
                        }
                    });
                    // one size control: scales text and layout together (Ctrl + / − / 0)
                    row(ui, "Size", |ui| {
                        let mut z = self.zoom;
                        ui.spacing_mut().slider_width = 120.0;
                        let resp = ui.add(egui::Slider::new(&mut z, 0.75..=1.75).step_by(0.05).show_value(false));
                        ui.label(RichText::new(format!("{:.0}%", z * 100.0)).color(MUTED()));
                        if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
                            self.set_zoom(ui.ctx(), z);
                        } else {
                            self.zoom = z;
                        }
                    });
                    row(ui, "Emoji", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                            let cur = picker::EMOJI_STYLE.load(Ordering::Relaxed) as usize;
                            for (i, (name, tip)) in picker::EMOJI_STYLES.iter().enumerate() {
                                if chip(ui, name, cur == i).on_hover_text(*tip).clicked() && cur != i {
                                    picker::EMOJI_STYLE.store(i as u8, Ordering::Relaxed);
                                    let _ = db::kv_set(&self.db, "emoji_set", &i.to_string());
                                    self.textures.retain(|k, _| !k.starts_with("em:"));
                                    if i == 5 {
                                        let dir = picker::custom_emoji_dir();
                                        let _ = std::fs::create_dir_all(&dir);
                                        picker::reload_custom_emoji();
                                    }
                                }
                            }
                        });
                    });
                    {
                        // custom emoji: always here (adding one switches to the Custom set)
                        egui::Frame::new().fill(CARD()).corner_radius(10).inner_margin(Margin::same(10)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.custom_emoji_settings(ui);
                        });
                    }
                    ui.label(RichText::new("Wallpaper").color(TEXT()));
                    self.wallpaper_settings(ui);
                });

                section_title(ui, icons::PAPER_PLANE_TILT, "Send animation");
                settings_card(ui, |ui| {
                    ui.label(RichText::new("Click one to preview it").color(MUTED()).small());
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        for (i, name, tip) in fx::SEND_ANIMS {
                            if chip(ui, name, self.send_anim == i).on_hover_text(tip).clicked() {
                                self.send_anim = i;
                                let _ = db::kv_set(&self.db, "send_anim", &i.to_string());
                                self.preview_fly = Some(Moment::now());
                            }
                        }
                    });
                    self.send_anim_preview(ui);
                });

                section_title(ui, icons::BELL, "Notifications & sounds");
                settings_card(ui, |ui| {
                    let mut changed = false;
                    changed |= switch(ui, &mut self.settings.notifications, "Message notifications");
                    changed |= switch(ui, &mut self.settings.previews, "Show message text in notifications");
                    if switch(ui, &mut self.settings.sound, "Message sound and ringtones") {
                        changed = true;
                        if self.settings.sound {
                            crate::sound::message();
                        }
                    }
                    if changed {
                        *self.shared.settings.lock() = self.settings.clone();
                        let _ = db::kv_set(&self.db, "notifications", if self.settings.notifications { "1" } else { "0" });
                        let _ = db::kv_set(&self.db, "previews", if self.settings.previews { "1" } else { "0" });
                        let _ = db::kv_set(&self.db, "sound", if self.settings.sound { "1" } else { "0" });
                    }
                });

section_title(ui, icons::LIGHTNING, "Quick replies");
                settings_card(ui, |ui| self.quick_reply_settings(ui));
                section_title(ui, icons::TEXT_AA, "Fonts");
                settings_card(ui, |ui| self.font_settings(ui));
                section_title(ui, icons::MUSIC_NOTES, "Message sound");
                settings_card(ui, |ui| self.sound_list(ui, false));
                section_title(ui, icons::PHONE_CALL, "Ringtone");
                settings_card(ui, |ui| self.sound_list(ui, true));
section_title(ui, icons::GAUGE, "Performance");
                settings_card(ui, |ui| self.performance_settings(ui));
                section_title(ui, icons::GEAR_SIX, "App");
                settings_card(ui, |ui| {
                    if switch(ui, &mut self.compact, "Compact mode (smaller chat list and bubbles)") {
                        let _ = db::kv_set(&self.db, "compact", if self.compact { "1" } else { "0" });
                        self.row_h.clear();
                    }
                    if switch(ui, &mut self.autostart, "Start LiteWA when I sign in (in the tray)") {
                        match set_autostart(self.autostart) {
                            Ok(()) => {
                                let _ = db::kv_set(&self.db, "autostart", if self.autostart { "1" } else { "0" });
                                let _ = db::kv_set(&self.db, "autostart_set", "1");
                            }
                            Err(e) => {
                                self.autostart = !self.autostart;
                                self.toast(format!("Couldn't change startup: {e}"));
                            }
                        }
                    }
                    if switch(ui, &mut self.close_to_tray, "Close button keeps LiteWA in the tray") {
                        let _ = db::kv_set(&self.db, "tray", if self.close_to_tray { "1" } else { "0" });
                    }
                    ui.label(RichText::new("Download photos by themselves").color(TEXT()));
                    let cur = match self.auto_dl { 1 => 0, 2 => 1, _ => 2 };
                    if let Some(v) = segmented(ui, "autodl_mode", &["All chats", "Personal chats", "Never"], cur) {
                        self.auto_dl = [1u8, 2, 0][v];
                        let _ = db::kv_set(&self.db, "autodl_mode", &self.auto_dl.to_string());
                    }
                    ui.label(RichText::new("Photos that don't download show a blurred preview: click it to download.").size(12.0).color(MUTED()));
                    ui.add_space(4.0);
                    if switch(ui, &mut self.bump_on_send, "Move a chat to the top when I send to it") {
                        let _ = db::kv_set(&self.db, "bump_on_send", if self.bump_on_send { "1" } else { "0" });
                    }
                });

                section_title(ui, icons::DOWNLOAD_SIMPLE, "Updates");
                settings_card(ui, |ui| self.update_settings(ui));

                section_title(ui, icons::SHIELD_CHECK, "Privacy");
                settings_card(ui, |ui| {
                    ui.label(RichText::new("Show me online").color(TEXT()));
                    ui.add_space(2.0);
                    if let Some(v) = segmented(ui, "presence_mode", &["When focused", "While open", "Never"], self.presence_mode as usize) {
                        self.presence_mode = v as u8;
                        let _ = db::kv_set(&self.db, "presence_mode", &v.to_string());
                    }
                    let hint = match self.presence_mode {
                        0 => "Online only while the LiteWA window is in front.",
                        1 => "Online the whole time LiteWA is running, even minimised or in the tray.",
                        _ => "Never online. People see your last seen (if you share it below).",
                    };
                    ui.label(RichText::new(hint).small().color(MUTED()));
                    ui.add_space(10.0);
                    self.settings_privacy(ui);
                });
                section_title(ui, icons::LOCK, "Security & shortcuts");
                settings_card(ui, |ui| self.settings_security(ui));
                section_title(ui, icons::MICROPHONE, "Devices");
                settings_card(ui, |ui| self.settings_devices(ui));
                section_title(ui, icons::MICROPHONE, "Voice messages to text");
                settings_card(ui, |ui| self.settings_transcribe(ui));
                section_title(ui, icons::SPARKLE, "Claude");
                settings_card(ui, |ui| self.settings_claude(ui));
                section_title(ui, icons::USERS_THREE, "Accounts");
                settings_card(ui, |ui| self.settings_accounts(ui));
                section_title(ui, icons::STACK, "Storage");
                settings_card(ui, |ui| {
                    let dir = dirs::data_dir().unwrap_or_default().join("LiteWA");
                    let media = dir.join("media");
                    // (cached: reading the folder every frame made the UI stutter)
                    let folder = media.clone();
                    let size = self.storage_cache.get(ui.ctx(), move || -> u64 {
                        std::fs::read_dir(&folder)
                            .map(|rd| rd.filter_map(|e| e.ok()).filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum())
                            .unwrap_or(0)
                    });
                    let size = size.map_or("…".to_string(), |s| format!("{:.1} MB", *s as f64 / 1_048_576.0));
                    ui.label(RichText::new(format!("Downloaded media: {size}")).color(MUTED()));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Open data folder").clicked() {
                            let _ = open::that_detached(&dir);
                        }
                        if ui.button("Clear downloaded media").clicked() {
                            if let Ok(rd) = std::fs::read_dir(&media) {
                                for e in rd.filter_map(|e| e.ok()) {
                                    if e.path().is_file() {
                                        let _ = std::fs::remove_file(e.path());
                                    }
                                }
                            }
                            let _ = self.db.execute("UPDATE messages SET media_path = NULL", []);
                            let _ = self.db.execute("UPDATE stickers SET path = NULL", []);
                            let _ = self.db.execute("UPDATE statuses SET media_path = NULL", []);
                            self.textures.retain(|k, _| k.starts_with("qr") || k.starts_with("av:") || k.starts_with("em:"));
                            self.sticker_requested.clear();
                            self.msgs_dirty = true;
                            self.stickers_dirty = true;
                            self.storage_cache = Default::default();
                        }
                    });
                });

                section_title(ui, icons::CURSOR_CLICK, "Keyboard shortcuts");
                settings_card(ui, |ui| {
                    for (k, what) in [
                        ("Ctrl+K", "Search chats"),
                        ("Ctrl+F", "Search in chat"),
                        ("Ctrl+E", "Emoji & stickers"),
                        ("Alt+Up / Down", "Previous / next chat"),
                        ("Ctrl+1…5", "Switch tabs"),
                        ("Ctrl+,", "Settings"),
                        ("Ctrl + / − / 0", "Size"),
                        ("Right-click message", "React, reply, forward…"),
                        ("Double-click message", "Reply"),
                        ("Hover + Delete", "Delete menu (Delete again: for everyone)"),
                        ("Hover + Alt+R / F / E", "Reply / forward / edit"),
                        ("Hover + Alt+S / P / I", "Star / pin / message info"),
                        ("Hover + Alt+C", "Copy text"),
                        ("Hover + Alt+Enter", "React ❤️"),
                        ("Esc", "Close / cancel"),
                    ] {
                        ui.horizontal_wrapped(|ui| {
                            egui::Frame::new().fill(SELECTED()).corner_radius(6).inner_margin(Margin::symmetric(7, 2)).show(ui, |ui| {
                                ui.label(RichText::new(k).font(bold(12.5)).color(TEXT()));
                            });
                            ui.label(RichText::new(what).color(MUTED()));
                        });
                    }
                });

                section_title(ui, icons::USER_CIRCLE, "Account");
                settings_card(ui, |ui| {
                    if ui.add(egui::Button::new(RichText::new(format!("{}  Log out", icons::SIGN_OUT)).color(DANGER()))).clicked() {
                        let _ = self.cmd.send(Cmd::Logout);
                    }
                });
                ui.add_space(12.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(format!("LiteWA {}", env!("CARGO_PKG_VERSION"))).small().color(MUTED())));
                ui.add_space(12.0);
            });
        }));
    }

    // ───────────── info panel ─────────────

}


fn set_autostart(on: bool) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let al = auto_launch::AutoLaunchBuilder::new()
        .set_app_name("LiteWA")
        .set_app_path(&exe.to_string_lossy())
        .set_args(&["--hidden"])
        .build()?;
    if on { al.enable()? } else { al.disable()? }
    Ok(())
}

impl App {
    pub(super) fn starred_panel(&mut self, ui: &mut egui::Ui) {
        self.panel_header(ui, "★  Starred messages");
        if self.starred.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("No starred messages.\nRight-click a message → Star.").color(MUTED())));
            return;
        }
        let list = self.starred.clone();
        let mut open = None;
        scroller::elastic(ui, "panels_844", egui::ScrollArea::vertical().id_salt("panels_844").auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
            for m in &list {
                let name = self.chats.iter().find(|c| c.jid == m.chat).map(|c| c.name.clone()).unwrap_or_default();
                let resp = egui::Frame::new()
                    .fill(HEADER())
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(10, 8))
                    .outer_margin(Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if m.from_me { "You".to_string() } else { m.sender_name.clone() }).small().strong().color(ACCENT()));
                            ui.label(RichText::new(format!("› {name}")).small().color(MUTED()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(fmt_day(m.ts)).small().color(MUTED())));
                        });
                        let t = if m.text.is_empty() { format!("[{}]", m.kind) } else { m.text.clone() };
                        ui.add(egui::Label::new(RichText::new(t).color(TEXT())).truncate());
                    })
                    .response;
                if ui.interact(resp.rect, egui::Id::unique(("starred", &m.id)), Sense::click()).clicked() {
                    open = Some((m.chat.clone(), m.id.clone(), m.ts));
                }
            }
        }));
        if let Some((chat, id, ts)) = open {
            self.open_chat(&chat, Some((id.clone(), ts)));
            self.flash = Some((id, Moment::now()));
        }
    }
}

/// UV rect that centre-crops an image of `size` to a square.
pub(super) fn square_uv(size: Vec2) -> egui::Rect {
    if size.x > size.y {
        let k = size.y / size.x;
        egui::Rect::from_min_max(egui::pos2((1.0 - k) / 2.0, 0.0), egui::pos2((1.0 + k) / 2.0, 1.0))
    } else {
        let k = size.x / size.y.max(1.0);
        egui::Rect::from_min_max(egui::pos2(0.0, (1.0 - k) / 2.0), egui::pos2(1.0, (1.0 + k) / 2.0))
    }
}

fn settings_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let slot = super::style::glass_slot(ui);
    let r = super::style::card_frame(HEADER()).inner_margin(Margin::same(14)).show(ui, |ui| {
        // (minus the stroke, or the side panel grows a little every frame)
        ui.set_width((ui.available_width() - 2.0).max(10.0));
        add(ui);
    });
    super::style::glass_fill(ui, slot, r.response.rect, super::style::look().card as f32, HEADER());
}

thread_local! {
    /// Settings: the section the jump bar asked to scroll to.
    static JUMP: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// Sections the Settings jump bar can scroll to: (chip, section title).
const JUMPS: [(&str, &str); 7] = [
    ("Look", "Appearance"),
    ("Sounds", "Notifications & sounds"),
    ("Fonts", "Fonts"),
    ("Speed", "Performance"),
    ("App", "App"),
    ("Privacy", "Privacy"),
    ("Keys", "Keyboard shortcuts"),
];

fn section_title(ui: &mut egui::Ui, glyph: &str, title: &str) {
    ui.add_space(18.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
    let p = ui.painter();
    paint_icon(p, r.left_center() + Vec2::new(8.0, 0.0), glyph, 15.0, ACCENT().gamma_multiply(0.9), false);
    p.text(r.left_center() + Vec2::new(22.0, 0.0), Align2::LEFT_CENTER, title, bold(13.5), MUTED());
    if JUMP.with(|j| j.get()) == Some(title) {
        JUMP.with(|j| j.set(None));
        ui.scroll_to_rect(r.expand(6.0), Some(Align::TOP));
    }
    ui.add_space(6.0);
}

/// A row of small chips under the Settings title that scroll to a section.
fn settings_jump_bar(ui: &mut egui::Ui) {
    egui::Frame::new().inner_margin(Margin { left: 14, right: 10, top: 0, bottom: 6 }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(5.0);
            for (chip_label, title) in JUMPS {
                let font = FontId::new(12.5, egui::FontFamily::Name("bold".into()));
                let g = ui.painter().layout_no_wrap(chip_label.to_string(), font, MUTED());
                let (r, resp) = ui.allocate_exact_size(g.size() + Vec2::new(16.0, 10.0), Sense::click());
                let hov = flow::on(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
                ui.painter().rect_filled(r, look_pill(12.0), CARD().lerp_to_gamma(SELECTED(), hov));
                ui.painter().galley(r.center() - g.size() / 2.0, g, MUTED().lerp_to_gamma(TEXT(), hov));
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    JUMP.with(|j| j.set(Some(title)));
                }
            }
        });
    });
}

fn field_label(ui: &mut egui::Ui, t: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(t).font(bold(12.5)).color(MUTED()));
}

pub(super) fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(36.0);
        let (r, _) = ui.allocate_exact_size(Vec2::new(84.0, 30.0), Sense::hover());
        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(14.5), TEXT());
        add(ui);
    });
}

impl App {
    /// Little live demo of the chosen send animation (loops while Settings is open).
    pub(super) fn send_anim_preview(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        let ctx = ui.ctx().clone();
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 190.0), Sense::hover());
        let p = ui.painter().with_clip_rect(r);
        // mini chat
        p.rect_filled(r, 12.0, BG());
        let pc = p.clone();
        paint_wallpaper(&ctx, &pc, r, self.wallpaper);
        let inc = egui::Rect::from_min_size(r.left_top() + Vec2::new(14.0, 14.0), Vec2::new(150.0, 34.0));
        p.rect_filled(inc, CornerRadius { nw: 4, ne: 16, sw: 6, se: 16 }, BUBBLE_IN());
        p.text(inc.left_center() + Vec2::new(12.0, 0.0), Align2::LEFT_CENTER, "did it work?", FontId::proportional(14.0), TEXT());
        let target = egui::Rect::from_min_size(egui::pos2(r.right() - 14.0 - 170.0, r.top() + 64.0), Vec2::new(170.0, 34.0));
        let btn = egui::pos2(r.right() - 34.0, r.bottom() - 30.0);
        let input = egui::Rect::from_min_max(egui::pos2(r.left() + 12.0, r.bottom() - 50.0), egui::pos2(btn.x - 30.0, r.bottom() - 10.0));
        p.rect_filled(input, 20.0, CARD());
        p.text(input.left_center() + Vec2::new(16.0, 0.0), Align2::LEFT_CENTER, "Message", FontId::proportional(14.0), MUTED());
        let style = self.send_anim;
        let text_at = input.left_center() + Vec2::new(16.0, -9.0);
        let l = fx::Launch { from: fx::From::Text { text: "on my way!".into(), at: text_at, wrap: 200.0 }, ..fx::Launch::plain(btn) };
        let secs = l.secs(style);
        let start = *self.preview_fly.get_or_insert_with(Moment::now);
        let el = start.elapsed().as_secs_f32();
        p.circle_filled(btn, 20.0, ACCENT());
        // with "Paper plane" the button's own plane is the one that flies; it grows back after
        let icon_k = if style == 0 && self.anim != AnimLevel::Off { if el < 0.05 { 1.0 } else if el < secs * 0.7 { 0.0 } else { fx::ease_back(((el - secs * 0.7) / 0.3).min(1.0)) } } else { 1.0 };
        if icon_k > 0.01 {
            paint_icon(&p, btn, icons::PAPER_PLANE_RIGHT, 19.0 * icon_k, Color32::WHITE, true);
        }
        // loop: fly, hold, restart
        if el > secs + 1.2 {
            self.preview_fly = Some(Moment::now());
        }
        let t = el;
        let fill = BUBBLE_OUT();
        let draw_bubble = |p: &egui::Painter| {
            p.add(gradient_shape(&ctx, target, CornerRadius { nw: 16, ne: 4, sw: 16, se: 6 }, BUBBLE_OUT(), BUBBLE_OUT2()));
            p.text(target.left_center() + Vec2::new(12.0, 0.0), Align2::LEFT_CENTER, "on my way!", FontId::proportional(14.0), TEXT());
            p.text(target.right_bottom() + Vec2::new(-10.0, -5.0), Align2::RIGHT_BOTTOM, "12:00", FontId::proportional(10.5), MUTED());
        };
        if t >= secs {
            draw_bubble(&p);
        } else if self.anim != AnimLevel::Off {
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("anim_preview_fx"));
            let fxp = ctx.layer_painter(layer).with_clip_rect(r);
            fx::fly_extras(&fxp, style, t, &l, target, target, fill);
            if let Some((xf, opacity)) = fx::fly_copy(style, t, &l, target, target) {
                let cl = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("anim_preview_copy"));
                let mut cp = ctx.layer_painter(cl).with_clip_rect(xf.inverse() * r);
                cp.set_opacity(opacity);
                draw_bubble(&cp);
                ctx.set_transform_layer(cl, xf);
            }
        }
        ctx.request_repaint();
    }
}

fn badge_at(p: &egui::Painter, center: egui::Pos2, text: &str) {
    badge(p, center + Vec2::new((text.len() as f32 - 1.0) * 3.0, 0.0), text, ACCENT(), RAIL());
}
