//! Protocol side: runs whatsapp-rust on its own tokio runtime, writes everything into the
//! local cache and pokes the UI. The UI never touches the network.

use crate::db::{self, NewMsg};
use anyhow::{Context as _, Result, anyhow};
use parking_lot::Mutex;
use rusqlite::Connection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::mpsc as tmpsc;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore_binary::jid::JidExt as _;
use whatsapp_rust::buffa::Message as _;
use whatsapp_rust::wacore::download::MediaType;
use whatsapp_rust::wacore::types::presence::{ChatPresence, ReceiptType};
use whatsapp_rust::wacore::types::call::{CallAction, IncomingCall};
use whatsapp_rust::voip::CallHandle;
use crate::{audio, player, video, voice};
#[path = "extras.rs"]
mod extras;
pub use extras::GroupEdit;
use whatsapp_rust::voip::{CallEvent, VideoUpgradeToken};

// ───────────── UI <-> backend messages ─────────────

#[derive(Debug)]
pub enum UiEvent {
    /// contacts / lid map changed: names shown should be looked up again
    NamesChanged,
    /// full-size profile picture fetched (None: they have none / it's private)
    FullAvatar { jid: String, path: Option<String> },
    Qr(String),
    PairCode(String),
    Status(String),
    Connected,
    Disconnected,
    LoggedOut,
    /// Chat list changed (new message, rename, unread...)
    ChatsChanged,
    /// Messages in this chat changed
    ChatChanged(String),
    MediaReady { chat: String, id: String },
    DownloadFailed { id: String, error: String },
    /// `who`: the sender's jid in groups
    Typing { chat: String, typing: bool, who: Option<String>, audio: bool },
    Call(CallUi),
    /// who is in the group call (without us)
    CallPeople(Vec<CallPerson>),
    /// our own picture: camera on, screen shared
    CallVideo { camera: bool, screen: bool },
    AvatarReady { jid: String, path: Option<String> },
    AvatarChanged(String),
    VideoUpgradeRequest,
    StickersChanged,
    CallsChanged,
    StatusesChanged,
    StatusMediaReady(String),
    Me { jid: String, name: String },
    MyAbout(String),
    /// a sticker couldn't be fetched (for now); the picker shows a retry tile
    StickerFailed(String),
    StickerSound { id: String, path: Option<PathBuf> },
    GroupInfo { jid: String, description: Option<String>, members: Vec<Member> },
    About { jid: String, about: Option<String> },
    Presence { jid: String, online: bool, last_seen: Option<i64> },
    Error(String),
    Toast(String),
    Blocked(Vec<String>),
    OpenChat(String),
    InviteLink(String),
    /// (category, value) pairs, e.g. ("Last", "Contacts")
    Privacy(Vec<(String, String)>),
    AvatarExpired(String),
    LinkPreview { url: String, title: String, descr: String, thumb: Option<Vec<u8>> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallPerson {
    pub jid: String,
    /// as in `video::Frames::remote`
    pub video_key: String,
    pub name: String,
    pub joined: bool,
    pub sharing: bool,
    pub hand: bool,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub jid: String,
    pub name: String,
    pub admin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChatAct {
    Pin(bool),
    Archive(bool),
    /// None = unmute, Some(0) = forever, Some(secs) = for that long
    Mute(Option<i64>),
    MarkRead(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallUi {
    Idle,
    Incoming { chat: String, name: String, video: bool },
    Outgoing { chat: String, name: String, video: bool },
    Active { chat: String, name: String, since: i64, video: bool },
}

#[derive(Debug)]
pub enum Cmd {
    SendText { chat: String, text: String, reply_to: Option<String>, mentions: Vec<String>, preview: Option<LinkPreviewData> },
    React { chat: String, id: String, emoji: String },
    Edit { chat: String, id: String, text: String },
    DeleteForEveryone { chat: String, id: String },
    DeleteForMe { chat: String, id: String },
    Forward { from_chat: String, id: String, to: Vec<String> },
    Star { chat: String, id: String, on: bool },
    ChatAction { chat: String, action: ChatAct },
    Typing { chat: String, state: u8 },
    Subscribe(String),
    SetOnline(bool),
    SendFile { chat: String, path: PathBuf, caption: String, view_once: bool, reply_to: Option<String>, mentions: Vec<String> },
    /// fetch the sound of a sticker in a chat, to play it
    StickerSound { chat: String, id: String },
    SendDocument { chat: String, path: PathBuf },
    SendContact { chat: String, contact: String },
    SendPoll { chat: String, question: String, options: Vec<String>, multi: bool },
    SendEvent { chat: String, name: String, description: String, start: i64 },
    SendNewSticker { chat: Option<String>, path: PathBuf, sound: Option<PathBuf> },
    RefreshAvatar(String),
    OpenedChat(String),
    Download { chat: String, id: String, manual: bool },
    PairWithPhone(String),
    Logout,
    StartCall { chat: String, video: bool },
    AcceptCall { video: bool },
    DeclineCall,
    Hangup,
    SetMuted(bool),
    SetCamera(bool),
    /// share a screen or window (None: stop)
    ShareScreen(Option<video::ScreenSource>),
    AcceptVideoUpgrade,
    FetchAvatar(String),
    /// full-size profile picture, for the viewer
    FullAvatar(String),
    SendSticker { chat: String, sha: String },
    DownloadSticker(String),
    StickerFavorite { sha: String, on: bool },
    /// fetch the favourite stickers from the phone again (picker → Stickers → sync button)
    ResyncFavorites,
    StickerRemove(String),
    SaveSticker { chat: String, id: String },
    SendVoice { chat: String, note: voice::VoiceNote },
    FetchGroupInfo(String),
    FetchAbout(String),
    SetPushName(String),
    SetAbout(String),
    DownloadStatus(String),
    PostTextStatus(String),
    LoadChannel(String),
    MarkCallsSeen,
    VotePoll { chat: String, id: String, options: Vec<String> },
    TallyPoll { chat: String, id: String },
    PinMessage { chat: String, id: String, on: bool, days: u32 },
    SetTimer { chat: String, secs: u32 },
    Block { jid: String, on: bool },
    SetMyPhoto(Option<PathBuf>),
    CreateGroup { name: String, members: Vec<String>, photo: Option<PathBuf> },
    EditGroup { jid: String, edit: GroupEdit },
    FetchPrivacy,
    SetPrivacy { category: String, value: String },
    ImportPack(PathBuf),
    RemovePack(i64),
    FetchPreview(String),
}

pub fn human_secs_pub(s: u32) -> String {
    extras::human_secs(s)
}

/// Link preview attached to an outgoing text message.
#[derive(Debug, Clone)]
pub struct LinkPreviewData {
    pub url: String,
    pub title: String,
    pub descr: String,
    pub thumb: Option<Vec<u8>>,
}

struct VideoIo {
    /// camera or screen; both write into `feed`
    source: Option<video::Guard>,
    screen: bool,
    feed: video::Feed,
    _decoder: video::Guard,
}

struct ActiveCall {
    handle: CallHandle,
    _audio: audio::AudioIo,
    video: Option<VideoIo>,
    chat: String,
    name: String,
    incoming: bool,
    started: i64,
    connected: bool,
    group: bool,
    /// the camera was on before the screen was shared: it comes back afterwards
    camera_before: bool,
    upgrade: Option<VideoUpgradeToken>,
}

#[derive(Default)]
struct Calls {
    ringing: Option<(IncomingCall, String, String, bool)>, // offer, chat, name, video
    active: Option<ActiveCall>,
}

/// State the UI shares with the backend (for notification decisions).
#[derive(Default)]
pub struct Shared {
    pub open_chat: Mutex<Option<String>>,
    pub focused: AtomicBool,
    pub repaint: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    pub video: Arc<video::Frames>,
    pub settings: Mutex<Settings>,
}

#[derive(Clone)]
pub struct Settings {
    pub notifications: bool,
    pub previews: bool,
    pub sound: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { notifications: true, previews: true, sound: true }
    }
}

struct Ctx {
    db: Mutex<Connection>,
    ui: Mutex<mpsc::Sender<UiEvent>>,
    shared: Arc<Shared>,
    media_dir: PathBuf,
    last_notify: Mutex<HashMap<String, Instant>>,
    pending_seq: AtomicU64,
    group_fetches: Mutex<std::collections::HashSet<String>>,
    /// chats whose read receipts couldn't be sent (offline): sent on the next connection
    unsent_reads: Mutex<std::collections::HashSet<String>>,
    calls: Mutex<Calls>,
    avatar_sem: tokio::sync::Semaphore,
    relink: tokio::sync::Notify,
}

impl Ctx {
    fn repaint_fn(&self) -> Arc<dyn Fn() + Send + Sync> {
        let shared = self.shared.clone();
        Arc::new(move || {
            if let Some(f) = shared.repaint.lock().as_ref() {
                f();
            }
        })
    }

    fn send(&self, ev: UiEvent) {
        let _ = self.ui.lock().send(ev);
        if let Some(f) = self.shared.repaint.lock().as_ref() {
            f();
        }
    }
}

pub fn start(data_dir: PathBuf, shared: Arc<Shared>, ui_tx: mpsc::Sender<UiEvent>) -> tmpsc::UnboundedSender<Cmd> {
    let (cmd_tx, cmd_rx) = tmpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("wa-backend".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let ui_err = ui_tx.clone();
                if let Err(e) = run(data_dir, shared, ui_tx, cmd_rx).await {
                    log::error!("backend crashed: {e:#}");
                    let _ = ui_err.send(UiEvent::Error(format!("{e:#}")));
                }
            });
        })
        .expect("spawn backend thread");
    cmd_tx
}

async fn run(
    data_dir: PathBuf,
    shared: Arc<Shared>,
    ui_tx: mpsc::Sender<UiEvent>,
    mut cmd_rx: tmpsc::UnboundedReceiver<Cmd>,
) -> Result<()> {
    let media_dir = data_dir.join("media");
    std::fs::create_dir_all(&media_dir)?;
    let ctx = Arc::new(Ctx {
        db: Mutex::new(db::open(&data_dir.join("cache.db"))?),
        ui: Mutex::new(ui_tx),
        shared,
        media_dir,
        last_notify: Mutex::new(HashMap::new()),
        pending_seq: AtomicU64::new(0),
        group_fetches: Mutex::new(Default::default()),
        unsent_reads: Mutex::new(Default::default()),
        calls: Mutex::new(Calls::default()),
        avatar_sem: tokio::sync::Semaphore::new(3),
        relink: tokio::sync::Notify::new(),
    });
    std::fs::create_dir_all(data_dir.join("media").join("avatars"))?;
    extras::spawn_expiry(ctx.clone());
    // favourite stickers starred on the phone (or another linked device) arrive here
    {
        let c = ctx.clone();
        let c2 = ctx.clone();
        let _ = wacore::appstate_sync::STALE_SNAPSHOT_HOOK.set(Box::new(move |_collection, muts| {
            let mut n = 0;
            for m in muts {
                if m.index.first().map(String::as_str) == Some("favoriteSticker") {
                    n += 1;
                    FAV_SEEN.fetch_add(1, Ordering::Relaxed);
                    let set = m.operation == wa::syncd_mutation::SyncdOperation::Set;
                    on_favorite_sticker(&c2, &m.index, set, m.action_value.as_ref());
                }
            }
            if n > 0 {
                log::info!("{n} favourite stickers read from an older snapshot");
            }
        }));
        let _ = whatsapp_rust::APP_STATE_HOOK.set(Box::new(move |index, set, value| {
            // old-style recent emoji sync, if a phone still sends it
            if index.first().map(String::as_str) == Some("recentEmojiWeights")
                && let Some(w) = value.and_then(|v| v.recent_emoji_weights_action.as_option())
            {
                let mut ws: Vec<(String, f32)> = w.weights.iter().filter_map(|x| Some((x.emoji.clone()?, x.weight.unwrap_or(0.0)))).collect();
                ws.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                let list: Vec<String> = ws.into_iter().map(|x| x.0).collect();
                let _ = db::kv_set(&c.db.lock(), "wa_recent_emoji", &list.join("\u{1f}"));
                log::info!("recent emoji from the phone: {}", list.len());
            }
            if index.first().map(String::as_str) == Some("favoriteSticker") {
                FAV_SEEN.fetch_add(1, Ordering::Relaxed);
                log::info!("app state: favoriteSticker {} {}", if set { "set" } else { "remove" }, index.get(1).map(String::as_str).unwrap_or("?"));
                on_favorite_sticker(&c, index, set, value);
            }
        }));
    }

    // Session file name lives in the cache DB so a logout can switch to a fresh file even if
    // Windows still holds a lock on the old one.
    let mut session_name = db::kv_get(&ctx.db.lock(), "session_file").unwrap_or_else(|| "session.db".into());
    loop {
        let session_path = data_dir.join(&session_name);
        let store = SqliteStore::new(session_path.to_string_lossy().as_ref())
            .await
            .map_err(|e| anyhow!("session store: {e}"))?;

        let hctx = ctx.clone();
        let bot = Bot::builder()
            .with_backend(store)
            .on_event(move |event, client| {
                let ctx = hctx.clone();
                async move {
                    if let Err(e) = on_event(&ctx, &event, &client).await {
                        log::warn!("event handling failed: {e:#}");
                    }
                }
            })
            .build()
            .await
            .map_err(|e| anyhow!("building client: {e}"))?;

        let handle = bot.spawn();
        let client = handle.client();
        ctx.send(UiEvent::Status("Connecting…".into()));

        // Run until the channel closes (app exit) or the session is logged out.
        let relink = loop {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    let Some(cmd) = cmd else { break false };
                    let ctx = ctx.clone();
                    let client = client.clone();
                    tokio::spawn(async move {
                        if let Err(e) = on_cmd(&ctx, &client, cmd).await {
                            log::warn!("command failed: {e:#}");
                            ctx.send(UiEvent::Error(format!("{e:#}")));
                        }
                    });
                }
                _ = ctx.relink.notified() => break true,
            }
        };
        handle.shutdown().await;
        drop(client);
        if !relink {
            return Ok(());
        }
        // Logged out: throw the dead session away and start a fresh one, which shows a new QR code.
        log::info!("session logged out; starting a new one");
        let old = data_dir.join(&session_name);
        session_name = format!("session-{}.db", now());
        db::kv_set(&ctx.db.lock(), "session_file", &session_name)?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", old.display()));
        }
        ctx.send(UiEvent::Status("Logged out. Getting a new QR code…".into()));
    }
}

// ───────────── helpers ─────────────

/// Collapse device suffixes and LID addresses so one person == one chat.
async fn norm(client: &Client, jid: &Jid) -> Jid {
    let j = jid.to_non_ad();
    if j.is_lid()
        && let Ok(Some(e)) = client.get_lid_pn_entry(&j).await
    {
        return Jid::pn(&*e.phone_number);
    }
    j
}

/// How far WhatsApp's clock is ahead of this computer's (seconds). A PC whose clock is off (a
/// dual-boot, or anything that changes the Windows time) used to stamp your own messages with
/// the wrong time, so they sorted in the wrong place.
static CLOCK_SKEW: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
/// (wall clock − monotonic clock) when CLOCK_SKEW was last set: if the PC clock is changed in
/// between, now() notices at once instead of waiting for the next measurement.
static SKEW_BASE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);

fn wall_minus_mono() -> i64 {
    static START: std::sync::OnceLock<(std::time::Instant, i64)> = std::sync::OnceLock::new();
    let (i0, w0) = *START.get_or_init(|| (std::time::Instant::now(), chrono::Utc::now().timestamp()));
    let mono = w0 + i0.elapsed().as_secs() as i64;
    chrono::Utc::now().timestamp() - mono
}

/// The library measures the server's clock at login and on every keepalive ping (about every
/// 20 seconds), against the PC clock at that moment: copy it.
fn set_skew(offset_s: i64) {
    use std::sync::atomic::Ordering::Relaxed;
    // a few seconds is network delay / normal drift
    let skew = if offset_s.abs() >= 5 { offset_s } else { 0 };
    SKEW_BASE.store(wall_minus_mono(), Relaxed);
    if CLOCK_SKEW.swap(skew, Relaxed) != skew {
        log::info!("PC clock is {}s off WhatsApp's: using WhatsApp's time", -skew);
    }
}

fn clock_moved() -> bool {
    let base = SKEW_BASE.load(std::sync::atomic::Ordering::Relaxed);
    base != i64::MIN && (wall_minus_mono() - base).abs() >= 5
}

/// Now, by WhatsApp's clock.
pub fn now() -> i64 {
    use std::sync::atomic::Ordering::Relaxed;
    let wall = chrono::Utc::now().timestamp();
    let mut skew = CLOCK_SKEW.load(Relaxed);
    let base = SKEW_BASE.load(Relaxed);
    if base != i64::MIN {
        // the PC clock was moved since the last measurement: undo the move
        let jump = wall_minus_mono() - base;
        if jump.abs() >= 5 {
            skew -= jump;
        }
    }
    wall + skew
}

/// Once per run, when the clock turns out to be off: your own recent messages that were stamped
/// by the wrong clock (they sit earlier than messages stored before them) get the correction.
fn repair_skewed_rows(ctx: &Arc<Ctx>) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static DONE: AtomicBool = AtomicBool::new(false);
    let skew = CLOCK_SKEW.load(Relaxed);
    if skew == 0 || DONE.swap(true, Relaxed) {
        return;
    }
    let n = ctx.db.lock().execute(
        "UPDATE messages SET ts = ts + ?1
         WHERE from_me = 1 AND id LIKE '3EB0%' AND ts > ?2 AND ts + ?1 <= ?3
           AND EXISTS (SELECT 1 FROM messages o WHERE o.chat = messages.chat AND o.rowid < messages.rowid AND o.ts > messages.ts + 60)",
        rusqlite::params![skew, now() - 3 * 86400, now() + 60],
    );
    log::info!("clock skew {skew}s: fixed {n:?} of your messages");
    if n.is_ok_and(|n| n > 0) {
        ctx.send(UiEvent::ChatsChanged);
    }
}


/// What we keep from a message: kind, display text, thumbnail, and whether the raw proto
/// must be stored so the media can be downloaded later.
struct Extracted {
    kind: &'static str,
    text: String,
    thumb: Option<Vec<u8>>,
    keep_proto: bool,
}

enum Parsed {
    Show(Extracted),
    Edit { id: String, text: String },
    Revoke { id: String },
    React { id: String, emoji: String },
    Ignore,
}

/// Reply/forward metadata of a message.
struct Quote {
    id: String,
    participant: String,
    text: String,
    forwarded: bool,
}

fn context_info(m: &wa::Message) -> Option<&wa::ContextInfo> {
    m.extended_text_message.as_option().and_then(|x| x.context_info.as_option())
        .or_else(|| m.image_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.video_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.audio_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.document_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.sticker_message.as_option().and_then(|x| x.context_info.as_option()))
}

fn quote_of(msg: &wa::Message) -> Option<Quote> {
    let ci = context_info(msg.get_base_message())?;
    let forwarded = ci.is_forwarded == Some(true);
    let id = ci.stanza_id.clone().unwrap_or_default();
    if id.is_empty() && !forwarded {
        return None;
    }
    let text = match ci.quoted_message.as_option() {
        Some(q) => match parse_message(q) {
            Parsed::Show(ex) => preview(ex.kind, &ex.text),
            _ => String::new(),
        },
        None => String::new(),
    };
    Some(Quote { id, participant: ci.participant.clone().unwrap_or_default(), text, forwarded })
}

