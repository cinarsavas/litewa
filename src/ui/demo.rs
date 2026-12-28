//! Scripted input for trying out the UI on a made-up copy (`--features demo`, never in releases):
//! LITEWA_SCREENSHOT=<data folder> LITEWA_SCRIPT="click 100 200; wait 500; shot name" litewa
//! Screenshots land in the data folder; copied text and timings go to stderr.

use super::*;
use std::time::Instant;

struct Run {
    steps: std::collections::VecDeque<String>,
    next: Instant,
    pos: egui::Pos2,
}

static RUN: parking_lot::Mutex<Option<Run>> = parking_lot::Mutex::new(None);

pub(super) fn drive(ctx: &egui::Context, raw: &mut egui::RawInput) {
    let mut g = RUN.lock();
    let r = g.get_or_insert_with(|| Run {
        steps: std::env::var("LITEWA_SCRIPT").unwrap_or_default().split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        next: Instant::now() + Duration::from_millis(1500),
        pos: egui::Pos2::ZERO,
    });
    raw.events.clear();
    raw.focused = true;
    ctx.request_repaint();
    if Instant::now() < r.next {
        return;
    }
    let Some(step) = r.steps.pop_front() else { return };
    r.next = Instant::now() + Duration::from_millis(40);
    let a: Vec<&str> = step.split_whitespace().collect();
    let n = |i: usize| a.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
    if matches!(a[0], "move" | "click" | "rclick" | "down" | "up") {
        r.pos = egui::pos2(n(1), n(2));
        raw.events.push(egui::Event::PointerMoved(r.pos));
    }
    use egui::PointerButton::{Primary, Secondary};
    match a[0] {
        "move" => {}
        "wait" => r.next = Instant::now() + Duration::from_millis(n(1) as u64),
        "click" => {
            r.steps.push_front(format!("release {} {}", r.pos.x, r.pos.y));
            r.steps.push_front(format!("press {} {}", r.pos.x, r.pos.y));
        }
        "rclick" => {
            r.steps.push_front(format!("rrelease {} {}", r.pos.x, r.pos.y));
            r.steps.push_front(format!("rpress {} {}", r.pos.x, r.pos.y));
        }
        "press" | "down" => raw.events.push(button(r.pos, Primary, true)),
        "release" | "up" => raw.events.push(button(r.pos, Primary, false)),
        "rpress" => raw.events.push(button(r.pos, Secondary, true)),
        "rrelease" => raw.events.push(button(r.pos, Secondary, false)),
        "wheel" => raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, n(1)), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }),
        "text" => raw.events.push(egui::Event::Text(step[5..].to_string())),
        "copy" => raw.events.push(egui::Event::Copy),
        "esc" => {
            for pressed in [true, false] {
                raw.events.push(egui::Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() });
            }
        }
        "size" => ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(n(1), n(2)))),
        "shot" => {
            let path = crate::DATA_DIR.get().cloned().unwrap_or_default().join(format!("{}.png", a[1]));
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image: Arc<egui::ColorImage>| {
                let px: Vec<u8> = image.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect();
                let _ = image::save_buffer(path, &px, image.size[0] as u32, image.size[1] as u32, image::ColorType::Rgba8);
            })));
            r.next = Instant::now() + Duration::from_millis(5);
        }
        "slow" => motion::SLOW.store(n(1) as u32, Ordering::Relaxed),
        "attach" => ATTACH.lock().extend(step[7..].split_whitespace().map(PathBuf::from)),
        "key" => {
            if let Some(k) = Key::from_name(a[1]) {
                let modifiers = egui::Modifiers { ctrl: a.contains(&"ctrl"), command: a.contains(&"ctrl"), shift: a.contains(&"shift"), ..Default::default() };
                for pressed in [true, false] {
                    raw.events.push(egui::Event::Key { key: k, physical_key: None, pressed, repeat: false, modifiers });
                }
            }
        }
        "fake" => *FAKE.lock() = Some(step[5..].to_string()),
        // "spin 1500 -1": a wheel notch every 60 ms for 1500 ms
        "spin" => {
            let left = n(1) - 60.0;
            if left > 0.0 {
                r.steps.push_front(format!("spin {left} {}", n(2)));
            }
            r.steps.push_front(format!("wheel {}", n(2)));
            r.next = Instant::now() + Duration::from_millis(20);
        }
        "stats" => {
            let mut t = std::mem::take(&mut *TIMES.lock());
            let name = step.get(6..).unwrap_or("");
            if t.len() > 5 {
                let mut dt: Vec<f32> = t.iter().map(|x| x.0).collect();
                let late = dt.iter().filter(|d| **d > motion::period() * 1500.0).count();
                let secs: f32 = dt.iter().sum::<f32>() / 1000.0;
                dt.sort_by(f32::total_cmp);
                t.sort_by(|a, b| a.1.total_cmp(&b.1));
                let at = |v: f32| (v * (t.len() - 1) as f32) as usize;
                eprintln!("{name:>14}: {:.0} fps, {} frames, {late} late, gap p99 {:.1} max {:.1} ms | work p50 {:.1} p99 {:.1} max {:.1} ms", t.len() as f32 / secs, t.len(), dt[at(0.99)], dt[dt.len() - 1], t[at(0.5)].1, t[at(0.99)].1, t[t.len() - 1].1);
            }
        }
        "quit" => std::process::exit(0),
        other => eprintln!("demo: unknown step {other}"),
    }
}

/// (time since the frame before, time this one took to make) in ms
pub(super) static TIMES: parking_lot::Mutex<Vec<(f32, f32)>> = parking_lot::Mutex::new(Vec::new());

