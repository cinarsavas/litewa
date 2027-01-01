//! Where the message list is. The list only lays out what you can see and guesses the height of
//! the rest, pictures load late, older messages are added on top: heights above you change all
//! the time. So the position isn't kept as a number of points from the top (that is how chats
//! used to end up days away from where they should be) but as "this message, at this height on
//! the screen", or "at the newest message". Whatever changes around it, that stays put.

use super::motion::{POINTS, Spring, Tuning, now, rubber_band, since, tuned};
use super::*;

/// The give at the ends of a list: the harder you pull, the less it follows, and it springs back.
#[derive(Clone, Copy, Default)]
pub(super) struct Elastic {
    pull: f32,
    over: Spring,
    at: f64,
}

impl Elastic {
    /// `past`: points scrolled past an end in this frame (up: negative). Returns how far the
    /// content is off now.
    pub fn step(&mut self, past: f32) -> f32 {
        self.step_by(past, since(self.at, false))
    }

    fn step_by(&mut self, past: f32, dt: f32) -> f32 {
        self.at = now();
        let Some(t) = tuned(Tuning::new(0.17, 1.0)) else {
            *self = Self::default();
            return 0.0;
        };
        self.pull = (self.pull + past) * (-9.0 * dt).exp();
        if self.pull.abs() < 0.3 {
            self.pull = 0.0;
        }
        self.over.step_within(rubber_band(self.pull, 58.0), t, dt, POINTS);
        self.over.value
    }

    pub fn moving(&self) -> bool {
        self.pull != 0.0 || self.over.value != 0.0
    }
}

/// Keeps egui's own motion out of a list whose position we set. Its rubber band compares with the
/// length the list had in the last frame: when a chat opens (we start far below everything to
/// measure it) or older messages come in on top, it took that for a pull past the end and flung
/// the list up, which loaded more messages, and so on up to the very first one.
/// `fling`: a finger that lets go may still give it a push.
pub(super) fn calm(ui: &mut egui::Ui, fling: bool) {
    let k = &mut ui.spacing_mut().scroll.kinetic;
    k.rubber_band = false;
    if !fling {
        k.decay_time = 0.0; // and forgets any speed left from before
    }
}

/// How much of `wheel` (up: positive) goes past the ends of a list.
fn past_end(offset: f32, max: f32, wheel: f32) -> f32 {
    let want = offset - wheel;
    if wheel > 0.0 && want < 0.0 {
        want.max(-wheel)
    } else if wheel < 0.0 && want > max {
        (want - max).min(-wheel)
    } else {
        0.0
    }
}

/// An egui scroll area whose ends give like rubber.
pub(super) fn elastic<R>(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, area: egui::ScrollArea, show: impl FnOnce(egui::ScrollArea, &mut egui::Ui) -> egui::scroll_area::ScrollAreaOutput<R>) -> egui::scroll_area::ScrollAreaOutput<R> {
    #[derive(Clone, Copy)]
    struct S {
        e: Elastic,
        offset: f32,
        max: f32,
        rect: egui::Rect,
        frame: u64,
    }
    let id = egui::Id::unique(("elastic", id));
    let ctx = ui.ctx().clone();
    let frame = ctx.cumulative_frame_nr();
    let mut area = area;
    let mut e = Elastic::default();
    if let Some(s) = ctx.data(|d| d.get_temp::<S>(id)).filter(|s| frame <= s.frame + 2) {
        e = s.e;
        let over_it = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| s.rect.contains(p)) && ctx.layer_id_at(ctx.pointer_hover_pos().unwrap_or_default()).is_none_or(|l| l == ui.layer_id());
        let wheel = if over_it && s.max > 1.0 { ctx.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        let off = e.step(past_end(s.offset, s.max, wheel));
        if e.moving() {
            area = area.vertical_scroll_offset(if off < 0.0 { off } else { s.max + off });
            ctx.request_repaint();
        }
    }
    calm(ui, true);
    let out = show(area, ui);
    let max = (out.content_size.y - out.inner_rect.height()).max(0.0);
    let s = S { e, offset: out.state.clamped_offset().y, max, rect: out.inner_rect, frame };
    ctx.data_mut(|d| d.insert_temp(id, s));
    out
}

/// Where on the screen a message we're going to ends up.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Place {
    /// the first unread message: near the top, so what's new is below it
    Top,
    /// a message you looked for
    Middle,
}