fn parse_message(msg: &wa::Message) -> Parsed {
    let m = msg.get_base_message();

    if let Some(r) = m.reaction_message.as_option() {
        let id = r.key.as_option().and_then(|k| k.id.clone()).unwrap_or_default();
        return Parsed::React { id, emoji: r.text.clone().unwrap_or_default() };
    }
    if let Some(p) = m.protocol_message.as_option() {
        use wa::message::protocol_message::Type;
        let target = p.key.as_option().and_then(|k| k.id.clone()).unwrap_or_default();
        return match p.r#type {
            Some(Type::Revoke) => Parsed::Revoke { id: target },
            Some(Type::MessageEdit) => {
                let text = p
                    .edited_message
                    .as_option()
                    .and_then(|e| e.text_content().map(str::to_string))
                    .unwrap_or_default();
                Parsed::Edit { id: target, text }
            }
            _ => Parsed::Ignore,
        };
    }

    let ex = |kind, text: Option<&str>, thumb: Option<&Vec<u8>>, keep| {
        Parsed::Show(Extracted { kind, text: text.unwrap_or_default().to_string(), thumb: thumb.cloned(), keep_proto: keep })
    };

    if let Some(t) = m.text_content() {
        return ex("text", Some(t), None, false);
    }
    let once = msg.is_view_once();
    if let Some(i) = m.image_message.as_option() {
        return ex(if once { "vo_image" } else { "image" }, i.caption.as_deref(), i.jpeg_thumbnail.as_ref(), true);
    }
    if let Some(v) = m.video_message.as_option() {
        return ex(if once { "vo_video" } else { "video" }, v.caption.as_deref(), v.jpeg_thumbnail.as_ref(), true);
    }
    if let Some(s) = m.sticker_message.as_option() {
        let sound = s.audio_message.as_option().map(|a| {
            let secs = a.seconds.unwrap_or(0);
            format!(" {SOUND_MARK} {}:{:02}", secs / 60, secs % 60)
        });
        return ex("sticker", sound.as_deref(), s.png_thumbnail.as_ref(), true);
    }
    if let Some(a) = m.audio_message.as_option() {
        let kind = if a.ptt == Some(true) { "voice" } else { "audio" };
        let secs = a.seconds.unwrap_or(0);
        return ex(kind, Some(&format!("{}:{:02}", secs / 60, secs % 60)), None, true);
    }
    if let Some(d) = m.document_message.as_option() {
        let name = d.file_name.clone().or_else(|| d.title.clone()).unwrap_or_else(|| "document".into());
        let text = match d.caption.as_deref() {
            Some(c) if !c.is_empty() => format!("{name}\n{c}"),
            _ => name,
        };
        return ex("document", Some(&text), d.jpeg_thumbnail.as_ref(), true);
    }
    if let Some(l) = m.location_message.as_option() {
        let t = format!(
            "📍 {}\nhttps://maps.google.com/?q={},{}",
            l.name.clone().unwrap_or_default(),
            l.degrees_latitude.unwrap_or_default(),
            l.degrees_longitude.unwrap_or_default()
        );
        return ex("text", Some(&t), None, false);
    }
    if let Some(c) = m.contact_message.as_option() {
        return ex("text", Some(&format!("👤 {}", c.display_name.clone().unwrap_or_default())), None, false);
    }
    if let Some(p) = m.poll_creation_message.as_option().or(m.poll_creation_message_v3.as_option()) {
        // shown as a real poll (options + votes); the text is the fallback / search text
        let opts: Vec<String> = p.options.iter().filter_map(|o| o.option_name.clone()).collect();
        let t = format!("{}\n{}", p.name.clone().unwrap_or_default(), opts.join("\n"));
        return ex("poll", Some(&t), None, false);
    }
    if let Some(e) = m.event_message.as_option() {
        let when = e.start_time.and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string()).unwrap_or_default();
        let t = format!("📅 {}\n{when}{}", e.name.clone().unwrap_or_default(), e.description.as_deref().map(|d| format!("\n{d}")).unwrap_or_default());
        return ex("text", Some(&t), None, false);
    }
    Parsed::Ignore
}

/// In the text of a sticker message: it has a sound.
pub const SOUND_MARK: char = '🔊';

fn preview(kind: &str, text: &str) -> String {
    let icon = match kind {
        "vo_image" | "vo_video" => return "View once media".into(),
        "poll" => "📊 ",
        "system" => "",
        "image" => "📷 ",
        "video" => "🎥 ",
        "sticker" => "Sticker",
        "voice" => "🎤 ",
        "audio" => "🎵 ",
        "document" => "📄 ",
        "deleted" => "🚫 ",
        _ => "",
    };
    let first = text.lines().next().unwrap_or("");
    let mut s = format!("{icon}{first}");
    if s.chars().count() > 80 {
        s = s.chars().take(80).collect::<String>() + "…";
    }
    s
}

// ───────────── inbound ─────────────

async fn on_event(ctx: &Arc<Ctx>, event: &Event, client: &Arc<Client>) -> Result<()> {
    match event {
        Event::PairingQrCode(q) => ctx.send(UiEvent::Qr(q.code.clone())),
        Event::PairingCode(p) => ctx.send(UiEvent::PairCode(p.code.clone())),
        Event::PairSuccess(_) => ctx.send(UiEvent::Status("Linked! Syncing chats…".into())),
        Event::PairError(e) => ctx.send(UiEvent::Error(format!("Pairing failed: {e:?}"))),
        Event::Connected(_) => {
            ctx.send(UiEvent::Connected);
            // follow the library's measurement of the server clock (login + every keepalive)
            {
                use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
                static WATCHING: AtomicBool = AtomicBool::new(false);
                let cl = client.clone();
                if !WATCHING.swap(true, Relaxed) {
                    tokio::spawn(async move {
                        let mut last = 0i64;
                        let mut jumped_at: Option<std::time::Instant> = None;
                        loop {
                            // only a new measurement counts (between them, now() itself
                            // notices the PC clock being moved)
                            let ms = cl.server_time_offset_ms();
                            if ms != 0 && ms != last {
                                last = ms;
                                jumped_at = None;
                                set_skew((ms as f64 / 1000.0).round() as i64);
                            } else if ms != 0 && clock_moved() {
                                // the clock "moved" but a minute of pings still measure the same
                                // difference: it was the PC sleeping, not the clock changing
                                let t = *jumped_at.get_or_insert_with(std::time::Instant::now);
                                if t.elapsed() > Duration::from_secs(60) {
                                    jumped_at = None;
                                    set_skew((ms as f64 / 1000.0).round() as i64);
                                }
                            }
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    });
                }
            }
            // who's who: copy the library's lid ↔ phone table (far fuller than ours) now and
            // every few minutes, so replies, mentions and senders show names, not @lid ids
            if let Some(lid) = client.lid() {
                let _ = db::kv_set(&ctx.db.lock(), "me_lid", &lid.to_non_ad().to_string());
            }
            {
                let c2 = ctx.clone();
                tokio::spawn(async move {
                    loop {
                        let n = copy_lid_map(&c2);
                        log::info!("lid map: {n} people");
                        c2.send(UiEvent::NamesChanged);
                        tokio::time::sleep(Duration::from_secs(300)).await;
                    }
                });
            }
            {
                let (c2, cl2) = (ctx.clone(), client.clone());
                tokio::spawn(async move {
                    let unsent = std::mem::take(&mut *c2.unsent_reads.lock());
                    for chat in unsent {
                        send_reads(&c2, &cl2, &chat, 0).await;
                    }
                    if db::kv_get(&c2.db.lock(), "read_repair1").is_some() {
                        return;
                    }
                    let me: Vec<String> = [cl2.pn(), cl2.lid()].into_iter().flatten().map(|j| j.to_non_ad().to_string()).collect();
                    if me.is_empty() {
                        return;
                    }
                    let c3 = c2.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        let mut conn = c3.db.lock();
                        let done = conn.transaction().map_err(anyhow::Error::from).and_then(|tx| {
                            let n = crate::db_extra::repair_reads(&tx, &me)?;
                            tx.commit()?;
                            Ok(n)
                        });
                        match done {
                            Ok((chats, ticks)) => log::info!("read state repaired: {chats} chats, {ticks} ticks"),
                            Err(e) => log::warn!("read state not repaired: {e:#}"),
                        }
                    })
                    .await;
                    c2.send(UiEvent::ChatsChanged);
                    // chats read on the phone whose messages we never got: ask for the current
                    // list of read chats once, when the first sync has settled
                    tokio::time::sleep(Duration::from_secs(20)).await;
                    resync_favorites(&c2, &cl2).await;
                    let _ = db::kv_set(&c2.db.lock(), "read_repair1", "1");
                    c2.send(UiEvent::ChatsChanged);
                });
            }
            // Favourites starred before this build were dropped during the first sync: fetch
            // the collection that holds them once more (one time only).
            if db::kv_get(&ctx.db.lock(), "fav_sticker_resync2").is_none() {
                let (c2, cl2) = (ctx.clone(), client.clone());
                tokio::spawn(async move {
                    // after the first sync has settled
                    tokio::time::sleep(Duration::from_secs(25)).await;
                    let n = resync_favorites(&c2, &cl2).await;
                    let _ = db::kv_set(&c2.db.lock(), "fav_sticker_resync2", "1");
                    log::info!("favourite stickers re-synced on start: {n} from the phone");
                });
            }
            let (ctx, client) = (ctx.clone(), client.clone());
            if let Some(me) = client.pn() {
                let me_s = me.to_non_ad().to_string();
                let mut name = client.push_name();
                // Older LiteWA builds registered the device with the push name "LiteWA". Put the
                // real one back: it's in the contacts list WhatsApp synced to us.
                if name.is_empty() || name == "LiteWA" {
                    let lid = client.lid().map(|l| l.to_non_ad().to_string());
                    let real = {
                        let conn = ctx.db.lock();
                        [Some(me_s.clone()), lid]
                            .into_iter()
                            .flatten()
                            .find_map(|j| db::own_push_name(&conn, &j))
                            .filter(|n| n != "LiteWA")
                    };
                    if let Some(real) = real {
                        let c2 = client.clone();
                        let r2 = real.clone();
                        tokio::spawn(async move {
                            if let Err(e) = c2.profile().set_push_name(&r2).await {
                                log::warn!("restore push name: {e:?}");
                            }
                        });
                        name = real;
                    }
                }
                ctx.send(UiEvent::Me { jid: me_s.clone(), name });
                // and your real About text
                let (c3, x3) = (client.clone(), ctx.clone());
                tokio::spawn(async move {
                    if let Ok(jid) = me_s.parse::<Jid>()
                        && let Ok(info) = c3.contacts().get_user_info(std::slice::from_ref(&jid)).await
                        && let Some(about) = info.values().next().and_then(|u| u.status.clone())
                    {
                        x3.send(UiEvent::MyAbout(about));
                    }
                });
            }
            tokio::spawn(async move {
                if let Err(e) = extras::sync_blocklist(&ctx, &client).await {
                    log::info!("blocklist: {e:#}");
                }
                if let Err(e) = sync_groups(&ctx, &client).await {
                    log::warn!("group sync: {e:#}");
                }
                if let Err(e) = sync_channels(&ctx, &client).await {
                    log::warn!("channel sync: {e:#}");
                }
            });
        }
        Event::Disconnected(_) => ctx.send(UiEvent::Disconnected),
        Event::LoggedOut(_) => {
            ctx.send(UiEvent::LoggedOut);
            ctx.relink.notify_one();
        }
        Event::Messages(batch) => {
            let live = matches!(batch.origin, BatchOrigin::Live);
            for m in batch.iter() {
                handle_message(ctx, client, &m.message, &m.info, live).await?;
            }
        }
        Event::Receipt(r) => {
            let (status, kind) = match r.r#type {
                ReceiptType::Delivered => (db::ST_DELIVERED, 0u8),
                ReceiptType::Read | ReceiptType::ReadSelf => (db::ST_READ, 1),
                ReceiptType::Played | ReceiptType::PlayedSelf => (db::ST_READ, 2),
                _ => return Ok(()),
            };
            let ids: Vec<String> = r.message_ids.iter().map(|i| i.to_string()).collect();
            let mine = r.source.is_from_me || is_me(client, &r.source.sender) || is_me(client, &r.source.chat);
            if mine {
                // read on our phone / another device: the chat is read here too. In a direct chat
                // the receipt comes from ourselves and names the chat as its recipient.
                if kind == 0 {
                    return Ok(());
                }
                let chat = match &r.source.recipient {
                    Some(to) => Some(norm(client, to).await.to_string()),
                    None if !is_me(client, &r.source.chat) => Some(norm(client, &r.source.chat).await.to_string()),
                    None => None,
                };
                let conn = ctx.db.lock();
                let (mut target, mut upto) = (chat, None);
                for id in &ids {
                    let row = match &target {
                        Some(c) => conn.query_row("SELECT chat, ts FROM messages WHERE chat = ?1 AND id = ?2 AND from_me = 0", [c, id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))),
                        None => conn.query_row("SELECT chat, ts FROM messages WHERE id = ?1 AND from_me = 0", [id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))),
                    };
                    if let Ok((c, ts)) = row {
                        target = Some(c);
                        upto = Some(upto.unwrap_or(0).max(ts));
                    }
                }
                if let Some(chat) = target {
                    // a message we don't have yet (both arrive after being offline): go by when it was read
                    crate::db_extra::read_upto(&conn, &chat, upto.unwrap_or(r.timestamp.timestamp()))?;
                    drop(conn);
                    ctx.send(UiEvent::ChatsChanged);
                }
                return Ok(());
            }
            let chat = norm(client, &r.source.chat).await.to_string();
            // who saw it (message info). Group receipts don't always come flagged as group
            // receipts, so go by the chat's address too.
            let is_group = r.source.is_group || chat.ends_with("@g.us");
            let who = if is_group {
                let w = norm(client, &r.source.sender).await.to_non_ad().to_string();
                let w = crate::db_extra::lid_to_pn(&ctx.db.lock(), &w).unwrap_or(w);
                if w.split('@').next() == chat.split('@').next() || w.ends_with("@g.us") {
                    // no participant: we can't tell who read it, so it counts for nobody
                    log::info!("group receipt without a participant in {chat}");
                    return Ok(());
                }
                w
            } else {
                chat.clone()
            };
            crate::db_extra::save_receipt(&ctx.db.lock(), &chat, &ids, &who, kind, r.timestamp.timestamp());
            if is_group && status == db::ST_READ {
                // blue ticks only once everyone else in the group has read it (like WhatsApp)
                let mut size = crate::db_extra::group_size(&ctx.db.lock(), &chat);
                if size.is_none()
                    && let Ok(meta) = client.groups().get_metadata(&r.source.chat.to_non_ad()).await
                {
                    crate::db_extra::set_group_size(&ctx.db.lock(), &chat, meta.participants.len());
                    size = Some(meta.participants.len());
                }
                let others = size.unwrap_or(usize::MAX).saturating_sub(1).max(1);
                let conn = ctx.db.lock();
                let (all, some): (Vec<String>, Vec<String>) = ids.iter().cloned().partition(|id| crate::db_extra::read_count(&conn, &chat, id) >= others);
                db::update_status(&conn, &chat, &all, db::ST_READ)?;
                db::update_status(&conn, &chat, &some, db::ST_DELIVERED)?;
                drop(conn);
                ctx.send(UiEvent::ChatChanged(chat));
                return Ok(());
            }
            {
                let conn = ctx.db.lock();
                db::update_status(&conn, &chat, &ids, status)?;
                if !is_group && status == db::ST_READ {
                    crate::db_extra::read_before(&conn, &chat, &ids);
                }
            }
            ctx.send(UiEvent::ChatChanged(chat));
            // the ticks in the chat list
            ctx.send(UiEvent::ChatsChanged);
        }
        Event::Presence(p) => {
            let jid = norm(client, &p.from).await.to_string();
            ctx.send(UiEvent::Presence { jid, online: !p.unavailable, last_seen: p.last_seen.map(|t| t.timestamp()) });
        }
        Event::ChatPresence(p) => {
            let chat = norm(client, &p.source.chat).await.to_string();
            // in groups, say who: "Bora is typing…"
            let who = if p.source.is_group { Some(norm(client, &p.source.sender).await.to_string()) } else { None };
            let audio = format!("{:?}", p.media).to_lowercase().contains("audio");
            ctx.send(UiEvent::Typing { chat, typing: matches!(p.state, ChatPresence::Composing), who, audio });
        }
        Event::SelfPushNameUpdated(p) => {
            if let Some(me) = client.pn() {
                ctx.send(UiEvent::Me { jid: me.to_non_ad().to_string(), name: p.new_name.clone() });
            }
        }
        Event::PushNameUpdate(p) => {
            let jid = norm(client, &p.jid).await.to_string();
            db::upsert_push_name(&ctx.db.lock(), &jid, &p.new_push_name)?;
            ctx.send(UiEvent::ChatsChanged);
        }
        Event::ContactUpdate(c) => {
            let name = c.action.full_name.clone().or_else(|| c.action.first_name.clone());
            if let Some(name) = name.filter(|n| !n.is_empty()) {
                let jid = match c.action.pn_jid.as_deref().and_then(|s| s.parse::<Jid>().ok()) {
                    Some(pn) => pn.to_non_ad(),
                    None => norm(client, &c.jid).await,
                };
                db::upsert_contact_name(&ctx.db.lock(), &jid.to_string(), &name)?;
                ctx.send(UiEvent::ChatsChanged);
            }
        }
        Event::MuteUpdate(u) => {
            let jid = norm(client, &u.jid).await.to_string();
            let v = if u.action.muted == Some(true) { norm_ts(u.action.mute_end_timestamp.unwrap_or(-1)) } else { 0 };
            db::set_flag(&ctx.db.lock(), &jid, "muted_until", v)?;
            ctx.send(UiEvent::ChatsChanged);
        }
        Event::ArchiveUpdate(u) => {
            let jid = norm(client, &u.jid).await.to_string();
            db::set_flag(&ctx.db.lock(), &jid, "archived", u.action.archived.unwrap_or(false) as i64)?;
            ctx.send(UiEvent::ChatsChanged);
        }
        Event::PinUpdate(u) => {
            let jid = norm(client, &u.jid).await.to_string();
            db::set_flag(&ctx.db.lock(), &jid, "pinned", u.action.pinned.unwrap_or(false) as i64)?;
            ctx.send(UiEvent::ChatsChanged);
        }
        Event::MarkChatAsReadUpdate(u) => {
            let jid = norm(client, &u.jid).await.to_string();
            // how far it was read: the newest message the other device had then
            let upto = u.action.message_range.as_option().and_then(|r| r.last_message_timestamp).filter(|t| *t > 0).map(norm_ts).unwrap_or(u.timestamp.timestamp());
            let conn = ctx.db.lock();
            if u.action.read == Some(true) {
                crate::db_extra::read_upto(&conn, &jid, upto)?;
            } else if u.action.read == Some(false) && crate::db_extra::newest_ts(&conn, &jid) <= upto.max(u.timestamp.timestamp()) {
                // marked as unread by hand, and nothing has happened there since
                conn.execute("UPDATE chats SET unread = MAX(unread, 1) WHERE jid = ?1", [&jid])?;
            }
            drop(conn);
            ctx.send(UiEvent::ChatsChanged);
        }
        Event::GroupUpdate(g) => {
            let (ctx, client, jid) = (ctx.clone(), client.clone(), g.group_jid.clone());
            tokio::spawn(async move {
                let _ = fetch_group(&ctx, &client, &jid).await;
            });
        }
        Event::HistorySync(h) => {
            handle_history(ctx, client, h).await?;
        }
        Event::IncomingCall(ic) => on_call_stanza(ctx, client, ic).await?,
        Event::MissedCall(m) => clear_ringing(ctx, &m.call_id),
        Event::CallEndedElsewhere(m) => clear_ringing(ctx, &m.call_id),
        Event::PictureUpdate(p) => {
            let jid = norm(client, &p.jid).await.to_string();
            db::expire_avatar(&ctx.db.lock(), &jid)?;
            ctx.send(UiEvent::AvatarChanged(jid));
        }
        Event::TemporaryBan(b) => ctx.send(UiEvent::Error(format!("WhatsApp temporarily banned this session: {b:?}"))),
        Event::ClientOutdated(_) => ctx.send(UiEvent::Error("WhatsApp says this client version is outdated — update whatsapp-rust.".into())),
        _ => {}
    }
    Ok(())
}

/// Some timestamps arrive in ms, some in s; -1 means forever.
fn norm_ts(v: i64) -> i64 {
    if v > 100_000_000_000 { v / 1000 } else { v }
}