pub(super) fn time_frame(work: Option<f32>) {
    static LAST: parking_lot::Mutex<Option<Instant>> = parking_lot::Mutex::new(None);
    let last = LAST.lock().replace(Instant::now());
    if let Some(l) = last {
        TIMES.lock().push((l.elapsed().as_secs_f32() * 1000.0, work.unwrap_or(0.0) * 1000.0));
    }
}

static ATTACH: parking_lot::Mutex<Vec<PathBuf>> = parking_lot::Mutex::new(vec![]);
static FAKE: parking_lot::Mutex<Option<String>> = parking_lot::Mutex::new(None);

impl App {
    /// "fake group 5 share" / "fake group 3" / "fake video" / "fake voice" / "fake ring" / "fake end"
    pub(super) fn demo_tick(&mut self) {
        self.attachments.append(&mut ATTACH.lock());
        if self.demo_reload.as_ref().is_some_and(|t| t.secs() > 0.15) {
            self.demo_reload = None;
            self.reload_msgs();
        }
        let Some(what) = FAKE.lock().take() else { return };
        let a: Vec<&str> = what.split_whitespace().collect();
        let pic = |w: usize, h: usize, c: [u8; 3]| crate::video::Rgba {
            w,
            h,
            px: (0..w * h).flat_map(|i| { let k = 0.5 + 0.5 * (i / w) as f32 / h as f32; [(c[0] as f32 * k) as u8, (c[1] as f32 * k) as u8, (c[2] as f32 * k) as u8, 255] }).collect(),
            seq: 0,
        };
        if a[0] == "anim" {
            self.send_anim = a[1].parse().unwrap_or(7);
            return;
        }
        if a[0] == "sendmedia" {
            // the draft goes out; its picture turns up in the chat a moment later
            let chat = self.open.clone().unwrap_or_default();
            self.media_send(&chat);
            let _ = self.db.execute("INSERT INTO messages(chat,id,sender,sender_raw,sender_name,from_me,ts,kind,text,status,media_path) VALUES(?1,?2,?1,?1,'',1,?3,'image','look',2,?4)", rusqlite::params![chat, format!("demo{}", motion::now()), now(), a[1]]);
            self.demo_reload = Some(Moment::now());
            return;
        }
        if matches!(a[0], "msg" | "mine" | "typing" | "toast") {
            // a message arrives / is sent, someone types, a notice pops up
            let chat = self.open.clone().unwrap_or_default();
            let text = what.split_once(' ').map(|x| x.1).unwrap_or("").to_string();
            match a[0] {
                "typing" => {
                    self.typing.insert(chat, (Moment::now(), "typing…".into(), None, false));
                }
                "toast" => self.toast(text),
                _ => {
                    let me = a[0] == "mine";
                    self.typing.remove(&chat);
                    let id = format!("demo{}", motion::now());
                    let _ = self.db.execute("INSERT INTO messages(chat,id,sender,sender_raw,sender_name,from_me,ts,kind,text,status) VALUES(?1,?2,?1,?1,'',?3,?4,'text',?5,2)", rusqlite::params![chat, id, me, now(), text]);
                    if me {
                        let at = egui::pos2(self.composer_at.x, self.composer_at.y);
                        self.launch(fx::From::Text { text: self.db.query_row("SELECT text FROM messages WHERE id = ?1", [&id], |r| r.get(0)).unwrap_or_default(), at, wrap: 900.0 }, None);
                        self.scroll_bottom = true;
                    }
                    self.reload_msgs();
                }
            }
            return;
        }
        self.shared.video.clear();
        self.call_people.clear();
        let (chat, name, since) = ("905550000000@s.whatsapp.net".to_string(), "Aylin".to_string(), now() - 75);
        self.call = match a[0] {
            "end" => CallUi::Idle,
            "ring" => CallUi::Incoming { chat: "905550000001@g.us".into(), name: "Study group · Deniz".into(), video: true },
            "voice" => CallUi::Active { chat, name, since, video: false },
            "aside" => {
                self.call_aside = !self.call_aside;
                self.shared.video.remote.lock().insert(String::new(), pic(640, 360, [90, 120, 160]));
                self.call.clone()
            }
            "video" => {
                self.shared.video.remote.lock().insert(String::new(), pic(640, 360, [90, 120, 160]));
                *self.shared.video.local.lock() = Some(pic(640, 360, [150, 100, 90]));
                CallUi::Active { chat, name, since, video: true }
            }
            _ => {
                let n: usize = a.get(1).and_then(|v| v.parse().ok()).unwrap_or(3);
                for i in 0..n {
                    let key = format!("k{i}");
                    if i % 2 == 0 {
                        self.shared.video.remote.lock().insert(key.clone(), if i == 0 && a.contains(&"share") { pic(1280, 720, [235, 235, 240]) } else { pic(360, 640, [60 + 30 * i as u8, 130, 110]) });
                    }
                    self.call_people.push(crate::backend::CallPerson { jid: format!("{i}@s.whatsapp.net"), video_key: key, name: ["Deniz", "Mert", "A person with a very long name indeed", "Selin", "Kaan", "Ece"][i % 6].into(), joined: i + 1 < n || n < 3, sharing: i == 0 && a.contains(&"share"), hand: i == 1 });
                }
                *self.shared.video.local.lock() = Some(pic(640, 360, [150, 100, 90]));
                CallUi::Active { chat: "905550000001@g.us".into(), name: "Study group".into(), since, video: true }
            }
        };
        self.camera_on = matches!(&self.call, CallUi::Active { video: true, .. });
    }
}