#[derive(Clone, Copy, Debug)]
enum Hold {
    /// at the newest message
    Bottom,
    /// this message's top edge is this far below the top of the view
    Row(i64, f32),
    /// on the way to a message
    To(i64, Place),
    /// opened, nothing laid out yet
    Fresh,
}

/// The room a message (or an album of `count` pictures) took, dates above it included.
#[derive(Clone, Copy, Default)]
pub(super) struct Extent {
    pub row: i64,
    pub count: usize,
    pub size: f32,
    /// where the message itself starts in it, and how tall it is
    pub top: f32,
    pub height: f32,
    pub guess: bool,
}

/// A laid out message: (rowid, top edge, height), in points from the top of the list.
pub(super) type Row = (i64, f32, f32);

pub(super) struct Scroller {
    hold: Hold,
    /// what is left of the glide to `hold`'s place
    left: Spring,
    at: f64,
    offset: f32,
    max: f32,
    view: f32,
    /// top edge of the message `hold` names, as last laid out
    row_y: f32,
    row_h: f32,
    elastic: Elastic,
    over: f32,
    /// your scrolling in the last frame
    you: f32,
    /// the next growth at the bottom is a new message: slide up instead of jumping
    arrived: bool,
    /// the floating header and message box cover this much of the view
    pub pad: (f32, f32),
}

impl Default for Scroller {
    fn default() -> Self {
        Self { hold: Hold::Bottom, left: Spring::new(0.0), at: -1.0, offset: 0.0, max: 0.0, view: 1.0, row_y: 0.0, row_h: 0.0, elastic: Default::default(), over: 0.0, you: 0.0, arrived: false, pad: (0.0, 0.0) }
    }
}

impl Scroller {
    /// A chat was opened: at its newest message, or at `to` right away.
    pub fn open(&mut self, to: Option<(i64, Place)>) {
        *self = Self { hold: Hold::Fresh, pad: self.pad, view: self.view, ..Default::default() };
        self.hold = match to {
            Some((row, place)) => Hold::To(row, place),
            None => Hold::Bottom,
        };
        // far below everything: the first pass only measures
        self.offset = 1e7;
        self.max = 1e7;
        self.row_y = 1e7;
    }

    /// Glide to a message in the chat that's open.
    pub fn go_to(&mut self, row: i64, place: Place) {
        self.hold = Hold::To(row, place);
        self.row_y = f32::NAN; // not known yet: `laid` sets off from where we are
    }

    /// Glide to the newest message.
    pub fn go_to_bottom(&mut self) {
        if !matches!(self.hold, Hold::Bottom) {
            self.hold = Hold::Bottom;
            self.left = Spring::new((self.offset - self.max).max(-1.5 * self.view));
        }
    }

    /// A new message is about to be laid out at the bottom.
    pub fn arrival(&mut self) {
        self.arrived = true;
    }

    pub fn at_bottom(&self) -> bool {
        matches!(self.hold, Hold::Bottom) || self.max - self.offset < 40.0
    }

    /// Was it you who moved away from the newest message, and are you near the top?
    pub fn wants_older(&self) -> bool {
        self.max < 1.0 || (!matches!(self.hold, Hold::Bottom | Hold::Fresh) && self.offset < self.view * 1.5 + 300.0)
    }

    fn place(&self) -> f32 {
        let end = self.max.max(0.0);
        match self.hold {
            Hold::Bottom | Hold::Fresh => end,
            Hold::Row(_, y) => (self.row_y - y).clamp(0.0, end),
            Hold::To(_, p) => {
                let free = (self.view - self.pad.0 - self.pad.1).max(1.0);
                let y = match p {
                    Place::Top => self.pad.0 + free * 0.18,
                    Place::Middle => self.pad.0 + ((free - self.row_h) / 2.0).max(20.0),
                };
                (self.row_y - y).clamp(0.0, end)
            }
        }
    }

    /// The messages (by index) whose real height matters for landing in the right place: they are
    /// laid out in the first pass already, wherever the guesses would have put them.
    pub fn needed(&self, n: usize, index: impl Fn(i64) -> Option<usize>) -> std::ops::Range<usize> {
        match self.hold {
            Hold::Bottom | Hold::Fresh => n.saturating_sub(24)..n,
            Hold::To(id, _) | Hold::Row(id, _) => index(id).map_or(0..0, |i| i.saturating_sub(8)..(i + 24).min(n)),
        }
    }

