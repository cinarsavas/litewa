//! Text helpers around messages: voice notes to text (on this PC), and Claude's summaries and
//! translations (optional; see `claude.rs`).

use super::*;
use crate::claude::{self, Task};
use crate::transcribe::{self, Status};

#[derive(Clone)]
enum Text {
    Working,
    Done(String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Transcript,
    Translation,
}

impl Kind {
    fn key(self, id: &str) -> String {
        format!("{}:{id}", if self == Kind::Transcript { "transcript" } else { "translation" })
    }
}

struct Summary {
    chat: String,
    title: String,
    /// how many of the newest messages
    count: usize,
    unread: usize,
    /// which request the dialog waits for (an older answer is dropped)
    ticket: u64,
    text: Option<Text>,
}

enum Done {
    Message(Kind, String, Result<String, String>),
    Summary(u64, Result<String, String>),
}

pub(super) struct Ai {
    /// Claude features switched on
    pub on: bool,
    key: String,
    key_edit: String,
    /// language to translate into
    lang: String,
    /// language of voice notes ("auto", "tr", "en")
    voice_lang: String,
    texts: HashMap<(Kind, String), Option<Text>>,
    summary: Option<Summary>,
    ticket: u64,
    inbox: Arc<parking_lot::Mutex<Vec<Done>>>,
}

const LANGS: [&str; 10] = ["Turkish", "English", "German", "French", "Spanish", "Italian", "Russian", "Arabic", "Japanese", "Korean"];
const VOICE_LANGS: [(&str, &str); 4] = [("auto", "Detect"), ("tr", "Turkish"), ("en", "English"), ("de", "German")];

impl Ai {
    pub(super) fn load(conn: &rusqlite::Connection) -> Self {
        let kv = |k: &str| db::kv_get(conn, k);
        Self {
            on: kv("claude_on").as_deref() == Some("1"),
            key: kv("claude_key").and_then(|k| claude::unseal(&k)).unwrap_or_default(),
            key_edit: String::new(),
            lang: kv("claude_lang").unwrap_or_else(|| "Turkish".into()),
            voice_lang: kv("voice_lang").unwrap_or_else(|| "auto".into()),
            texts: HashMap::new(),
            summary: None,
            ticket: 0,
            inbox: Default::default(),
        }
    }

    /// Changes when a message gets (or loses) text of its own underneath: its height changes too.
    pub(super) fn height_key(&self, id: &str) -> u8 {
        let k = |kind| self.texts.get(&(kind, id.to_string())).is_some_and(|t| t.is_some()) as u8;
        k(Kind::Transcript) + 2 * k(Kind::Translation)
    }
}

impl App {
    /// Picks up finished work; call once per frame.
    pub(super) fn ai_tick(&mut self) {
        let done = std::mem::take(&mut *self.ai.inbox.lock());
        for d in done {
            match d {
                Done::Message(kind, id, res) => {
                    let t = match res {
                        Ok(t) => {
                            let _ = db::kv_set(&self.db, &kind.key(&id), &t);
                            Text::Done(t)
                        }
                        Err(e) => Text::Failed(e),
                    };
                    self.ai.texts.insert((kind, id), Some(t));
                }
                Done::Summary(ticket, res) => {
                    if let Some(s) = self.ai.summary.as_mut().filter(|s| s.ticket == ticket) {
                        s.text = Some(match res {
                            Ok(t) => Text::Done(t),
                            Err(e) => Text::Failed(e),
                        });
                    }
                }
            }
        }
    }

    fn text_of(&mut self, kind: Kind, id: &str) -> Option<Text> {
        let conn = &self.db;
        self.ai.texts.entry((kind, id.to_string())).or_insert_with(|| db::kv_get(conn, &kind.key(id)).map(Text::Done)).clone()
    }

    /// Where background work puts its result.
    fn deliver(&self) -> impl Fn(Done) + Send + 'static {
        let (inbox, repaint) = (self.ai.inbox.clone(), self.repaint_fn());
        move |d| {
            inbox.lock().push(d);
            repaint();
        }
    }