async fn handle_message(ctx: &Arc<Ctx>, client: &Arc<Client>, msg: &wa::Message, info: &MessageInfo, live: bool) -> Result<()> {
    let src = &info.source;
    if src.chat.is_status_broadcast() {
        if !src.is_from_me {
            handle_status(ctx, client, msg, info).await?;
        }
        return Ok(());
    }
    let chat = norm(client, &src.chat).await;
    let chat_s = chat.to_string();
    let is_group = chat.is_group();
    let sender = norm(client, &src.sender).await;
    let sender_s = sender.to_string();
    let ts = info.timestamp.timestamp();
    repair_skewed_rows(ctx);

    if !src.is_from_me && !info.push_name.is_empty() && !is_group {
        db::upsert_push_name(&ctx.db.lock(), &sender_s, &info.push_name)?;
    } else if !src.is_from_me && !info.push_name.is_empty() {
        // Only fill push names for group members we don't know yet (cheap, avoids churn).
        let conn = ctx.db.lock();
        if db::contact_name(&conn, &sender_s).is_none() {
            db::upsert_push_name(&conn, &sender_s, &info.push_name)?;
        }
    }

    if let Some(x) = extras::parse_extra(msg) {
        return extras::handle_extra(ctx, client, &chat_s, &sender_s, src.is_from_me, ts, x).await;
    }
    match parse_message(msg) {
        Parsed::Ignore => return Ok(()),
        Parsed::Revoke { id } => {
            db::edit_text(&ctx.db.lock(), &chat_s, &id, Some("deleted"), "This message was deleted")?;
            ctx.send(UiEvent::ChatChanged(chat_s));
            return Ok(());
        }
        Parsed::Edit { id, text } => {
            db::mark_edited(&ctx.db.lock(), &chat_s, &id, &text)?;
            ctx.send(UiEvent::ChatChanged(chat_s));
            return Ok(());
        }
        Parsed::React { id, emoji } => {
            let who = if src.is_from_me { "me".to_string() } else { sender_s.clone() };
            db::set_reaction(&ctx.db.lock(), &chat_s, &id, &who, &emoji, ts)?;
            if live && !src.is_from_me && !emoji.is_empty() {
                let mine = ctx.db.lock().query_row(
                    "SELECT from_me FROM messages WHERE chat = ?1 AND id = ?2",
                    [&chat_s, &id],
                    |r| r.get::<_, i64>(0),
                );
                if mine.unwrap_or(0) == 1 {
                    let who = db::contact_name(&ctx.db.lock(), &sender_s).unwrap_or(info.push_name.clone());
                    maybe_notify(ctx, &chat_s, &format!("{who} reacted {emoji} to your message"));
                }
            }
            ctx.send(UiEvent::ChatChanged(chat_s));
            return Ok(());
        }
        Parsed::Show(ex) => {
            let proto = ex.keep_proto.then(|| msg.get_base_message().encode_to_vec());
            remember_sticker(ctx, msg.get_base_message(), info.timestamp.timestamp(), Some((&chat_s, &info.id)), src.is_from_me);
            let preview_txt = {
                let p = preview(ex.kind, &ex.text);
                if is_group && !src.is_from_me {
                    let who = info.push_name.split_whitespace().next().unwrap_or("").to_string();
                    if who.is_empty() { p } else { format!("{who}: {p}") }
                } else {
                    p
                }
            };
            let is_open = ctx.shared.open_chat.lock().as_deref() == Some(chat_s.as_str())
                && ctx.shared.focused.load(Ordering::Relaxed);
            let inserted = {
                let conn = ctx.db.lock();
                db::ensure_chat(&conn, &chat_s, &src.chat.to_non_ad().to_string(), is_group)?;
                let inserted = db::insert_message(
                    &conn,
                    &NewMsg {
                        chat: &chat_s,
                        id: &info.id,
                        sender: &sender_s,
                        sender_raw: &src.sender.to_non_ad().to_string(),
                        sender_name: &info.push_name,
                        from_me: src.is_from_me,
                        ts,
                        kind: ex.kind,
                        text: &ex.text,
                        media: proto.as_deref(),
                        thumb: ex.thumb.as_deref(),
                        media_path: None,
                        status: db::ST_SENT,
                    },
                )?;
                if inserted {
                    let add = if !src.is_from_me && !(live && is_open) && ts > crate::db_extra::read_upto_ts(&conn, &chat_s) { 1 } else { 0 };
                    db::touch_chat(&conn, &chat_s, ts, &preview_txt, add)?;
                    if src.is_from_me {
                        crate::db_extra::read_upto(&conn, &chat_s, ts)?;
                        crate::db_extra::settle_ticks(&conn, &chat_s, &info.id);
                    }
                }
                inserted
            };
            if !inserted {
                return Ok(());
            }
            {
                let creator = if src.is_from_me { client.pn().map(|j| j.to_non_ad().to_string()).unwrap_or_default() } else { sender_s.clone() };
                extras::store_extras(&ctx.db.lock(), &chat_s, &info.id, &creator, ts, msg);
            }
            if let Some(q) = quote_of(msg) {
                let qs = match q.participant.parse::<Jid>() {
                    Ok(j) => norm(client, &j).await.to_string(),
                    Err(_) => q.participant.clone(),
                };
                db::set_quote(&ctx.db.lock(), &chat_s, &info.id, &q.id, &qs, &q.text, q.forwarded)?;
            }
            if is_group {
                let known = ctx.db.lock().query_row(
                    "SELECT name IS NOT NULL AND name != '' FROM chats WHERE jid = ?1",
                    [&chat_s],
                    |r| r.get::<_, bool>(0),
                )?;
                if !known && ctx.group_fetches.lock().insert(chat_s.clone()) {
                    let (ctx, client, j) = (ctx.clone(), client.clone(), chat.clone());
                    tokio::spawn(async move {
                        let _ = fetch_group(&ctx, &client, &j).await;
                    });
                }
            }
            if live && is_open && !src.is_from_me {
                // Chat is on screen: read it (and anything missed before) like the official client.
                send_reads(ctx, client, &chat_s, 0).await;
            }
            let me = [client.pn(), client.lid()].into_iter().flatten().map(|j| j.to_non_ad().to_string()).collect::<Vec<_>>();
            let mine = src.is_from_me || me.contains(&sender_s) || me.contains(&src.sender.to_non_ad().to_string());
            // only fresh messages notify (not backlog that was already seen on the phone)
            let fresh = (now() - ts).abs() < 90;
            if live && !mine && !is_open && !info.is_offline && fresh {
                maybe_notify(ctx, &chat_s, &preview_txt);
            }
            ctx.send(UiEvent::ChatChanged(chat_s));
            ctx.send(UiEvent::ChatsChanged);
        }
    }
    Ok(())
}

/// Send read receipts for every incoming message in `chat` that hasn't had one yet
/// (WhatsApp needs one per message, or the sender sees some as unread).
async fn send_reads(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: &str, fallback: i64) {
    let (raw, is_group, rows, unread) = {
        let conn = ctx.db.lock();
        let unread: i64 = conn.query_row("SELECT unread FROM chats WHERE jid = ?1", [chat], |r| r.get(0)).unwrap_or(0);
        let _ = db::set_unread(&conn, chat, 0);
        let Ok(Some((raw, _, is_group))) = db::chat_info(&conn, chat) else { return };
        let rows = crate::db_extra::unreceipted(&conn, chat, fallback);
        let newest = crate::db_extra::newest_ts(&conn, chat);
        let _ = crate::db_extra::read_upto(&conn, chat, newest);
        crate::db_extra::set_read_mark(&conn, chat);
        (raw, is_group, rows, unread)
    };
    let Ok(chat_jid) = raw.parse::<Jid>() else { return };
    if rows.is_empty() {
        // unread, but its messages never reached this computer: tell the phone the chat is read
        if unread > 0
            && !chat.ends_with("@newsletter")
            && let Err(e) = client.chat_actions().mark_chat_as_read(&chat_jid, true, None).await
        {
            log::info!("chat not marked as read: {e:?}");
        }
        return;
    }
    // group receipts are split per sender
    let mut by_sender: HashMap<String, Vec<String>> = HashMap::new();
    let oldest = rows.iter().map(|r| r.0).min().unwrap_or(0);
    for (_, id, s) in rows {
        if !id.starts_with("sys-") {
            by_sender.entry(if is_group { s } else { String::new() }).or_default().push(id);
        }
    }
    let mut failed = false;
    for (sender, ids) in by_sender {
        let sj = sender.parse::<Jid>().ok();
        for chunk in ids.chunks(50) {
            let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
            if let Err(e) = client.mark_as_read(&chat_jid, sj.as_ref(), &refs).await {
                log::info!("read receipt not sent: {e:#}");
                failed = true;
            }
        }
    }
    if failed {
        // offline: keep them, they go out once we're connected again
        let _ = ctx.db.lock().execute("UPDATE read_mark SET rowid = MIN(rowid, ?2) WHERE chat = ?1", rusqlite::params![chat, oldest - 1]);
        ctx.unsent_reads.lock().insert(chat.to_string());
    }
}

/// Is this one of our own addresses (phone number or hidden id, any device)?
fn is_me(client: &Client, j: &Jid) -> bool {
    [client.pn(), client.lid()].into_iter().flatten().any(|m| m.user == j.user && m.server == j.server)
}

fn maybe_notify(ctx: &Arc<Ctx>, chat: &str, body: &str) {
    let st = ctx.shared.settings.lock().clone();
    if !st.notifications {
        return;
    }
    let body = if st.previews { body } else { "New message" };
    let (title, muted) = {
        let conn = ctx.db.lock();
        let muted = db::chat_info(&conn, chat)
            .ok()
            .flatten()
            .map(|(_, m, _)| m == -1 || m > now())
            .unwrap_or(false);
        (db::display_name(&conn, chat), muted)
    };
    if muted {
        return;
    }
    // locked chats: say only that something arrived
    let locked = db::kv_get(&ctx.db.lock(), "locked_chats").is_some_and(|l| l.split('\n').any(|j| j == chat));
    let (title, body) = if locked { ("LiteWA".to_string(), "New message") } else { (title, body) };
    {
        let mut last = ctx.last_notify.lock();
        if let Some(t) = last.get(chat)
            && t.elapsed() < Duration::from_secs(3)
        {
            return;
        }
        last.insert(chat.to_string(), Instant::now());
    }
    let body = body.to_string();
    let (ctx, chat) = (ctx.clone(), chat.to_string());
    tokio::spawn(async move {
        // give the phone a moment: if the chat is open there, it's read already → stay quiet
        tokio::time::sleep(Duration::from_millis(1800)).await;
        let unread: i64 = ctx.db.lock().query_row("SELECT unread FROM chats WHERE jid = ?1", [&chat], |r| r.get(0)).unwrap_or(0);
        let open_here = ctx.shared.open_chat.lock().as_deref() == Some(chat.as_str()) && ctx.shared.focused.load(Ordering::Relaxed);
        if unread == 0 || open_here {
            return;
        }
        if st.sound {
            crate::sound::message();
        }
        let _ = tokio::task::spawn_blocking(move || {
            let mut n = notify_rust::Notification::new();
            n.summary(&title).body(&body).appname("LiteWA");
            if let Err(e) = n.show() {
                log::warn!("notification failed: {e}");
            }
        })
        .await;
    });
}

async fn sync_groups(ctx: &Arc<Ctx>, client: &Arc<Client>) -> Result<()> {
    let groups = client.groups().get_participating().await.map_err(|e| anyhow!("{e:?}"))?;
    {
        let conn = ctx.db.lock();
        for (jid, meta) in &groups {
            let j = jid.to_non_ad().to_string();
            db::ensure_chat(&conn, &j, &j, true)?;
            db::set_chat_name(&conn, &j, &meta.subject)?;
            let parent = meta.parent_group_jid.as_ref().map(|p| p.to_non_ad().to_string());
            db::set_group_meta(&conn, &j, parent.as_deref(), meta.is_parent_group, meta.description.as_deref())?;
        }
    }
    ctx.send(UiEvent::ChatsChanged);
    Ok(())
}

async fn fetch_group(ctx: &Arc<Ctx>, client: &Arc<Client>, jid: &Jid) -> Result<()> {
    let meta = client.groups().get_metadata(jid).await.map_err(|e| anyhow!("{e:?}"))?;
    let j = jid.to_non_ad().to_string();
    {
        let conn = ctx.db.lock();
        db::ensure_chat(&conn, &j, &j, true)?;
        db::set_chat_name(&conn, &j, &meta.subject)?;
    }
    ctx.send(UiEvent::ChatsChanged);
    Ok(())
}

async fn handle_history(ctx: &Arc<Ctx>, client: &Arc<Client>, h: &whatsapp_rust::wacore::types::events::LazyHistorySync) -> Result<()> {
    let h = h.clone();
    // Decoding a history blob can be several MB of protobuf: keep it off the async workers.
    let hs = tokio::task::spawn_blocking(move || h.get().cloned())
        .await?
        .context("could not decode history sync")?;

    // LID -> phone number map: from the blob itself, then from the client's store.
    let mut lid_map: HashMap<String, String> = HashMap::new();
    for m in &hs.phone_number_to_lid_mappings {
        if let (Some(pn), Some(lid)) = (m.pn_jid.as_deref(), m.lid_jid.as_deref())
            && let (Ok(pn), Ok(lid)) = (pn.parse::<Jid>(), lid.parse::<Jid>())
        {
            lid_map.insert(lid.to_non_ad().to_string(), pn.to_non_ad().to_string());
        }
    }
    let mut want: Vec<String> = Vec::new();
    let mut note = |s: &str| {
        if s.ends_with("@lid") && !lid_map.contains_key(s) {
            want.push(s.to_string());
        }
    };
    for c in &hs.conversations {
        note(&c.id);
        for hm in &c.messages {
            if let Some(w) = hm.message.as_option()
                && let Some(p) = w.participant.as_deref().or_else(|| w.key.as_option().and_then(|k| k.participant.as_deref()))
            {
                note(p);
            }
        }
    }
    for p in &hs.pushnames {
        if let Some(id) = p.id.as_deref() {
            note(id);
        }
    }
    want.sort();
    want.dedup();
    for l in want {
        if let Ok(j) = l.parse::<Jid>() {
            let n = norm(client, &j).await;
            if !n.is_lid() {
                lid_map.insert(l, n.to_string());
            }
        }
    }

    let ctx2 = ctx.clone();
    let me_pn = client.pn().map(|j| j.to_non_ad().to_string()).unwrap_or_default();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let fix = |s: &str| -> String {
            let base = s.parse::<Jid>().map(|j| j.to_non_ad().to_string()).unwrap_or_else(|_| s.to_string());
            lid_map.get(&base).cloned().unwrap_or(base)
        };
        let mut conn = ctx2.db.lock();
        let tx = conn.transaction()?;
        for p in &hs.pushnames {
            if let (Some(id), Some(name)) = (p.id.as_deref(), p.pushname.as_deref()) {
                db::upsert_push_name(&tx, &fix(id), name)?;
            }
        }
        for c in &hs.conversations {
            let raw = c.id.clone();
            if raw.contains("status@broadcast") || raw.ends_with("@newsletter") {
                continue;
            }
            let chat = fix(&raw);
            let is_group = chat.ends_with("@g.us");
            db::ensure_chat(&tx, &chat, &raw, is_group)?;
            if let Some(name) = c.name.as_deref().filter(|n| !n.is_empty())
                && is_group
            {
                db::set_chat_name(&tx, &chat, name)?;
            }
            if let Some(n) = c.unread_count {
                // an old copy of the chat must not bring back what has been read since
                let last = c.conversation_timestamp.or(c.last_msg_timestamp).unwrap_or(0) as i64;
                if last > crate::db_extra::read_upto_ts(&tx, &chat) {
                    db::set_unread(&tx, &chat, n as i64)?;
                }
            }
            if c.archived == Some(true) {
                db::set_flag(&tx, &chat, "archived", 1)?;
            }
            if c.pinned.unwrap_or(0) > 0 {
                db::set_flag(&tx, &chat, "pinned", 1)?;
            }
            if let Some(m) = c.mute_end_time.filter(|m| *m > 0) {
                db::set_flag(&tx, &chat, "muted_until", norm_ts(m as i64))?;
            }
            if let Some(t) = c.conversation_timestamp.or(c.last_msg_timestamp) {
                tx.execute("UPDATE chats SET last_ts = MAX(last_ts, ?2) WHERE jid = ?1", rusqlite::params![chat, t as i64])?;
            }
            for hm in &c.messages {
                let Some(w) = hm.message.as_option() else { continue };
                let Some(key) = w.key.as_option() else { continue };
                let Some(id) = key.id.as_deref() else { continue };
                let Some(msg) = w.message.as_option() else { continue };
                let from_me = key.from_me == Some(true);
                let sender_raw = if is_group {
                    w.participant.clone().or_else(|| key.participant.clone()).unwrap_or_default()
                } else if from_me {
                    String::new()
                } else {
                    raw.clone()
                };
                let sender = if sender_raw.is_empty() { String::new() } else { fix(&sender_raw) };
                let ts = w.message_timestamp.unwrap_or(0) as i64;
                if let Some(x) = extras::parse_extra(msg) {
                    use crate::db_extra as dx;
                    match x {
                        extras::Extra::PollVote { poll_id, payload, iv } => {
                            let voter = if from_me { me_pn.clone() } else { sender.clone() };
                            dx::save_vote(&tx, &chat, &poll_id, &voter, ts, &payload, &iv)?;
                        }
                        extras::Extra::Pin { id, on } => dx::set_pin(&tx, &chat, &id, on, ts)?,
                        extras::Extra::Timer(secs) => dx::set_timer(&tx, &chat, secs, ts)?,
                    }
                    continue;
                }
                let Parsed::Show(ex) = parse_message(msg) else { continue };
                let proto = ex.keep_proto.then(|| msg.get_base_message().encode_to_vec());
                if let Some(stk) = msg.get_base_message().sticker_message.as_option()
                    && let Some(sha) = stk.file_sha256.as_ref()
                    && stk.is_lottie != Some(true)
                {
                    let m = wa::Message { sticker_message: MessageField::some(stk.clone()), ..Default::default() };
                    db::upsert_sticker(&tx, &hex(sha), &m.encode_to_vec(), w.message_timestamp.unwrap_or(0) as i64, Some((&chat, id)), from_me)?;
                }
                let status = if from_me {
                    use wa::web_message_info::Status;
                    match w.status {
                        Some(Status::Read) | Some(Status::Played) => db::ST_READ,
                        Some(Status::DeliveryAck) => db::ST_DELIVERED,
                        _ => db::ST_SENT,
                    }
                } else {
                    db::ST_SENT
                };
                if db::insert_message(
                    &tx,
                    &NewMsg {
                        chat: &chat,
                        id,
                        sender: &sender,
                        sender_raw: &sender_raw,
                        sender_name: w.push_name.as_deref().unwrap_or(""),
                        from_me,
                        ts,
                        kind: ex.kind,
                        text: &ex.text,
                        media: proto.as_deref(),
                        thumb: ex.thumb.as_deref(),
                        media_path: None,
                        status,
                    },
                )? {
                    db::touch_chat(&tx, &chat, ts, &preview(ex.kind, &ex.text), 0)?;
                    let creator = if from_me { me_pn.clone() } else if sender.is_empty() { chat.clone() } else { sender.clone() };
                    extras::store_extras(&tx, &chat, id, &creator, ts, msg);
                    if let Some(q) = quote_of(msg) {
                        let qs = if q.participant.is_empty() { String::new() } else { fix(&q.participant) };
                        db::set_quote(&tx, &chat, id, &q.id, &qs, &q.text, q.forwarded)?;
                    }
                    for r in &w.reactions {
                        let (Some(e), Some(k)) = (r.text.as_deref(), r.key.as_option()) else { continue };
                        let who = if k.from_me == Some(true) {
                            "me".to_string()
                        } else {
                            fix(k.participant.as_deref().or(k.remote_jid.as_deref()).unwrap_or(""))
                        };
                        db::set_reaction(&tx, &chat, id, &who, e, r.sender_timestamp_ms.unwrap_or(0) / 1000)?;
                    }
                }
            }
        }
        for st in &hs.recent_stickers {
            let Some(sha) = st.file_sha256.as_ref() else { continue };
            let m = wa::Message {
                sticker_message: MessageField::some(wa::message::StickerMessage {
                    url: st.url.clone(),
                    file_sha256: st.file_sha256.clone(),
                    file_enc_sha256: st.file_enc_sha256.clone(),
                    media_key: st.media_key.clone(),
                    mimetype: st.mimetype.clone(),
                    height: st.height,
                    width: st.width,
                    direct_path: st.direct_path.clone(),
                    file_length: st.file_length,
                    is_animated: st.is_lottie,
                    ..Default::default()
                }),
                ..Default::default()
            };
            db::upsert_sticker(&tx, &hex(sha), &m.encode_to_vec(), st.last_sticker_sent_ts.unwrap_or(0) / 1000, None, true)?;
        }
        for c in &hs.call_log_records {
            let (Some(id), Some(creator)) = (c.call_id.as_deref(), c.call_creator_jid.as_deref()) else { continue };
            if c.group_jid.is_some() {
                continue;
            }
            use wa::call_log_record::CallResult;
            let result = match c.call_result {
                Some(CallResult::Connected) => "answered",
                Some(CallResult::Rejected) => "declined",
                _ if c.is_incoming == Some(true) => "missed",
                _ => "unanswered",
            };
            let peer = if c.is_incoming == Some(true) {
                fix(creator)
            } else {
                c.participants.first().and_then(|p| p.user_jid.as_deref()).map(&fix).unwrap_or_default()
            };
            if peer.is_empty() {
                continue;
            }
            let ts = norm_ts(c.start_time.unwrap_or(0));
            db::log_call(&tx, id, &peer, c.is_incoming == Some(true), c.is_video == Some(true), ts, result, c.duration.unwrap_or(0))?;
        }
        tx.commit()?;
        Ok(())
    })
    .await??;
    ctx.send(UiEvent::StickersChanged);
    ctx.send(UiEvent::CallsChanged);
    if let Some(p) = hs.progress {
        ctx.send(UiEvent::Status(format!("Syncing history… {p}%")));
    }
    ctx.send(UiEvent::ChatsChanged);
    Ok(())
}