    /// The scroll offset to lay this pass out with. `wheel`: this frame's scrolling over the chat.
    pub fn begin(&mut self, wheel: f32) -> f32 {
        let dt = since(self.at, self.left.value == 0.0);
        self.begin_by(wheel, dt)
    }

    fn begin_by(&mut self, wheel: f32, dt: f32) -> f32 {
        if dt > 0.0 {
            self.at = now();
            match tuned(Tuning::new(0.42, 1.0)) {
                Some(t) => {
                    self.left.step_within(0.0, t, dt, POINTS);
                }
                None => self.left.set(0.0),
            }
            let you = std::mem::take(&mut self.you);
            if let Hold::Row(_, y) = &mut self.hold {
                *y = self.row_y - (self.row_y - *y + you).clamp(0.0, self.max.max(0.0));
            }
            let past = if self.max > 1.0 { past_end(self.offset, self.max, wheel) } else { 0.0 };
            self.over = self.elastic.step_by(past, dt);
        }
        if !self.row_y.is_nan() {
            self.offset = (self.place() + self.left.value).clamp(0.0, self.max.max(0.0));
        }
        self.offset + self.over
    }

    /// After a pass: `rows` in order, the size of it all, and the offset egui ended up with (you
    /// may have scrolled). Returns true if the pass has to be done again before anyone sees it.
    /// `hands`: you are scrolling right now; otherwise nothing but us may move the list.
    pub fn laid(&mut self, rows: &[Row], content: f32, view: f32, out: f32, hands: bool) -> bool {
        let shown = self.offset + self.over;
        let was_max = self.max;
        self.view = view;
        self.max = (content - view).max(0.0);
        let drawn = self.offset;
        let you = out - shown.clamp(0.0, self.max);
        let measured = was_max < 1e6;
        if hands && you.abs() > 0.01 && measured {
            // you moved it yourself: that ends every glide. Heights may have changed in the
            // same moment, which must not show.
            let shift = match self.hold {
                Hold::Row(id, _) | Hold::To(id, _) => rows.iter().find(|r| r.0 == id).map_or(0.0, |r| r.1 - self.row_y),
                _ => self.max - was_max,
            };
            let shift = if shift.is_finite() { shift } else { 0.0 };
            self.left.set(0.0);
            self.offset = (drawn + shift).clamp(0.0, self.max);
            if you > 0.0 && self.offset + you >= self.max - 1.0 {
                self.hold = Hold::Bottom;
            } else {
                self.anchor(rows);
                self.you = you; // shown from the next frame on, as egui does
            }
            return shift.abs() > 0.25;
        }
        // where the message we hold on to is now
        if let Hold::Row(id, _) | Hold::To(id, _) = self.hold {
            match rows.iter().find(|r| r.0 == id) {
                Some(r) => {
                    let set_off = self.row_y.is_nan();
                    (self.row_y, self.row_h) = (r.1, r.2);
                    if set_off {
                        // no farther than a screen and a half: you see where it goes, quickly
                        self.left = Spring::new((drawn - self.place()).clamp(-1.5 * view, 1.5 * view));
                    }
                }
                None if self.row_y.is_nan() || !measured => self.hold = Hold::Bottom,
                None => self.anchor(rows), // it was deleted
            }
        } else if self.arrived && measured && self.max > was_max {
            self.left.value -= (self.max - was_max).min(view);
        }
        self.arrived = false;
        self.offset = (self.place() + self.left.value).clamp(0.0, self.max);
        // a finished trip turns into holding on to that place
        if matches!(self.hold, Hold::To(..)) && self.left.value == 0.0 && measured && (self.offset - drawn).abs() < 0.25 {
            self.anchor(rows);
        }
        (self.offset - drawn).abs() > 0.25
    }

    /// Hold on to the first message you can see.
    fn anchor(&mut self, rows: &[Row]) {
        let top = self.offset + self.pad.0;
        let Some(r) = rows.iter().find(|r| r.1 + r.2 > top).or(rows.last()) else { return };
        self.hold = Hold::Row(r.0, r.1 - self.offset);
        (self.row_y, self.row_h) = (r.1, r.2);
    }

    pub fn moving(&self) -> bool {
        self.left.value != 0.0 || self.elastic.moving()
    }
}