    // ───────────── voice notes ─────────────

    fn transcribe(&mut self, m: &MsgRow) {
        let Some(path) = m.media_path.clone() else { return };
        self.ai.texts.insert((Kind::Transcript, m.id.clone()), Some(Text::Working));
        let (id, lang, send) = (m.id.clone(), self.ai.voice_lang.clone(), self.deliver());
        std::thread::spawn(move || {
            let res = std::fs::read(&path).map_err(anyhow::Error::from).and_then(|b| voice::decode_ogg(&b)).and_then(|pcm| transcribe::run(&pcm, &lang));
            let res = match res {
                Ok(t) if t.is_empty() => Err("No words found in this voice message.".to_string()),
                Ok(t) => Ok(t),
                Err(e) => Err(format!("{e:#}")),
            };
            send(Done::Message(Kind::Transcript, id, res));
        });
    }

    /// Under a voice note: its text, or the button to get it.
    pub(super) fn transcript_ui(&mut self, ui: &mut egui::Ui, m: &MsgRow) {
        if !cfg!(windows) || m.media_path.is_none() {
            return;
        }
        let link = |ui: &mut egui::Ui, t: &str| ui.add(egui::Label::new(RichText::new(t).size(12.5).color(ACCENT())).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
        match self.text_of(Kind::Transcript, &m.id) {
            Some(Text::Done(t)) => {
                ui.scope(|ui| {
                    ui.set_max_width(320.0);
                    self.rich_text(ui, &t, 14.0);
                });
            }
            Some(Text::Working) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(13.0));
                    ui.label(RichText::new("Transcribing…").size(12.5).color(MUTED()));
                });
            }
            Some(Text::Failed(e)) => {
                ui.scope(|ui| {
                    ui.set_max_width(280.0);
                    ui.label(RichText::new(e).size(12.5).color(MUTED()));
                });
                if link(ui, "Try again") {
                    self.transcribe(m);
                }
            }
            None => match transcribe::status() {
                Status::Downloading(k) => {
                    ui.label(RichText::new(format!("Getting the transcriber… {:.0}%", k * 100.0)).size(12.5).color(MUTED()));
                }
                s => {
                    if link(ui, "Transcribe") {
                        if s == Status::Ready { self.transcribe(m) } else { self.confirm = Some(Confirm::GetTranscriber) }
                    }
                }
            },
        }
    }

    pub(super) fn settings_transcribe(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Turns voice messages into text on this PC. Nothing is sent anywhere.").size(12.5).color(MUTED()));
        ui.add_space(4.0);
        match transcribe::status() {
            Status::Ready => {
                ui.label(RichText::new("Spoken language").color(TEXT()));
                let cur = VOICE_LANGS.iter().position(|l| l.0 == self.ai.voice_lang).unwrap_or(0);
                if let Some(i) = segmented(ui, "voice_lang", &VOICE_LANGS.map(|l| l.1), cur) {
                    self.ai.voice_lang = VOICE_LANGS[i].0.into();
                    let _ = db::kv_set(&self.db, "voice_lang", VOICE_LANGS[i].0);
                }
                ui.add_space(4.0);
                if ui.small_button("Remove it (frees 200 MB)").clicked() {
                    transcribe::remove();
                }
            }
            Status::Downloading(k) => {
                ui.add(egui::ProgressBar::new(k).text(format!("{:.0}%", k * 100.0)));
            }
            s => {
                if let Status::Failed(e) = &s {
                    ui.label(RichText::new(format!("Didn't work: {e}")).size(12.5).color(DANGER()));
                }
                if ui.button("Download (200 MB)").clicked() {
                    transcribe::install(self.repaint_fn());
                }
            }
        }
    }

    // ───────────── Claude ─────────────

    pub(super) fn translate_message(&mut self, id: &str) {
        let Some(text) = self.msgs.iter().find(|m| m.id == id).map(|m| m.text.clone()) else { return };
        self.ai.texts.insert((Kind::Translation, id.to_string()), Some(Text::Working));
        let (id, send) = (id.to_string(), self.deliver());
        claude::start(self.ai.key.clone(), Task::Translate(self.ai.lang.clone()), text, move |r| send(Done::Message(Kind::Translation, id, r)));
    }

    pub(super) fn has_translation(&mut self, id: &str) -> bool {
        matches!(self.text_of(Kind::Translation, id), Some(Text::Done(_)))
    }

    pub(super) fn drop_translation(&mut self, id: &str) {
        let _ = self.db.execute("DELETE FROM kv WHERE k = ?1", [Kind::Translation.key(id)]);
        self.ai.texts.insert((Kind::Translation, id.to_string()), None);
    }

    /// Between a message and its time: the translation, if you asked for one. Draws the message
    /// text itself too, because the time goes on the last line of whichever comes last.
    pub(super) fn text_and_translation(&mut self, ui: &mut egui::Ui, id: &str, text: &str, tail: f32) {
        let Some(t) = self.text_of(Kind::Translation, id) else {
            self.rich_text_tail(ui, text, 15.0, tail);
            return;
        };
        self.rich_text(ui, text, 15.0);
        ui.add_space(2.0);
        ui.label(RichText::new(format!("{}  {}", icons::TRANSLATE, self.ai.lang)).size(11.5).color(MUTED()));
        match t {
            Text::Done(t) => self.rich_text_tail(ui, &t, 15.0, tail),
            Text::Working => self.rich_text_tail(ui, "Translating…", 14.0, tail),
            Text::Failed(e) => self.rich_text_tail(ui, &e, 13.0, tail),
        }
    }

    pub(super) fn open_summary(&mut self, chat: &str, title: &str) {
        let unread = self.unread_marker.as_ref().map(|u| u.1 as usize).unwrap_or(0);
        self.ai.summary = Some(Summary { chat: chat.into(), title: title.into(), count: if unread > 5 { unread.min(500) } else { 100 }, unread, ticket: 0, text: None });
    }

    /// The newest `n` messages as plain lines.
    fn chat_lines(&mut self, chat: &str, n: usize) -> (usize, String) {
        let msgs = db::load_messages(&self.db, chat, None, n as i64).unwrap_or_default();
        let mut out = String::new();
        let mut count = 0;
        for m in &msgs {
            let text = match m.kind.as_str() {
                "system" | "deleted" => continue,
                "voice" => match self.text_of(Kind::Transcript, &m.id) {
                    Some(Text::Done(t)) => format!("[voice message] {t}"),
                    _ => "[voice message]".into(),
                },
                "text" => self.with_mentions(&m.text),
                k => format!("[{k}] {}", m.text),
            };
            let who = if m.from_me { "You".to_string() } else { self.sender_label(m).trim_start_matches("~ ").to_string() };
            let when = Local.timestamp_opt(m.ts, 0).single().map(|d| d.format("%a %d %b %H:%M").to_string()).unwrap_or_default();
            out.push_str(&format!("[{when}] {who}: {}\n", text.replace('\n', " ")));
            count += 1;
        }
        (count, out)
    }

    pub(super) fn summary_ui(&mut self, ctx: &egui::Context) {
        let Some(mut s) = self.ai.summary.take() else { return };
        let mut open = !ctx.input(|i| i.key_pressed(Key::Escape));
        let mut go = false;
        super::features::modal(ctx, "summary", 440.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Summary").font(bold(18.0)).color(TEXT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, icons::X, 18.0, "Close", false).clicked() {
                        open = false;
                    }
                });
            });
            ui.add(egui::Label::new(RichText::new(&s.title).color(MUTED())).truncate());
            ui.add_space(8.0);
            match &s.text {
                None => {
                    let mut options = vec![(50, "Last 50".to_string()), (100, "Last 100".into()), (300, "Last 300".into())];
                    if s.unread > 5 {
                        options.insert(0, (s.unread.min(500), format!("{} unread", s.unread)));
                    }
                    let cur = options.iter().position(|o| o.0 == s.count).unwrap_or(0);
                    let labels: Vec<&str> = options.iter().map(|o| o.1.as_str()).collect();
                    if let Some(i) = segmented(ui, "summary_n", &labels, cur) {
                        s.count = options[i].0;
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new("These messages, with names and times, are sent to Anthropic to write the summary. Photos and files are not.").size(12.5).color(MUTED()));
                    ui.add_space(8.0);
                    if ui.add(egui::Button::new(RichText::new("Summarize").color(readable(Color32::WHITE, ACCENT()))).fill(ACCENT())).clicked() {
                        go = true;
                    }
                }
                Some(Text::Working) => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(18.0));
                        ui.label(RichText::new("Claude is reading the chat…").color(MUTED()));
                    });
                    ui.add_space(8.0);
                }
                Some(Text::Done(t)) => {
                    let t = t.clone();
                    self.rich_text(ui, &t, 14.5);
                    ui.add_space(10.0);
                    if ui.button("Copy").clicked() {
                        ctx.copy_text(t);
                        self.toast("Copied".into());
                    }
                }
                Some(Text::Failed(e)) => {
                    ui.label(RichText::new(e).color(DANGER()));
                    ui.add_space(8.0);
                    if ui.button("Try again").clicked() {
                        go = true;
                    }
                }
            }
        });
        if go {
            let (n, text) = self.chat_lines(&s.chat, s.count);
            if n == 0 {
                s.text = Some(Text::Failed("There's nothing to summarize here yet.".into()));
            } else {
                self.ai.ticket += 1;
                s.ticket = self.ai.ticket;
                s.text = Some(Text::Working);
                let (ticket, send) = (s.ticket, self.deliver());
                claude::start(self.ai.key.clone(), Task::Summarize, text, move |r| send(Done::Summary(ticket, r)));
            }
        }
        if open {
            self.ai.summary = Some(s);
        }
    }

    pub(super) fn settings_claude(&mut self, ui: &mut egui::Ui) {
        if switch(ui, &mut self.ai.on, "Summaries and translation with Claude") {
            let _ = db::kv_set(&self.db, "claude_on", if self.ai.on { "1" } else { "0" });
        }
        ui.label(RichText::new("When you press Summarize or Translate, those messages are sent to Anthropic, which may keep them for up to 30 days. Nothing is sent otherwise. Usage is billed to your Anthropic account.").size(12.5).color(MUTED()));
        if !self.ai.on {
            return;
        }
        ui.add_space(8.0);
        ui.label(RichText::new("API key").color(TEXT()));
        if self.ai.key.is_empty() {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.ai.key_edit).password(true).hint_text("sk-ant-…").desired_width(ui.available_width() - 70.0));
                if ui.button("Save").clicked() && !self.ai.key_edit.trim().is_empty() {
                    let key = std::mem::take(&mut self.ai.key_edit).trim().to_string();
                    match claude::seal(&key) {
                        Some(sealed) => {
                            let _ = db::kv_set(&self.db, "claude_key", &sealed);
                            self.toast("Key saved, encrypted for your Windows account".into());
                        }
                        None => self.toast("The key is kept until you close LiteWA".into()),
                    }
                    self.ai.key = key;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Create one at").size(12.5).color(MUTED()));
                if ui.link(RichText::new("platform.claude.com").size(12.5)).clicked() {
                    let _ = open::that_detached("https://platform.claude.com/settings/keys");
                }
                ui.label(RichText::new("or leave this empty if you've signed in with \"ant auth login\" on this PC.").size(12.5).color(MUTED()));
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Saved").color(MUTED()));
                if ui.small_button("Remove").clicked() {
                    self.ai.key.clear();
                    let _ = self.db.execute("DELETE FROM kv WHERE k = 'claude_key'", []);
                }
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Translate into").color(TEXT()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                egui::ComboBox::from_id_salt("claude_lang").width(150.0).selected_text(self.ai.lang.clone()).show_ui(ui, |ui| {
                    for l in LANGS {
                        if ui.selectable_label(self.ai.lang == l, l).clicked() {
                            self.ai.lang = l.into();
                            let _ = db::kv_set(&self.db, "claude_lang", l);
                        }
                    }
                });
            });
        });
    }
}