// ───────────── outbound ─────────────

async fn on_cmd(ctx: &Arc<Ctx>, client: &Arc<Client>, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::SendText { chat, text, reply_to, mentions, preview } => send_text(ctx, client, chat, text, reply_to, mentions, preview).await?,
        Cmd::React { chat, id, emoji } => {
            let key = message_key(ctx, client, &chat, &id)?;
            let raw = raw_chat(ctx, &chat)?;
            db::set_reaction(&ctx.db.lock(), &chat, &id, "me", &emoji, now())?;
            ctx.send(UiEvent::ChatChanged(chat.clone()));
            client.send_reaction(raw, key, &emoji).await.map_err(|e| anyhow!("reaction: {e}"))?;
        }
        Cmd::Edit { chat, id, text } => {
            let to = raw_chat(ctx, &chat)?;
            db::mark_edited(&ctx.db.lock(), &chat, &id, &text)?;
            ctx.send(UiEvent::ChatChanged(chat.clone()));
            client.edit_message(to, id, wa::Message { conversation: Some(text), ..Default::default() }).await.map_err(|e| anyhow!("edit: {e}"))?;
        }
        Cmd::DeleteForEveryone { chat, id } => {
            let to = raw_chat(ctx, &chat)?;
            let (from_me, sender_raw, ..) = db::message_ref(&ctx.db.lock(), &chat, &id).ok_or_else(|| anyhow!("unknown message"))?;
            let kind = if from_me {
                whatsapp_rust::send::RevokeType::Sender
            } else {
                whatsapp_rust::send::RevokeType::Admin { original_sender: sender_raw.parse().map_err(|e| anyhow!("{e:?}"))? }
            };
            client.revoke_message(to, id.clone(), kind).await.map_err(|e| anyhow!("delete: {e}"))?;
            db::edit_text(&ctx.db.lock(), &chat, &id, Some("deleted"), "This message was deleted")?;
            ctx.send(UiEvent::ChatChanged(chat));
        }
        Cmd::DeleteForMe { chat, id } => {
            let to = raw_chat(ctx, &chat)?;
            let (from_me, sender_raw, ts, ..) = db::message_ref(&ctx.db.lock(), &chat, &id).ok_or_else(|| anyhow!("unknown message"))?;
            db::delete_message(&ctx.db.lock(), &chat, &id)?;
            ctx.send(UiEvent::ChatChanged(chat.clone()));
            let p = if to.is_group() && !from_me { sender_raw.parse::<Jid>().ok() } else { None };
            client.chat_actions().delete_message_for_me(&to, p.as_ref(), &id, from_me, true, Some(ts * 1000)).await.map_err(|e| anyhow!("delete: {e:?}"))?;
        }
        Cmd::Forward { from_chat, id, to } => forward(ctx, client, from_chat, id, to).await?,
        Cmd::Star { chat, id, on } => {
            let to = raw_chat(ctx, &chat)?;
            let (from_me, sender_raw, ..) = db::message_ref(&ctx.db.lock(), &chat, &id).ok_or_else(|| anyhow!("unknown message"))?;
            db::set_starred(&ctx.db.lock(), &chat, &id, on)?;
            ctx.send(UiEvent::ChatChanged(chat.clone()));
            let p = if to.is_group() && !from_me { sender_raw.parse::<Jid>().ok() } else { None };
            let ca = client.chat_actions();
            if on { ca.star_message(&to, p.as_ref(), &id, from_me).await } else { ca.unstar_message(&to, p.as_ref(), &id, from_me).await }
                .map_err(|e| anyhow!("star: {e:?}"))?;
        }
        Cmd::ChatAction { chat, action } => {
            let to = raw_chat(ctx, &chat)?;
            let ca = client.chat_actions();
            {
                let conn = ctx.db.lock();
                match action {
                    ChatAct::Pin(on) => db::set_flag(&conn, &chat, "pinned", on as i64)?,
                    ChatAct::Archive(on) => db::set_flag(&conn, &chat, "archived", on as i64)?,
                    ChatAct::Mute(m) => db::set_flag(&conn, &chat, "muted_until", match m { None => 0, Some(0) => -1, Some(s) => now() + s })?,
                    ChatAct::MarkRead(true) => db::set_unread(&conn, &chat, 0)?,
                    ChatAct::MarkRead(false) => db::set_unread(&conn, &chat, 1)?,
                }
            }
            ctx.send(UiEvent::ChatsChanged);
            match action {
                ChatAct::Pin(true) => ca.pin_chat(&to).await,
                ChatAct::Pin(false) => ca.unpin_chat(&to).await,
                ChatAct::Archive(true) => ca.archive_chat(&to, None).await,
                ChatAct::Archive(false) => ca.unarchive_chat(&to, None).await,
                ChatAct::Mute(None) => ca.unmute_chat(&to).await,
                ChatAct::Mute(Some(0)) => ca.mute_chat(&to).await,
                ChatAct::Mute(Some(s)) => ca.mute_chat_until(&to, (now() + s) * 1000).await,
                ChatAct::MarkRead(r) => ca.mark_chat_as_read(&to, r, None).await,
            }
            .map_err(|e| anyhow!("{e:?}"))?;
        }
        Cmd::Typing { chat, state } => {
            if let Ok(to) = raw_chat(ctx, &chat) {
                let cs = client.chatstate();
                let _ = match state {
                    1 => cs.send_composing(&to).await,
                    2 => cs.send_recording(&to).await,
                    _ => cs.send_paused(&to).await,
                };
            }
        }
        Cmd::Subscribe(jid) => {
            if let Ok(j) = jid.parse::<Jid>() {
                let _ = client.presence().subscribe(j).await;
            }
        }
        Cmd::SetOnline(on) => {
            let p = client.presence();
            let _ = if on { p.set_available().await } else { p.set_unavailable().await };
        }
        Cmd::SendFile { chat, path, caption, view_once, reply_to, mentions } => send_file(ctx, client, chat, path, caption, view_once, reply_to, mentions).await?,
        Cmd::StickerSound { chat, id } => {
            let blob = db::get_media_blob(&ctx.db.lock(), &chat, &id)?;
            let path = match blob.and_then(|(_, b)| decode_msg(&b).ok()).and_then(|m| m.sticker_message.as_option().and_then(|s| s.audio_message.as_option().cloned())) {
                Some(a) => match ensure_sound(ctx, client, &a).await {
                    Ok(p) => Some(p),
                    Err(e) => {
                        log::warn!("sticker sound {id}: {e:#}");
                        None
                    }
                },
                None => None,
            };
            ctx.send(UiEvent::StickerSound { id, path });
        }
        Cmd::OpenedChat(chat) => {
            let unread: i64 = ctx.db.lock().query_row("SELECT unread FROM chats WHERE jid = ?1", [&chat], |r| r.get(0)).unwrap_or(0);
            send_reads(ctx, client, &chat, unread.min(50)).await;
            ctx.send(UiEvent::ChatsChanged);
        }
        Cmd::Download { chat, id, manual } => {
            if let Err(e) = download_with(ctx, client, &chat, &id, manual).await {
                log::warn!("download {id}: {e:#}");
                // auto-downloads fail quietly (the bubble shows a retry button instead)
                ctx.send(UiEvent::DownloadFailed { id, error: if manual { friendly_err(&e) } else { String::new() } });
            }
        }
        Cmd::SendDocument { chat, path } => send_document(ctx, client, chat, path).await?,
        Cmd::SendContact { chat, contact } => {
            let name = db::display_name(&ctx.db.lock(), &contact).trim_start_matches("~ ").to_string();
            let num = contact.split('@').next().unwrap_or("").to_string();
            let vcard = format!("BEGIN:VCARD\nVERSION:3.0\nN:;{name};;;\nFN:{name}\nTEL;type=CELL;type=VOICE;waid={num}:+{num}\nEND:VCARD");
            let msg = wa::Message {
                contact_message: MessageField::some(wa::message::ContactMessage { display_name: Some(name.clone()), vcard: Some(vcard), ..Default::default() }),
                ..Default::default()
            };
            send_simple(ctx, client, &chat, msg, "text", &format!("👤 {name}")).await?;
        }
        Cmd::SendPoll { chat, question, options, multi } => {
            let to = raw_chat(ctx, &chat)?;
            let label = format!("📊 {question}\n{}", options.iter().map(|o| format!("○ {o}")).collect::<Vec<_>>().join("\n"));
            let tmp = insert_pending(ctx, &chat, "text", &label, None, None, None)?;
            let res = client.polls().create(to, &question, &options, if multi { options.len() as u32 } else { 1 }).await;
            finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|(r, _)| r.message_id.as_str()))?;
            res.map_err(|e| anyhow!("poll: {e:?}"))?;
        }
        Cmd::SendEvent { chat, name, description, start } => {
            let to = raw_chat(ctx, &chat)?;
            let when = chrono::DateTime::from_timestamp(start, 0).map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string()).unwrap_or_default();
            let label = format!("📅 {name}\n{when}{}", if description.is_empty() { String::new() } else { format!("\n{description}") });
            let tmp = insert_pending(ctx, &chat, "text", &label, None, None, None)?;
            let params = whatsapp_rust::features::EventCreationParams {
                name,
                description: (!description.is_empty()).then_some(description),
                start_time: Some(start),
                end_time: None,
                join_link: None,
                location: None,
                is_scheduled_call: None,
                extra_guests_allowed: None,
            };
            let res = client.events().create(to, params).await;
            finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|(r, _)| r.message_id.as_str()))?;
            res.map_err(|e| anyhow!("event: {e}"))?;
        }
        Cmd::SendNewSticker { chat, path, sound } => send_new_sticker(ctx, client, chat, path, sound).await?,
        Cmd::RefreshAvatar(jid) => {
            db::expire_avatar(&ctx.db.lock(), &jid)?;
            fetch_avatar(ctx, client, jid).await?;
        }
        Cmd::PairWithPhone(phone) => {
            let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
            let code = client
                .pair_with_code(PairCodeOptions { phone_number: digits, ..Default::default() })
                .await
                .map_err(|e| {
                    if format!("{e:?}").contains("NotConnected") {
                        anyhow!("Still connecting to WhatsApp — wait for the QR code to appear, then try the phone number again.")
                    } else {
                        anyhow!("pair code: {e:?}")
                    }
                })?;
            ctx.send(UiEvent::PairCode(code));
        }
        Cmd::Logout => {
            client.logout().await;
            ctx.send(UiEvent::LoggedOut);
            ctx.relink.notify_one();
        }
        Cmd::StartCall { chat, video } => start_call(ctx, client, chat, video).await?,
        Cmd::AcceptCall { video } => accept_call(ctx, client, video).await?,
        Cmd::DeclineCall => {
            let r = ctx.calls.lock().ringing.take();
            ctx.send(UiEvent::Call(CallUi::Idle));
            if let Some((ic, chat, _, video)) = r {
                let _ = db::log_call(&ctx.db.lock(), ic.action.call_id(), &chat, true, video, now(), "declined", 0);
                ctx.send(UiEvent::CallsChanged);
                client.voip().reject(&ic).await.map_err(|e| anyhow!("decline: {e}"))?;
            }
        }
        Cmd::Hangup => {
            let a = ctx.calls.lock().active.take();
            match a {
                Some(a) => end_call(ctx, a).await,
                None => ctx.send(UiEvent::Call(CallUi::Idle)),
            }
        }
        Cmd::SetCamera(on) => set_camera(ctx, on).await?,
        Cmd::ShareScreen(what) => share_screen(ctx, what).await?,
        Cmd::AcceptVideoUpgrade => set_camera(ctx, true).await?,
        Cmd::SendSticker { chat, sha } => send_sticker(ctx, client, chat, sha).await?,
        Cmd::DownloadSticker(sha) => download_sticker(ctx, client, sha).await?,
        Cmd::StickerFavorite { sha, on } => {
            db::set_sticker_flag(&ctx.db.lock(), &sha, "favorite", on)?;
            ctx.send(UiEvent::StickersChanged);
            push_favorite(ctx, client, &sha, on).await;
        }
        Cmd::ResyncFavorites => {
            let n = resync_favorites(ctx, client).await;
            ctx.send(UiEvent::Toast(if n > 0 {
                format!("Got {n} favourite sticker{} from your phone", if n == 1 { "" } else { "s" })
            } else {
                "Your phone didn't send any favourite stickers. Star one on the phone (or here) and it syncs from then on.".into()
            }));
        }
        Cmd::StickerRemove(sha) => {
            db::set_sticker_flag(&ctx.db.lock(), &sha, "hidden", true)?;
            ctx.send(UiEvent::StickersChanged);
        }
        Cmd::SaveSticker { chat, id } => {
            // "Add to favourites" on a sticker in a chat
            let blob = db::get_media_blob(&ctx.db.lock(), &chat, &id)?;
            if let Some((_, blob)) = blob {
                let msg = decode_msg(&blob)?;
                if let Some(sha) = msg.sticker_message.as_option().and_then(|s| s.file_sha256.as_ref()).map(|s| hex(s)) {
                    remember_sticker(ctx, &msg, now(), Some((&chat, &id)), true);
                    {
                        let conn = ctx.db.lock();
                        db::set_sticker_flag(&conn, &sha, "favorite", true)?;
                        db::set_sticker_flag(&conn, &sha, "hidden", false)?;
                        if let Ok(Some(m)) = db::get_message(&conn, &chat, &id)
                            && let Some(p) = m.media_path
                        {
                            db::set_sticker_path(&conn, &sha, &p)?;
                        }
                    }
                    ctx.send(UiEvent::StickersChanged);
                    push_favorite(ctx, client, &sha, true).await;
                }
            }
        }
        Cmd::SendVoice { chat, note } => send_voice(ctx, client, chat, note).await?,
        // Background lookups for the info panel: log, don't toast.
        Cmd::FetchGroupInfo(j) => {
            if let Err(e) = group_info(ctx, client, j).await {
                log::info!("group info: {e:#}");
            }
        }
        Cmd::FetchAbout(j) => {
            if let Err(e) = fetch_about(ctx, client, j).await {
                log::info!("about: {e:#}");
            }
        }
        Cmd::SetPushName(n) => {
            client.profile().set_push_name(&n).await.map_err(|e| anyhow!("{e:?}"))?;
            if let Some(me) = client.pn() {
                ctx.send(UiEvent::Me { jid: me.to_non_ad().to_string(), name: n });
            }
        }
        Cmd::SetAbout(t) => {
            client.profile().set_status_text(&t).await.map_err(|e| anyhow!("{e:?}"))?;
        }
        Cmd::DownloadStatus(id) => download_status(ctx, client, id).await?,
        Cmd::PostTextStatus(text) => {
            use whatsapp_rust::features::StatusSendOptions;
            // Recipients: everyone we have a 1:1 chat with (WhatsApp's "My contacts" default).
            let recipients: Vec<Jid> = {
                let conn = ctx.db.lock();
                let mut st = conn.prepare("SELECT jid FROM chats WHERE jid LIKE '%@s.whatsapp.net' AND last_ts > 0")?;
                st.query_map([], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()).filter_map(|j| j.parse().ok()).collect()
            };
            client
                .status()
                .send_text(&text, 0xff1f_7a8c, wa::message::extended_text_message::FontType::SYSTEM, &recipients, StatusSendOptions::default())
                .await
                .map_err(|e| anyhow!("status: {e}"))?;
            ctx.send(UiEvent::Error("Status posted".into()));
        }
        Cmd::LoadChannel(j) => load_channel(ctx, client, j).await?,
        Cmd::MarkCallsSeen => {
            db::mark_calls_seen(&ctx.db.lock())?;
            ctx.send(UiEvent::CallsChanged);
        }
        Cmd::VotePoll { chat, id, options } => extras::vote(ctx, client, chat, id, options).await?,
        Cmd::TallyPoll { chat, id } => extras::tally(ctx, client, &chat, &id).await?,
        Cmd::PinMessage { chat, id, on, days } => extras::pin(ctx, client, chat, id, on, days).await?,
        Cmd::SetTimer { chat, secs } => extras::set_timer(ctx, client, chat, secs).await?,
        Cmd::Block { jid, on } => extras::block(ctx, client, jid, on).await?,
        Cmd::SetMyPhoto(p) => extras::set_my_photo(ctx, client, p).await?,
        Cmd::CreateGroup { name, members, photo } => extras::create_group(ctx, client, name, members, photo).await?,
        Cmd::EditGroup { jid, edit } => extras::edit_group(ctx, client, jid, edit).await?,
        Cmd::FetchPrivacy => extras::fetch_privacy(ctx, client).await?,
        Cmd::SetPrivacy { category, value } => extras::set_privacy(ctx, client, category, value).await?,
        Cmd::ImportPack(path) => {
            let c2 = ctx.clone();
            let n = tokio::task::spawn_blocking(move || extras::import_pack(&c2, path)).await??;
            ctx.send(UiEvent::Toast(format!("Imported {n} stickers")));
            ctx.send(UiEvent::StickersChanged);
        }
        Cmd::RemovePack(id) => {
            crate::db_extra::remove_pack(&ctx.db.lock(), id)?;
            ctx.send(UiEvent::StickersChanged);
        }
        Cmd::FetchPreview(url) => {
            let u2 = url.clone();
            if let Ok(Ok(p)) = tokio::task::spawn_blocking(move || extras::fetch_link_preview(&u2)).await {
                ctx.send(UiEvent::LinkPreview { url, title: p.title, descr: p.descr, thumb: p.thumb });
            }
        }
        Cmd::SetMuted(m) => {
            if let Some(a) = ctx.calls.lock().active.as_ref() {
                a.handle.set_muted(m);
            }
        }
        Cmd::FetchAvatar(jid) => fetch_avatar(ctx, client, jid).await?,
        Cmd::FullAvatar(jid_s) => {
            let jid: Jid = jid_s.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
            let pic = client.contacts().get_profile_picture(&jid, false).await.ok().flatten();
            let path = match pic {
                Some(pic) => {
                    let path = ctx.media_dir.join("avatars").join(format!("{}-{}-full.jpg", sanitize(&jid_s), sanitize(&pic.id)));
                    if !path.exists() {
                        let url = pic.url.clone();
                        let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
                            let mut resp = ureq::get(&url).call().map_err(|e| anyhow!("{e}"))?;
                            resp.body_mut().read_to_vec().map_err(|e| anyhow!("{e}"))
                        })
                        .await??;
                        tokio::fs::write(&path, &bytes).await?;
                    }
                    Some(path.to_string_lossy().to_string())
                }
                None => None,
            };
            ctx.send(UiEvent::FullAvatar { jid: jid_s, path });
        }
    }
    Ok(())
}