/// A guess at how tall a message will be; only used far away from what you see.
pub(super) fn guess(m: &MsgRow, first: bool) -> f32 {
    let text = m.text.split('\n').map(|l| 1 + l.chars().count() / 52).sum::<usize>().min(60) as f32 * 20.0;
    let body = match m.kind.as_str() {
        "system" => 34.0,
        "sticker" => 190.0,
        "image" | "video" | "gif" => 260.0 + if m.text.is_empty() { 0.0 } else { text },
        "voice" | "audio" | "document" => 64.0,
        _ => 14.0 + text,
    };
    body + if m.quote_id.is_some() { 54.0 } else { 0.0 } + if first { 10.0 } else { 3.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: f32 = 700.0;
    const DT: f32 = 1.0 / 144.0;

    /// A chat whose messages turn out to have other heights than guessed once you see them.
    struct Chat {
        s: Scroller,
        real: Vec<f32>,
        known: Vec<Option<f32>>,
        first: i64,
    }

    impl Chat {
        fn new(n: usize) -> Self {
            motion::LEVEL.store(2, Ordering::Relaxed);
            let real: Vec<f32> = (0..n).map(|i| 30.0 + ((i * 7919) % 11) as f32 * 45.0).collect();
            Self { s: Scroller { pad: (70.0, 70.0), ..Default::default() }, known: vec![None; n], real, first: 1000 }
        }
        /// One frame; returns (id, y on the screen) of the messages as they were shown.
        fn frame(&mut self, wheel: f32) -> Vec<(i64, f32)> {
            let mut wheel = wheel;
            let mut dt = DT;
            for _ in 0..6 {
                let off = self.s.begin_by(wheel, dt);
                let mut y = 0.0;
                let mut rows: Vec<Row> = vec![];
                let first = self.first;
                let needed = self.s.needed(self.real.len(), |id| Some((id - first) as usize));
                for i in 0..self.real.len() {
                    let near = y + self.known[i].unwrap_or(60.0) > off - 300.0 && y < off + VIEW + 300.0;
                    if near || needed.contains(&i) {
                        self.known[i] = Some(self.real[i]);
                    }
                    let h = self.known[i].unwrap_or(60.0);
                    rows.push((self.first + i as i64, y, h));
                    y += h;
                }
                let max = (y - VIEW).max(0.0);
                let out = (off - wheel).clamp(0.0, max);
                let again = self.s.laid(&rows, y, VIEW, out, wheel != 0.0);
                if !again {
                    return rows.iter().filter(|r| r.1 + r.2 > off && r.1 < off + VIEW).map(|r| (r.0, r.1 - off)).collect();
                }
                (wheel, dt) = (0.0, 0.0);
            }
            panic!("never settled");
        }
        fn y(&mut self, id: i64) -> Option<f32> {
            self.frame(0.0).into_iter().find(|r| r.0 == id).map(|r| r.1)
        }
    }

    #[test]
    fn opens_where_it_should_and_stays() {
        let mut c = Chat::new(400);
        c.s.open(None);
        let last = 1399;
        // the newest message is in place in the very first frame anyone sees
        let y = c.y(last).expect("newest message on screen");
        assert!((y + c.real[399] - VIEW).abs() < 0.5, "{y}");
        assert_eq!(c.y(last), Some(y));
        assert!(!c.s.wants_older());

        // one unread message, far more in the list than guessed: lands on it, not days away
        for unread in [1398, 1390, 1200, 1003] {
            let mut c = Chat::new(400);
            c.s.open(Some((unread, Place::Top)));
            let y = c.y(unread).unwrap_or_else(|| panic!("{unread} isn't on screen"));
            assert!((70.0..=VIEW - 30.0).contains(&y), "{unread} at {y}");
            // opening a chat doesn't pull in its whole history
            assert_eq!(c.s.wants_older(), unread == 1003);
            for _ in 0..200 {
                assert!((c.y(unread).unwrap() - y).abs() < 0.5, "{unread} drifted");
            }
        }
    }

    #[test]
    fn scrolling_up_never_jumps() {
        let mut c = Chat::new(400);
        c.s.open(None);
        let mut before = c.frame(0.0);
        for f in 0..900 {
            // older messages are added on top now and then
            if f % 200 == 150 {
                let more: Vec<f32> = (0..80).map(|i| 40.0 + ((i * 31) % 7) as f32 * 60.0).collect();
                c.first -= 80;
                c.known.splice(0..0, vec![None; 80]);
                c.real.splice(0..0, more);
            }
            // a picture above you finishes loading and gets taller
            if f % 90 == 40 {
                let i = (before[0].0 - c.first) as usize - 1;
                c.real[i] += 120.0;
                c.known[i] = Some(c.real[i]);
            }
            let now = c.frame(12.0);
            for (id, y) in &now {
                if let Some((_, y0)) = before.iter().find(|b| b.0 == *id) {
                    let d = y - y0;
                    assert!((-0.6..=12.6).contains(&d), "frame {f}: message {id} moved by {d}");
                }
            }
            assert!(now.iter().any(|n| before.iter().any(|b| b.0 == n.0)), "frame {f}: everything changed at once");
            before = now;
        }
    }

    #[test]
    fn new_messages_slide_in_and_glides_arrive() {
        let mut c = Chat::new(100);
        c.s.open(None);
        let y0 = c.y(1099).unwrap();
        c.real.push(80.0);
        c.known.push(Some(80.0));
        c.s.arrival();
        // the message before it doesn't jump by the height of the new one, it slides
        let y1 = c.y(1099).unwrap();
        assert!(y0 - y1 < 12.0, "jumped by {}", y0 - y1);
        for _ in 0..200 {
            c.frame(0.0);
        }
        assert!((c.y(1099).unwrap() - (y0 - 80.0)).abs() < 0.5);

        // to an answered message far up, then back down
        c.s.go_to(1010, Place::Middle);
        for _ in 0..300 {
            c.frame(0.0);
        }
        let y = c.y(1010).expect("arrived");
        assert!((70.0..VIEW - 70.0).contains(&y), "{y}");
        c.s.go_to_bottom();
        for _ in 0..300 {
            c.frame(0.0);
        }
        assert!(c.s.at_bottom() && c.y(1100).is_some());
    }

    #[test]
    fn the_end_gives_and_springs_back() {
        let mut c = Chat::new(60);
        c.s.open(None);
        c.frame(0.0);
        let rest = c.y(1059).unwrap();
        for _ in 0..12 {
            c.frame(-20.0);
        }
        let pulled = c.y(1059).unwrap();
        assert!(rest - pulled > 8.0 && rest - pulled < 60.0, "{}", rest - pulled);
        for _ in 0..200 {
            c.frame(0.0);
        }
        assert!((c.y(1059).unwrap() - rest).abs() < 0.5);
    }

    /// The same, but in egui's own scroll area with its own ideas about motion.
    struct Live {
        ctx: egui::Context,
        s: Scroller,
        heights: Vec<f32>,
        first: i64,
        time: f64,
        /// older pages that were asked for
        pages: usize,
        calm: bool,
        mouse: egui::Pos2,
    }

    impl Live {
        fn new(n: usize, calm: bool) -> Self {
            motion::LEVEL.store(2, Ordering::Relaxed);
            let ctx = egui::Context::default();
            ctx.options_mut(|o| o.max_passes = 4.try_into().unwrap());
            Self { ctx, s: Scroller { pad: (70.0, 70.0), ..Default::default() }, heights: (0..n).map(|i| 30.0 + ((i * 7919) % 11) as f32 * 25.0).collect(), first: 100_000, time: 1.0, pages: 0, calm, mouse: egui::pos2(-50.0, 300.0) }
        }

        fn open(&mut self, to: Option<(i64, Place)>) {
            self.s.open(to);
        }

        /// One frame; returns (id, y on the screen) of what was shown.
        fn frame(&mut self, wheel: f32) -> Vec<(i64, f32)> {
            self.time += DT as f64;
            let mut events = vec![egui::Event::PointerMoved(self.mouse)];
            if wheel != 0.0 {
                events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, wheel), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Trackpad, modifiers: Default::default() });
            }
            let raw = egui::RawInput { time: Some(self.time), predicted_dt: DT, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(500.0, VIEW))), events, ..Default::default() };
            let (ctx, mut pass, mut shown, mut more) = (self.ctx.clone(), 0, vec![], false);
            let (s, heights, first, calm) = (&mut self.s, &self.heights, self.first, self.calm);
            let _ = ctx.run_ui(raw, |ui| {
                let here = ui.max_rect();
                let wheel = if ui.ctx().pointer_hover_pos().is_some_and(|p| here.contains(p)) { ui.input(|i| i.smooth_scroll_delta().y) } else { 0.0 };
                let off = s.begin_by(wheel, if pass == 0 { DT } else { 0.0 });
                pass += 1;
                if calm {
                    super::calm(ui, false);
                }
                let out = egui::ScrollArea::vertical().id_salt("list").auto_shrink([false, false]).vertical_scroll_offset(off).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut rows: Vec<Row> = vec![];
                    let mut y = 0.0;
                    for (i, h) in heights.iter().enumerate() {
                        ui.allocate_space(Vec2::new(100.0, *h));
                        rows.push((first + i as i64, y, *h));
                        y += h;
                    }
                    rows
                });
                let (view, at) = (out.inner_rect.height(), out.state.clamped_offset().y);
                if s.laid(&out.inner, out.content_size.y, view, at, wheel != 0.0 || !calm) {
                    ui.ctx().request_discard("test");
                }
                shown = out.inner.iter().filter(|r| r.1 + r.2 > off && r.1 < off + view).map(|r| (r.0, r.1 - off)).collect();
                more = !ui.ctx().will_discard() && s.wants_older();
            });
            if more && self.pages < 40 {
                self.pages += 1;
                let page: Vec<f32> = (0..60).map(|i| 40.0 + ((i * 31) % 7) as f32 * 30.0).collect();
                self.heights.splice(0..0, page);
                self.first -= 60;
            }
            shown
        }
    }

    /// Opening a chat used to set off egui's rubber band, which ran up through the whole history.
    fn opens_quietly(calm: bool) -> Result<(), String> {
        for unread in [None, Some(5), Some(30)] {
            let mut c = Live::new(80, calm);
            // three chats one after the other, and the last one clicked again
            for round in 0..4 {
                let to = unread.map(|n| (c.first + c.heights.len() as i64 - n, Place::Top));
                c.open(to);
                let goal = to.map_or(c.first + c.heights.len() as i64 - 1, |t| t.0);
                let mut at = None;
                for f in 0..200 {
                    let shown = c.frame(0.0);
                    let Some(y) = shown.iter().find(|r| r.0 == goal).map(|r| r.1) else { return Err(format!("unread {unread:?}, round {round}, frame {f}: the list ran away, {} pages loaded", c.pages)) };
                    if f > 2 && (y - *at.get_or_insert(y)).abs() > 0.6 {
                        return Err(format!("unread {unread:?}, round {round}, frame {f}: moved by {}", y - at.unwrap()));
                    }
                }
                if c.pages > 0 {
                    return Err(format!("{} pages loaded by themselves", c.pages));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_chat_stays_where_it_opens() {
        opens_quietly(true).unwrap();
        // (this is the bug as it was; if egui ever stops doing it, `calm` may go)
        println!("without calm: {:?}", opens_quietly(false));
    }

    #[test]
    fn older_messages_dont_throw_you() {
        let mut c = Live::new(80, true);
        c.open(None);
        for _ in 0..20 {
            c.frame(0.0);
        }
        c.mouse = egui::pos2(250.0, 300.0);
        let mut before = c.frame(0.0);
        let mut still = 0;
        for f in 0..1500 {
            let wheel = if f % 300 < 220 { 25.0 } else { 0.0 };
            let now = c.frame(wheel);
            let d: Vec<f32> = now.iter().filter_map(|(id, y)| before.iter().find(|b| b.0 == *id).map(|b| y - b.1)).collect();
            assert!(!d.is_empty(), "frame {f}: everything changed at once");
            for d in &d {
                assert!((-0.6..=60.0).contains(d), "frame {f}: moved by {d}");
            }
            // let go of the wheel: nothing moves by itself
            if f % 300 > 260 {
                still += 1;
                assert!(d.iter().all(|d| d.abs() < 0.6), "frame {f}: moves by itself, {d:?}");
            }
            before = now;
        }
        assert!(still > 100 && c.pages >= 2, "{} pages", c.pages);
        assert!(c.pages < 40, "ran through the whole history");
        // and back down to the newest one
        for _ in 0..3000 {
            c.frame(-60.0);
        }
        c.frame(0.0);
        assert!(c.s.at_bottom());
    }
}