fn raw_chat(ctx: &Arc<Ctx>, chat: &str) -> Result<Jid> {
    let raw = db::chat_info(&ctx.db.lock(), chat)?.map(|c| c.0).unwrap_or_else(|| chat.to_string());
    raw.parse().map_err(|e| anyhow!("bad jid {raw}: {e:?}"))
}

fn message_key(ctx: &Arc<Ctx>, client: &Client, chat: &str, id: &str) -> Result<wa::MessageKey> {
    let to = raw_chat(ctx, chat)?;
    let (from_me, sender_raw, ..) = db::message_ref(&ctx.db.lock(), chat, id).ok_or_else(|| anyhow!("unknown message"))?;
    let _ = client;
    Ok(wa::MessageKey {
        remote_jid: Some(to.to_string()),
        from_me: Some(from_me),
        id: Some(id.to_string()),
        participant: (to.is_group() && !from_me && !sender_raw.is_empty()).then_some(sender_raw),
        ..Default::default()
    })
}

/// The wa::Message to embed when quoting/forwarding a stored message.
fn stored_message(ctx: &Arc<Ctx>, chat: &str, id: &str) -> Result<(wa::Message, String, bool, String)> {
    let (from_me, sender_raw, _, text, kind) = db::message_ref(&ctx.db.lock(), chat, id).ok_or_else(|| anyhow!("unknown message"))?;
    let blob = db::get_media_blob(&ctx.db.lock(), chat, id)?;
    let msg = match blob {
        Some((_, b)) => decode_msg(&b)?,
        None => wa::Message { conversation: Some(text.clone()), ..Default::default() },
    };
    Ok((msg, sender_raw, from_me, kind))
}

/// What a reply carries of the message it answers.
struct QuoteFor {
    info: wa::ContextInfo,
    id: String,
    sender: String,
    text: String,
}

fn quote_for(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: &str, qid: &str) -> Option<QuoteFor> {
    let (qmsg, sender_raw, from_me, _) = stored_message(ctx, chat, qid).ok()?;
    let me = client.pn().map(|j| j.to_non_ad().to_string()).unwrap_or_default();
    let sender = if from_me { me } else if sender_raw.is_empty() { chat.to_string() } else { sender_raw };
    let text = match parse_message(&qmsg) {
        Parsed::Show(ex) => preview(ex.kind, &ex.text),
        _ => String::new(),
    };
    Some(QuoteFor { info: whatsapp_rust::wacore::proto_helpers::build_quote_context(qid.to_string(), sender.clone(), &qmsg), id: qid.to_string(), sender, text })
}

async fn send_text(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, text: String, reply_to: Option<String>, mentions: Vec<String>, link: Option<LinkPreviewData>) -> Result<()> {
    let tmp = insert_pending(ctx, &chat, "text", &text, None, None, None)?;
    let timer = crate::db_extra::timer(&ctx.db.lock(), &chat);
    let to: Jid = chat.parse().map_err(|e| anyhow!("bad jid {chat}: {e:?}"))?;
    let mut ci = wa::ContextInfo::default();
    let mut has_ci = false;
    if let Some(qid) = &reply_to
        && let Some(q) = quote_for(ctx, client, &chat, qid)
    {
        ci = q.info;
        has_ci = true;
        db::set_quote(&ctx.db.lock(), &chat, &tmp, &q.id, &q.sender, &q.text, false)?;
    }
    if !mentions.is_empty() {
        ci.mentioned_jid = mentions;
        has_ci = true;
    }
    if timer > 0 {
        ci.expiration = Some(timer);
        has_ci = true;
    }
    let msg = if has_ci || link.is_some() {
        let mut x = wa::message::ExtendedTextMessage { text: Some(text), context_info: if has_ci { MessageField::some(ci) } else { MessageField::none() }, ..Default::default() };
        if let Some(p) = &link {
            x.matched_text = Some(p.url.clone());
            x.title = Some(p.title.clone());
            x.description = Some(p.descr.clone());
            x.jpeg_thumbnail = p.thumb.clone();
            x.preview_type = Some(wa::message::extended_text_message::PreviewType::None);
        }
        wa::Message { extended_text_message: MessageField::some(x), ..Default::default() }
    } else {
        wa::Message { conversation: Some(text), ..Default::default() }
    };
    let res = client.send_message(to, msg).await;
    let real_id = res.as_ref().ok().map(|r| r.message_id.clone());
    finish_pending(ctx, &chat, &tmp, real_id.as_deref())?;
    if let (Some(p), Some(id)) = (link, real_id) {
        crate::db_extra::save_preview(&ctx.db.lock(), &chat, &id, &crate::db_extra::LinkPreview { url: p.url, title: p.title, descr: p.descr, thumb: p.thumb })?;
        ctx.send(UiEvent::ChatChanged(chat.clone()));
    }
    res.map_err(|e| anyhow!("send failed: {e}"))?;
    Ok(())
}

/// Forward a message. Media with a local copy is re-uploaded (old CDN links expire);
/// otherwise the original media reference is reused.
async fn forward(ctx: &Arc<Ctx>, client: &Arc<Client>, from_chat: String, id: String, to: Vec<String>) -> Result<()> {
    let (mut msg, _, _, kind) = stored_message(ctx, &from_chat, &id)?;
    let local = db::get_message(&ctx.db.lock(), &from_chat, &id)?.and_then(|m| m.media_path).filter(|p| Path::new(p).exists());
    for chat in to {
        if let Some(path) = &local
            && matches!(kind.as_str(), "image" | "document")
        {
            send_file(ctx, client, chat.clone(), PathBuf::from(path), String::new(), false, None, vec![]).await?;
            continue;
        }
        if kind == "text" {
            let text = msg.conversation.clone().unwrap_or_default();
            msg = wa::Message {
                extended_text_message: MessageField::some(wa::message::ExtendedTextMessage {
                    text: Some(text),
                    context_info: MessageField::some(wa::ContextInfo { is_forwarded: Some(true), forwarding_score: Some(1), ..Default::default() }),
                    ..Default::default()
                }),
                ..Default::default()
            };
        }
        let blob = msg.encode_to_vec();
        let out = with_sound(msg.clone(), &chat);
        let label = db::message_ref(&ctx.db.lock(), &from_chat, &id).map(|r| r.3).unwrap_or_default();
        let tmp = insert_pending(ctx, &chat, &kind, &label, None, local.as_deref(), (kind != "text").then_some(blob.as_slice()))?;
        db::set_quote(&ctx.db.lock(), &chat, &tmp, "", "", "", true)?;
        let dest: Jid = chat.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
        let res = client.send_message(dest, out).await;
        finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
        res.map_err(|e| anyhow!("forward failed: {e}"))?;
    }
    Ok(())
}

fn insert_pending(
    ctx: &Arc<Ctx>,
    chat: &str,
    kind: &str,
    text: &str,
    thumb: Option<&[u8]>,
    media_path: Option<&str>,
    media: Option<&[u8]>,
) -> Result<String> {
    let tmp = format!("pending-{}-{}", now(), ctx.pending_seq.fetch_add(1, Ordering::Relaxed));
    let ts = now();
    {
        let conn = ctx.db.lock();
        db::ensure_chat(&conn, chat, chat, chat.ends_with("@g.us"))?;
        db::insert_message(
            &conn,
            &NewMsg {
                chat,
                id: &tmp,
                sender: "",
                sender_raw: "",
                sender_name: "",
                from_me: true,
                ts,
                kind,
                text,
                media,
                thumb,
                media_path,
                status: db::ST_PENDING,
            },
        )?;
        db::touch_chat(&conn, chat, ts, &preview(kind, text), 0)?;
    }
    ctx.send(UiEvent::ChatChanged(chat.to_string()));
    ctx.send(UiEvent::ChatsChanged);
    Ok(tmp)
}

fn finish_pending(ctx: &Arc<Ctx>, chat: &str, tmp: &str, real: Option<&str>) -> Result<()> {
    let status = if real.is_some() { db::ST_SENT } else { db::ST_FAILED };
    db::replace_pending(&ctx.db.lock(), chat, tmp, real, status)?;
    ctx.send(UiEvent::ChatChanged(chat.to_string()));
    Ok(())
}

fn make_thumb(data: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(data).ok()?;
    let (w, h) = (img.width(), img.height());
    let t = img.thumbnail(96, 96).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 60).encode_image(&t).ok()?;
    Some((out, w, h))
}

async fn send_simple(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: &str, msg: wa::Message, kind: &str, label: &str) -> Result<()> {
    let tmp = insert_pending(ctx, chat, kind, label, None, None, None)?;
    let to: Jid = chat.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
    let res = client.send_message(to, msg).await;
    finish_pending(ctx, chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
    res.map_err(|e| anyhow!("send failed: {e}"))?;
    Ok(())
}

async fn send_document(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, path: PathBuf) -> Result<()> {
    // Same as send_file's document branch, forced for any file type.
    let data = tokio::fs::read(&path).await?;
    let mime = mime_guess::from_path(&path).first_or_octet_stream().essence_str().to_string();
    let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let local = ctx.media_dir.join(format!("out-{}-{}", now(), sanitize(&file_name)));
    let _ = tokio::fs::copy(&path, &local).await;
    let tmp = insert_pending(ctx, &chat, "document", &file_name, None, Some(&local.to_string_lossy()), None)?;
    let len = data.len() as u64;
    let up = match client.upload(data, MediaType::Document, Default::default()).await {
        Ok(u) => u,
        Err(e) => {
            finish_pending(ctx, &chat, &tmp, None)?;
            return Err(anyhow!("upload: {e}"));
        }
    };
    let msg = wa::Message {
        document_message: MessageField::some(wa::message::DocumentMessage {
            url: Some(up.url),
            direct_path: Some(up.direct_path),
            media_key: Some(up.media_key.to_vec()),
            file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
            file_sha256: Some(up.file_sha256.to_vec()),
            file_length: Some(len),
            media_key_timestamp: Some(up.media_key_timestamp),
            mimetype: Some(mime),
            file_name: Some(file_name.clone()),
            title: Some(file_name),
            ..Default::default()
        }),
        ..Default::default()
    };
    let to: Jid = chat.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
    let res = client.send_message(to, msg).await;
    finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
    res.map_err(|e| anyhow!("send failed: {e}"))?;
    Ok(())
}

// ───────────── stickers with sound ─────────────

/// WhatsApp doesn't put sounds on stickers in channels and statuses.
fn takes_sound(chat: &str) -> bool {
    !(chat.ends_with("@newsletter") || chat.ends_with("@broadcast") || chat.ends_with("@bot"))
}

fn sound_mark(a: Option<&wa::message::AudioMessage>) -> String {
    a.map(|a| {
        let secs = a.seconds.unwrap_or(0);
        format!(" {SOUND_MARK} {}:{:02}", secs / 60, secs % 60)
    })
    .unwrap_or_default()
}

/// The form a sticker with a sound travels in: the same sticker in a wrapper of its own.
fn with_sound(mut msg: wa::Message, chat: &str) -> wa::Message {
    if let Some(s) = msg.sticker_message.as_option_mut()
        && !takes_sound(chat)
    {
        s.audio_message = MessageField::none();
    }
    if msg.sticker_message.as_option().is_none_or(|s| !s.audio_message.is_set()) {
        return msg;
    }
    let inner = wa::Message { sticker_message: std::mem::take(&mut msg.sticker_message), ..Default::default() };
    msg.audio_sticker_message = MessageField::some(wa::message::FutureProofMessage { message: MessageField::some(inner), ..Default::default() });
    msg
}

fn sound_file(ctx: &Ctx, sha: &[u8]) -> PathBuf {
    ctx.media_dir.join(format!("sticker-sound-{}.ogg", hex(sha)))
}

async fn upload_sound(ctx: &Arc<Ctx>, client: &Arc<Client>, ogg: Vec<u8>, seconds: u32, mime: Option<String>) -> Result<wa::message::AudioMessage> {
    let len = ogg.len() as u64;
    let up = client.upload(ogg.clone(), MediaType::Audio, Default::default()).await.map_err(|e| anyhow!("upload: {e}"))?;
    // our own copy, for playing it and for sending the sticker again
    let _ = tokio::fs::write(sound_file(ctx, &up.file_sha256), &ogg).await;
    Ok(wa::message::AudioMessage {
        url: Some(up.url),
        direct_path: Some(up.direct_path),
        media_key: Some(up.media_key.to_vec()),
        file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
        file_sha256: Some(up.file_sha256.to_vec()),
        file_length: Some(len),
        media_key_timestamp: Some(up.media_key_timestamp),
        mimetype: Some(mime.unwrap_or_else(|| "audio/ogg; codecs=opus".into())),
        seconds: Some(seconds.max(1)),
        ..Default::default()
    })
}

async fn ensure_sound(ctx: &Arc<Ctx>, client: &Arc<Client>, a: &wa::message::AudioMessage) -> Result<PathBuf> {
    let sha = a.file_sha256.as_ref().ok_or_else(|| anyhow!("the sound has no checksum"))?;
    let path = sound_file(ctx, sha);
    if !path.exists() {
        let msg = wa::Message { audio_message: MessageField::some(a.clone()), ..Default::default() };
        let (bytes, _, _) = download_msg(client, &msg).await?;
        tokio::fs::write(&path, &bytes).await?;
    }
    Ok(path)
}

/// The sound uploaded afresh (links on WhatsApp's servers expire).
async fn again_sound(ctx: &Arc<Ctx>, client: &Arc<Client>, a: &wa::message::AudioMessage) -> Result<wa::message::AudioMessage> {
    let ogg = tokio::fs::read(ensure_sound(ctx, client, a).await?).await?;
    upload_sound(ctx, client, ogg, a.seconds.unwrap_or(1), a.mimetype.clone()).await
}

/// Upload a sticker made in the creator; send it if a chat is given, and keep it in favourites.
async fn send_new_sticker(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: Option<String>, path: PathBuf, sound: Option<PathBuf>) -> Result<()> {
    let audio = match &sound {
        Some(s) => {
            let ogg = tokio::fs::read(s).await?;
            let pcm = voice::decode_ogg(&ogg)?;
            let secs = (pcm.len() as u32).div_ceil(16_000);
            Some(upload_sound(ctx, client, ogg, secs, None).await?)
        }
        None => None,
    };
    let mark = sound_mark(audio.as_ref());
    let data = tokio::fs::read(&path).await?;
    let animated = data.len() > 40 && data[..data.len().min(64)].windows(4).any(|w| w == b"ANIM" || w == b"VP8X") && data.windows(4).any(|w| w == b"ANMF");
    let len = data.len() as u64;
    let up = client.upload(data, MediaType::Sticker, Default::default()).await.map_err(|e| anyhow!("upload: {e}"))?;
    let sha = hex(&up.file_sha256);
    let msg = wa::Message {
        sticker_message: MessageField::some(wa::message::StickerMessage {
            url: Some(up.url),
            direct_path: Some(up.direct_path),
            media_key: Some(up.media_key.to_vec()),
            file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
            file_sha256: Some(up.file_sha256.to_vec()),
            file_length: Some(len),
            media_key_timestamp: Some(up.media_key_timestamp),
            mimetype: Some("image/webp".into()),
            width: Some(512),
            height: Some(512),
            is_animated: Some(animated),
            audio_message: audio.map(MessageField::some).unwrap_or_else(MessageField::none),
            ..Default::default()
        }),
        ..Default::default()
    };
    let blob = msg.encode_to_vec();
    let p = path.to_string_lossy().to_string();
    {
        let conn = ctx.db.lock();
        db::upsert_sticker(&conn, &sha, &blob, now(), None, true)?;
        db::set_sticker_path(&conn, &sha, &p)?;
        db::set_sticker_flag(&conn, &sha, "favorite", true)?;
    }
    ctx.send(UiEvent::StickersChanged);
    push_favorite(ctx, client, &sha, true).await;
    if let Some(chat) = chat {
        let tmp = insert_pending(ctx, &chat, "sticker", &mark, None, Some(&p), Some(&blob))?;
        let to: Jid = chat.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
        let res = client.send_message(to, with_sound(msg, &chat)).await;
        finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
        res.map_err(|e| anyhow!("send failed: {e}"))?;
    }
    Ok(())
}

/// A picture from the start of a video, so there's something to see before it's downloaded:
/// small JPEG, size and length.
async fn video_still(p: PathBuf) -> Option<(Vec<u8>, u32, u32, f64)> {
    tokio::task::spawn_blocking(move || {
        let secs = player::video_info(&p).ok()?.0;
        let (img, _) = player::frames(&p, 0.0, 0.1, 10.0, 1280).ok()?.into_iter().next()?;
        let (w, h) = img.dimensions();
        let mut out = Vec::new();
        let small = image::DynamicImage::ImageRgba8(img).thumbnail(160, 160).to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 65).encode_image(&small).ok()?;
        Some((out, w, h, secs))
    })
    .await
    .ok()?
}

/// Sounds phones play as they are.
fn sound_ready(p: &Path) -> bool {
    player::ends_in(p, &["mp3", "ogg", "opus", "oga", "amr", "aac"]) || (player::ends_in(p, &["m4a"]) && std::fs::read(p).is_ok_and(|b| b.windows(4).any(|w| w == b"mp4a")))
}

#[allow(clippy::too_many_arguments)]
async fn send_file(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, path: PathBuf, caption: String, view_once: bool, reply_to: Option<String>, mentions: Vec<String>) -> Result<()> {
    let timer = crate::db_extra::timer(&ctx.db.lock(), &chat);
    let quote = reply_to.and_then(|qid| quote_for(ctx, client, &chat, &qid));
    let ctxi = || {
        if timer == 0 && quote.is_none() && mentions.is_empty() {
            return MessageField::none();
        }
        let mut ci = quote.as_ref().map(|q| q.info.clone()).unwrap_or_default();
        ci.expiration = (timer > 0).then_some(timer);
        ci.mentioned_jid = mentions.clone();
        MessageField::some(ci)
    };
    let quoted = |tmp: &str| match &quote {
        Some(q) => db::set_quote(&ctx.db.lock(), &chat, tmp, &q.id, &q.sender, &q.text, false),
        None => Ok(()),
    };
    // videos and sounds other phones may not play become H.264 and AAC first
    let video = player::ends_in(&path, &player::VIDEOS);
    let sound = player::ends_in(&path, &player::SOUNDS);
    let mut path = path;
    let mut still = if video { video_still(path.clone()).await } else { None };
    let mut shown: Option<String> = None;
    let mut as_file = false;
    let p = path.clone();
    if (video || sound) && !tokio::task::spawn_blocking(move || if video { player::phone_ready(&p) } else { sound_ready(&p) }).await? {
        if video {
            // it's in the chat right away, however long that takes
            let tmp = insert_pending(ctx, &chat, if view_once { "vo_video" } else { "video" }, &caption, still.as_ref().map(|s| s.0.as_slice()), Some(&path.to_string_lossy()), None)?;
            quoted(&tmp)?;
            shown = Some(tmp);
        }
        let (from, name) = (path.clone(), path.file_stem().map(|n| sanitize(&n.to_string_lossy())).unwrap_or_else(|| "video".into()));
        let done = tokio::task::spawn_blocking(move || {
            let dir = std::env::temp_dir().join("LiteWA").join("sending");
            std::fs::create_dir_all(&dir)?;
            let to = dir.join(format!("{name}-{}.{}", chrono::Utc::now().timestamp_millis(), if video { "mp4" } else { "m4a" }));
            let t = std::time::Instant::now();
            crate::mf::convert(&from, &to, 1280, &AtomicBool::new(false), &|_| {}).inspect_err(|_| {
                let _ = std::fs::remove_file(&to);
            })?;
            log::info!("converted for sending in {:.1?}", t.elapsed());
            anyhow::Ok(to)
        })
        .await?;
        match done {
            Ok(p) => path = p,
            Err(e) => {
                // it still arrives, as a file to open with something else
                log::warn!("sending {} as a file: {e:#}", path.display());
                ctx.send(UiEvent::Toast(format!("This {} couldn't be converted ({e}), so it goes as a file.", if video { "video" } else { "sound" })));
                as_file = true;
                still = None;
            }
        }
    }
    let data = tokio::fs::read(&path).await.with_context(|| format!("reading {}", path.display()))?;
    let mime = mime_guess::from_path(&path).first_or_octet_stream().essence_str().to_string();
    let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let is_image = !as_file && matches!(mime.as_str(), "image/jpeg" | "image/png" | "image/webp");
    let to: Jid = chat.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;

    // Keep a local copy so our own bubble can show the full file without re-downloading.
    let local = ctx.media_dir.join(format!("out-{}-{}", now(), sanitize(&file_name)));
    let _ = tokio::fs::copy(&path, &local).await;
    let local_s = local.to_string_lossy().to_string();

    if is_image {
        let d2 = data.clone();
        let thumb = tokio::task::spawn_blocking(move || make_thumb(&d2)).await?;
        let tmp = insert_pending(ctx, &chat, if view_once { "vo_image" } else { "image" }, &caption, thumb.as_ref().map(|t| t.0.as_slice()), Some(&local_s), None)?;
        quoted(&tmp)?;
        let len = data.len() as u64;
        let up = match client.upload(data, MediaType::Image, Default::default()).await {
            Ok(u) => u,
            Err(e) => {
                finish_pending(ctx, &chat, &tmp, None)?;
                return Err(anyhow!("upload: {e}"));
            }
        };
        let msg = wa::Message {
            image_message: MessageField::some(wa::message::ImageMessage {
                url: Some(up.url),
                direct_path: Some(up.direct_path),
                media_key: Some(up.media_key.to_vec()),
                file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
                file_sha256: Some(up.file_sha256.to_vec()),
                file_length: Some(len),
                media_key_timestamp: Some(up.media_key_timestamp),
                mimetype: Some(mime),
                width: thumb.as_ref().map(|t| t.1),
                height: thumb.as_ref().map(|t| t.2),
                jpeg_thumbnail: thumb.map(|t| t.0),
                caption: (!caption.is_empty()).then_some(caption),
                view_once: view_once.then_some(true),
                context_info: ctxi(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let res = client.send_message(to, msg).await;
        finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
        res.map_err(|e| anyhow!("send failed: {e}"))?;
    } else if !as_file && (video || sound) {
        let is_video = video;
        let mime = if video { "video/mp4".to_string() } else if mime == "audio/m4a" || mime == "audio/x-m4a" { "audio/mp4".into() } else { mime };
        let kind = if is_video { if view_once { "vo_video" } else { "video" } } else { "audio" };
        let tmp = match shown.take() {
            Some(t) => {
                db::set_media_path(&ctx.db.lock(), &chat, &t, &local_s)?;
                t
            }
            None => {
                let t = insert_pending(ctx, &chat, kind, &caption, still.as_ref().map(|s| s.0.as_slice()), Some(&local_s), None)?;
                quoted(&t)?;
                t
            }
        };
        let len = data.len() as u64;
        let up = match client.upload(data, if is_video { MediaType::Video } else { MediaType::Audio }, Default::default()).await {
            Ok(u) => u,
            Err(e) => {
                finish_pending(ctx, &chat, &tmp, None)?;
                return Err(anyhow!("upload: {e}"));
            }
        };
        let msg = if is_video {
            wa::Message {
                video_message: MessageField::some(wa::message::VideoMessage {
                    url: Some(up.url),
                    direct_path: Some(up.direct_path),
                    media_key: Some(up.media_key.to_vec()),
                    file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
                    file_sha256: Some(up.file_sha256.to_vec()),
                    file_length: Some(len),
                    media_key_timestamp: Some(up.media_key_timestamp),
                    mimetype: Some(mime),
                    caption: (!caption.is_empty()).then_some(caption),
                    streaming_sidecar: up.streaming_sidecar,
                    seconds: still.as_ref().map(|s| s.3.round() as u32),
                    width: still.as_ref().map(|s| s.1),
                    height: still.as_ref().map(|s| s.2),
                    jpeg_thumbnail: still.map(|s| s.0),
                    view_once: view_once.then_some(true),
                    context_info: ctxi(),
                    ..Default::default()
                }),
                ..Default::default()
            }
        } else {
            wa::Message {
                audio_message: MessageField::some(wa::message::AudioMessage {
                    url: Some(up.url),
                    direct_path: Some(up.direct_path),
                    media_key: Some(up.media_key.to_vec()),
                    file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
                    file_sha256: Some(up.file_sha256.to_vec()),
                    file_length: Some(len),
                    media_key_timestamp: Some(up.media_key_timestamp),
                    mimetype: Some(mime),
                    ptt: Some(false),
                    context_info: ctxi(),
                    ..Default::default()
                }),
                ..Default::default()
            }
        };
        let res = client.send_message(to, msg).await;
        finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
        res.map_err(|e| anyhow!("send failed: {e}"))?;
    } else {
        let label = if caption.is_empty() { file_name.clone() } else { format!("{file_name}\n{caption}") };
        let tmp = match shown.take() {
            Some(t) => {
                // it was shown as a video so far
                ctx.db.lock().execute("UPDATE messages SET kind = 'document', text = ?3, thumb = NULL, media_path = ?4 WHERE chat = ?1 AND id = ?2", rusqlite::params![chat, t, label, local_s])?;
                ctx.send(UiEvent::ChatChanged(chat.clone()));
                t
            }
            None => {
                let t = insert_pending(ctx, &chat, "document", &label, None, Some(&local_s), None)?;
                quoted(&t)?;
                t
            }
        };
        let len = data.len() as u64;
        let up = match client.upload(data, MediaType::Document, Default::default()).await {
            Ok(u) => u,
            Err(e) => {
                finish_pending(ctx, &chat, &tmp, None)?;
                return Err(anyhow!("upload: {e}"));
            }
        };
        let msg = wa::Message {
            document_message: MessageField::some(wa::message::DocumentMessage {
                url: Some(up.url),
                direct_path: Some(up.direct_path),
                media_key: Some(up.media_key.to_vec()),
                file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
                file_sha256: Some(up.file_sha256.to_vec()),
                file_length: Some(len),
                media_key_timestamp: Some(up.media_key_timestamp),
                mimetype: Some(mime),
                file_name: Some(file_name.clone()),
                title: Some(file_name),
                caption: (!caption.is_empty()).then_some(caption),
                context_info: ctxi(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let res = client.send_message(to, msg).await;
        finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
        res.map_err(|e| anyhow!("send failed: {e}"))?;
    }
    Ok(())
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect()
}

/// Download any media message. If the CDN copy expired (403/404/410), ask the sender's phone to
/// re-upload it (WhatsApp's "media retry"), patch the path and try again.
async fn download(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: &str, id: &str) -> Result<()> {
    download_with(ctx, client, chat, id, true).await
}

fn friendly_err(e: &anyhow::Error) -> String {
    let s = format!("{e:#}");
    if s.contains("timed out") && s.contains("retry") {
        "This file expired on WhatsApp's servers and the sender's phone didn't re-upload it (it may be offline, or the file is gone from their phone).".into()
    } else if is_expired(e) {
        "This file is no longer available on WhatsApp's servers.".into()
    } else {
        s
    }
}

/// `allow_retry`: only manual downloads ask the sender's phone to re-upload expired media
/// (that request can take ~30 s to time out, so auto-downloads skip it).
async fn download_with(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: &str, id: &str, allow_retry: bool) -> Result<()> {
    let Some((_kind, blob)) = db::get_media_blob(&ctx.db.lock(), chat, id)? else {
        return Err(anyhow!("no media for this message"));
    };
    let mut msg = decode_msg(&blob)?;
    let (bytes, ext, name) = match download_msg(client, &msg).await {
        Ok(x) => x,
        Err(e) if is_expired(&e) && allow_retry => {
            log::info!("media {id} expired ({e:#}); requesting re-upload");
            let (raw_chat, from_me, participant) = {
                let conn = ctx.db.lock();
                let raw = db::chat_info(&conn, chat)?.map(|c| c.0).unwrap_or_else(|| chat.to_string());
                let (from_me, p) = db::message_sender_raw(&conn, chat, id).unwrap_or((false, String::new()));
                (raw, from_me, p)
            };
            let key = media_key(&msg).ok_or_else(|| anyhow!("media has no key"))?;
            let chat_jid: Jid = raw_chat.parse().map_err(|e| anyhow!("{e:?}"))?;
            let pj = participant.parse::<Jid>().ok().filter(|_| chat_jid.is_group());
            let req = whatsapp_rust::features::MediaReuploadRequest {
                msg_id: id,
                chat_jid: &chat_jid,
                media_key: &key,
                is_from_me: from_me,
                participant: pj.as_ref(),
            };
            match client.media_reupload().request(&req).await {
                Ok(whatsapp_rust::features::MediaRetryResult::Success { direct_path }) => {
                    set_direct_path(&mut msg, direct_path);
                    db::update_media_proto(&ctx.db.lock(), chat, id, &msg.encode_to_vec())?;
                    download_msg(client, &msg).await?
                }
                Ok(other) => return Err(anyhow!("media is no longer available on WhatsApp's servers ({other:?})")),
                Err(e2) => return Err(anyhow!("media expired and the phone didn't re-upload it: {e2}")),
            }
        }
        Err(e) => return Err(e),
    };
    // photos/videos/documents go to the temp folder (a cache, not files on your PC);
    // stickers stay with the app data since the sticker tab reuses them
    let is_sticker = msg.sticker_message.as_option().is_some();
    let dir = if is_sticker { ctx.media_dir.clone() } else { temp_media_dir() };
    let path = match name {
        Some(n) => unique_path(&dir, &sanitize(&n)),
        None => dir.join(format!("{}.{ext}", sanitize(id))),
    };
    tokio::fs::write(&path, &bytes).await?;
    db::set_media_path(&ctx.db.lock(), chat, id, &path.to_string_lossy())?;
    if let Some(sha) = msg.sticker_message.as_option().and_then(|s| s.file_sha256.as_ref()) {
        let conn = ctx.db.lock();
        db::set_sticker_path(&conn, &hex(sha), &path.to_string_lossy())?;
        // keep the (possibly re-uploaded) proto so the tab can fetch it again later
        let m = wa::Message { sticker_message: msg.sticker_message.clone(), ..Default::default() };
        db::set_sticker_proto(&conn, &hex(sha), &m.encode_to_vec())?;
        drop(conn);
        ctx.send(UiEvent::StickersChanged);
    }
    ctx.send(UiEvent::MediaReady { chat: chat.into(), id: id.into() });
    Ok(())
}

fn is_expired(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}");
    s.contains("403") || s.contains("404") || s.contains("410")
}

fn decode_msg(blob: &[u8]) -> Result<wa::Message> {
    <wa::Message as whatsapp_rust::waproto::buffa::Message>::decode(&mut &blob[..]).map_err(|e| anyhow!("decode: {e:?}"))
}

/// Old sticker/media records sometimes only carry the full URL; the downloader needs the
/// direct path, which is just the URL's path + query.
fn fill_direct_path(msg: &mut wa::Message) {
    macro_rules! fix {
        ($f:ident) => {
            if let Some(m) = msg.$f.as_option_mut()
                && m.direct_path.as_deref().is_none_or(str::is_empty)
                && let Some(url) = m.url.as_deref()
                && let Some(i) = url.find("://").and_then(|p| url[p + 3..].find('/').map(|q| p + 3 + q))
            {
                m.direct_path = Some(url[i..].to_string());
            }
        };
    }
    fix!(image_message);
    fix!(video_message);
    fix!(audio_message);
    fix!(document_message);
    fix!(sticker_message);
}

/// (bytes, extension, original file name for documents)
async fn download_msg(client: &Client, msg: &wa::Message) -> Result<(Vec<u8>, String, Option<String>)> {
    let mut fixed = msg.clone();
    fill_direct_path(&mut fixed);
    let msg = &fixed;
    if let Some(m) = msg.image_message.as_option() {
        Ok((client.download(m).await?, ext_for(m.mimetype.as_deref(), "jpg"), None))
    } else if let Some(m) = msg.sticker_message.as_option() {
        Ok((client.download(m).await?, "webp".into(), None))
    } else if let Some(m) = msg.video_message.as_option() {
        Ok((client.download(m).await?, ext_for(m.mimetype.as_deref(), "mp4"), None))
    } else if let Some(m) = msg.audio_message.as_option() {
        Ok((client.download(m).await?, ext_for(m.mimetype.as_deref(), "ogg"), None))
    } else if let Some(m) = msg.document_message.as_option() {
        let name = m.file_name.clone().unwrap_or_else(|| format!("document.{}", ext_for(m.mimetype.as_deref(), "bin")));
        Ok((client.download(m).await?, String::new(), Some(name)))
    } else {
        Err(anyhow!("unsupported media"))
    }
}

fn media_key(msg: &wa::Message) -> Option<Vec<u8>> {
    msg.image_message.as_option().and_then(|m| m.media_key.clone())
        .or_else(|| msg.video_message.as_option().and_then(|m| m.media_key.clone()))
        .or_else(|| msg.audio_message.as_option().and_then(|m| m.media_key.clone()))
        .or_else(|| msg.document_message.as_option().and_then(|m| m.media_key.clone()))
        .or_else(|| msg.sticker_message.as_option().and_then(|m| m.media_key.clone()))
}

fn set_direct_path(msg: &mut wa::Message, p: String) {
    macro_rules! patch {
        ($f:ident) => {
            if let Some(m) = msg.$f.as_option_mut() {
                m.direct_path = Some(p.clone());
                m.url = None;
            }
        };
    }
    patch!(image_message);
    patch!(video_message);
    patch!(audio_message);
    patch!(document_message);
    patch!(sticker_message);
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn remember_sticker(ctx: &Arc<Ctx>, msg: &wa::Message, ts: i64, origin: Option<(&str, &str)>, mine: bool) {
    if let Some(st) = msg.sticker_message.as_option()
        && let Some(sha) = st.file_sha256.as_ref()
        && st.is_lottie != Some(true)
    {
        let m = wa::Message { sticker_message: MessageField::some(st.clone()), ..Default::default() };
        let _ = db::upsert_sticker(&ctx.db.lock(), &hex(sha), &m.encode_to_vec(), ts, origin, mine);
        ctx.send(UiEvent::StickersChanged);
    }
}

/// Make sure we have the sticker file locally. Order: already downloaded → reuse the copy from
/// the chat message it came from → download from the CDN → if expired, ask the sender's phone to
/// re-upload (needs the original message). Stickers that can't be recovered are marked broken
/// and disappear from the tab instead of showing errors.
async fn ensure_sticker_file(ctx: &Arc<Ctx>, client: &Arc<Client>, sha: &str) -> Result<String> {
    if let Some(p) = db::sticker_path(&ctx.db.lock(), sha).filter(|p| Path::new(p).exists()) {
        return Ok(p);
    }
    let origin = db::sticker_origin(&ctx.db.lock(), sha);
    if let Some((chat, id)) = &origin
        && let Ok(Some(m)) = db::get_message(&ctx.db.lock(), chat, id)
        && let Some(p) = m.media_path.filter(|p| Path::new(p).exists())
    {
        db::set_sticker_path(&ctx.db.lock(), sha, &p)?;
        return Ok(p);
    }
    let Some(blob) = db::sticker_proto(&ctx.db.lock(), sha)? else { return Err(anyhow!("unknown sticker")) };
    let msg = decode_msg(&blob)?;
    // A few CDN downloads at a time; opening the sticker tab used to fire dozens at once.
    static CDN: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
    let direct = {
        let _permit = CDN.acquire().await;
        download_msg(client, &msg).await
    };
    let bytes = match direct {
        Ok((b, _, _)) => b,
        Err(e) => {
            // Through the original message we can ask the phone to re-upload (media retry).
            // WhatsApp rate-limits those (429 rate-overlimit), so: one at a time, spaced out,
            // and back off + try again when we hit the limit.
            static RETRY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
            if let Some((chat, id)) = origin {
                for attempt in 0..4u64 {
                    let res = {
                        let _permit = RETRY.acquire().await;
                        let r = download(ctx, client, &chat, &id).await;
                        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                        r
                    };
                    match res {
                        Ok(_) => {
                            if let Some(p) = db::sticker_path(&ctx.db.lock(), sha).filter(|p| Path::new(p).exists()) {
                                return Ok(p);
                            }
                            break;
                        }
                        Err(e2) if format!("{e2:#}").contains("429") || format!("{e2:#}").contains("rate-overlimit") => {
                            tokio::time::sleep(std::time::Duration::from_secs(15 * (attempt + 1))).await;
                        }
                        Err(_) => break,
                    }
                }
            }
            // Only give up for good when the CDN says it's gone; network hiccups retry next launch.
            if is_expired(&e) {
                db::set_sticker_flag(&ctx.db.lock(), sha, "broken", true)?;
                ctx.send(UiEvent::StickersChanged);
            }
            return Err(anyhow!("sticker no longer available: {e:#}"));
        }
    };
    let path = ctx.media_dir.join(format!("sticker-{sha}.webp"));
    tokio::fs::write(&path, &bytes).await?;
    let p = path.to_string_lossy().to_string();
    db::set_sticker_path(&ctx.db.lock(), sha, &p)?;
    Ok(p)
}

/// Send a sticker. The file is re-uploaded each time (stickers are tiny), so the recipient never
/// gets a dead CDN link even when the sticker is months old. That's what the phone app does too.
async fn send_sticker(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, sha: String) -> Result<()> {
    let Some(blob) = db::sticker_proto(&ctx.db.lock(), &sha)? else { return Err(anyhow!("unknown sticker")) };
    let orig = decode_msg(&blob)?;
    let Some(orig_st) = orig.sticker_message.as_option().cloned() else { return Err(anyhow!("not a sticker")) };
    let path = ensure_sticker_file(ctx, client, &sha).await?;
    let data = tokio::fs::read(&path).await?;
    let sound = orig_st.audio_message.as_option().cloned().filter(|_| takes_sound(&chat));
    let tmp = insert_pending(ctx, &chat, "sticker", &sound_mark(sound.as_ref()), None, Some(&path), Some(&blob))?;
    let audio = match &sound {
        Some(a) => match again_sound(ctx, client, a).await {
            Ok(a) => Some(a),
            Err(e) => {
                log::warn!("sticker goes without its sound: {e:#}");
                None
            }
        },
        None => None,
    };
    let len = data.len() as u64;
    let up = match client.upload(data, MediaType::Sticker, Default::default()).await {
        Ok(u) => u,
        Err(e) => {
            finish_pending(ctx, &chat, &tmp, None)?;
            return Err(anyhow!("upload: {e}"));
        }
    };
    let msg = wa::Message {
        sticker_message: MessageField::some(wa::message::StickerMessage {
            url: Some(up.url),
            direct_path: Some(up.direct_path),
            media_key: Some(up.media_key.to_vec()),
            file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
            file_sha256: Some(up.file_sha256.to_vec()),
            file_length: Some(len),
            media_key_timestamp: Some(up.media_key_timestamp),
            mimetype: orig_st.mimetype.clone().or_else(|| Some("image/webp".into())),
            width: orig_st.width,
            height: orig_st.height,
            is_animated: orig_st.is_animated,
            png_thumbnail: orig_st.png_thumbnail.clone(),
            audio_message: audio.or(orig_st.audio_message.as_option().cloned()).map(MessageField::some).unwrap_or_else(MessageField::none),
            ..Default::default()
        }),
        ..Default::default()
    };
    let to: Jid = chat.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
    let res = client.send_message(to, with_sound(msg.clone(), &chat)).await;
    finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
    if let Ok(r) = &res {
        // the fresh upload is the best copy to keep for next time
        let conn = ctx.db.lock();
        db::set_sticker_proto(&conn, &sha, &msg.encode_to_vec())?;
        db::update_media_proto(&conn, &chat, &r.message_id, &msg.encode_to_vec())?;
    }
    db::touch_sticker(&ctx.db.lock(), &sha, now())?;
    ctx.send(UiEvent::StickersChanged);
    res.map_err(|e| anyhow!("send failed: {e}"))?;
    Ok(())
}

async fn download_sticker(ctx: &Arc<Ctx>, client: &Arc<Client>, sha: String) -> Result<()> {
    match ensure_sticker_file(ctx, client, &sha).await {
        Ok(_) => ctx.send(UiEvent::StickersChanged),
        Err(e) => {
            log::info!("sticker {sha}: {e:#}");
            ctx.send(UiEvent::StickerFailed(sha));
        }
    }
    Ok(())
}

/// The wave the sender's phone put into a voice message (`media`: the stored message).
pub fn sent_waveform(media: &[u8]) -> Option<Vec<u8>> {
    wa::Message::decode_from_slice(media).ok()?.audio_message.as_option()?.waveform.as_ref().map(|w| w.to_vec())
}

async fn send_voice(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, note: voice::VoiceNote) -> Result<()> {
    let local = ctx.media_dir.join(format!("out-voice-{}.ogg", now()));
    tokio::fs::write(&local, &note.ogg).await?;
    let label = format!("{}:{:02}", note.seconds / 60, note.seconds % 60);
    let tmp = insert_pending(ctx, &chat, "voice", &label, None, Some(&local.to_string_lossy()), None)?;
    let len = note.ogg.len() as u64;
    let up = match client.upload(note.ogg, MediaType::Audio, Default::default()).await {
        Ok(u) => u,
        Err(e) => {
            finish_pending(ctx, &chat, &tmp, None)?;
            return Err(anyhow!("upload: {e}"));
        }
    };
    let msg = wa::Message {
        audio_message: MessageField::some(wa::message::AudioMessage {
            url: Some(up.url),
            direct_path: Some(up.direct_path),
            media_key: Some(up.media_key.to_vec()),
            file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
            file_sha256: Some(up.file_sha256.to_vec()),
            file_length: Some(len),
            media_key_timestamp: Some(up.media_key_timestamp),
            mimetype: Some("audio/ogg; codecs=opus".into()),
            seconds: Some(note.seconds),
            ptt: Some(true),
            waveform: Some(note.waveform),
            streaming_sidecar: up.streaming_sidecar,
            ..Default::default()
        }),
        ..Default::default()
    };
    let to: Jid = chat.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
    let res = client.send_message(to, msg).await;
    finish_pending(ctx, &chat, &tmp, res.as_ref().ok().map(|r| r.message_id.as_str()))?;
    res.map_err(|e| anyhow!("send failed: {e}"))?;
    Ok(())
}

// ───────────── status / channels / info ─────────────

async fn handle_status(ctx: &Arc<Ctx>, client: &Arc<Client>, msg: &wa::Message, info: &MessageInfo) -> Result<()> {
    let sender = norm(client, &info.source.sender).await.to_string();
    if !info.push_name.is_empty() {
        let conn = ctx.db.lock();
        if db::contact_name(&conn, &sender).is_none() {
            db::upsert_push_name(&conn, &sender, &info.push_name)?;
        }
    }
    let base = msg.get_base_message();
    if let Some(p) = base.protocol_message.as_option() {
        if let Some(k) = p.key.as_option().and_then(|k| k.id.clone()) {
            db::delete_status(&ctx.db.lock(), &k)?;
            ctx.send(UiEvent::StatusesChanged);
        }
        return Ok(());
    }
    let ts = info.timestamp.timestamp();
    let bg = base.extended_text_message.as_option().and_then(|t| t.background_argb).map(|v| v as i64);
    match parse_message(msg) {
        Parsed::Show(ex) if matches!(ex.kind, "text" | "image" | "video") => {
            let proto = ex.keep_proto.then(|| base.encode_to_vec());
            db::insert_status(&ctx.db.lock(), &info.id, &sender, ts, ex.kind, &ex.text, bg, proto.as_deref(), ex.thumb.as_deref())?;
            ctx.send(UiEvent::StatusesChanged);
        }
        _ => {}
    }
    Ok(())
}

async fn download_status(ctx: &Arc<Ctx>, client: &Arc<Client>, id: String) -> Result<()> {
    let Some(blob) = db::status_media(&ctx.db.lock(), &id)? else { return Ok(()) };
    let msg = decode_msg(&blob)?;
    let (bytes, ext, _) = download_msg(client, &msg).await?;
    let path = ctx.media_dir.join(format!("status-{}.{ext}", sanitize(&id)));
    tokio::fs::write(&path, &bytes).await?;
    db::set_status_path(&ctx.db.lock(), &id, &path.to_string_lossy())?;
    ctx.send(UiEvent::StatusMediaReady(id));
    Ok(())
}

async fn sync_channels(ctx: &Arc<Ctx>, client: &Arc<Client>) -> Result<()> {
    // The "all subscribed" query is rejected by WhatsApp's servers for some accounts (400 Bad
    // Request); fall back to asking for each channel we already know about, one by one.
    let list = match client.newsletter().list_subscribed().await {
        Ok(l) => l,
        Err(e) => {
            log::warn!("channel list: {e:?}; falling back to per-channel lookups");
            let known: Vec<String> = db::newsletter_jids(&ctx.db.lock())?;
            let mut out = vec![];
            for j in known {
                let Ok(jid) = j.parse::<Jid>() else { continue };
                match client.newsletter().get_metadata(&jid).await {
                    Ok(m) => out.push(m),
                    Err(e) => log::warn!("channel {j}: {e:?}"),
                }
            }
            out
        }
    };
    let mut pics = vec![];
    {
        let conn = ctx.db.lock();
        for n in &list {
            let j = n.jid.to_string();
            db::ensure_chat(&conn, &j, &j, false)?;
            if !n.name.trim().is_empty() {
                db::set_chat_name(&conn, &j, &n.name)?;
            }
            db::set_group_meta(&conn, &j, None, false, n.description.as_deref())?;
            if let Some(u) = n.preview_url.clone().or(n.picture_url.clone()) {
                pics.push((j, u));
            }
        }
    }
    ctx.send(UiEvent::ChatsChanged);
    // channel pictures come with the metadata, not from the profile-picture query
    for (j, url) in pics {
        let path = ctx.media_dir.join("avatars").join(format!("{}-ch.jpg", sanitize(&j)));
        let u = if url.starts_with("http") { url } else { format!("https://mmg.whatsapp.net{url}") };
        let p2 = path.clone();
        let ok = tokio::task::spawn_blocking(move || -> Result<()> {
            let mut resp = ureq::get(&u).call().map_err(|e| anyhow!("{e}"))?;
            let bytes = resp.body_mut().read_to_vec().map_err(|e| anyhow!("{e}"))?;
            std::fs::write(&p2, bytes)?;
            Ok(())
        })
        .await;
        if matches!(ok, Ok(Ok(()))) {
            let p = path.to_string_lossy().to_string();
            db::set_avatar(&ctx.db.lock(), &j, Some("ch"), Some(&p), now() + 30 * 24 * 3600)?;
            ctx.send(UiEvent::AvatarReady { jid: j, path: Some(p) });
        }
    }
    Ok(())
}

async fn load_channel(ctx: &Arc<Ctx>, client: &Arc<Client>, jid_s: String) -> Result<()> {
    let jid: Jid = jid_s.parse().map_err(|e| anyhow!("{e:?}"))?;
    let msgs = client.newsletter().get_messages(jid, 40, None).await.map_err(|e| anyhow!("{e:?}"))?;
    {
        let conn = ctx.db.lock();
        for m in &msgs {
            let Some(msg) = m.message.as_ref() else { continue };
            let Parsed::Show(ex) = parse_message(msg) else { continue };
            let proto = ex.keep_proto.then(|| msg.get_base_message().encode_to_vec());
            let ts = m.timestamp as i64;
            if db::insert_message(
                &conn,
                &NewMsg {
                    chat: &jid_s,
                    id: &m.message_id,
                    sender: &jid_s,
                    sender_raw: &jid_s,
                    sender_name: "",
                    from_me: m.is_sender,
                    ts,
                    kind: ex.kind,
                    text: &ex.text,
                    media: proto.as_deref(),
                    thumb: ex.thumb.as_deref(),
                    media_path: None,
                    status: db::ST_SENT,
                },
            )? {
                db::touch_chat(&conn, &jid_s, ts, &preview(ex.kind, &ex.text), 0)?;
            }
        }
    }
    ctx.send(UiEvent::ChatChanged(jid_s));
    ctx.send(UiEvent::ChatsChanged);
    Ok(())
}

async fn group_info(ctx: &Arc<Ctx>, client: &Arc<Client>, jid_s: String) -> Result<()> {
    let jid: Jid = jid_s.parse().map_err(|e| anyhow!("{e:?}"))?;
    let meta = client.groups().get_metadata(&jid).await.map_err(|e| anyhow!("{e:?}"))?;
    let mut members = Vec::new();
    crate::db_extra::set_group_size(&ctx.db.lock(), &jid_s, meta.participants.len());
    for p in &meta.participants {
        if let Some(pn) = &p.phone_number
            && p.jid.is_lid()
        {
            crate::db_extra::save_lid(&ctx.db.lock(), &p.jid.to_non_ad().to_string(), &pn.to_non_ad().to_string());
        }
        let pj = p.phone_number.clone().unwrap_or_else(|| p.jid.clone());
        let j = norm(client, &pj).await.to_string();
        let name = {
            let conn = ctx.db.lock();
            db::contact_name(&conn, &j).unwrap_or_else(|| format!("+{}", j.split('@').next().unwrap_or("")))
        };
        members.push(Member { jid: j, name, admin: p.is_admin() });
    }
    let me = client.pn().map(|j| j.to_non_ad().to_string());
    members.sort_by_key(|m| (Some(&m.jid) != me.as_ref(), !m.admin, m.name.to_lowercase()));
    db::set_group_meta(&ctx.db.lock(), &jid_s, meta.parent_group_jid.as_ref().map(|p| p.to_non_ad().to_string()).as_deref(), meta.is_parent_group, meta.description.as_deref())?;
    ctx.send(UiEvent::GroupInfo { jid: jid_s, description: meta.description, members });
    Ok(())
}

async fn fetch_about(ctx: &Arc<Ctx>, client: &Arc<Client>, jid_s: String) -> Result<()> {
    let jid: Jid = jid_s.parse().map_err(|e| anyhow!("{e:?}"))?;
    let info = client.contacts().get_user_info(std::slice::from_ref(&jid)).await.map_err(|e| anyhow!("{e:?}"))?;
    let about = info.values().next().and_then(|u| u.status.clone());
    ctx.send(UiEvent::About { jid: jid_s, about });
    Ok(())
}

fn ext_for(mime: Option<&str>, fallback: &str) -> String {
    let m = mime.unwrap_or("").split(';').next().unwrap_or("").trim();
    match m {
        "image/jpeg" => "jpg".into(),
        "image/png" => "png".into(),
        "image/webp" => "webp".into(),
        "image/gif" => "gif".into(),
        "video/mp4" => "mp4".into(),
        "audio/ogg" => "ogg".into(),
        "audio/mpeg" => "mp3".into(),
        "audio/mp4" | "audio/aac" => "m4a".into(),
        "application/pdf" => "pdf".into(),
        _ => mime_guess::get_mime_extensions_str(m)
            .and_then(|e| e.first())
            .map(|s| s.to_string())
            .unwrap_or_else(|| fallback.into()),
    }
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (name.to_string(), String::new()),
    };
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| !p.exists())
        .unwrap()
}

// ───────────── calls ─────────────

async fn on_call_stanza(ctx: &Arc<Ctx>, client: &Arc<Client>, ic: &IncomingCall) -> Result<()> {
    match &ic.action {
        CallAction::Offer { call_id, is_video, group_jid, caller_pn, .. } => {
            // a group call we can join carries the list of who's in it
            let group_jid = group_jid.clone().or_else(|| ic.group.as_ref().and_then(|g| g.group_jid.clone()));
            let joinable_group = ic.group.is_some();
            if ic.offline {
                return Ok(()); // replayed from the offline queue, already dead
            }
            let who = caller_pn.clone().unwrap_or_else(|| ic.from.clone());
            let chat = norm(client, &who).await.to_string();
            let name = ic.notify.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| db::display_name(&ctx.db.lock(), &chat));
            if group_jid.is_some() && !joinable_group {
                notify_now(&format!("Group call from {name}"), "This call can only be answered on your phone.");
                return Ok(());
            }
            // in a group: ring as the group, and say who's calling
            let (chat, name) = match &group_jid {
                Some(g) => {
                    let g = g.to_string();
                    let title = db::display_name(&ctx.db.lock(), &g);
                    (g, format!("{title} · {name}"))
                }
                None if joinable_group => (chat, format!("{name} and others")),
                None => (chat, name),
            };
            {
                let mut c = ctx.calls.lock();
                if c.active.is_some() || c.ringing.is_some() {
                    return Ok(()); // busy; let it ring out on the phone
                }
                c.ringing = Some((ic.clone(), chat.clone(), name.clone(), *is_video));
            }
            let _ = db::log_call(&ctx.db.lock(), call_id, &chat, true, *is_video, now(), "missed", 0);
            ctx.send(UiEvent::CallsChanged);
            log::info!("incoming call {call_id} from {chat}");
            ctx.send(UiEvent::Call(CallUi::Incoming { chat, name: name.clone(), video: *is_video }));
            notify_now(&format!("{} {name}", if *is_video { "📹" } else { "📞" }), if *is_video { "Incoming video call" } else { "Incoming voice call" });
        }
        CallAction::Accept { call_id, .. } => {
            let up = {
                let mut c = ctx.calls.lock();
                c.active.as_mut().filter(|a| a.handle.call_id() == call_id).map(|a| {
                    a.connected = true;
                    a.started = now();
                    (a.chat.clone(), a.name.clone(), a.video.is_some())
                })
            };
            if let Some((chat, name, video)) = up {
                let _ = db::log_call(&ctx.db.lock(), call_id, &chat, false, video, now(), "answered", 0);
                ctx.send(UiEvent::Call(CallUi::Active { chat, name, since: now(), video }));
            }
        }
        CallAction::Reject { call_id, .. } | CallAction::Terminate { call_id, .. } => {
            // one member declining or leaving doesn't end a group call (watch_call sees the end)
            if ctx.calls.lock().active.as_ref().is_some_and(|a| a.group && a.handle.call_id() == call_id) {
                return Ok(());
            }
            clear_ringing(ctx, call_id);
            let ended = {
                let mut c = ctx.calls.lock();
                if c.active.as_ref().is_some_and(|a| a.handle.call_id() == call_id) { c.active.take() } else { None }
            };
            if let Some(a) = ended {
                end_call(ctx, a).await;
            }
        }
        _ => {}
    }
    Ok(())
}

fn clear_ringing(ctx: &Arc<Ctx>, call_id: &str) {
    let mut c = ctx.calls.lock();
    if c.ringing.as_ref().is_some_and(|(ic, ..)| ic.action.call_id() == call_id) {
        c.ringing = None;
        drop(c);
        ctx.send(UiEvent::Call(CallUi::Idle));
    }
}

fn notify_now(title: &str, body: &str) {
    let (t, b) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new().summary(&t).body(&b).appname("LiteWA").show();
    });
}

async fn end_call(ctx: &Arc<Ctx>, a: ActiveCall) {
    let dur = if a.connected { now() - a.started } else { 0 };
    let result = if a.connected { "answered" } else if a.incoming { "missed" } else { "unanswered" };
    let _ = db::log_call(&ctx.db.lock(), a.handle.call_id(), &a.chat, a.incoming, a.video.is_some(), a.started, result, dur);
    a.handle.hangup().await;
    ctx.shared.video.clear();
    ctx.send(UiEvent::CallPeople(vec![]));
    ctx.send(UiEvent::CallsChanged);
    ctx.send(UiEvent::Call(CallUi::Idle));
}

/// When the media task ends (remote hangup, network loss…), drop our state and tell the UI.
/// Also forwards the peer's "switch to video" requests.
fn watch_call(ctx: &Arc<Ctx>, client: &Arc<Client>, handle: CallHandle) {
    let client = client.clone();
    let (ctx2, h2) = (ctx.clone(), handle.clone());
    tokio::spawn(async move {
        let events = h2.events();
        group_people(&ctx2, &client, &h2).await;
        while let Ok(ev) = events.recv().await {
            match ev {
                CallEvent::GroupUpdated(_) | CallEvent::ScreenShareChanged { .. } | CallEvent::HandRaised { .. } => group_people(&ctx2, &client, &h2).await,
                CallEvent::VideoStateChanged { upgrade_token: Some(t), .. } => {
                    if let Some(a) = ctx2.calls.lock().active.as_mut()
                        && a.handle.call_id() == h2.call_id()
                        && a.video.is_none()
                    {
                        a.upgrade = Some(t);
                        ctx2.send(UiEvent::VideoUpgradeRequest);
                    }
                }
                CallEvent::RelayAllocateFailed(_) | CallEvent::RelayAllocateTimedOut | CallEvent::RelayReconnectTimedOut => {
                    ctx2.send(UiEvent::Error("Call connection failed".into()));
                }
                CallEvent::OutboundMediaDropped { video_access_units, .. } if video_access_units > 0 => video::note_congestion(video_access_units),
                _ => {}
            }
        }
    });
    let ctx = ctx.clone();
    tokio::spawn(async move {
        handle.wait_ended().await;
        let a = {
            let mut c = ctx.calls.lock();
            if c.active.as_ref().is_some_and(|a| a.handle.call_id() == handle.call_id()) { c.active.take() } else { None }
        };
        if let Some(a) = a {
            end_call(&ctx, a).await;
        }
    });
}

/// Tells the UI who is in the group call; the call counts as answered once somebody joined.
async fn group_people(ctx: &Arc<Ctx>, client: &Arc<Client>, handle: &CallHandle) {
    let Some(state) = handle.group_state() else { return };
    let Some(snap) = state.snapshot() else { return };
    let me: Vec<Jid> = [client.lid(), client.pn()].into_iter().flatten().map(|j| j.to_non_ad()).collect();
    let mut people = vec![];
    for p in &snap.participants {
        let j = p.jid.to_non_ad();
        if me.contains(&j) || p.pn.as_ref().is_some_and(|x| me.contains(&x.to_non_ad())) {
            continue;
        }
        let jid = norm(client, p.pn.as_ref().unwrap_or(&j)).await.to_string();
        let name = db::display_name(&ctx.db.lock(), &jid);
        let sharing = state.screen_shares().get(&j).is_some_and(|s| s.state == whatsapp_rust::voip::ScreenShareState::Started);
        people.push(CallPerson { jid, video_key: j.to_string(), name, joined: p.is_connected(), sharing, hand: state.raised_hands().contains(&j) });
    }
    people.sort_by_key(|p| (!p.joined, p.name.to_lowercase()));
    let answered = people.iter().any(|p| p.joined);
    // someone who left takes their picture with them
    ctx.shared.video.remote.lock().retain(|k, _| k.is_empty() || people.iter().any(|p| p.joined && p.video_key == *k));
    ctx.send(UiEvent::CallPeople(people));
    let up = {
        let mut c = ctx.calls.lock();
        c.active.as_mut().filter(|a| answered && !a.connected && a.handle.call_id() == handle.call_id()).map(|a| {
            a.connected = true;
            a.started = now();
            (a.chat.clone(), a.name.clone(), a.video.is_some())
        })
    };
    if let Some((chat, name, video)) = up {
        let _ = db::log_call(&ctx.db.lock(), handle.call_id(), &chat, false, video, now(), "answered", 0);
        ctx.send(UiEvent::Call(CallUi::Active { chat, name, since: now(), video }));
    }
}

/// Camera (optional) + decoder for a video call.
fn video_endpoints(ctx: &Arc<Ctx>, camera: bool) -> Result<(VideoIo, video::CameraFeed, async_channel::Sender<whatsapp_rust::voip::VideoFrame>)> {
    let (dec_guard, sink) = video::start_decoder(ctx.shared.video.clone(), ctx.repaint_fn())?;
    let (feed, src) = video::feed();
    // camera off: nothing is sent, the call keeps the video plane open
    let source = camera.then(|| video::start_camera(ctx.shared.video.clone(), ctx.repaint_fn(), feed.clone())).transpose()?;
    Ok((VideoIo { source, screen: false, feed, _decoder: dec_guard }, src, sink))
}

async fn start_call(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, video: bool) -> Result<()> {
    if ctx.calls.lock().active.is_some() {
        return Err(anyhow!("already in a call"));
    }
    let jid: Jid = chat.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
    let group = jid.is_group();
    let name = db::display_name(&ctx.db.lock(), &chat);
    ctx.send(UiEvent::Call(CallUi::Outgoing { chat: chat.clone(), name: name.clone(), video }));
    let started = async {
        let (io, mic, play) = audio::start()?;
        let voip = client.voip();
        let mut vio = None;
        let mut ends = None;
        if video {
            let (v, src, sink) = video_endpoints(ctx, true)?;
            ends = Some((src, sink));
            vio = Some(v);
        }
        // the same steps for a person and for a group, but different builder types
        macro_rules! place {
            ($b:expr) => {{
                let mut b = $b.audio(mic, play);
                if let Some((src, sink)) = ends {
                    b = b.video(src, sink);
                }
                b.start().await.map_err(|e| anyhow!("call failed: {e}"))?
            }};
        }
        let handle = if group { place!(voip.group_call_by_id(&jid)) } else { place!(voip.call(&jid)) };
        anyhow::Ok((io, vio, handle))
    }
    .await;
    let (io, vio, handle) = match started {
        Ok(x) => x,
        Err(e) => {
            ctx.send(UiEvent::Call(CallUi::Idle));
            return Err(e);
        }
    };
    let _ = db::log_call(&ctx.db.lock(), handle.call_id(), &chat, false, video, now(), "unanswered", 0);
    ctx.send(UiEvent::CallsChanged);
    ctx.calls.lock().active = Some(ActiveCall {
        handle: handle.clone(),
        _audio: io,
        video: vio,
        chat,
        name,
        incoming: false,
        started: now(),
        connected: false,
        group,
        camera_before: false,
        upgrade: None,
    });
    watch_call(ctx, client, handle);
    Ok(())
}

async fn accept_call(ctx: &Arc<Ctx>, client: &Arc<Client>, with_video: bool) -> Result<()> {
    let Some((ic, chat, name, offered_video)) = ctx.calls.lock().ringing.take() else { return Ok(()) };
    let video = with_video && offered_video;
    let group = ic.group.is_some();
    let started = async {
        let (io, mic, play) = audio::start()?;
        let voip = client.voip();
        let mut b = voip.accept(&ic).audio(mic, play);
        let mut vio = None;
        if video {
            let (v, src, sink) = video_endpoints(ctx, true)?;
            b = b.video(src, sink);
            vio = Some(v);
        }
        let handle = b.start().await.map_err(|e| anyhow!("answer failed: {e}"))?;
        anyhow::Ok((io, vio, handle))
    }
    .await;
    let (io, vio, handle) = match started {
        Ok(x) => x,
        Err(e) => {
            ctx.send(UiEvent::Call(CallUi::Idle));
            let _ = client.voip().reject(&ic).await;
            return Err(e);
        }
    };
    let _ = db::log_call(&ctx.db.lock(), handle.call_id(), &chat, true, video, now(), "answered", 0);
    ctx.send(UiEvent::CallsChanged);
    ctx.calls.lock().active = Some(ActiveCall {
        handle: handle.clone(),
        _audio: io,
        video: vio,
        chat: chat.clone(),
        name: name.clone(),
        incoming: true,
        started: now(),
        connected: true,
        group,
        camera_before: false,
        upgrade: None,
    });
    ctx.send(UiEvent::Call(CallUi::Active { chat, name, since: now(), video }));
    watch_call(ctx, client, handle);
    Ok(())
}

/// Turn the camera on/off mid-call (also answers a pending "switch to video" request).
async fn set_camera(ctx: &Arc<Ctx>, on: bool) -> Result<()> {
    set_picture(ctx, if on { Picture::Camera } else { Picture::Off }).await
}

/// Share a screen or window, or go back to what was there before.
async fn share_screen(ctx: &Arc<Ctx>, what: Option<video::ScreenSource>) -> Result<()> {
    let back = ctx.calls.lock().active.as_ref().is_some_and(|a| a.camera_before);
    set_picture(ctx, match what {
        Some(w) => Picture::Screen(w),
        None if back => Picture::Camera,
        None => Picture::Off,
    })
    .await
}

enum Picture {
    Off,
    Camera,
    Screen(video::ScreenSource),
}

/// Switches what we send as video.
async fn set_picture(ctx: &Arc<Ctx>, want: Picture) -> Result<()> {
    let (handle, token, feed, was_screen, chat, name, since, connected, group) = {
        let mut c = ctx.calls.lock();
        let Some(a) = c.active.as_mut() else { return Ok(()) };
        let was_screen = a.video.as_ref().is_some_and(|v| v.screen);
        if matches!(want, Picture::Screen(_)) && !was_screen {
            a.camera_before = a.video.as_ref().is_some_and(|v| v.source.is_some());
        }
        let feed = a.video.as_ref().map(|v| v.feed.clone());
        (a.handle.clone(), a.upgrade.take(), feed, was_screen, a.chat.clone(), a.name.clone(), a.started, a.connected, a.group)
    };
    let (camera, screen) = (matches!(want, Picture::Camera), matches!(want, Picture::Screen(_)));
    if was_screen && !screen && group && let Err(e) = handle.stop_screen_share().await {
        log::warn!("stop screen share: {e}");
    }
    let video = if let Picture::Off = want {
        if feed.is_some() {
            // the guard goes first: camera light and capture off, whatever the network says
            if let Some(a) = ctx.calls.lock().active.as_mut() {
                a.video = None;
            }
            ctx.shared.video.clear();
            handle.stop_video().await.map_err(|e| anyhow!("video: {e}"))?;
        }
        false
    } else {
        // no video yet: set up both directions first
        let fresh = match &feed {
            Some(_) => None,
            None => Some(video_endpoints(ctx, false)?),
        };
        let out = feed.unwrap_or_else(|| fresh.as_ref().map(|f| f.0.feed.clone()).expect("either there or just made"));
        // stop the old source before the new one starts: a camera can't be opened twice
        if let Some(v) = ctx.calls.lock().active.as_mut().and_then(|a| a.video.as_mut()) {
            v.source = None;
        }
        let (frames, repaint) = (ctx.shared.video.clone(), ctx.repaint_fn());
        // starting a camera or a capture takes a moment: not on the async threads
        let source = tokio::task::spawn_blocking(move || match want {
            Picture::Screen(w) => video::start_screen(frames, repaint, out, w),
            _ => video::start_camera(frames, repaint, out),
        })
        .await?;
        let source = match source {
            Ok(s) => s,
            Err(e) => {
                ctx.send(UiEvent::CallVideo { camera: false, screen: false });
                return Err(e);
            }
        };
        if let Some((mut io, src, sink)) = fresh {
            match token {
                Some(t) => handle.accept_video(t, src, sink).await,
                None => handle.start_video(src, sink).await,
            }
            .map_err(|e| anyhow!("video: {e}"))?;
            io.source = Some(source);
            io.screen = screen;
            if let Some(a) = ctx.calls.lock().active.as_mut() {
                a.video = Some(io);
            }
        } else if let Some(v) = ctx.calls.lock().active.as_mut().and_then(|a| a.video.as_mut()) {
            v.source = Some(source);
            v.screen = screen;
        }
        // group calls say so; in a 1:1 call the screen simply takes the camera's place
        if screen && group && let Err(e) = handle.start_screen_share(None).await {
            log::warn!("screen share notice: {e}");
        }
        true
    };
    ctx.send(UiEvent::Call(if connected { CallUi::Active { chat, name, since, video } } else { CallUi::Outgoing { chat, name, video } }));
    ctx.send(UiEvent::CallVideo { camera, screen });
    Ok(())
}

// ───────────── profile pictures ─────────────

const AVATAR_TTL: i64 = 6 * 3600;

async fn fetch_avatar(ctx: &Arc<Ctx>, client: &Arc<Client>, jid_s: String) -> Result<()> {
    let cached = db::get_avatar(&ctx.db.lock(), &jid_s)?;
    if let Some((_, path, checked)) = &cached
        && now() - checked < AVATAR_TTL
        && path.as_ref().is_none_or(|p| Path::new(p).exists())
    {
        ctx.send(UiEvent::AvatarReady { jid: jid_s, path: path.clone() });
        return Ok(());
    }
    let _permit = ctx.avatar_sem.acquire().await?;
    let jid: Jid = jid_s.parse().map_err(|e| anyhow!("bad jid: {e:?}"))?;
    // "not-authorized" (privacy) means no picture; other errors (offline…) keep what we have.
    let pic = match client.contacts().get_profile_picture(&jid, true).await {
        Ok(p) => p,
        Err(e) if format!("{e:?}").to_lowercase().contains("not-authorized") || format!("{e:?}").contains("401") => None,
        Err(e) => {
            log::info!("avatar {jid_s}: {e:?}");
            if let Some((_, path, _)) = cached {
                ctx.send(UiEvent::AvatarReady { jid: jid_s, path });
            }
            return Ok(());
        }
    };
    let Some(pic) = pic else {
        db::set_avatar(&ctx.db.lock(), &jid_s, None, None, now())?;
        ctx.send(UiEvent::AvatarReady { jid: jid_s, path: None });
        return Ok(());
    };
    if let Some((Some(old_id), Some(path), _)) = &cached
        && *old_id == pic.id
        && Path::new(path).exists()
    {
        db::set_avatar(&ctx.db.lock(), &jid_s, Some(&pic.id), Some(path), now())?;
        ctx.send(UiEvent::AvatarReady { jid: jid_s, path: Some(path.clone()) });
        return Ok(());
    }
    let url = pic.url.clone();
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let mut resp = ureq::get(&url).call().map_err(|e| anyhow!("{e}"))?;
        resp.body_mut().read_to_vec().map_err(|e| anyhow!("{e}"))
    })
    .await??;
    let path = ctx.media_dir.join("avatars").join(format!("{}-{}.jpg", sanitize(&jid_s), sanitize(&pic.id)));
    tokio::fs::write(&path, &bytes).await?;
    if let Some((_, Some(old), _)) = &cached
        && Path::new(old) != path
    {
        let _ = tokio::fs::remove_file(old).await;
    }
    let p = path.to_string_lossy().to_string();
    db::set_avatar(&ctx.db.lock(), &jid_s, Some(&pic.id), Some(&p), now())?;
    ctx.send(UiEvent::AvatarReady { jid: jid_s, path: Some(p) });
    Ok(())
}

/// %TEMP%/LiteWA/<account>: downloaded media lives here, Windows cleans it up over time.
pub fn temp_media_dir() -> PathBuf {
    let acc = crate::DATA_DIR.get().and_then(|d| d.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_default();
    let d = std::env::temp_dir().join("LiteWA").join(if acc == "LiteWA" { "main".to_string() } else { acc });
    let _ = std::fs::create_dir_all(&d);
    d
}


// ───────────── favourite stickers ↔ the phone (app-state "favoriteSticker") ─────────────

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// The index's file hash → our sticker key (hex sha256). WhatsApp uses base64.
fn fav_hash_to_sha(h: &str) -> Option<String> {
    use base64::Engine as _;
    if h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(h.to_lowercase());
    }
    let b = b64().decode(h).or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(h)).ok()?;
    (b.len() == 32).then(|| hex(&b))
}

fn on_favorite_sticker(ctx: &Arc<Ctx>, index: &[String], set: bool, value: Option<&wa::SyncActionValue>) {
    let Some(sha) = index.get(1).and_then(|h| fav_hash_to_sha(h)) else { return };
    let action = value.and_then(|v| v.sticker_action.as_option());
    let fav = set && action.map(|a| a.is_favorite.unwrap_or(true)).unwrap_or(true);
    let conn = ctx.db.lock();
    if fav {
        // a sticker we may never have seen: build its message from the action so it can be
        // downloaded and sent like any other
        if let Some(a) = action
            && a.direct_path.is_some()
            && db::sticker_proto(&conn, &sha).ok().flatten().is_none()
        {
            let raw: Vec<u8> = (0..32).filter_map(|i| u8::from_str_radix(&sha[i * 2..i * 2 + 2], 16).ok()).collect();
            let msg = wa::Message {
                sticker_message: MessageField::some(wa::message::StickerMessage {
                    url: a.url.clone(),
                    direct_path: a.direct_path.clone(),
                    media_key: a.media_key.clone(),
                    file_enc_sha256: a.file_enc_sha256.clone(),
                    file_sha256: Some(raw),
                    file_length: a.file_length,
                    mimetype: a.mimetype.clone().or(Some("image/webp".into())),
                    width: a.width,
                    height: a.height,
                    is_animated: Some(false),
                    is_lottie: a.is_lottie,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let _ = db::upsert_sticker(&conn, &sha, &msg.encode_to_vec(), now(), None, true);
        }
        if db::sticker_proto(&conn, &sha).ok().flatten().is_none() {
            log::info!("favourite {sha}: the phone sent no download details, can't show it");
        }
        let _ = db::set_sticker_flag(&conn, &sha, "favorite", true);
        let _ = db::set_sticker_flag(&conn, &sha, "hidden", false);
    } else {
        let _ = db::set_sticker_flag(&conn, &sha, "favorite", false);
    }
    drop(conn);
    ctx.send(UiEvent::StickersChanged);
}

/// Copy the session store's lid ↔ phone-number table into the cache's `lid_map`.
fn copy_lid_map(ctx: &Arc<Ctx>) -> usize {
    let Some(dir) = crate::DATA_DIR.get() else { return 0 };
    let Some(name) = db::kv_get(&ctx.db.lock(), "session_file") else { return 0 };
    let Ok(s) = rusqlite::Connection::open_with_flags(dir.join(name), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else { return 0 };
    let rows: Vec<(String, String)> = match s.prepare("SELECT lid, phone_number FROM lid_pn_mapping") {
        Ok(mut st) => st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.filter_map(|x| x.ok()).collect()).unwrap_or_default(),
        Err(_) => vec![],
    };
    let conn = ctx.db.lock();
    let _ = conn.execute_batch("BEGIN");
    for (lid, pn) in &rows {
        crate::db_extra::save_lid(&conn, &format!("{lid}@lid"), &format!("{pn}@s.whatsapp.net"));
    }
    let _ = conn.execute_batch("COMMIT");
    rows.len()
}

/// favoriteSticker mutations seen so far (any source)
static FAV_SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Fetch the collection that holds favourite stickers again, from a snapshot; how many
/// favourite-sticker entries came with it.
async fn resync_favorites(ctx: &Arc<Ctx>, client: &Arc<Client>) -> usize {
    let before = FAV_SEEN.load(Ordering::Relaxed);
    let res = tokio::time::timeout(Duration::from_secs(90), client.resync_regular_low()).await;
    if res.is_err() {
        log::warn!("favourite sticker re-sync timed out");
    }
    let n = FAV_SEEN.load(Ordering::Relaxed) - before;
    let total: i64 = ctx.db.lock().query_row("SELECT COUNT(*) FROM stickers WHERE favorite = 1", [], |r| r.get(0)).unwrap_or(0);
    log::info!("favourite sticker re-sync: {n} entries from the phone, {total} favourites stored");
    ctx.send(UiEvent::StickersChanged);
    n
}

/// Tell the phone (and other linked devices) about a favourite added/removed here.
async fn push_favorite(ctx: &Arc<Ctx>, client: &Arc<Client>, sha: &str, on: bool) {
    use base64::Engine as _;
    let blob = db::sticker_proto(&ctx.db.lock(), sha).ok().flatten();
    let st = blob.as_deref().and_then(|b| wa::Message::decode_from_slice(b).ok()).and_then(|m| m.sticker_message.as_option().cloned());
    let Some(st) = st else {
        log::info!("favourite {sha}: no sticker details to sync");
        return;
    };
    let Some(raw) = st.file_sha256.clone() else { return };
    let hash = b64().encode(&raw);
    let value = wa::SyncActionValue {
        sticker_action: MessageField::some(wa::sync_action_value::StickerAction {
            url: st.url.clone(),
            file_enc_sha256: st.file_enc_sha256.clone(),
            media_key: st.media_key.clone(),
            mimetype: st.mimetype.clone(),
            height: st.height,
            width: st.width,
            direct_path: st.direct_path.clone(),
            file_length: st.file_length,
            is_favorite: Some(on),
            device_id_hint: Some(0),
            is_lottie: st.is_lottie,
            ..Default::default()
        }),
        timestamp: Some(chrono_ms()),
        ..Default::default()
    };
    if let Err(e) = client.send_app_state_action(&whatsapp_rust::schemas::FAVORITE_STICKER, &[hash.as_str()], &value).await {
        log::warn!("couldn't sync favourite sticker: {e:?}");
    }
}

fn chrono_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Size in bytes of the photo/video/file a stored message points at (for "Download 1.2 MB").
pub fn media_size(blob: &[u8]) -> Option<u64> {
    let m = wa::Message::decode_from_slice(blob).ok()?;
    m.image_message.as_option().and_then(|x| x.file_length)
        .or_else(|| m.video_message.as_option().and_then(|x| x.file_length))
        .or_else(|| m.document_message.as_option().and_then(|x| x.file_length))
        .or_else(|| m.audio_message.as_option().and_then(|x| x.file_length))
}

#[cfg(test)]
mod clock_tests {
    #[test]
    fn skew_applies() {
        super::set_skew(3600);
        let d = super::now() - chrono::Utc::now().timestamp();
        assert!((3599..=3601).contains(&d), "{d}");
        super::set_skew(2);
        assert!((super::now() - chrono::Utc::now().timestamp()).abs() <= 1);
    }
}

#[cfg(test)]
mod sound_sticker_tests {
    use super::*;

    /// Fields of a protobuf message: (number, contents) of the ones with a length.
    fn fields(mut b: &[u8]) -> Vec<(u64, Vec<u8>)> {
        let int = |b: &mut &[u8]| {
            let (mut v, mut n) = (0u64, 0);
            loop {
                let x = b[0];
                *b = &b[1..];
                v |= ((x & 0x7f) as u64) << n;
                n += 7;
                if x < 0x80 {
                    return v;
                }
            }
        };
        let mut out = vec![];
        while !b.is_empty() {
            let tag = int(&mut b);
            match tag & 7 {
                2 => {
                    let n = int(&mut b) as usize;
                    out.push((tag >> 3, b[..n].to_vec()));
                    b = &b[n..];
                }
                0 => {
                    int(&mut b);
                }
                other => panic!("wire type {other}"),
            }
        }
        out
    }

    fn sticker(sound: bool) -> wa::Message {
        let audio = wa::message::AudioMessage { seconds: Some(7), mimetype: Some("audio/ogg; codecs=opus".into()), ..Default::default() };
        wa::Message {
            sticker_message: MessageField::some(wa::message::StickerMessage {
                mimetype: Some("image/webp".into()),
                audio_message: if sound { MessageField::some(audio) } else { MessageField::none() },
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_sound_travels_the_way_whatsapp_sends_it() {
        let out = with_sound(sticker(true), "905550000000@s.whatsapp.net");
        let bytes = out.encode_to_vec();
        // audioStickerMessage (134) { message (1) { stickerMessage (26) { audioMessage (26) } } }
        let inside = |b: &[u8], n: u64| fields(b).into_iter().find(|f| f.0 == n).unwrap_or_else(|| panic!("no field {n}")).1;
        assert_eq!(fields(&bytes).len(), 1, "nothing beside the wrapper");
        let st = inside(&inside(&inside(&bytes, 134), 1), 26);
        let audio = inside(&st, 26);
        // mimetype is field 2 of an audio message, 5 of a sticker
        assert_eq!(inside(&audio, 2), b"audio/ogg; codecs=opus");
        assert_eq!(inside(&st, 5), b"image/webp");
    }

    #[test]
    fn a_sound_sticker_is_shown_as_a_sticker() {
        let bytes = with_sound(sticker(true), "1@s.whatsapp.net").encode_to_vec();
        let got = wa::Message::decode_from_slice(&bytes).unwrap();
        let Parsed::Show(ex) = parse_message(&got) else { panic!("not shown") };
        assert_eq!(ex.kind, "sticker");
        assert!(ex.text.contains(SOUND_MARK) && ex.text.contains("0:07"));
        // what's stored still has the sound, for playing and sending it on
        let kept = decode_msg(&got.get_base_message().encode_to_vec()).unwrap();
        assert!(kept.sticker_message.as_option().unwrap().audio_message.is_set());
    }

    #[test]
    fn silent_stickers_and_channels_stay_plain() {
        for (sound, chat) in [(false, "1@s.whatsapp.net"), (true, "1@newsletter")] {
            let m = with_sound(sticker(sound), chat);
            assert!(m.sticker_message.is_set() && !m.audio_sticker_message.is_set());
            assert!(!m.sticker_message.as_option().unwrap().audio_message.is_set());
        }
    }
}
