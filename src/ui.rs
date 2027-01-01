use crate::backend::{CallUi, Cmd, Member, Settings, Shared, UiEvent};
use crate::voice;

mod attach;
mod apptools;
mod anim;
mod input;
mod motion;
mod flow;
mod scroller;
mod bgsearch;
mod style;
mod liquid;
mod wallpaper;
mod fonts;
mod emoji_custom;
mod names;
mod anim_sticker;
mod sticker_view;
mod locked;
mod update_ui;
mod organize;
use style::{look, Slot};
mod features;
mod icons;
mod widgets;
mod video_ui;
#[cfg(feature = "demo")]
mod demo;
mod ai;
mod callview;
mod fx;
mod msgops;
mod layers;
mod media;
mod sticker_maker;
mod panels;
mod picker;

use fx::AnimLevel;
use widgets::*;
use features::{Confirm, NewGroup};

/// Fixed font scale (Segoe UI reads small at its nominal size); the user-facing "Size" is zoom.
const FONT_SCALE: f32 = 1.08;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Chats,
    Calls,
    Status,
    Channels,
    Communities,
    Settings,
    Starred,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerTab {
    Emoji,
    Stickers,
}
use crate::db::{self, ChatRow, MsgRow, SearchHit};
use crate::tray;
use chrono::{Datelike, Local, TimeZone};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Key, KeyboardShortcut, Layout, Margin, Modifiers, RichText,
    Sense, Stroke, TextureHandle, TextureOptions, Vec2, text::LayoutJob, text::TextWrapping,
};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use motion::{Moment, Spring, Tuning};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

// WhatsApp-dark palette


// ───────────── theme ─────────────
// Palette is global (read on every paint); changed from Settings.
static THEME: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0); // 0 dark, 1 light
static ACCENT_IX: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Accent: 0 = the style's own colour, 1..=5 = the style's presets, 6 = your own colour.
pub(crate) const ACCENT_CUSTOM: u8 = 6;
/// Your own accent (0xRRGGBB), used when the accent is ACCENT_CUSTOM.
static ACCENT_RGB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x00a884);

fn light() -> bool {
    THEME.load(std::sync::atomic::Ordering::Relaxed) == 1
}
#[allow(non_snake_case)]
fn ACCENT() -> Color32 {
    match ACCENT_IX.load(std::sync::atomic::Ordering::Relaxed) {
        ACCENT_CUSTOM => {
            let v = ACCENT_RGB.load(std::sync::atomic::Ordering::Relaxed);
            Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
        }
        i @ 1..=5 => style::accent_presets()[i as usize - 1].1,
        _ => style::style_accent(Color32::from_rgb(0x00, 0xa8, 0x84), true),
    }
}
/// Accent mixed toward black (k<0) or white (k>0).
/// Perceived brightness 0..1 (alpha ignored).
fn luma(c: Color32) -> f32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0
}

/// `fg` if it reads well on `bg`, otherwise near-white or near-black.
fn readable(fg: Color32, bg: Color32) -> Color32 {
    let (f, b) = (luma(fg), luma(bg));
    if (f - b).abs() >= 0.4 {
        fg
    } else if b < 0.55 {
        Color32::from_gray(240)
    } else {
        Color32::from_gray(35)
    }
}

/// A name colour that stays readable on the bubble behind it.
fn name_color(name: &str) -> Color32 {
    let c = color_for(name);
    let bg = BUBBLE_IN().to_opaque();
    if luma(bg) > 0.55 { shade(c, -0.4) } else { c.lerp_to_gamma(Color32::WHITE, 0.25) }
}

fn shade(c: Color32, k: f32) -> Color32 {
    let t = if k >= 0.0 { Color32::WHITE } else { Color32::BLACK };
    c.lerp_to_gamma(t, k.abs())
}
// "Midnight" (dark) / "Paper" (light) palettes
#[allow(non_snake_case)]
fn BG() -> Color32 {
    if let Some(c) = style::pal(Slot::Bg, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::from_rgb(0xef, 0xea, 0xe2) } else { Color32::from_rgb(0x0b, 0x14, 0x1a) }
}
#[allow(non_snake_case)]
fn SIDEBAR() -> Color32 {
    if let Some(c) = style::pal(Slot::Sidebar, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::WHITE } else { Color32::from_rgb(0x11, 0x1b, 0x21) }
}
#[allow(non_snake_case)]
fn HEADER() -> Color32 {
    if let Some(c) = style::pal(Slot::Header, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::from_rgb(0xf0, 0xf2, 0xf5) } else { Color32::from_rgb(0x20, 0x2c, 0x33) }
}
#[allow(non_snake_case)]
fn RAIL() -> Color32 {
    if let Some(c) = style::pal(Slot::Rail, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::from_rgb(0xf0, 0xf2, 0xf5) } else { Color32::from_rgb(0x20, 0x2c, 0x33) }
}
/// Raised surfaces: search box, composer, cards, menus.
#[allow(non_snake_case)]
fn CARD() -> Color32 {
    if let Some(c) = style::pal(Slot::Card, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::from_rgb(0xf0, 0xf2, 0xf5) } else { Color32::from_rgb(0x20, 0x2c, 0x33) }
}
#[allow(non_snake_case)]
fn LINE() -> Color32 {
    if let Some(c) = style::pal(Slot::Line, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::from_rgb(0xe9, 0xed, 0xef) } else { Color32::from_rgb(0x2a, 0x37, 0x3f) }
}
#[allow(non_snake_case)]
fn BUBBLE_IN() -> Color32 {
    if let Some(c) = style::pal(Slot::BubbleIn, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::WHITE } else { Color32::from_rgb(0x20, 0x2c, 0x33) }
}
#[allow(non_snake_case)]
fn BUBBLE_OUT() -> Color32 {
    if let Some(c) = organize::chat_out_color() {
        return c;
    }
    let a = ACCENT();
    if let Some(c) = style::pal(Slot::BubbleOut, light(), a) {
        return c;
    }
    if ACCENT_IX.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        // WhatsApp's own outgoing colours
        return if light() { Color32::from_rgb(0xd9, 0xfd, 0xd3) } else { Color32::from_rgb(0x00, 0x5c, 0x4b) };
    }
    if light() { a.lerp_to_gamma(Color32::WHITE, 0.8) } else { a.lerp_to_gamma(Color32::from_rgb(0x0b, 0x14, 0x1a), 0.5) }
}
/// Bottom colour of the outgoing bubble gradient.
#[allow(non_snake_case)]
fn BUBBLE_OUT2() -> Color32 {
    BUBBLE_OUT() // flat, like WhatsApp
}
#[allow(non_snake_case)]
fn TEXT() -> Color32 {
    if style::on_dark() {
        return Color32::WHITE;
    }
    if style::in_out_bubble() && style::white_on_out() {
        return Color32::WHITE;
    }
    if let Some(c) = style::pal(Slot::Text, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::from_rgb(0x11, 0x1b, 0x21) } else { Color32::from_rgb(0xe9, 0xed, 0xef) }
}
#[allow(non_snake_case)]
fn MUTED() -> Color32 {
    if style::on_dark() {
        return Color32::from_white_alpha(200);
    }
    if style::in_out_bubble() && style::white_on_out() {
        return Color32::from_white_alpha(200);
    }
    if let Some(c) = style::pal(Slot::Muted, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::from_rgb(0x66, 0x78, 0x81) } else { Color32::from_rgb(0x86, 0x96, 0xa0) }
}
#[allow(non_snake_case)]
fn SELECTED() -> Color32 {
    if let Some(c) = style::pal(Slot::Selected, light(), ACCENT()) {
        return c;
    }
    if light() { Color32::from_rgb(0xf0, 0xf2, 0xf5) } else { Color32::from_rgb(0x2a, 0x39, 0x42) }
}
#[allow(non_snake_case)]
fn READ_BLUE() -> Color32 {
    Color32::from_rgb(0x4f, 0xc3, 0xf7)
}
#[allow(non_snake_case)]
fn DANGER() -> Color32 {
    Color32::from_rgb(0xf1, 0x5c, 0x6d)
}

const PAGE: i64 = 150;

enum Phase {
    Connecting,
    Login,
    Main,
}

struct ImgDone {
    key: String,
    img: Option<egui::ColorImage>,
}

pub struct App {
    rx: mpsc::Receiver<UiEvent>,
    cmd: UnboundedSender<Cmd>,
    shared: Arc<Shared>,
    db: Connection,
    tray: Option<tray::Tray>,
    visible: bool,
    quitting: bool,

    phase: Phase,
    status: String,
    connected: bool,
    qr: Option<TextureHandle>,
    pair_code: Option<String>,
    phone_input: String,

    chats: Vec<ChatRow>,
    chats_dirty: bool,
    chats_loaded_at: Moment,
    show_archived: bool,
    search: String,
    search_ran: String,
    hits: Vec<SearchHit>,

    open: Option<String>,
    msgs: Vec<MsgRow>,
    msgs_dirty: bool,
    has_more: bool,
    scroll_to: Option<(String, scroller::Place)>,
    composer: String,

    textures: HashMap<String, TextureHandle>,
    bubble_w: HashMap<String, f32>,
    img_loading: HashSet<String>,
    img_tx: mpsc::Sender<ImgDone>,
    img_rx: mpsc::Receiver<ImgDone>,
    downloads: HashSet<String>,
    failed_downloads: HashSet<String>,
    open_after_download: HashSet<String>,
    /// chat -> (when, 'Bora is typing', who (groups), audio)
    typing: HashMap<String, (Moment, String, Option<String>, bool)>,
    avatars: HashMap<String, Option<String>>,
    avatar_requested: HashSet<String>,
    call: CallUi,
    muted: bool,
    toasts: Vec<(String, Moment)>,

    // v0.3
    tab: Tab,
    info_open: bool,
    group_info: Option<(String, Option<String>, Vec<Member>)>,
    about: HashMap<String, Option<String>>,
    me: Option<(String, String)>,
    stickers: Vec<db::StickerRow>,
    stickers_dirty: bool,
    sticker_requested: HashSet<String>,
    calls_list: Vec<db::CallRow>,
    calls_dirty: bool,
    missed_calls: i64,
    statuses: Vec<db::StatusRow>,
    statuses_dirty: bool,
    status_view: Option<(String, usize, Moment)>,
    status_requested: HashSet<String>,
    status_compose: String,
    picker: Option<PickerTab>,
    emoji_search: String,
    /// the emoji button (the picker card opens above it) and the tab used last
    picker_anchor: Option<egui::Rect>,
    /// top edge of the open picker and the window height it was made for
    picker_top: Option<(f32, f32)>,
    /// recent emoji as they were when the picker opened (their order holds still while it's open)
    emoji_shown: Option<Vec<String>>,
    /// speed of the smooth wheel scrolling, and when it last moved
    wheel_vel: Vec2,
    wheel_at: Moment,
    /// smallest window size asked for (follows the zoom)
    min_size_for: f32,
    picker_last: PickerTab,
    /// sticker section to scroll to (footer bar)
    sticker_jump: Option<String>,
    /// emoji section to scroll to (category bar)
    emoji_jump: Option<usize>,
    /// emoji you use most in WhatsApp (worked out when the picker first opens)
    emoji_freq: Option<Vec<String>>,
    /// emoji picker sections, cached: (search/tone/set key, sections)
    emoji_sections: Option<(String, std::sync::Arc<Vec<(String, usize, Vec<String>)>>)>,
    recent_emojis: Vec<String>,
    recorder: Option<voice::Recorder>,
    player: Option<voice::Player>,
    video_upgrade: bool,
    camera_on: bool,
    screen_on: bool,
    /// group call: the others
    call_people: Vec<crate::backend::CallPerson>,
    /// the call screen is put aside (small banner instead)
    call_aside: bool,
    /// the call bar / camera view: what it last showed (jid, name, status, camera view?), whether
    /// it's on screen, whether it stands still, and since when our own picture is there
    call_seen: Option<(String, String, String, bool)>,
    call_shown: bool,
    call_at_rest: bool,
    self_view_since: Option<Moment>,
    /// which picture of whom is on the graphics card (number, width, height)
    vid_shown: HashMap<String, (u64, usize, usize)>,
    /// what can be shared, listed when the menu opens
    screens: Vec<(String, crate::video::ScreenSource)>,
    ai: ai::Ai,
    settings: Settings,
    close_to_tray: bool,
    /// download photos by themselves: 0 never, 1 every chat, 2 personal chats only
    auto_dl: u8,
    /// message id → size of its media (None: unknown)
    media_sizes: HashMap<String, Option<u64>>,
    name_edit: String,
    about_edit: String,
    loaded_channels: HashSet<String>,

    // v0.4
    fx: fx::Fx,
    anim: AnimLevel,
    reactions: HashMap<String, Vec<(String, String)>>,
    reply_to: Option<String>,
    editing: Option<String>,
    forward: Option<msgops::ForwardState>,
    confirm_delete: Option<(String, bool)>,
    delete_opened: Option<Moment>,
    hover_msg: Option<String>,
    hover_msg_next: Option<String>,
    chat_search: Option<msgops::ChatSearch>,
    viewer: Option<msgops::Viewer>,
    attachments: Vec<PathBuf>,
    /// photos and files on their way out, by chat (see media.rs)
    media: HashMap<String, media::Draft>,
    /// send photos in HD
    media_hd: bool,
    /// notices from sending and saving in the background
    media_errors: Arc<parking_lot::Mutex<Vec<String>>>,
    /// where typed text starts in the message box
    composer_at: egui::Pos2,
    mentions: HashMap<String, String>,
    mention_fetch: Option<String>,
    flash: Option<(String, Moment)>,
    appear: HashMap<String, Moment>,
    max_rowid: i64,
    unread_marker: Option<(String, i64)>,
    at_bottom: bool,
    new_below: usize,
    scroll_bottom: bool,
    drafts: HashMap<String, String>,
    presence: HashMap<String, (bool, Option<i64>)>,
    typing_sent: Option<(String, Moment)>,
    last_keystroke: Moment,
    online_sent: Option<bool>,
    /// 0 = online while the window is focused, 1 = while LiteWA is open, 2 = never
    presence_mode: u8,
    ring: Option<crate::sound::Loop>,
    ring_kind: u8,
    zoom: f32,
    autostart: bool,
    starred: Vec<MsgRow>,
    tab_changed: Moment,
    send_btn: egui::Pos2,

    // v0.5
    wallpaper: u8,
    send_anim: u8,
    /// own messages flying from the send button: id -> (start time, start pos)
    fly: HashMap<i64, std::rc::Rc<fx::Launch>>,
    attach_open: bool,
    attach_dialog_state: attach::AttachDialog,
    sticker_maker: Option<sticker_maker::StickerMaker>,
    /// a sticker in a chat whose sound is being fetched
    sound_wait: Option<String>,
    /// when a press that began in the chat was last held
    chat_held: Moment,
    sticker_player: Option<crate::player::SoundPlayer>,
    #[cfg(feature = "demo")]
    demo_reload: Option<Moment>,
    focus_composer: bool,
    refreshed_avatars: HashSet<String>,
    aspect: HashMap<String, f32>,
    info_cache: Option<(String, Vec<(String, String, Option<Vec<u8>>, Option<String>)>, i64, Option<String>)>,
    storage_cache: Later<u64>,
    rx_names: HashMap<String, String>,
    pending_fly: Option<fx::Launch>,
    /// when the send button's plane left (it's hidden, then pops back)
    plane_launch: Option<Moment>,
    bubble_rects: HashMap<i64, egui::Rect>,
    letters: ((u32, u8), usize),
    /// voice messages: their real sound as bars (from the file itself?), being worked out in
    /// the background, and the one about to play
    waves: HashMap<String, (bool, Option<(Arc<Vec<f32>>, Moment)>)>,
    wave_rx: (std::sync::mpsc::Sender<(String, bool, Vec<f32>)>, std::sync::mpsc::Receiver<(String, bool, Vec<f32>)>),
    voice_load: Option<(String, f32, std::sync::mpsc::Receiver<Option<Vec<i16>>>)>,
    /// how much room each message took in the last frame, and for which width that holds
    extents: Vec<scroller::Extent>,
    extent_for: (i32, u32, bool),
    /// the chat list: where it is, and what's left of gliding back to its top
    list_offset: f32,
    list_glide: Option<Spring>,
    last_lifted: Option<String>,
    /// the reply/edit strip above the message box: which one, since when
    banner_since: Option<(String, Moment)>,
    /// where each photo is drawn, for growing out of it
    media_rects: HashMap<String, egui::Rect>,
    /// when each picture was last on screen
    tex_used: HashMap<String, Moment>,
    /// where the message list is
    scroller: scroller::Scroller,
    clock: motion::Clock,
    surfaces: flow::Surfaces,
    /// right-click popup on a message
    msg_menu: Option<msgops::MsgMenu>,
    /// chat list filter chip: 0 all, 1 unread, 2 groups
    chat_filter: u8,
    /// stickers that couldn't be downloaded (click to retry)
    sticker_failed: HashSet<String>,
    blocked: HashSet<String>,
    confirm: Option<Confirm>,
    new_group: Option<NewGroup>,
    polls_tallied: HashSet<String>,
    /// pinned message ids of the open chat (newest first) and which one the banner shows
    pins: Vec<String>,
    pin_idx: usize,
    /// "chat/id" → stored link preview of a message
    preview_cache: HashMap<String, Option<crate::db_extra::LinkPreview>>,
    /// url → fetched preview for the composer (None = loading / none)
    link_previews: HashMap<String, Option<crate::backend::LinkPreviewData>>,
    preview_dismissed: Option<String>,
    group_name_edit: Option<String>,
    group_desc_edit: Option<String>,
    info_tab: u8,
    privacy: Vec<(String, String)>,
    app_lock: Option<String>,
    locked: bool,
    lock_input: String,
    lock_error: String,
    lock_minutes: u32,
    last_input: Moment,
    pin_setup: Option<(String, String)>,
    hotkey: Option<Box<dyn std::any::Any>>,
    hotkey_on: bool,
    spellcheck: bool,
    mini_chat: Option<String>,
    mini_msgs: Option<(String, Moment, Vec<MsgRow>)>,
    mini_text: String,
    privacy_requested: bool,
    devices: Later<(Vec<String>, Vec<String>, Vec<String>)>,
    new_account: String,
    spell_word: Option<(usize, usize, String)>,
    anims: HashMap<String, anim::Anim>,
    gif_players: HashMap<String, anim::GifPlayer>,
    gif_ids: HashSet<String>,
    autoplay: bool,
    packs: Vec<(i64, String, Vec<String>)>,
    wheel_pending: Vec2,
    smooth_scroll: bool,
    voice_speed: f32,
    msg_info: Option<(String, String)>,
    swipe: Option<(String, f32, Moment)>,
    chat_timer: u32,
    /// the chat list paints the selection itself (gliding pill)
    glide_sel: bool,
    /// id → name to show (see names.rs)
    names: HashMap<String, String>,
    update: crate::updater::Shared,
    auto_update: bool,
    update_checked: Option<Moment>,
    update_dismissed: Option<String>,
    update_toasted: bool,
    started: Moment,
    /// locked chats (jids) and whether their list is showing (after the PIN)
    locked_chats: HashSet<String>,
    show_locked: bool,
    lock_prompt: Option<locked::LockPrompt>,
    /// sticker tab: Recent above Favorites
    recent_first: bool,
    /// sticker info card: (chat, message id, opened at)
    sticker_view: Option<(String, String, f64)>,
    /// animated sticker being made: (chat to send it to, result)
    /// the last typing indicator per chat (kept while its bubble shrinks away)
    last_typer: Option<(String, (String, Option<String>, bool))>,
    /// a chat you send to moves to the top of the list (Settings → Chats)
    bump_on_send: bool,
    /// scroll the chat list back to the top next frame
    list_to_top: bool,
    /// quoted message id → its thumbnail (None: not a photo / not on this device)
    quote_thumbs: HashMap<String, Option<Vec<u8>>>,
    /// "Add a custom emoji" dialog
    emoji_add: Option<emoji_custom::EmojiAdd>,
    /// style/theme change waiting for the "before" picture, whether it's captured, fade start
    pending_look: Option<(Option<u8>, Option<u8>)>,
    look_captured: bool,
    look_fade: Option<Moment>,
    /// position of the chat row being drawn in the visible list (for the reorder glide)
    row_pos: Option<usize>,
    /// first chat row laid out this frame: (position in the list, rect)
    first_row: Option<(usize, egui::Rect)>,
    /// a message deleted for me: (chat, id, when) — it fades out before it goes
    vanish: Option<(String, String, Moment)>,
    /// rail: last tab seen, the selected pill's rect, where it glides from and when it started
    /// when the open chat was switched (entrance animation)
    chat_opened: Moment,
    /// first time a "pop" key was seen (badges, ticks, reactions)
    pops: HashMap<u64, Moment>,
    row_h: HashMap<String, (u64, f32)>,
    run_last: bool,
    wall_dialog: Option<String>,
    org: organize::Organize,
    pending_folder_chat: Option<String>,
    chat_col: Option<(String, Option<Color32>)>,
    compact: bool,
    link_previews_on: bool,
    bg_pause: bool,
    bad_images: HashSet<String>,
    slider_tmp: HashMap<String, f32>,
    searcher: bgsearch::Searcher,
    pin_text: Option<(String, String)>,
    /// message id we're picking a (non-quick) reaction emoji for
    react_picker: Option<String>,
    /// settings preview of the send animation
    preview_fly: Option<Moment>,
    /// in-app video player overlay: (player, texture, last frame seq, title)
    video: Option<(crate::player::VideoPlayer, Option<TextureHandle>, u64, String)>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rx: mpsc::Receiver<UiEvent>,
        cmd: UnboundedSender<Cmd>,
        shared: Arc<Shared>,
        db: Connection,
    ) -> Self {
        cc.egui_ctx.add_plugin(CleanCopies);
        setup_style(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        // a chat opens in place: guess, measure and put right before anyone sees it
        cc.egui_ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(4).unwrap());
        *shared.repaint.lock() = Some(Box::new(move || ctx.request_repaint()));

        let tray = if cfg!(windows) { tray::Tray::new(cc.egui_ctx.clone()) } else { None };

        let chats = db::load_chats(&db, now()).unwrap_or_default();
        picker::index_emoji();
        let bump_on_send = db::kv_get(&db, "bump_on_send").as_deref() != Some("0");
        let recent_first = db::kv_get(&db, "stickers_recent_first").as_deref() == Some("1");
        let locked_chats = App::load_locked(&db);
        let auto_update = db::kv_get(&db, "auto_update").as_deref() != Some("0");
        let avatars: HashMap<String, Option<String>> =
            db::all_avatars(&db).unwrap_or_default().into_iter().map(|(j, p)| (j, Some(p))).collect();
        let (img_tx, img_rx) = mpsc::channel();
        let flag = |k: &str| db::kv_get(&db, k).map(|v| v == "1").unwrap_or(true);
        let settings = Settings { notifications: flag("notifications"), previews: flag("previews"), sound: true };
        *shared.settings.lock() = settings.clone();
        let close_to_tray = flag("tray");
        // groups full of photos shouldn't fill the disk: by default only personal chats download
        // by themselves (switching it off in 0.7.1 and earlier still means never)
        let auto_dl: u8 = match db::kv_get(&db, "autodl_mode").and_then(|v| v.parse().ok()) {
            Some(v) => v,
            None if db::kv_get(&db, "autodl").as_deref() == Some("0") => 0,
            None => 2,
        };
        picker::SKIN_TONE.store(db::kv_get(&db, "skin_tone").and_then(|v| v.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        let ai = ai::Ai::load(&db);
        let recent_emojis = db::kv_get(&db, "recent_emojis")
            .map(|v| v.split('\u{1f}').filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        let stickers = db::list_stickers(&db, 300).unwrap_or_default();
        let kv = |k: &str| db::kv_get(&db, k);
        let presence_mode: u8 = kv("presence_mode").and_then(|v| v.parse().ok()).unwrap_or(0);
        THEME.store(kv("theme").and_then(|v| v.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        style::STYLE.store(kv("style").and_then(|v| v.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        ACCENT_IX.store(kv("accent").and_then(|v| v.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        if let Some(v) = kv("accent_rgb").and_then(|v| u32::from_str_radix(v.trim_start_matches('#'), 16).ok()) {
            ACCENT_RGB.store(v, Ordering::Relaxed);
        }
        // one "Size" setting scales everything (text and layout together, so nothing overlaps)
        let zoom: f32 = kv("ui_size").or_else(|| kv("zoom")).and_then(|v| v.parse().ok()).unwrap_or(1.0f32).clamp(0.75, 1.75);
        cc.egui_ctx.set_zoom_factor(zoom);
        picker::CUSTOM_ON_PHOTOS.store(kv("custom_on_photos").as_deref() != Some("0"), Ordering::Relaxed);
        picker::EMOJI_STYLE.store(kv("emoji_set").and_then(|v| v.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        let wallpaper: u8 = kv("wallpaper").and_then(|v| v.parse().ok()).unwrap_or(0);
        let packs_init = crate::db_extra::packs(&db);
        let organize_init = organize::Organize::load(&db);
        let compact = kv("compact").as_deref() == Some("1");
        let searcher = bgsearch::Searcher::new(db.path().map(PathBuf::from), cc.egui_ctx.clone());
        let blocked_init: HashSet<String> = crate::db_extra::blocked(&db).into_iter().collect();
        let app_lock = kv("app_lock").filter(|s| !s.is_empty());
        let lock_minutes: u32 = kv("lock_minutes").and_then(|v| v.parse().ok()).unwrap_or(0);
        let hotkey_on = kv("hotkey").as_deref() != Some("0");
        let spellcheck = kv("spellcheck").as_deref() != Some("0");
        let autoplay = kv("autoplay").as_deref() != Some("0");
        crate::sound::MESSAGE_SOUND.store(kv("msg_sound").and_then(|v| v.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        crate::sound::RINGTONE.store(kv("ringtone").and_then(|v| v.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        apptools::load_custom_sounds(kv("msg_sound_file"), kv("ring_file"));
        let smooth_scroll = kv("smooth_scroll").as_deref() != Some("0");
        style::SHADOWS.store(kv("shadows").as_deref() != Some("0"), Ordering::Relaxed);
        style::REAL_GLASS.store(kv("real_glass").as_deref() != Some("0"), Ordering::Relaxed);
        let link_previews = kv("link_previews").as_deref() != Some("0");
        let bg_pause = kv("bg_pause").as_deref() != Some("0");
        apply_visuals(&cc.egui_ctx);
        let voice_speed: f32 = kv("voice_speed").and_then(|v| v.parse().ok()).unwrap_or(1.0);
        *crate::audio::MIC.lock() = kv("dev_mic").unwrap_or_default();
        crate::audio::ECHO_CANCELLATION.store(kv("echo_cancellation").as_deref() != Some("0"), Ordering::Relaxed);
        crate::audio::NOISE_SUPPRESSION.store(kv("noise_suppression").as_deref() != Some("0"), Ordering::Relaxed);
        *crate::audio::SPEAKER.lock() = kv("dev_spk").unwrap_or_default();
        crate::video::CAMERA.store(kv("dev_cam").and_then(|v| v.parse().ok()).unwrap_or(0), Ordering::Relaxed);
        fonts::load(&db);
        setup_fonts(&cc.egui_ctx, FONT_SCALE);
        apply_visuals(&cc.egui_ctx);
        // "Lift" came with 0.11 as the new standard
        if kv("send_lift").is_none() {
            let _ = db::kv_set(&db, "send_lift", "1");
            let _ = db::kv_set(&db, "send_anim", "7");
        }
        let send_anim: u8 = kv("send_anim").and_then(|v| v.parse().ok()).unwrap_or(7);
        let media_hd = kv("media_hd").as_deref() != Some("0");
        // 0.10 made every animation anew: everyone sees them once, "Reduced" and "Off" stay a
        // click away in the settings
        if kv("anim_new").is_none() {
            let _ = db::kv_set(&db, "anim_new", "1");
            if kv("anim").as_deref() == Some("1") {
                let _ = db::kv_set(&db, "anim", "2");
            }
        }
        let anim = AnimLevel::from_u8(kv("anim").and_then(|v| v.parse().ok()).unwrap_or(2));
        let mut settings = settings;
        settings.sound = flag("sound");
        *shared.settings.lock() = settings.clone();
        let drafts: HashMap<String, String> = {
            let mut st = db.prepare("SELECT substr(k, 7), v FROM kv WHERE k LIKE 'draft:%'").expect("drafts");
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.filter_map(|x| x.ok()).collect()).unwrap_or_default()
        };
        let autostart = flag("autostart_set") && kv("autostart").as_deref() == Some("1");
        let start_hidden = std::env::args().any(|a| a == "--hidden");
        let calls_list = db::list_calls(&db, 200).unwrap_or_default();
        let missed_calls = db::unseen_missed_calls(&db);
        let statuses = db::list_statuses(&db, now()).unwrap_or_default();
        Self {
            rx,
            cmd,
            shared,
            db,
            tray,
            visible: true,
            quitting: false,
            phase: if chats.is_empty() { Phase::Connecting } else { Phase::Main },
            status: "Connecting…".into(),
            connected: false,
            qr: None,
            pair_code: None,
            phone_input: String::new(),
            chats,
            chats_dirty: false,
            chats_loaded_at: Moment::now(),
            show_archived: false,
            search: String::new(),
            search_ran: String::new(),
            hits: vec![],
            open: None,
            msgs: vec![],
            msgs_dirty: false,
            has_more: false,
            scroll_to: None,
            composer: String::new(),
            textures: HashMap::new(),
            bubble_w: HashMap::new(),
            img_loading: HashSet::new(),
            img_tx,
            img_rx,
            downloads: HashSet::new(),
            failed_downloads: HashSet::new(),
            open_after_download: HashSet::new(),
            typing: HashMap::new(),
            avatars,
            avatar_requested: HashSet::new(),
            call: CallUi::Idle,
            muted: false,
            toasts: vec![],
            tab: Tab::Chats,
            info_open: false,
            group_info: None,
            about: HashMap::new(),
            me: None,
            stickers,
            stickers_dirty: false,
            sticker_requested: HashSet::new(),
            calls_list,
            calls_dirty: false,
            missed_calls,
            statuses,
            statuses_dirty: false,
            status_view: None,
            status_requested: HashSet::new(),
            status_compose: String::new(),
            picker: None,
            emoji_search: String::new(),
            picker_anchor: None,
            picker_top: None,
            emoji_shown: None,
            wheel_vel: Vec2::ZERO,
            wheel_at: Moment::now(),
            min_size_for: 0.0,
            picker_last: PickerTab::Emoji,
            sticker_jump: None,
            emoji_jump: None,
            emoji_freq: None,
            emoji_sections: None,
            recent_emojis,
            recorder: None,
            player: None,
            video_upgrade: false,
            camera_on: false,
            screen_on: false,
            call_people: vec![],
            call_aside: false,
            call_seen: None,
            call_shown: false,
            call_at_rest: true,
            self_view_since: None,
            vid_shown: HashMap::new(),
            screens: vec![],
            ai,
            settings,
            close_to_tray,
            auto_dl,
            media_sizes: HashMap::new(),
            name_edit: String::new(),
            about_edit: String::new(),
            loaded_channels: HashSet::new(),
            fx: fx::Fx::default(),
            anim,
            reactions: HashMap::new(),
            reply_to: None,
            editing: None,
            forward: None,
            confirm_delete: None,
            delete_opened: None,
            hover_msg: None,
            hover_msg_next: None,
            chat_search: None,
            viewer: None,
            attachments: vec![],
            media: HashMap::new(),
            media_hd,
            media_errors: Default::default(),
            composer_at: egui::Pos2::ZERO,
            mentions: HashMap::new(),
            mention_fetch: None,
            flash: None,
            appear: HashMap::new(),
            max_rowid: 0,
            unread_marker: None,
            at_bottom: true,
            new_below: 0,
            scroll_bottom: false,
            drafts,
            presence: HashMap::new(),
            typing_sent: None,
            last_keystroke: Moment::now(),
            online_sent: None,
            presence_mode,
            ring: None,
            ring_kind: 0,
            zoom,
            autostart,
            starred: vec![],
            tab_changed: Moment::now(),
            send_btn: egui::Pos2::ZERO,
            wallpaper,
            send_anim,
            fly: HashMap::new(),
            attach_open: false,
            attach_dialog_state: attach::AttachDialog::None,
            sticker_maker: None,
            sound_wait: None,
            chat_held: Moment::past(),
            sticker_player: None,
            #[cfg(feature = "demo")]
            demo_reload: None,
            focus_composer: false,
            refreshed_avatars: HashSet::new(),
            aspect: HashMap::new(),
            info_cache: None,
            storage_cache: Default::default(),
            rx_names: HashMap::new(),
            pending_fly: None,
            plane_launch: None,
            bubble_rects: HashMap::new(),
            letters: ((0, 255), 0),
            waves: HashMap::new(),
            wave_rx: std::sync::mpsc::channel(),
            voice_load: None,
            extents: vec![],
            extent_for: (0, 0, false),
            list_offset: 0.0,
            list_glide: None,
            last_lifted: None,
            banner_since: None,
            media_rects: HashMap::new(),
            tex_used: HashMap::new(),
            scroller: Default::default(),
            clock: Default::default(),
            surfaces: Default::default(),
            msg_menu: None,
            chat_filter: 0,
            sticker_failed: HashSet::new(),
            blocked: blocked_init,
            confirm: None,
            new_group: None,
            polls_tallied: HashSet::new(),
            pins: vec![],
            pin_idx: 0,
            preview_cache: HashMap::new(),
            link_previews: HashMap::new(),
            preview_dismissed: None,
            group_name_edit: None,
            group_desc_edit: None,
            info_tab: 0,
            privacy: vec![],
            app_lock: app_lock.clone(),
            locked: app_lock.is_some(),
            lock_input: String::new(),
            lock_error: String::new(),
            lock_minutes,
            last_input: Moment::now(),
            pin_setup: None,
            hotkey: None,
            hotkey_on,
            spellcheck,
            mini_chat: None,
            mini_msgs: None,
            mini_text: String::new(),
            privacy_requested: false,
            devices: Default::default(),
            new_account: String::new(),
            spell_word: None,
            anims: HashMap::new(),
            gif_players: HashMap::new(),
            gif_ids: HashSet::new(),
            autoplay,
            packs: packs_init,
            wheel_pending: Vec2::ZERO,
            smooth_scroll,
            voice_speed,
            msg_info: None,
            swipe: None,
            chat_timer: 0,
            glide_sel: false,
            names: HashMap::new(),
            update: Default::default(),
            auto_update,
            update_checked: None,
            update_dismissed: None,
            update_toasted: false,
            started: Moment::now(),
            locked_chats,
            show_locked: false,
            lock_prompt: None,
            recent_first,
            sticker_view: None,
            last_typer: None,
            bump_on_send: bump_on_send,
            list_to_top: false,
            quote_thumbs: HashMap::new(),
            emoji_add: None,
            pending_look: None,
            look_captured: false,
            look_fade: None,
            row_pos: None,
            first_row: None,
            vanish: None,
                                            chat_opened: Moment::now(),
            pops: HashMap::new(),
            row_h: HashMap::new(),
            run_last: true,
            wall_dialog: None,
            org: organize_init,
            pending_folder_chat: None,
            chat_col: None,
            compact,
            link_previews_on: link_previews,
            bg_pause,
            bad_images: HashSet::new(),
            slider_tmp: HashMap::new(),
            searcher,
            pin_text: None,
            react_picker: None,
            preview_fly: None,
            video: None,
        }
        .with_hidden(start_hidden)
    }

    fn with_hidden(mut self, hidden: bool) -> Self {
        if hidden && self.tray.is_some() {
            self.visible = false;
        }
        self
    }

    fn repaint_fn(&self) -> Arc<dyn Fn() + Send + Sync> {
        let shared = self.shared.clone();
        Arc::new(move || {
            if let Some(f) = shared.repaint.lock().as_ref() {
                f();
            }
        })
    }

    fn handle_event(&mut self, ctx: &egui::Context, ev: UiEvent) {
        match ev {
            UiEvent::Qr(code) => {
                self.phase = Phase::Login;
                self.qr = Some(qr_texture(ctx, &code));
            }
            UiEvent::PairCode(code) => {
                self.phase = Phase::Login;
                self.pair_code = Some(code);
            }
            UiEvent::Status(s) => self.status = s,
            UiEvent::NamesChanged => self.names.clear(),
            UiEvent::FullAvatar { jid, path } => self.full_avatar_ready(&jid, path),
            UiEvent::Connected => {
                self.connected = true;
                self.status = "Online".into();
                self.phase = Phase::Main;
                self.qr = None;
                self.pair_code = None;
                self.chats_dirty = true;
                // pictures asked for before we were online failed with NotConnected: ask again
                let known: HashSet<String> = self.avatars.keys().cloned().collect();
                self.avatar_requested.retain(|j| known.contains(j));
            }
            UiEvent::Disconnected => {
                self.connected = false;
                self.status = "Reconnecting…".into();
            }
            UiEvent::LoggedOut => {
                self.connected = false;
                self.phase = Phase::Login;
                self.qr = None;
                self.pair_code = None;
                self.status = "Logged out. Getting a new QR code…".into();
            }
            UiEvent::ChatsChanged => {
                self.chats_dirty = true;
                self.msgs_dirty = true;
            }
            UiEvent::ChatChanged(c) => {
                // its place in the list (and the last-message line) may have changed too
                self.chats_dirty = true;
                if self.open.as_deref() == Some(&c) {
                    self.msgs_dirty = true;
                }
            }
            UiEvent::MediaReady { chat, id } => {
                self.downloads.remove(&id);
                if self.open_after_download.remove(&id)
                    && let Ok(Some(m)) = db::get_message(&self.db, &chat, &id)
                    && let Some(p) = m.media_path
                {
                    self.open_media(&p, "Video");
                }
                if self.open.as_deref() == Some(&chat) {
                    self.msgs_dirty = true;
                }
            }
            UiEvent::Typing { chat, typing, who, audio } => {
                if typing {
                    let what = if audio { "recording audio" } else { "typing" };
                    let label = match &who {
                        Some(w) => {
                            let n = self.who(w).unwrap_or_default();
                            let n = n.trim_start_matches("~ ");
                            let first = if n.starts_with('+') { n } else { n.split_whitespace().next().unwrap_or("Someone") };
                            format!("{first} is {what}")
                        }
                        None => what.to_string(),
                    };
                    self.typing.insert(chat, (Moment::now(), label, who, audio));
                } else {
                    self.typing.remove(&chat);
                }
            }
            UiEvent::AvatarReady { jid, path } => {
                self.textures.remove(&format!("av:{jid}"));
                self.avatars.insert(jid, path);
            }
            UiEvent::Toast(t) => self.toast(t),
            UiEvent::Blocked(list) => self.blocked = list.into_iter().collect(),
            UiEvent::OpenChat(j) => {
                self.chats_dirty = true;
                self.tab = Tab::Chats;
                self.open_chat(&j, None);
            }
            UiEvent::InviteLink(link) => {
                ui_ctx_copy(&link);
                self.toast(format!("Invite link copied: {link}"));
            }
            UiEvent::Privacy(list) => self.privacy = list,
            UiEvent::AvatarExpired(jid) => {
                self.textures.remove(&format!("av:{jid}"));
                self.avatars.remove(&jid);
                self.avatar_requested.remove(&jid);
            }
            UiEvent::LinkPreview { url, title, descr, thumb } => {
                self.link_previews.insert(url.clone(), Some(crate::backend::LinkPreviewData { url, title, descr, thumb }));
            }
            UiEvent::AvatarChanged(jid) => {
                self.textures.remove(&format!("av:{jid}"));
                self.avatars.remove(&jid);
                self.avatar_requested.remove(&jid);
            }
            UiEvent::Call(c) => {
                if matches!(c, CallUi::Incoming { .. }) {
                    // Pop the window up even if it's in the tray.
                    self.visible = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
                }
                if matches!(c, CallUi::Idle) {
                    self.muted = false;
                    self.video_upgrade = false;
                    self.camera_on = false;
                    self.screen_on = false;
                    self.call_aside = false;
                    self.call_people.clear();
                }
                if let CallUi::Active { video, .. } | CallUi::Outgoing { video, .. } = &c {
                    self.camera_on = *video && !self.screen_on;
                }
                self.call = c;
            }
            UiEvent::CallPeople(p) => self.call_people = p,
            UiEvent::CallVideo { camera, screen } => {
                self.camera_on = camera;
                self.screen_on = screen;
            }
            UiEvent::VideoUpgradeRequest => self.video_upgrade = true,
            UiEvent::StickersChanged => self.stickers_dirty = true,
            UiEvent::CallsChanged => self.calls_dirty = true,
            UiEvent::StatusesChanged => self.statuses_dirty = true,
            UiEvent::StatusMediaReady(id) => {
                self.status_requested.remove(&id);
                self.statuses_dirty = true;
            }
            UiEvent::Me { jid, name } => {
                // don't overwrite what the user is typing; do replace the old "LiteWA" placeholder
                if self.name_edit.is_empty() || self.name_edit == "LiteWA" || self.me.as_ref().is_some_and(|m| m.1 == self.name_edit) {
                    self.name_edit = name.clone();
                }
                self.me = Some((jid, name));
            }
            UiEvent::MyAbout(about) => {
                if self.about_edit.is_empty() {
                    self.about_edit = about;
                }
            }
            UiEvent::StickerFailed(sha) => {
                self.sticker_failed.insert(sha);
            }
            UiEvent::StickerSound { id, path } => self.sticker_sound_ready(id, path),
            UiEvent::GroupInfo { jid, description, members } => self.group_info = Some((jid, description, members)),
            UiEvent::Presence { jid, online, last_seen } => {
                self.presence.insert(jid, (online, last_seen));
            }
            UiEvent::About { jid, about } => {
                self.about.insert(jid, about);
            }
            UiEvent::DownloadFailed { id, error } => {
                self.downloads.remove(&id);
                self.open_after_download.remove(&id);
                // Never auto-retry a failed download (expired media etc.); a click still retries.
                self.failed_downloads.insert(id);
                if !error.is_empty() {
                    self.toast(error);
                }
            }
            UiEvent::Error(e) => {
                log::warn!("{e}");
                self.toast(e);
            }
        }
    }

    fn toast(&mut self, msg: String) {
        if self.toasts.iter().any(|(t, _)| *t == msg) {
            return;
        }
        self.toasts.push((msg, Moment::now()));
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    fn open_chat(&mut self, jid: &str, jump_to: Option<(String, i64)>) {
        if self.open.as_deref() != Some(jid) {
            // pictures of the last chats stay loaded, so going back and forth doesn't flash
            self.trim_textures();
            self.bubble_w.clear();
            self.row_h.clear();
            self.extents.clear();
            self.save_draft();
            self.composer = self.drafts.get(jid).cloned().unwrap_or_default();
            self.media_resume(jid);
            self.reply_to = None;
            self.editing = None;
            self.chat_search = None;
            self.appear.clear();
            self.media_rects.clear();
            self.chat_opened = Moment::now();
            self.new_below = 0;
            self.unread_marker = None;
            if jid.ends_with("@s.whatsapp.net") {
                let _ = self.cmd.send(Cmd::Subscribe(jid.to_string()));
            }
        }
        self.open = Some(jid.to_string());
        self.status_view = None;
        self.group_info = None;
        self.picker = None;
        *self.shared.open_chat.lock() = Some(jid.to_string());
        if jid.ends_with("@newsletter") && self.loaded_channels.insert(jid.to_string()) {
            let _ = self.cmd.send(Cmd::LoadChannel(jid.to_string()));
        }
        if self.info_open {
            self.request_info(jid);
        }
        match jump_to {
            Some((id, ts)) => {
                self.msgs = db::load_messages_since(&self.db, jid, ts - 3600).unwrap_or_default();
                self.has_more = true;
                self.scroll_to = Some((id, scroller::Place::Middle));
            }
            None => {
                let unread = self.chats.iter().find(|c| c.jid == jid).map(|c| c.unread).unwrap_or(0);
                self.msgs = db::load_messages(&self.db, jid, None, PAGE.max(unread + 20)).unwrap_or_default();
                self.has_more = self.msgs.len() as i64 >= PAGE;
                self.scroll_to = None;
                // "N unread messages" divider before the first unread incoming message
                if unread > 0 {
                    let incoming: Vec<&MsgRow> = self.msgs.iter().filter(|m| !m.from_me).collect();
                    if let Some(first) = incoming.len().checked_sub(unread as usize).and_then(|i| incoming.get(i)) {
                        self.unread_marker = Some((first.id.clone(), unread));
                        self.scroll_to = Some((first.id.clone(), scroller::Place::Top));
                    }
                }
            }
        }
        // a chat always opens at its newest message, or at the one it was opened for
        let to = self.scroll_to.take().and_then(|(id, place)| self.msgs.iter().find(|m| m.id == id).map(|m| (m.rowid, place)));
        self.scroller.open(to);
        self.at_bottom = to.is_none();
        self.max_rowid = self.msgs.iter().map(|m| m.rowid).max().unwrap_or(0);
        self.reactions = db::chat_reactions(&self.db, jid).unwrap_or_default();
        self.refresh_rx_names();
        self.info_cache = None;
        self.focus_composer = true;
        if self.refreshed_avatars.insert(jid.to_string()) {
            let _ = self.cmd.send(Cmd::RefreshAvatar(jid.to_string()));
        }
        let _ = self.cmd.send(Cmd::OpenedChat(jid.to_string()));
    }

    /// Draws the letters of every text size once, a size per frame right after the start. egui
    /// makes them on first use otherwise, and when its picture of letters is full it has to grow
    /// and go to the graphics card again: a tenth of a second in the middle of an animation.
    fn warm_letters(&mut self, ctx: &egui::Context) {
        const LETTERS: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789çğıöşüÇĞİÖŞÜâéñäß.,:;!?'\"()/-_+*@#%&=<>…·~“”’";
        const SIZES: [f32; 10] = [14.5, 13.5, 12.5, 15.5, 12.0, 13.0, 14.0, 11.0, 16.0, 24.0];
        let shape = (ctx.pixels_per_point().to_bits(), style::style());
        if self.letters.0 != shape {
            // very large letters first: they make it grow to its full size at once
            self.letters = (shape, 0);
            for i in 0..3 {
                ctx.fonts_mut(|f| f.layout_no_wrap("MWQB@".into(), FontId::proportional(210.0 + i as f32), Color32::WHITE));
            }
        }
        let n = self.letters.1;
        let bold_f = egui::FontFamily::Name("bold".into());
        if let Some(size) = SIZES.get(n / 2) {
            let family = if n % 2 == 0 { egui::FontFamily::Proportional } else { bold_f };
            ctx.fonts_mut(|f| f.layout_no_wrap(LETTERS.into(), FontId::new(*size, family), Color32::WHITE));
            self.letters.1 += 1;
            ctx.request_repaint();
        }
    }

    /// Drops the pictures that weren't shown for the longest time once there are too many.
    fn trim_textures(&mut self) {
        const KEEP: usize = 160 << 20;
        let sticky = |k: &str| k.starts_with("qr") || k.starts_with("av:") || k.starts_with("em:") || k.starts_with("wall:");
        let size = |t: &TextureHandle| t.byte_size();
        let mut total: usize = self.textures.iter().filter(|(k, _)| !sticky(k)).map(|(_, t)| size(t)).sum();
        if total <= KEEP {
            return;
        }
        let mut old: Vec<(Moment, String)> = self.textures.keys().filter(|k| !sticky(k)).map(|k| (self.tex_used.get(k).copied().unwrap_or(Moment::past()), k.clone())).collect();
        old.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        for (_, k) in old {
            if total <= KEEP / 2 {
                break;
            }
            if let Some(t) = self.textures.remove(&k) {
                total = total.saturating_sub(size(&t));
            }
            self.tex_used.remove(&k);
        }
    }

    fn request_info(&mut self, jid: &str) {
        if jid.ends_with("@g.us") {
            let _ = self.cmd.send(Cmd::FetchGroupInfo(jid.to_string()));
        } else if jid.ends_with("@s.whatsapp.net") && !self.about.contains_key(jid) {
            let _ = self.cmd.send(Cmd::FetchAbout(jid.to_string()));
        }
    }

    fn save_draft(&mut self) {
        self.media_park();
        if let Some(old) = self.open.clone() {
            let d = if self.editing.is_some() { String::new() } else { self.composer.trim_end().to_string() };
            let k = format!("draft:{old}");
            if d.is_empty() {
                self.drafts.remove(&old);
                let _ = self.db.execute("DELETE FROM kv WHERE k = ?1", [&k]);
            } else {
                self.drafts.insert(old, d.clone());
                let _ = db::kv_set(&self.db, &k, &d);
            }
        }
    }

    fn reload_msgs(&mut self) {
        let Some(chat) = self.open.clone() else { return };
        // Keep the already-loaded window size so "load older" isn't undone.
        // keep exactly the same oldest message: re-querying "newest N" would pull in extra
        // older messages on top and make the whole list jump for a frame (on every send)
        let first_ts = self.msgs.first().map(|m| m.ts);
        let msgs = match first_ts {
            Some(ft) => db::load_messages_since(&self.db, &chat, ft).unwrap_or_default(),
            None => db::load_messages(&self.db, &chat, None, PAGE).unwrap_or_default(),
        };
        // new arrivals get an entrance animation, and the list slides up to make room
        if msgs.iter().any(|m| m.rowid > self.max_rowid) {
            self.scroller.arrival();
        }
        let now = Moment::now();
        for m in msgs.iter().filter(|m| m.rowid > self.max_rowid) {
            if m.from_me
                && let Some(mut l) = self.pending_fly.take()
                && l.at.elapsed() < Duration::from_secs(8)
            {
                l.at = Moment::now();
                self.fly.insert(m.rowid, std::rc::Rc::new(l));
                continue;
            }
            self.appear.insert(m.id.clone(), now);
            if !self.at_bottom && !m.from_me {
                self.new_below += 1;
            }
        }
        self.max_rowid = msgs.iter().map(|m| m.rowid).max().unwrap_or(self.max_rowid);
        // sizes stay with their messages when some come or go
        if msgs.len() != self.msgs.len() {
            let old: HashMap<i64, scroller::Extent> = self.extents.iter().filter(|e| e.count == 1).map(|e| (e.row, *e)).collect();
            self.extents = msgs.iter().map(|m| old.get(&m.rowid).copied().unwrap_or_default()).collect();
        }
        self.msgs = msgs;
        self.pins = crate::db_extra::pins(&self.db, &chat);
        self.gif_ids = crate::db_extra::gifs(&self.db, &chat);
        self.chat_timer = crate::db_extra::timer(&self.db, &chat);
        self.pin_text = None;
        self.preview_cache.clear();
        self.reactions = db::chat_reactions(&self.db, &chat).unwrap_or_default();
        self.refresh_rx_names();
        self.info_cache = None;
    }

    fn refresh_rx_names(&mut self) {
        for list in self.reactions.values() {
            for (_, w) in list {
                if w != "me" && !self.rx_names.contains_key(w) {
                    let n = db::contact_name(&self.db, w).unwrap_or_else(|| format!("+{}", w.split('@').next().unwrap_or("")));
                    self.rx_names.insert(w.clone(), n);
                }
            }
        }
    }

    fn load_older(&mut self) {
        let Some(chat) = self.open.clone() else { return };
        let Some(first) = self.msgs.first() else { return };
        let mut older = db::load_messages(&self.db, &chat, Some((first.ts, first.rowid)), PAGE).unwrap_or_default();
        self.has_more = older.len() as i64 == PAGE;
        self.extents.splice(0..0, std::iter::repeat_n(Default::default(), older.len()));
        older.append(&mut self.msgs);
        self.msgs = older;
    }

    /// Profile picture texture for a chat; asks the backend for it the first time it's on screen.
    fn avatar(&mut self, ctx: &egui::Context, jid: &str) -> Option<TextureHandle> {
        match self.avatars.get(jid) {
            Some(Some(path)) => {
                let path = path.clone();
                self.texture(ctx, &format!("av:{jid}"), 96, || std::fs::read(path).ok())
            }
            Some(None) => None,
            None => {
                if self.avatar_requested.insert(jid.to_string()) {
                    let _ = self.cmd.send(Cmd::FetchAvatar(jid.to_string()));
                }
                None
            }
        }
    }

    fn paint_avatar(&mut self, ui: &egui::Ui, center: egui::Pos2, r: f32, jid: &str, name: &str, is_group: bool) {
        let ctx = ui.ctx().clone();
        if let Some(t) = self.avatar(&ctx, jid) {
            egui::Image::new(&t)
                .uv(panels::square_uv(t.size_vec2()))
                .corner_radius(r as u8)
                .paint_at(ui, egui::Rect::from_center_size(center, Vec2::splat(r * 2.0)));
            return;
        }
        let p = ui.painter();
        // WhatsApp's default picture: grey disc with a silhouette
        let _ = (jid, name);
        let (bg, fg) = if luma(BG().to_opaque()) > 0.5 { (Color32::from_rgb(0xdf, 0xe5, 0xe7), Color32::WHITE) } else { (Color32::from_rgb(0x6a, 0x71, 0x75), Color32::from_rgb(0xcf, 0xd4, 0xd6)) };
        p.circle_filled(center, r, bg);
        paint_icon(&p.with_clip_rect(egui::Rect::from_center_size(center, Vec2::splat(r * 2.0))), center + Vec2::new(0.0, r * 0.12), if is_group { icons::USERS_THREE } else { icons::USER }, r * 1.25, fg, true);
    }

    /// Global keyboard shortcuts.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Alt+letter is a shortcut, never typing (AltGr = Ctrl+Alt still types @, € …)
        ctx.input_mut(|i| {
            let alt_combo = (i.modifiers.alt && !i.modifiers.ctrl && !i.modifiers.command)
                || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, modifiers, .. } if modifiers.alt && !modifiers.ctrl && !modifiers.command));
            if alt_combo {
                i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
            }
        });
        let (cmd, alt, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.alt, i.modifiers.shift));
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
        if pressed(Key::Escape) {
            if self.viewer.is_some() || self.forward.is_some() || self.confirm_delete.is_some() || self.media_open() {
                // overlays handle their own Esc
            } else if self.chat_search.is_some() {
                self.chat_search = None;
            } else if self.editing.is_some() || self.reply_to.is_some() {
                if self.editing.take().is_some() {
                    self.composer.clear();
                }
                self.reply_to = None;
            } else if self.picker.is_some() {
                self.picker = None;
            } else if self.status_view.is_some() {
                self.status_view = None;
            } else if self.info_open {
                self.info_open = false;
            }
        }
        if cmd && pressed(Key::F) && self.open.is_some() {
            self.chat_search = Some(msgops::ChatSearch { query: String::new(), ran: String::new(), hits: vec![], idx: 0 });
        }
        if cmd && pressed(Key::K) {
            self.tab = Tab::Chats;
            self.tab_changed = Moment::now();
            ctx.memory_mut(|m| m.request_focus(egui::Id::unique("chat_list_search")));
        }
        if cmd && pressed(Key::E) && self.open.is_some() {
            self.picker = if self.picker.is_some() { None } else { Some(self.picker_last) };
        }
        if cmd && pressed(Key::Comma) {
            self.tab = Tab::Settings;
            self.tab_changed = Moment::now();
        }
        if cmd && !shift {
            for (k, t) in [(Key::Num1, Tab::Chats), (Key::Num2, Tab::Calls), (Key::Num3, Tab::Status), (Key::Num4, Tab::Channels), (Key::Num5, Tab::Communities)] {
                if pressed(k) {
                    self.tab = t;
                    self.tab_changed = Moment::now();
                }
            }
        }
        // zoom
        let mut z = self.zoom;
        if cmd && (pressed(Key::Plus) || pressed(Key::Equals)) {
            z = (z + 0.05).min(1.75);
        }
        if cmd && pressed(Key::Minus) {
            z = (z - 0.05).max(0.75);
        }
        if cmd && pressed(Key::Num0) {
            z = 1.0;
        }
        if (z - self.zoom).abs() > 0.001 {
            self.set_zoom(ctx, z);
        }
        self.hover_shortcuts(ctx);
        self.auto_update_check(ctx);
        // Alt+Up/Down: previous/next chat in the list
        if alt && (pressed(Key::ArrowUp) || pressed(Key::ArrowDown)) {
            let list: Vec<String> = self.chats.iter().filter(|c| !c.archived && !c.is_channel() && !c.is_community).map(|c| c.jid.clone()).collect();
            if !list.is_empty() {
                let cur = self.open.as_ref().and_then(|o| list.iter().position(|j| j == o));
                let next = match (cur, pressed(Key::ArrowDown)) {
                    (None, _) => 0,
                    (Some(i), true) => (i + 1).min(list.len() - 1),
                    (Some(i), false) => i.saturating_sub(1),
                };
                let j = list[next].clone();
                self.open_chat(&j, None);
            }
        }
    }

    fn set_zoom(&mut self, ctx: &egui::Context, z: f32) {
        let z = z.clamp(0.75, 1.75);
        self.zoom = z;
        ctx.set_zoom_factor(z);
        let _ = db::kv_set(&self.db, "ui_size", &format!("{z:.2}"));
    }


    /// Get (or start decoding) a texture. `bytes` is read lazily only if needed.
    /// Texture for `key`; `src` (reading the file, usually) and decoding both run on the
    /// decode threads, so a slow disk / virus scanner never stalls the window.
    fn texture(&mut self, ctx: &egui::Context, key: &str, max_px: u32, src: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) -> Option<TextureHandle> {
        if let Some(t) = self.textures.get(key) {
            let t = t.clone();
            match self.tex_used.get_mut(key) {
                Some(u) => *u = Moment::now(),
                None => {
                    self.tex_used.insert(key.to_string(), Moment::now());
                }
            }
            return Some(t);
        }
        if self.img_loading.contains(key) || self.bad_images.contains(key) {
            return None;
        }
        self.img_loading.insert(key.to_string());
        let tx = self.img_tx.clone();
        let key = key.to_string();
        let ctx = ctx.clone();
        decode_pool(move || {
            let img = src().and_then(|bytes| decode_image(&bytes, max_px));
            let _ = tx.send(ImgDone { key, img });
            ctx.request_repaint();
        });
        None
    }
}

/// Decode any picture (format guessed from the bytes, no size limits), upright per its EXIF
/// orientation, scaled down to `max_px`.
fn decode_image(bytes: &[u8], max_px: u32) -> Option<egui::ColorImage> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    reader.no_limits();
    let mut dec = reader.into_decoder().ok()?;
    let orient = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut i = image::DynamicImage::from_decoder(dec).ok()?;
    i.apply_orientation(orient);
    let i = if i.width() > max_px || i.height() > max_px { i.thumbnail(max_px, max_px) } else { i };
    let rgba = i.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba))
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.input_hook(ctx, raw);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if std::env::var_os("LITEWA_FPS").is_some() {
            use std::sync::atomic::AtomicU64;
            static N: AtomicU64 = AtomicU64::new(0);
            static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let t0 = T0.get_or_init(std::time::Instant::now);
            let n = N.fetch_add(1, Ordering::Relaxed);
            if n.is_multiple_of(60) {
                eprintln!("frame {n} at {:.2}s", t0.elapsed().as_secs_f32());
            }
            if n.is_multiple_of(7) {
                eprintln!("causes: {:?}", ctx.repaint_causes());
            }
        }
        while let Ok(ev) = self.rx.try_recv() {
            self.handle_event(ctx, ev);
        }
        for t in std::mem::take(&mut *BG_TOASTS.lock()) {
            self.toast(t);
        }
        while let Ok(done) = self.img_rx.try_recv() {
            self.img_loading.remove(&done.key);
            if let Some(img) = done.img {
                // wallpapers repeat (for "Tile"); everything else clamps
                let opts = if done.key.starts_with("wall:") { TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..TextureOptions::LINEAR } } else { TextureOptions::LINEAR };
                let t = ctx.load_texture(&done.key, img, opts);
                self.textures.insert(done.key, t);
            } else {
                // broken file: remember it, so it isn't re-read and re-decoded every frame
                self.bad_images.insert(done.key);
            }
        }

        // Tray actions
        if let Some(t) = &self.tray {
            if t.take_quit() {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if t.take_show() {
                self.visible = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        if !self.visible {
            self.shared.focused.store(false, Ordering::Relaxed);
        }

        // Batch chat-list reloads (history sync can fire hundreds of events).
        if self.chats_dirty {
            if self.chats_loaded_at.elapsed() > Duration::from_millis(250) {
                let before: Option<usize> = self.open.as_ref().and_then(|o| self.chats.iter().position(|c| c.jid == *o));
                self.chats = db::load_chats(&self.db, now()).unwrap_or_default();
                self.chats_dirty = false;
                // "Move chat to the top when you send" turned off: the open chat stays where it was
                if !self.bump_on_send
                    && let (Some(b), Some(o)) = (before, self.open.clone())
                    && let Some(now_i) = self.chats.iter().position(|c| c.jid == o)
                    && now_i != b
                    && !self.chats[now_i].pinned
                {
                    let c = self.chats.remove(now_i);
                    self.chats.insert(b.min(self.chats.len()), c);
                }
                self.chats_loaded_at = Moment::now();
                if let Some(t) = &self.tray {
                    t.set_unread(self.chats.iter().filter(|c| c.unread > 0 && !c.muted).count());
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(260));
            }
        }
        if self.msgs_dirty {
            self.reload_msgs();
            self.msgs_dirty = false;
        }
        if self.stickers_dirty {
            self.packs = crate::db_extra::packs(&self.db);
            self.stickers = db::list_stickers(&self.db, 300).unwrap_or_default();
            self.stickers_dirty = false;
        }
        if self.calls_dirty {
            self.calls_list = db::list_calls(&self.db, 200).unwrap_or_default();
            self.missed_calls = db::unseen_missed_calls(&self.db);
            self.calls_dirty = false;
        }
        if self.statuses_dirty {
            self.statuses = db::list_statuses(&self.db, now()).unwrap_or_default();
            self.statuses_dirty = false;
        }
        if self.sticker_player.as_ref().is_some_and(|p| p.finished()) {
            self.sticker_player = None;
        }
        if self.player.as_ref().is_some_and(|p| p.finished()) {
            self.player = None;
        }
        // call sounds
        let want = match &self.call {
            CallUi::Incoming { .. } if self.settings.sound => 1,
            CallUi::Outgoing { .. } if self.settings.sound => 2,
            _ => 0,
        };
        if want != self.ring_kind {
            self.ring_kind = want;
            self.ring = match want {
                1 => Some(crate::sound::ringtone()),
                2 => Some(crate::sound::ringback()),
                _ => None,
            };
        }
        // presence (Settings → Privacy → Show me online): while focused / while open / never
        let focused = self.shared.focused.load(Ordering::Relaxed);
        let online = match self.presence_mode {
            1 => true,
            2 => false,
            _ => focused,
        };
        if self.online_sent != Some(online) && self.connected {
            self.online_sent = Some(online);
            let _ = self.cmd.send(Cmd::SetOnline(online));
        }
        self.typing.retain(|_, t| t.0.elapsed() < Duration::from_secs(8));
        self.toasts.retain(|(_, t)| t.elapsed() < Duration::from_secs(6));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(feature = "demo")]
        if !ui.ctx().will_discard() {
            demo::time_frame(_frame.info().cpu_usage);
        }
        let prof = std::env::var_os("LITEWA_PROF").is_some().then(std::time::Instant::now);
        self.ui_inner(ui);
        let ctx = ui.ctx().clone();
        self.flow_popups(&ctx);
        style::glass_popups(&ctx);
        self.look_frame_end(&ctx);
        style::paint_scanlines(ui.ctx());
        if let Some(t) = prof {
            static ACC: parking_lot::Mutex<(f64, u32)> = parking_lot::Mutex::new((0.0, 0));
            let mut a = ACC.lock();
            a.0 += t.elapsed().as_secs_f64() * 1000.0;
            a.1 += 1;
            if a.1 == 60 {
                eprintln!("ui avg {:.2} ms", a.0 / 60.0);
                *a = (0.0, 0);
            }
        }
    }
}

impl App {
    fn ui_inner(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        liquid::reset_snapshot();
        self.look_frame_start(&ctx);
        self.warm_letters(&ctx);
        self.keep_min_size(&ctx);
        // glass lights up where you press it
        if style::real_glass()
            && self.anim != AnimLevel::Off
            && let Some(p) = ctx.input(|i| i.pointer.press_origin().filter(|_| i.pointer.primary_pressed()))
        {
            *liquid::PRESS.lock() = Some((p, Moment::now()));
        }
        if liquid::press_active() {
            ctx.request_repaint();
        }
        if let Some((chat, id, t)) = &self.vanish
            && t.elapsed().as_secs_f32() >= self.anim_secs(0.3)
        {
            let _ = self.cmd.send(Cmd::DeleteForMe { chat: chat.clone(), id: id.clone() });
            self.vanish = None;
        }
        fx::ANIM_OFF.store(self.anim == AnimLevel::Off, Ordering::Relaxed);
        motion::LEVEL.store(self.anim.as_u8() as u32, Ordering::Relaxed);
        // the pointer is the light that glints on the glass
        *liquid::LIGHT.lock() = if style::real_glass() { ctx.input(|i| i.pointer.hover_pos()) } else { None };
        // The graphics driver prepares each kind of glass (and the copies it looks through) the
        // first time it's drawn: do that now, under the background, and not in the first chat.
        if (2..6).contains(&self.letters.1) && style::real_glass() {
            let screen = ctx.content_rect();
            let chat = screen.with_min_x(screen.left() + 420.0);
            let p = ctx.layer_painter(egui::LayerId::background());
            p.add(liquid::snapshot(chat));
            for (i, h) in [60.0, 140.0, 300.0].into_iter().enumerate() {
                let r = egui::Rect::from_min_size(chat.min + Vec2::new(20.0, 80.0 * i as f32), Vec2::new(260.0, h));
                p.add(style::glass_bubble(r, CornerRadius::same(16), BUBBLE_OUT()));
                p.add(style::selection_glass(r, 16.0, Color32::from_white_alpha(30), 0.5));
                p.add(style::melted_menu(r, 14.0, (r.translate(Vec2::new(0.0, h + 6.0)), 14.0, 20.0), 1.0));
            }
            p.add(style::glass_shape_ex(egui::Rect::from_min_size(chat.min + Vec2::splat(8.0), Vec2::new(chat.width() - 16.0, 60.0)), 20.0, style::bar_tint(), style::Glass::Bar, 1.0));
        }
        self.glass_backdrop(&ctx);
        if self.hotkey.is_none() && self.hotkey_on {
            self.setup_hotkey(&ctx);
        }
        self.handle_hotkey(&ctx);
        // Close button → hide to tray (handled here, where input is fresh)
        if ctx.input(|i| i.viewport().close_requested()) && self.tray.is_some() && self.close_to_tray && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.visible = false;
            self.shared.focused.store(false, Ordering::Relaxed);
            // Free GPU memory while hidden.
            self.textures.retain(|k, _| k.starts_with("qr"));
            self.img_loading.clear();
            return;
        }
        let focused_now = self.visible && ctx.input(|i| i.focused);
        let was_focused = self.shared.focused.swap(focused_now, Ordering::Relaxed);
        // coming back to the window with a chat open: everything in it is now read
        if focused_now && !was_focused && !self.locked
            && let Some(c) = self.open.clone()
        {
            let _ = self.cmd.send(Cmd::OpenedChat(c));
        }
        if self.lock_screen(ui) {
            return;
        }
        // Drag & drop files into the open chat
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() && self.open.is_some() && self.sticker_maker.is_none() {
            self.attachments.extend(dropped);
        }
        // type anywhere → goes into the message box
        if self.open.is_some()
            && self.viewer.is_none()
            && self.sticker_maker.is_none()
            && matches!(self.attach_dialog_state, attach::AttachDialog::None)
            && ctx.memory(|m| m.focused().is_none())
        {
            let typed: String = ctx.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.clone()) } else { None }).collect());
            if !typed.is_empty() && !ctx.input(|i| i.modifiers.command || i.modifiers.alt) {
                self.composer.push_str(&typed);
                self.focus_composer = true;
            }
        }
        self.shortcuts(&ctx);
        self.media_take_in(&ctx);

        let mut main_area = ctx.content_rect();
        match self.phase {
            Phase::Connecting => {
                egui::CentralPanel::default().frame(egui::Frame::new().fill(BG())).show(ui, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.label(RichText::new(format!("LiteWA\n\n{}", self.status)).size(18.0).color(MUTED()));
                    });
                });
            }
            Phase::Login => self.login_ui(ui),
            Phase::Main => {
                egui::Panel::left("rail")
                    .exact_size(if style::style() == 1 { 80.0 } else { 64.0 })
                    .resizable(false)
                    .frame(style::panel_frame(RAIL(), 20))
                    .show_separator_line(style::style() != 1)
                    .show(ui, |ui| {
                        let slot = style::glass_slot(ui);
                        if let Some(sh) = style::bar_shape(ui.ctx(), ui.max_rect(), true) {
                            ui.painter().add(sh);
                        }
                        style::set_on_dark(style::style() == 2);
                        self.rail(ui);
                        style::set_on_dark(false);
                        style::glass_fill(ui, slot, ui.max_rect(), 20.0, RAIL());
                    });
                egui::Panel::left("chats")
                    .resizable(true)
                    .default_size(340.0)
                    .min_size(260.0)
                    // the chat keeps its room when the window gets narrow
                    .max_size((ctx.content_rect().width() - 80.0 - MIN_CHAT_W).clamp(260.0, 520.0))
                    .frame(style::panel_frame(SIDEBAR(), 20))
                    .show_separator_line(style::style() != 1)
                    .show(ui, |ui| {
                        if let Some(s) = style::glass_slot(ui) {
                            let r = ui.max_rect();
                            ui.painter().set(s, style::glass_shape(r, 20.0, SIDEBAR()));
                        }
                        let k = motion::curve(self.tab_changed.secs(), Tuning::new(0.30, 1.0));
                        if k < 0.998 {
                            ui.set_opacity(k);
                            ui.ctx().request_repaint();
                        }
                        // the new panel slides in from the rail
                        let r = ui.max_rect().translate(Vec2::new(-(1.0 - k) * 16.0, 0.0));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| match self.tab {
                            Tab::Chats => self.sidebar(ui),
                            Tab::Calls => self.calls_panel(ui),
                            Tab::Status => self.status_panel(ui),
                            Tab::Channels => self.channels_panel(ui),
                            Tab::Communities => self.communities_panel(ui),
                            Tab::Settings => self.settings_panel(ui),
                            Tab::Starred => self.starred_panel(ui),
                        });
                    });
                let in_call_screen = self.call_screen_open();
                let to_call = self.call_wants_screen();
                let info_t = self.anim_bool(ui.ctx(), "info_open", self.info_open && self.open.is_some() && !to_call && self.status_view.is_none(), 0.25);
                // Beside the chat while the chat keeps a usable width, otherwise over it: it used to
                // take its 360 points no matter what and squash the chat into a thin strip.
                let room = ui.available_rect_before_wrap();
                let info_w = INFO_W.min(room.width());
                let beside = room.width() - INFO_W >= MIN_CHAT_W;
                if info_t > 0.01 && beside {
                    egui::Panel::right("info")
                        .resizable(false)
                        .exact_size(info_w * info_t)
                        .show_separator_line(false)
                        .frame(egui::Frame::new().fill(if style::style() == 1 { Color32::TRANSPARENT } else { SIDEBAR() }))
                        .show(ui, |ui| {
                            // laid out at full width and uncovered, so nothing reflows on the way in
                            let r = ui.max_rect();
                            ui.set_clip_rect(ui.clip_rect().intersect(r));
                            let full = egui::Rect::from_min_size(r.min, Vec2::new(info_w, r.height()));
                            self.info_body(ui, full);
                        });
                }
                egui::CentralPanel::default().frame(egui::Frame::new().fill(BG())).show(ui, |ui| {
                    main_area = ui.max_rect();
                    if in_call_screen {
                        self.call_screen(ui);
                    } else if self.status_view.is_some() {
                        self.status_viewer(ui);
                    } else {
                        self.chat_view(ui);
                        self.clear_chat_color();
                    }
                });
                if info_t > 0.01 && !beside {
                    self.info_sheet(&ctx, room, info_w, info_t);
                }
            }
        }

        self.call_surface(&ctx, main_area);
        self.ai_tick();
        if self.shared.video.screen_closed.swap(false, Ordering::Relaxed) && self.screen_on {
            let _ = self.cmd.send(Cmd::ShareScreen(None));
            self.toast("The window you shared was closed".into());
        }
        #[cfg(feature = "demo")]
        self.demo_tick();
        self.summary_ui(&ctx);

        self.attach_dialogs(&ctx);
        self.sticker_maker_ui(&ctx);
        self.forward_dialog(&ctx);
        self.delete_dialog(&ctx);
        self.viewer_ui(&ctx);
        self.take_opened_video();
        self.video_overlay(&ctx);
        self.confirm_ui(&ctx);
        self.organize_tick(&ctx);
        self.organize_dialogs(&ctx);
        self.msg_info_ui(&ctx);
        self.sticker_view_ui(&ctx);
        self.lock_prompt_ui(&ctx);
        self.chat_wallpaper_ui(&ctx);
        self.emoji_add_ui(&ctx);
        self.custom_emoji_tick();
        self.new_group_ui(&ctx);
        self.mini_window(&ctx);

        // Toasts: slide in from the right, fade out
        if !self.toasts.is_empty() {
            egui::Area::new(egui::Id::unique("litewa_toasts"))
                .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -80.0))
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    for (t, at) in &self.toasts {
                        // springs in like a drop, and the others close the gap when it goes
                        let k = motion::curve(at.secs(), Tuning::APPEAR);
                        let out = motion::smoothstep(6.0 - self.anim_secs(0.35).max(0.001), 6.0, at.secs());
                        ui.set_opacity(motion::smoothstep(0.0, 0.6, k) * (1.0 - out));
                        let r = flow::scaled(ui, (0.7 + 0.3 * k) * (1.0 - 0.15 * out), |r: &egui::Response| r.rect.right_center(), |ui| {
                            let err = t.contains("fail") || t.contains("rror") || t.contains("couldn't") || t.contains("no longer");
                            egui::Frame::new()
                                .fill(if err { Color32::from_rgb(0x5c, 0x1e, 0x1e) } else { style::popup_fill() })
                                .stroke(Stroke::new(1.0, if err { Color32::from_rgb(0x8c, 0x2e, 0x2e) } else { ACCENT().gamma_multiply(0.6) }))
                                .corner_radius(14)
                                .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(80) })
                                .inner_margin(Margin::symmetric(14, 9))
                                .show(ui, |ui| {
                                    ui.set_max_width(360.0);
                                    ui.label(RichText::new(t).color(if err { Color32::WHITE } else { TEXT() }));
                                })
                                .response
                        });
                        ui.add_space(6.0 - (r.rect.height() + 6.0 + ui.spacing().item_spacing.y) * out);
                    }
                });
            // only draw while one is moving; otherwise wake up when the next one leaves
            let busy = self.toasts.iter().any(|(_, t)| t.secs() < 1.5 || t.secs() > 5.6);
            if busy {
                ctx.request_repaint();
            } else {
                let next = self.toasts.iter().map(|(_, t)| 5.6 - t.secs()).fold(5.6, f32::min);
                ctx.request_repaint_after(Duration::from_secs_f32(next.max(0.01)));
            }
        }
        self.fx_paint(&ctx);
    }
}

/// Something slow to find out: worked out once, on a thread of its own.
pub(crate) enum Later<T> {
    New,
    Asked(std::sync::mpsc::Receiver<T>),
    Here(T),
}

impl<T> Default for Later<T> {
    fn default() -> Self {
        Self::New
    }
}

impl<T: Send + 'static> Later<T> {
    fn get(&mut self, ctx: &egui::Context, find: impl FnOnce() -> T + Send + 'static) -> Option<&T> {
        match self {
            Self::New => {
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(find());
                    ctx.request_repaint();
                });
                *self = Self::Asked(rx);
            }
            Self::Asked(rx) => {
                if let Ok(v) = rx.try_recv() {
                    *self = Self::Here(v);
                }
            }
            Self::Here(_) => {}
        }
        if let Self::Here(v) = self { Some(v) } else { None }
    }
}

/// Width of the contact / group info panel, and the least a chat is squeezed to for it.
const INFO_W: f32 = 360.0;
const MIN_CHAT_W: f32 = 400.0;

impl App {
    /// The info panel over the chat (narrow windows): slides in, a click beside it closes it.
    fn info_sheet(&mut self, ctx: &egui::Context, room: egui::Rect, w: f32, t: f32) {
        let rect = egui::Rect::from_min_size(egui::pos2(room.right() - w * t, room.top()), Vec2::new(w, room.height()));
        egui::Area::new(egui::Id::unique("info_sheet")).order(egui::Order::Foreground).fixed_pos(room.min).constrain(false).show(ctx, |ui| {
            ui.set_clip_rect(room);
            let (_, back) = ui.allocate_exact_size(room.size(), Sense::click());
            ui.painter().rect_filled(room, 0.0, Color32::from_black_alpha((90.0 * t) as u8));
            if back.clicked() {
                self.info_open = false;
            }
            // clicks on the sheet itself stay there
            ui.interact(rect, egui::Id::unique("info_sheet_body"), Sense::click());
            if style::style() != 1 {
                if style::shadows() {
                    ui.painter().add(egui::epaint::Shadow { offset: [0, 0], blur: 24, spread: 0, color: Color32::from_black_alpha((120.0 * t) as u8) }.as_shape(rect, CornerRadius::ZERO));
                }
                ui.painter().rect_filled(rect, 0.0, SIDEBAR().to_opaque());
            }
            self.info_body(ui, rect);
        });
    }

    /// The info panel in `r`; a rounded pane of its own in Liquid Glass, like the chat list.
    fn info_body(&mut self, ui: &mut egui::Ui, r: egui::Rect) {
        if style::style() != 1 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| self.info_panel(ui));
            return;
        }
        let r = r.shrink(6.0);
        ui.painter().add(style::glass_shape(r, 20.0, SIDEBAR()));
        // the content keeps clear of the round corners
        ui.scope_builder(egui::UiBuilder::new().max_rect(r.shrink2(Vec2::new(4.0, 5.0))), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(r.shrink(3.0)));
            self.info_panel(ui);
        });
    }

    /// The window can't be made so small that the layout falls apart (counts the zoom in).
    fn keep_min_size(&mut self, ctx: &egui::Context) {
        let z = ctx.zoom_factor();
        if self.min_size_for != z {
            self.min_size_for = z;
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(760.0, 440.0)));
        }
    }
}

// ───────────── screens ─────────────

impl App {
    fn login_ui(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG())).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(RichText::new("Link LiteWA to your phone").size(24.0).color(TEXT()));
                ui.add_space(8.0);
                ui.label(RichText::new("WhatsApp → Settings → Linked devices → Link a device").color(MUTED()));
                ui.add_space(20.0);
                if let Some(code) = &self.pair_code {
                    ui.label(RichText::new("Enter this code on your phone:").color(MUTED()));
                    ui.add_space(8.0);
                    ui.label(RichText::new(code).size(40.0).monospace().color(ACCENT()));
                } else if let Some(qr) = &self.qr {
                    egui::Frame::new().fill(Color32::WHITE).inner_margin(Margin::same(16)).corner_radius(8).show(ui, |ui| {
                        ui.add(egui::Image::new(qr).fit_to_exact_size(Vec2::splat(280.0)));
                    });
                } else {
                    ui.spinner();
                }
                ui.add_space(24.0);
                ui.label(RichText::new("…or link with phone number (country code, digits only)").color(MUTED()));
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 320.0).max(0.0) / 2.0);
                    ui.add(egui::TextEdit::singleline(&mut self.phone_input).hint_text("905551234567").desired_width(220.0));
                    if ui.button("Get code").clicked() && !self.phone_input.trim().is_empty() {
                        let _ = self.cmd.send(Cmd::PairWithPhone(self.phone_input.clone()));
                    }
                });
                ui.add_space(16.0);
                ui.label(RichText::new(&self.status).color(MUTED()));
            });
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        // Header
        egui::Frame::new().inner_margin(Margin { left: 18, right: 10, top: 14, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Chats").font(bold(24.0)).color(TEXT()));
                // (LITEWA_SCREENSHOT: README screenshots from a copy that isn't linked to a phone)
                if !self.connected && std::env::var_os("LITEWA_SCREENSHOT").is_none() {
                    // static dot: a pulsing one kept the whole window redrawing 20×/s
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.5, Color32::from_rgb(0xe8, 0xa3, 0x3d));
                    resp.on_hover_text(&self.status);
                    ui.label(RichText::new(&self.status).size(12.0).color(MUTED()));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = icon_btn(ui, icons::DOTS_THREE_VERTICAL, 20.0, "Menu", false);
                    egui::Popup::menu(&r).show(|ui| {
                        if menu_item(ui, icons::USERS_THREE, "New group", false) {
                            self.new_group = Some(NewGroup::default());
                            ui.close();
                        }
                        if menu_item(ui, icons::STAR, "Starred messages", false) {
                            self.starred = db::starred_messages(&self.db).unwrap_or_default();
                            self.tab = Tab::Starred;
                            self.tab_changed = Moment::now();
                            ui.close();
                        }
                        if menu_item(ui, icons::ARCHIVE, "Archived chats", false) {
                            self.show_archived = true;
                            ui.close();
                        }
                        if menu_item(ui, icons::CHECKS, "Mark all as read", false) {
                            for c in self.chats.iter().filter(|c| c.unread > 0) {
                                let _ = self.cmd.send(Cmd::ChatAction { chat: c.jid.clone(), action: crate::backend::ChatAct::MarkRead(true) });
                            }
                            ui.close();
                        }
                        if menu_item(ui, icons::GEAR_SIX, "Settings", false) {
                            self.tab = Tab::Settings;
                            self.tab_changed = Moment::now();
                            ui.close();
                        }
                        if self.app_lock.is_some() && menu_item(ui, icons::LOCK, "Lock now", false) {
                            self.locked = true;
                            ui.close();
                        }
                        menu_sep(ui);
                        if menu_item(ui, icons::SIGN_OUT, "Log out", true) {
                            let _ = self.cmd.send(Cmd::Logout);
                            ui.close();
                        }
                    });
                });
            });
        });
        // Search + filter chips
        egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 4, bottom: 8 }).show(ui, |ui| {
            search_pill(ui, &mut self.search, "chat_list_search", "Search chats and messages");
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                widgets::glide_chips(ui, "filters", |ui| {
                    for (i, label) in ["All", "Unread", "Groups"].iter().enumerate() {
                        if chip(ui, label, self.chat_filter == i as u8 && !self.show_archived).clicked() {
                            self.chat_filter = i as u8;
                            self.show_archived = false;
                        }
                    }
                    self.folder_chips(ui);
                });
            });
        });
        let q = db::fold(self.search.trim());
        if q != self.search_ran {
            self.search_ran = q.clone();
            if q.chars().count() < 2 {
                self.hits.clear();
            }
            self.searcher.ask(&q, None);
        }
        self.take_search_results();

        self.update_banner(ui);
        let archived_n = self.chats.iter().filter(|c| c.archived && !self.locked_chats.contains(&c.jid)).count();
        let locked_n = self.chats.iter().filter(|c| self.locked_chats.contains(&c.jid)).count();
        let show_locked = self.show_locked;
        let filter = self.chat_filter;
        let list: Vec<usize> = self
            .chats
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                if c.is_channel() || c.is_community {
                    false
                } else if self.locked_chats.contains(&c.jid) != show_locked {
                    false
                } else if show_locked {
                    q.is_empty() || db::fold(&c.name).contains(&q)
                } else if !q.is_empty() {
                    db::fold(&c.name).contains(&q)
                } else if c.archived != self.show_archived {
                    false
                } else {
                    match filter {
                        1 => c.unread > 0,
                        2 => c.is_group,
                        f if f >= 10 => self.in_filter(&c.jid, f).unwrap_or(true),
                        _ => true,
                    }
                }
            })
            .map(|(i, _)| i)
            .collect();

        if q.is_empty() && !self.show_archived && (locked_n > 0 || show_locked) {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r.shrink2(Vec2::new(8.0, 1.0)), 10.0, SELECTED());
            }
            let p = ui.painter();
            if show_locked {
                paint_icon(p, r.left_center() + Vec2::new(40.0, 0.0), icons::ARROW_LEFT, 18.0, ACCENT(), false);
                p.text(r.left_center() + Vec2::new(76.0, 0.0), Align2::LEFT_CENTER, "Back to chats", bold(14.5), ACCENT());
            } else {
                paint_icon(p, r.left_center() + Vec2::new(40.0, 0.0), icons::LOCK, 19.0, MUTED(), false);
                p.text(r.left_center() + Vec2::new(76.0, 0.0), Align2::LEFT_CENTER, "Locked chats", bold(14.5), TEXT());
                p.text(r.right_center() - Vec2::new(18.0, 0.0), Align2::RIGHT_CENTER, locked_n.to_string(), FontId::proportional(12.5), MUTED());
            }
            if resp.clicked() {
                self.open_locked();
            }
        }
        if q.is_empty() && !show_locked && (archived_n > 0 || self.show_archived) {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r.shrink2(Vec2::new(8.0, 1.0)), 10.0, SELECTED());
            }
            let p = ui.painter();
            if self.show_archived {
                paint_icon(p, r.left_center() + Vec2::new(40.0, 0.0), icons::ARROW_LEFT, 18.0, ACCENT(), false);
                p.text(r.left_center() + Vec2::new(76.0, 0.0), Align2::LEFT_CENTER, "Back to chats", bold(14.5), ACCENT());
            } else {
                paint_icon(p, r.left_center() + Vec2::new(40.0, 0.0), icons::ARCHIVE, 19.0, MUTED(), false);
                p.text(r.left_center() + Vec2::new(76.0, 0.0), Align2::LEFT_CENTER, "Archived", bold(14.5), TEXT());
                p.text(r.right_center() - Vec2::new(18.0, 0.0), Align2::RIGHT_CENTER, archived_n.to_string(), FontId::proportional(12.5), MUTED());
            }
            if resp.clicked() {
                self.show_archived = !self.show_archived;
            }
        }

        let mut clicked: Option<(String, Option<(String, i64)>)> = None;
        if !self.hits.is_empty() {
            // Search mode: chats first, then message hits.
            scroller::elastic(ui, "ui_1737", egui::ScrollArea::vertical().id_salt("ui_1737").auto_shrink([false, false]), |area, ui| area.show(ui, |ui| {
                if !list.is_empty() {
                    list_title(ui, "Chats");
                    for &i in &list {
                        if self.chat_row(ui, i) {
                            clicked = Some((self.chats[i].jid.clone(), None));
                        }
                    }
                }
                list_title(ui, "Messages");
                for h in &self.hits {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 60.0), Sense::click());
                    let p = ui.painter();
                    if resp.hovered() {
                        p.rect_filled(rect.shrink2(Vec2::new(8.0, 2.0)), 12.0, SELECTED());
                    }
                    p.text(rect.left_top() + Vec2::new(20.0, 10.0), Align2::LEFT_TOP, &h.chat_name, bold(14.5), TEXT());
                    p.text(rect.right_top() + Vec2::new(-20.0, 10.0), Align2::RIGHT_TOP, fmt_day(h.ts), FontId::proportional(12.0), MUTED());
                    let g = one_line(p, &h.snippet, rect.width() - 40.0, 13.5, MUTED());
                    p.galley(rect.left_top() + Vec2::new(20.0, 33.0), g, MUTED());
                    if resp.clicked() {
                        clicked = Some((h.chat.clone(), Some((h.id.clone(), h.ts))));
                    }
                }
            }));
        } else if list.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(icons::CHAT_CIRCLE_DOTS).font(ico(40.0)).color(MUTED()));
                ui.label(RichText::new(match filter { 1 => "No unread chats", 2 => "No groups", _ => "No chats yet" }).color(MUTED()));
            });
        } else {
            let row_h = if self.compact { 54.0 } else { 74.0 };
            let sel_j = self.open.as_ref().and_then(|o| list.iter().position(|&i| self.chats[i].jid == *o));
            let ctx = ui.ctx().clone();
            let mut area = egui::ScrollArea::vertical().id_salt("ui_1772").auto_shrink([false, false]);
            // back to the top glides there
            let gap = row_h + ui.spacing().item_spacing.y;
            if std::mem::take(&mut self.list_to_top) {
                self.list_glide = Some(Spring::new(self.list_offset.min(gap * 12.0)));
            }
            if let Some(g) = &mut self.list_glide {
                let wheel = ctx.input(|i| i.smooth_scroll_delta.y != 0.0);
                let moving = motion::tuned(Tuning::new(0.42, 1.0)).is_some_and(|t| g.step_within(0.0, t, ctx.input(|i| i.stable_dt).min(0.05), motion::POINTS));
                area = area.vertical_scroll_offset(g.value.max(0.0));
                if !moving || wheel {
                    self.list_glide = None;
                }
                ctx.request_repaint();
            }
            let out = scroller::elastic(ui, "chat_list", area, |area, ui| area.show_rows(ui, row_h, list.len(), |ui, range| {
                // the selection is one pill that glides from row to row
                let slot = ui.painter().add(egui::Shape::Noop);
                self.first_row = None;
                self.glide_sel = sel_j.is_some();
                let start = range.start;
                for (n, &i) in list[range].iter().enumerate() {
                    self.row_pos = Some(start + n);
                    if self.chat_row(ui, i) {
                        clicked = Some((self.chats[i].jid.clone(), None));
                    }
                }
                self.row_pos = None;
                self.glide_sel = false;
                // positions come from a row that was really laid out this frame (scroll-proof)
                if let (Some(j), Some((n0, r0))) = (sel_j, self.first_row) {
                    let base = egui::pos2(ui.max_rect().left(), r0.top() - n0 as f32 * gap);
                    let to = egui::Rect::from_min_size(base + Vec2::new(0.0, j as f32 * gap), Vec2::new(ui.max_rect().width(), row_h)).shrink2(Vec2::new(8.0, 2.0));
                    // it stretches along the way and slims a little, like a drop
                    let (card, moving) = flow::travel(&ctx, egui::Id::unique("sel_glide"), base, to, Tuning::new(0.34, 0.80));
                    let mut shapes = vec![];
                    let p = ui.painter().clone();
                    style::selected_row_shapes(&p, card, 1.0, moving, &mut shapes);
                    ui.painter().set(slot, egui::Shape::Vec(shapes));
                }
            }));
            self.list_offset = out.state.clamped_offset().y;
        }
        if let Some((jid, jump)) = clicked {
            self.open_chat(&jid, jump);
        }
    }

    /// Custom-painted chat row (rounded card); returns true when clicked.
    fn chat_row(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        let c = self.chats[i].clone();
        let cm = self.compact;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), if cm { 54.0 } else { 74.0 }), Sense::click());
        if !ui.is_rect_visible(rect) {
            return resp.clicked();
        }
        let ctx = ui.ctx().clone();
        if let Some(pos) = self.row_pos
            && self.first_row.is_none()
        {
            self.first_row = Some((pos, rect));
        }
        // a chat that moved in the list (new message → top) glides to its new place
        let rect = match self.row_pos {
            Some(pos) => {
                let a = self.anim_value(&ctx, ("rowpos", &c.jid), pos as f32, 0.25);
                let d = (a - pos as f32).clamp(-12.0, 12.0);
                if d.abs() > 0.001 {
                    ctx.request_repaint();
                }
                rect.translate(Vec2::new(0.0, d * (rect.height() + ui.spacing().item_spacing.y)))
            }
            None => rect,
        };
        let selected = self.open.as_deref() == Some(&c.jid);
        let hov = self.anim_hover(&ctx, ("row_h", &c.jid), resp.hovered());
        let sel = self.anim_bool(&ctx, ("row_s", &c.jid), selected, 0.2);
        let card = rect.shrink2(Vec2::new(8.0, 2.0));
        if hov > 0.0 && sel < 1.0 {
            ui.painter().rect_filled(card, style::row_radius(), SELECTED().gamma_multiply(hov * 0.6));
        }
        if sel > 0.0 && !self.glide_sel {
            style::selected_row(ui.painter(), card, sel);
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let _ = p;
        }
        resp.context_menu(|ui| self.chat_menu(ui, &c));
        let ac = card.left_center() + Vec2::new(if cm { 28.0 } else { 36.0 }, 0.0);
        self.paint_avatar(ui, ac, if cm { 17.0 } else { 24.0 }, &c.jid, &c.name, c.is_group);
        if let Some((true, _)) = self.presence.get(&c.jid).copied() {
            let d = ac + Vec2::new(17.0, 17.0);
            ui.painter().circle_filled(d, 7.0, SIDEBAR());
            ui.painter().circle_filled(d, 5.0, Color32::from_rgb(0x3d, 0xd6, 0x8c));
        }
        let p = ui.painter();
        let x = card.left() + if cm { 56.0 } else { 72.0 };
        let right = card.right() - 12.0;
        let unread = c.unread > 0;
        let time = fmt_day(c.last_ts);
        let time_color = if unread && !c.muted { ACCENT() } else { MUTED() };
        let tf = if unread { FontId::new(12.0, egui::FontFamily::Name("bold".into())) } else { FontId::proportional(12.0) };
        p.text(egui::pos2(right, card.top() + if cm { 9.0 } else { 16.0 }), Align2::RIGHT_TOP, &time, tf, time_color);
        let time_w = ui.painter().layout_no_wrap(time.clone(), FontId::proportional(12.0), MUTED()).size().x;
        let name_w = right - x - time_w - 12.0;
        self.paint_line(ui, egui::pos2(x, card.top() + if cm { 16.0 } else { 24.0 }), &c.name, namef(if cm { 14.5 } else { 15.5 }), TEXT(), name_w);
        let p = ui.painter();

        let mut badge_w = 0.0;
        let line2 = card.top() + if cm { 36.0 } else { 48.0 };
        if unread {
            let txt = if c.unread > 99 { "99+".into() } else { c.unread.to_string() };
            let pop = self.pop_in(&ctx, ("badge", &c.jid, c.unread), 0.35);
            let w = (txt.len() as f32 * 7.0 + 12.0).max(22.0);
            let r = egui::Rect::from_center_size(egui::pos2(right - w / 2.0, line2), Vec2::new(w, 22.0) * pop.max(0.01));
            if c.muted {
                p.rect_filled(r, 11.0, MUTED());
            } else {
                p.rect_filled(r, 11.0, ACCENT());
            }
            let fill = if c.muted { MUTED() } else { ACCENT() };
            p.text(r.center(), Align2::CENTER_CENTER, txt, FontId::new(12.0, egui::FontFamily::Name("bold".into())), readable(Color32::WHITE, fill));
            badge_w = w + 6.0;
        }
        for (on, glyph) in [(c.muted, icons::BELL_SLASH), (c.pinned, icons::PUSH_PIN)] {
            if on {
                paint_icon(p, egui::pos2(right - badge_w - 8.0, line2), glyph, 15.0, MUTED(), c.pinned && glyph == icons::PUSH_PIN);
                badge_w += 20.0;
            }
        }
        let draft = (!selected).then(|| self.drafts.get(&c.jid)).flatten();
        let pf = FontId::proportional(14.0);
        if let Some((_, label, ..)) = self.typing.get(&c.jid) {
            let w = fx::typing_dots(ui, egui::pos2(x, line2), ACCENT());
            let g = one_line_font(ui.painter(), &format!("{label}…"), right - x - badge_w - w - 8.0, pf, ACCENT());
            ui.painter().galley(egui::pos2(x + w + 4.0, line2 - g.size().y / 2.0), g, ACCENT());
        } else if let Some(d) = draft {
            let p = ui.painter();
            let lw = p.text(egui::pos2(x, line2), Align2::LEFT_CENTER, "Draft: ", bold(14.0), Color32::from_rgb(0x3d, 0xd6, 0x8c)).width();
            let g = one_line_font(p, d, right - x - badge_w - 4.0 - lw, pf, MUTED());
            p.galley(egui::pos2(x + lw, line2 - g.size().y / 2.0), g, MUTED());
        } else {
            let col = if unread { TEXT().gamma_multiply(0.85) } else { MUTED() };
            let (ticks, text) = self.chat_preview(&c);
            let mut tx = x;
            if let Some(st) = ticks {
                paint_status_s(ui.painter(), egui::pos2(x, line2), st, false, 1.0);
                tx += 19.0;
            }
            self.paint_line(ui, egui::pos2(tx, line2), &text, pf, col, right - tx - badge_w - 4.0);
        }
        resp.clicked()
    }

    fn header_title(&mut self, ui: &mut egui::Ui, chat: &str, title: &str, is_group: bool) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(420.0), 21.0), Sense::hover());
            self.paint_line(ui, r.left_center(), title, namef(16.5), TEXT(), r.width());
            if let Some((_, label, ..)) = self.typing.get(chat) {
                let (r, _) = ui.allocate_exact_size(Vec2::new(220.0, 15.0), Sense::hover());
                let w = fx::typing_dots(ui, r.left_center(), ACCENT());
                ui.painter().text(r.left_center() + Vec2::new(w + 4.0, 0.0), Align2::LEFT_CENTER, format!("{label}…"), FontId::proportional(12.5), ACCENT());
                return;
            }
            let presence = self.presence.get(chat).copied();
            let sub = if let Some((true, _)) = presence {
                RichText::new("online").color(ACCENT())
            } else if let Some((false, Some(ls))) = presence {
                RichText::new(format!("last seen {}", fmt_last_seen(ls))).color(MUTED())
            } else if is_group {
                let n = self.group_info.as_ref().filter(|g| g.0 == chat).map(|g| g.2.len()).unwrap_or(0);
                RichText::new(if n > 0 { format!("{n} members · tap for info") } else { "tap for group info".into() }).color(MUTED())
            } else {
                RichText::new(chat.split('@').next().map(|n| format!("+{n}")).unwrap_or_default()).color(MUTED())
            };
            ui.add(egui::Label::new(sub.size(12.5)).truncate().selectable(false));
        });
    }

    fn chat_view(&mut self, ui: &mut egui::Ui) {
        // hovered message: what last frame's bubbles reported (stale rects of bubbles that
        // scrolled away used to pick the wrong message)
        self.hover_msg = self.hover_msg_next.take();
        let Some(chat) = self.open.clone() else {
            let ctx = ui.ctx().clone();
            let r = ui.max_rect();
            self.chat_background(&ctx, &ui.painter().clone(), r, None);
            // quiet empty state (like the desktop app): small mark, one line of text
            let c = r.center();
            if let Some(t) = self.texture(&ctx, "logo", 256, || Some(include_bytes!("../assets/logo-256.png").to_vec())) {
                egui::Image::new(&t).tint(Color32::from_white_alpha(200)).paint_at(ui, egui::Rect::from_center_size(c - Vec2::new(0.0, 36.0), Vec2::splat(64.0)));
            }
            ui.painter().text(c + Vec2::new(0.0, 20.0), Align2::CENTER_CENTER, "LiteWA for Windows", FontId::proportional(22.0), TEXT());
            ui.painter().text(c + Vec2::new(0.0, 48.0), Align2::CENTER_CENTER, "Your messages, without the browser.", FontId::proportional(13.5), MUTED());
            return;
        };
        let ctx = ui.ctx().clone();
        self.apply_chat_color(&chat);
        let info = self.chats.iter().find(|c| c.jid == chat).cloned();
        let is_group = info.as_ref().map(|c| c.is_group).unwrap_or(chat.ends_with("@g.us"));
        let title = info.as_ref().map(|c| c.name.clone()).unwrap_or_else(|| chat.clone());

        // Glass: header and composer float over the messages, which scroll underneath
        let overlay = style::style() == 1;
        let full = ui.available_rect_before_wrap();
        let head_frame = if overlay {
            egui::Frame::new().outer_margin(Margin { left: 8, right: 8, top: 8, bottom: 0 }).inner_margin(Margin { left: 16, right: 10, top: 9, bottom: 9 })
        } else {
            egui::Frame::new().fill(HEADER()).inner_margin(Margin { left: 16, right: 10, top: 9, bottom: 9 }).stroke(Stroke::new(1.0, LINE()))
        };
        let sending = self.media_open();
        dock(ui, true, "chat_header", overlay, head_frame, |ui| {
                let gslot = style::glass_slot(ui);
                let bar_slot = ui.painter().add(egui::Shape::Noop);
                style::set_on_dark(style::bar_is_dark());
                if sending {
                    self.media_bar(ui, &chat);
                } else {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(42.0), Sense::hover());
                    self.paint_avatar(ui, r.center(), 21.0, &chat, &title, is_group);
                    if let Some((true, _)) = self.presence.get(&chat).copied() {
                        let d = r.center() + Vec2::new(15.0, 15.0);
                        ui.painter().circle_filled(d, 6.5, HEADER());
                        ui.painter().circle_filled(d, 4.5, Color32::from_rgb(0x3d, 0xd6, 0x8c));
                    }
                    ui.add_space(8.0);
                    let is_channel = chat.ends_with("@newsletter");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if icon_btn(ui, icons::INFO, 20.0, "Info", self.info_open).clicked() {
                            self.info_open = !self.info_open;
                            if self.info_open {
                                self.request_info(&chat);
                            }
                        }
                        let timer = self.chat_timer;
                        if timer > 0 && icon_btn(ui, icons::TIMER, 20.0, &format!("Disappearing messages: {}", crate::backend::human_secs_pub(timer)), false).clicked() {
                            self.info_open = true;
                            self.request_info(&chat);
                        }
                        if icon_btn(ui, icons::MAGNIFYING_GLASS, 20.0, "Search (Ctrl+F)", self.chat_search.is_some()).clicked() {
                            self.chat_search = if self.chat_search.is_some() { None } else { Some(msgops::ChatSearch { query: String::new(), ran: String::new(), hits: vec![], idx: 0 }) };
                        }
                        if self.ai.on && !is_channel && icon_btn(ui, icons::SPARKLE, 20.0, "Summarize with Claude", false).clicked() {
                            self.open_summary(&chat, &title);
                        }
                        if !is_channel && matches!(self.call, CallUi::Idle) {
                            for (glyph, size, tip, video) in [(icons::PHONE, 20.0, "Voice call", false), (icons::VIDEO_CAMERA, 21.0, "Video call", true)] {
                                if icon_btn(ui, glyph, size, tip, false).clicked() {
                                    if is_group {
                                        // rings everyone: ask first
                                        self.confirm = Some(Confirm::GroupCall(chat.clone(), title.clone(), video));
                                    } else {
                                        let _ = self.cmd.send(Cmd::StartCall { chat: chat.clone(), video });
                                    }
                                }
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let r = ui.scope(|ui| self.header_title(ui, &chat, &title, is_group)).response;
                            if ui.interact(r.rect, egui::Id::unique("hdr_title"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                self.info_open = !self.info_open;
                                if self.info_open {
                                    self.request_info(&chat);
                                }
                            }
                        });
                    });
                });
                }
                style::set_on_dark(false);
                {
                    let r = ui.min_rect();
                    let r = egui::Rect::from_min_max(r.min - Vec2::new(16.0, 9.0), r.max + Vec2::new(10.0, 9.0));
                    if let Some(sh) = style::bar_shape(ui.ctx(), r, false) {
                        ui.painter().set(bar_slot, sh);
                    }
                }
                if let Some(sl) = gslot {
                    let r = ui.min_rect();
                    let r = egui::Rect::from_min_max(r.min - Vec2::new(16.0, 9.0), r.max + Vec2::new(10.0, 9.0));
                    ui.painter().set(sl, style::glass_shape_ex(r, 20.0, style::bar_tint(), style::Glass::Bar, 1.0));
                }
                if overlay && !sending {
                    // search bar and pinned message ride along under the floating header
                    if self.chat_search.is_some() {
                        self.chat_search_bar(ui, &chat);
                    }
                    self.pinned_banner(ui, &chat);
                }
            });

        // Composer: a floating pill + one round button (mic when empty, send when there's text)
        let mut send_now = false;
        let is_channel = chat.ends_with("@newsletter");
        let comp_frame = egui::Frame::new().fill(if overlay { Color32::TRANSPARENT } else { BG() }).inner_margin(Margin { left: 14, right: 14, top: 8, bottom: 12 });
        dock(ui, false, "composer", overlay, comp_frame, |ui| {
            if is_channel {
                ui.vertical_centered(|ui| ui.label(RichText::new("Only admins can send messages in this channel").color(MUTED())));
                return;
            }
            if self.recorder.is_some() {
                self.recording_bar(ui, &chat);
                return;
            }
            self.composer_banner(ui);
            if sending {
                self.media_strip(ui, &chat);
            } else {
                self.scheduled_bar(ui, &chat);
                self.composer_link_preview(ui);
            }
            let sending = self.media_open();
            ui.horizontal(|ui| {
                let btn = 46.0;
                let pill_w = ui.available_width() - btn - 10.0;
                let lk = look();
                let glass_at = style::glass_slot(ui);
                let pill = egui::Frame::new()
                    .fill(if glass_at.is_some() { Color32::TRANSPARENT } else { CARD() })
                    .corner_radius(if style::style() == 0 { 23 } else { lk.pill.min(23) })
                    .stroke(if glass_at.is_some() { Stroke::NONE } else { Stroke::new(lk.outline.max(1.0), LINE()) })
                    .shadow(if glass_at.is_some() { egui::epaint::Shadow::NONE } else if lk.hard_shadow > 0.0 {
                        egui::epaint::Shadow { offset: [lk.hard_shadow as i8, lk.hard_shadow as i8], blur: 0, spread: 0, color: LINE() }
                    } else {
                        egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(((if light() { 18.0 } else { 60.0 }) * lk.soft) as u8) }
                    })
                    .inner_margin(Margin { left: 4, right: 10, top: 2, bottom: 2 })
                    .show(ui, |ui| {
                        ui.set_width(pill_w - 14.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let emoji_on = self.picker.is_some();
                            let eb = icon_btn(ui, icons::SMILEY, 22.0, "Emoji & stickers (Ctrl+E)", emoji_on);
                            self.picker_anchor = Some(eb.rect);
                            if eb.clicked() {
                                self.picker = if emoji_on { None } else { Some(self.picker_last) };
                            }
                            let clip = icon_btn(ui, if sending { icons::PLUS } else { icons::PAPERCLIP }, 22.0, if sending { "Add more photos or files" } else { "Attach" }, self.attach_open);
                            if clip.clicked() {
                                if sending {
                                    self.pick_media();
                                } else {
                                    self.attach_open = !self.attach_open;
                                }
                            }
                            self.attach_menu(ui.ctx(), clip.rect, &chat);
                            ui.add_space(4.0);
                            // HD and view once stand at the end of a caption
                            let w = ui.available_width() - if sending { 80.0 } else { 0.0 };
                            let spell_on = self.spellcheck;
                            // the words just sent are still lifting off here
                            let leaving = self.pending_fly.is_some() || self.fly.values().any(|l| l.at.secs() < 0.16);
                            // centre the text on the icon buttons, whatever the style's font
                            let row_h = ui.fonts_mut(|f| f.row_height(&FontId::proportional(15.5)));
                            let pad = ((eb.rect.height().max(clip.rect.height()) - row_h) / 2.0).round().clamp(4.0, 20.0) as i8;
                            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| apptools::spell_layout(ui, buf.as_str(), wrap, spell_on);
                            let out = egui::TextEdit::multiline(&mut self.composer)
                                    .layouter(&mut layouter)
                                    .id(egui::Id::unique("composer"))
                                    .hint_text(RichText::new(if sending { "Add a caption…" } else if leaving { "" } else { "Message" }).color(MUTED()))
                                    .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(0, pad)))
                                    .font(FontId::proportional(15.5))
                                    .desired_rows(1)
                                    .desired_width(w)
                                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                                    .show(ui);
                            let resp = out.response.response.clone();
                            self.composer_at = out.galley_pos;
                            self.spell_menu(&resp, &out.galley, out.galley_pos);
                            let shown = self.composer.clone();
                            self.paint_composer_emoji(ui, &shown, &out.galley, out.galley_pos, resp.rect);
                            if std::mem::take(&mut self.focus_composer) {
                                resp.request_focus();
                                // caret after what's there (typed-to-focus letters included), so the
                                // next keys don't land in front of the first one
                                let mut st = out.state.clone();
                                let end = egui::text::CCursor::new(self.composer.chars().count());
                                st.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                                st.store(ui.ctx(), resp.id);
                            }
                            let mention_took = self.mention_popup(ui, &chat, resp.rect);
                            if resp.has_focus() && !mention_took && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift) {
                                // "/shortcut" + Enter puts the quick reply in instead of sending
                                if let Some(t) = self.quick_reply_exact() {
                                    self.composer = t;
                                } else {
                                    send_now = true;
                                }
                            }
                            if resp.changed() {
                                self.last_keystroke = Moment::now();
                                let stale = self.typing_sent.as_ref().is_none_or(|(c, t)| *c != chat || t.elapsed() > Duration::from_secs(8));
                                if !self.composer.trim().is_empty() && stale {
                                    self.typing_sent = Some((chat.clone(), Moment::now()));
                                    let _ = self.cmd.send(Cmd::Typing { chat: chat.clone(), state: 1 });
                                }
                            }
                            if send_now {
                                resp.request_focus();
                            }
                            if sending {
                                let hd = self.media_hd;
                                if letter_btn(ui, "HD", hd, if hd { "HD: photos go out sharp (click for standard quality, smaller files)" } else { "Standard quality (click for HD)" }) {
                                    self.media_hd = !hd;
                                    let _ = db::kv_set(&self.db, "media_hd", if hd { "0" } else { "1" });
                                }
                                if let Some(d) = self.media.get_mut(&chat)
                                    && letter_btn(ui, "1", d.once, if d.once { "View once is on: they can open it one time" } else { "View once" })
                                {
                                    d.once = !d.once;
                                }
                            }
                        });
                    });
                // the picker floats above the whole box, however many lines it has
                if let Some(a) = &mut self.picker_anchor {
                    a.min.y = pill.response.rect.top() + 2.0;
                }
                if let Some(t) = self.quick_reply_popup(ui, pill.response.rect) {
                    self.composer = t;
                    self.focus_composer = true;
                }
                if let Some(s) = glass_at {
                    ui.painter().set(s, style::glass_shape_ex(pill.response.rect, lk.pill.min(23) as f32, style::bar_tint(), style::Glass::Bar, 1.0));
                }
                // the round action button
                let empty = self.composer.trim().is_empty() && !sending;
                let (r, b) = ui.allocate_exact_size(Vec2::splat(btn), Sense::click());
                let r = egui::Rect::from_center_size(egui::pos2(r.center().x, pill.response.rect.center().y), r.size());
                self.send_btn = r.center();
                let ready = self.anim_bool(ui.ctx(), "send_ready", !empty, 0.18);
                let hov = self.anim_bool(ui.ctx(), "send_hov", b.hovered(), 0.12);
                let press = flow::press(ui.ctx(), egui::Id::unique("send"), b.is_pointer_button_down_on());
                let o = r.center();
                let p = ui.painter();
                let rad = 23.0 * (1.0 + 0.05 * hov - 0.12 * press);
                match style::style() {
                    // Material: rounded-square FAB; brutal: outlined block with a hard shadow
                    3 => {
                        p.rect_filled(egui::Rect::from_center_size(o, Vec2::splat(rad * 2.0)), 16.0, ACCENT());
                    }
                    1 => {
                        style::paint_glass(p, egui::Rect::from_center_size(o, Vec2::splat(rad * 2.0)), rad, ACCENT().gamma_multiply(0.85));
                    }
                    2 => {
                        p.add(style::gloss_shape(egui::Rect::from_center_size(o, Vec2::splat(rad * 2.0)), rad, ACCENT()));
                    }
                    6 => {
                        // XP "start button" green
                        p.add(style::gloss_shape(egui::Rect::from_center_size(o, Vec2::splat(rad * 2.0 - 4.0)), 6.0, Color32::from_rgb(0x3c, 0x9a, 0x3c)));
                    }
                    8 => {
                        p.rect_stroke(egui::Rect::from_center_size(o, Vec2::splat(rad * 2.0 - 6.0)), 0.0, Stroke::new(1.5, ACCENT()), egui::StrokeKind::Inside);
                    }
                    _ => {
                        p.circle_filled(o, rad, ACCENT());
                    }
                }
                // icon morph: mic shrinks + rotates away, plane grows in
                let mic_k = 1.0 - ready;
                if mic_k > 0.01 {
                    let g = p.layout_no_wrap(icons::MICROPHONE.to_string(), icof(22.0 * mic_k), Color32::WHITE);
                    p.galley(o - g.size() / 2.0, g, Color32::WHITE);
                }
                // "Paper plane": the icon itself flew away; it pops back in afterwards
                let regrow = match self.plane_launch {
                    Some(t) if self.send_anim == 0 && self.anim != AnimLevel::Off => {
                        let e = t.elapsed().as_secs_f32();
                        if e > 1.2 {
                            self.plane_launch = None;
                        }
                        ui.ctx().request_repaint();
                        if e < 0.55 { 0.0 } else { motion::curve(e - 0.55, Tuning::new(0.34, 0.55)) }
                    }
                    _ => 1.0,
                };
                if ready > 0.01 && regrow > 0.01 {
                    let ang = (1.0 - ready) * -1.2;
                    let g = p.layout_no_wrap(icons::PAPER_PLANE_RIGHT.to_string(), icof(22.0 * fx::ease_back(ready) * regrow), Color32::WHITE);
                    let rot = egui::emath::Rot2::from_angle(ang);
                    let tl = o + rot * (-(g.size() / 2.0)) + Vec2::new(1.0, 0.0);
                    p.add(egui::epaint::TextShape::new(tl, g, Color32::WHITE).with_angle(ang));
                }
                let tip = if empty { "Record voice message" } else { "Send (Enter) · right-click to schedule" };
                let tip = if sending { "Send (Enter)" } else { tip };
                if sending {
                    self.media_count(ui, o + Vec2::new(16.0, -16.0), &chat);
                }
                if !empty && !sending {
                    b.context_menu(|ui| {
                        if menu_item(ui, icons::CLOCK, "Schedule message…", false) {
                            self.org.schedule = Some((chat.clone(), self.composer.trim().to_string(), "09:00".into(), 1));
                            ui.close();
                        }
                    });
                }
                if b.on_hover_text(tip).clicked() {
                    if empty {
                        match voice::Recorder::start(self.repaint_fn()) {
                            Ok(r) => self.recorder = Some(r),
                            Err(e) => self.toast(format!("Microphone: {e:#}")),
                        }
                    } else {
                        send_now = true;
                    }
                }
            });
        });
        // emoji & stickers: a floating card above the message box (drawn as its own layer)
        self.picker_popup(&ctx, &chat);
        if send_now && self.media_open() {
            self.media_send(&chat);
            send_now = false;
        }
        if send_now {
            let typed = self.composer.trim_end().to_string();
            let mut text = self.composer.trim().to_string();
            // "@Name" picked from the list → "@number" for WhatsApp (longest names first)
            let mut picked: Vec<(String, String)> = self.mentions.iter().map(|(l, j)| (l.clone(), j.clone())).collect();
            picked.sort_by_key(|(l, _)| std::cmp::Reverse(l.len()));
            let mut mentions: Vec<String> = vec![];
            for (label, jid) in picked {
                if text.contains(&label) {
                    text = text.replace(&label, &format!("@{}", jid.split('@').next().unwrap_or("")));
                    mentions.push(jid);
                }
            }
            if !text.is_empty() {
                if let Some(id) = self.editing.take() {
                    let _ = self.cmd.send(Cmd::Edit { chat: chat.clone(), id, text });
                } else {
                    let link = self.take_composer_preview();
                    let _ = self.cmd.send(Cmd::OpenedChat(chat.clone())); // replying reads the chat
                    let _ = self.cmd.send(Cmd::SendText { chat: chat.clone(), text, reply_to: self.reply_to.take(), mentions, preview: link });
                    let wrap = (self.send_btn.x - 34.0 - self.composer_at.x).max(80.0);
                    self.launch(fx::From::Text { text: typed, at: self.composer_at, wrap }, None);
                    if self.bump_on_send && !self.chats.first().is_some_and(|c| c.jid == chat) {
                        self.list_to_top = true;
                    }
                }
                self.unread_marker = None;
                self.scroll_bottom = true;
            }
            self.composer.clear();
            self.mentions.clear();
            self.drafts.remove(&chat);
            let _ = self.db.execute("DELETE FROM kv WHERE k = ?1", [format!("draft:{chat}")]);
            if self.typing_sent.take().is_some() {
                let _ = self.cmd.send(Cmd::Typing { chat: chat.clone(), state: 0 });
            }
        }
        // typing indicator for the other side: "composing" while keys are pressed, "paused" after 4 s
        if self.typing_sent.as_ref().is_some_and(|(c, _)| *c == chat) && self.last_keystroke.elapsed() > Duration::from_secs(4) {
            self.typing_sent = None;
            let _ = self.cmd.send(Cmd::Typing { chat: chat.clone(), state: 0 });
        }

        if self.media_open() {
            // photos to send take the place of the messages
            let stage = ui.available_rect_before_wrap();
            let stage = if overlay { egui::Rect::from_min_max(stage.min + Vec2::new(0.0, dock_height(&ctx, "chat_header") + 4.0), stage.max - Vec2::new(0.0, dock_height(&ctx, "composer"))) } else { stage };
            ui.scope_builder(egui::UiBuilder::new().max_rect(stage), |ui| self.media_stage(ui, &chat));
            return;
        }
        if let Some(l) = &self.pending_fly {
            if l.at.elapsed() > Duration::from_secs(8) {
                self.pending_fly = None;
            } else if self.anim != AnimLevel::Off {
                fx::waiting(&ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("fly_wait"))), self.send_anim, l);
                ctx.request_repaint();
            }
        }
        if !overlay {
            if self.chat_search.is_some() {
                egui::Panel::top("chat_search").frame(egui::Frame::new()).show(ui, |ui| self.chat_search_bar(ui, &chat));
            }
            self.pinned_banner(ui, &chat);
        }
        let (pad_top, pad_bottom) = if overlay { (dock_height(&ctx, "chat_header"), dock_height(&ctx, "composer")) } else { (0.0, 0.0) };
        let _ = full;

        // Messages
        let max_bubble = (ui.available_width() * 0.68).clamp(220.0, 620.0);
        let mut rows: Vec<scroller::Row> = Vec::with_capacity(self.msgs.len());
        let mut actions: Vec<Action> = vec![];
        // a message to go to in this chat (search, a quote, a pin): glide there
        if let Some((id, place)) = self.scroll_to.take()
            && let Some(m) = self.msgs.iter().find(|m| m.id == id)
        {
            self.scroller.go_to(m.rowid, place);
        }
        if std::mem::take(&mut self.scroll_bottom) {
            self.scroller.go_to_bottom();
            self.new_below = 0;
        }
        let msgs = std::mem::take(&mut self.msgs);
        // only wheel input over the chat counts (scrolling Settings or the chat list must not
        // move the chat or load older messages)
        let over_chat = ctx.pointer_hover_pos().is_some_and(|p| ui.max_rect().contains(p) && ctx.layer_id_at(p).is_none_or(|l| l.order <= egui::Order::Middle));
        let wheel = if over_chat { ctx.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        // the floating bars grow and shrink smoothly, and so does the room left for them
        let pad_bottom = motion::go(&ctx, egui::Id::unique("pad_bottom"), pad_bottom, Tuning::SNAP).0;
        let pad_top = motion::go(&ctx, egui::Id::unique("pad_top"), pad_top, Tuning::SNAP).0;
        self.scroller.pad = (pad_top, pad_bottom);
        let offset = self.scroller.begin(wheel);
        // only your own hands move the list: the wheel, or a press that began in the chat (the
        // scroll bar, a finger), which may coast on for a moment
        if ctx.input(|i| i.pointer.any_down() && i.pointer.press_origin().is_some_and(|p| ui.max_rect().contains(p))) {
            self.chat_held = Moment::now();
        }
        let held = self.chat_held.secs() < 3.0 && self.chat_held.secs() < self.chat_opened.secs();
        let hands = wheel != 0.0 || held;
        scroller::calm(ui, held);
        let area = egui::ScrollArea::vertical().id_salt(("msgs", &chat)).auto_shrink([false, false]).vertical_scroll_offset(offset);
        let bg_rect = if overlay { full } else { ui.available_rect_before_wrap() };
        self.chat_background(&ctx, &ui.painter().clone(), bg_rect, Some(&chat));
        if style::real_glass() {
            // one copy of the chat background per frame; every glass bubble refracts it
            ui.painter().add(liquid::snapshot(bg_rect));
        }
        let clip_before = ui.clip_rect();
        if overlay {
            // nothing scrolls above the floating header's top edge
            ui.set_clip_rect(clip_before.intersect(full.with_min_y(full.top() + 8.0)));
        }
        let enter = motion::curve(self.chat_opened.secs(), Tuning::new(0.30, 1.0));
        let enter = if enter > 0.998 { 1.0 } else { enter };
        if enter < 1.0 {
            ctx.request_repaint();
        }
        let out = area.show(ui, |ui| {
            // a freshly opened chat fades in and slides in from the right
            ui.multiply_opacity(enter);
            let slid = ui.max_rect().translate(Vec2::new((1.0 - enter) * 18.0, 0.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(slid), |ui| {
            let origin = ui.cursor().min.y;
            ui.add_space(8.0 + pad_top);
            if self.has_more {
                // older messages load by themselves when you get near the top
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
                egui::Spinner::new().size(16.0).color(MUTED()).paint_at(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(16.0)));
            }
            let mut last_day = None;
            let mut skip_to = 0usize;
            // Rows far away from what you see cost nothing but an addition: their size is taken
            // from the last frame. (Anything that changed there is noticed when it comes near;
            // the scroller keeps the picture still when that happens.)
            let shape = (ui.available_width() as i32, self.zoom.to_bits(), self.compact);
            if self.extent_for != shape {
                self.extent_for = shape;
                self.extents.clear();
            }
            self.extents.resize(msgs.len(), scroller::Extent::default());
            let (seen_top, seen_bottom) = (ui.clip_rect().top() - 300.0, ui.clip_rect().bottom() + 300.0);
            let mut skipped = 0.0;
            let needed = self.scroller.needed(msgs.len(), |id| msgs.iter().position(|m| m.rowid == id));
            for (i, m) in msgs.iter().enumerate() {
                if i < skip_to {
                    continue;
                }
                let y_start = ui.cursor().min.y + skipped;
                let e = self.extents[i];
                if e.row == m.rowid && e.count > 0 && (y_start + e.size < seen_top || y_start > seen_bottom) && !(e.guess && needed.contains(&i)) {
                    if e.height > 0.0 {
                        rows.extend(msgs[i..(i + e.count).min(msgs.len())].iter().map(|x| (x.rowid, y_start - origin + e.top, e.height)));
                    }
                    skipped += e.size;
                    skip_to = i + e.count;
                    continue;
                }
                if skipped > 0.0 {
                    ui.add_space(std::mem::take(&mut skipped));
                    // the day of the message before this one, for the date in between
                    last_day = Local.timestamp_opt(msgs[i - 1].ts, 0).single().map(|d| d.date_naive());
                }
                self.extents[i] = Default::default();
                let day = Local.timestamp_opt(m.ts, 0).single().map(|d| d.date_naive());
                if day != last_day {
                    last_day = day;
                    date_chip(ui, &fmt_date(m.ts));
                }
                if let Some((mid, n)) = &self.unread_marker
                    && *mid == m.id
                {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
                    ui.painter().rect_filled(r.shrink2(Vec2::new(0.0, 3.0)), 0.0, SIDEBAR().gamma_multiply(0.9));
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{n} unread message{}", if *n == 1 { "" } else { "s" }), FontId::proportional(12.5), ACCENT());
                }
                // group consecutive messages from the same person (tail only on the first)
                let first = i == 0 || {
                    let p = &msgs[i - 1];
                    p.from_me != m.from_me || p.sender_name != m.sender_name || m.ts - p.ts > 300 || Local.timestamp_opt(p.ts, 0).single().map(|d| d.date_naive()) != day
                };
                // last of a run (Apple puts the tail there)
                self.run_last = msgs.get(i + 1).is_none_or(|n| n.from_me != m.from_me || n.sender_name != m.sender_name || n.ts - m.ts > 300 || n.kind == "system");
                if m.kind == "system" {
                    self.system_row(ui, m);
                    self.extents[i] = scroller::Extent { row: m.rowid, count: 1, size: ui.cursor().min.y - y_start, ..Default::default() };
                    continue;
                }
                let alb = App::album_len(&msgs, i);
                if alb > 0 {
                    let y0 = ui.cursor().min.y;
                    let key = {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        (m.rowid, alb, ui.available_width() as i32, self.zoom.to_bits()).hash(&mut h);
                        for x in &msgs[i..i + alb] {
                            (x.media_path.is_some(), x.thumb.is_some(), self.reactions.get(&x.id).map(|r| r.len()).unwrap_or(0)).hash(&mut h);
                        }
                        h.finish()
                    };
                    skip_to = i + alb;
                    let known = self.row_h.get(&m.id).filter(|(k, _)| *k == key).map(|k| k.1);
                    let h = known.unwrap_or(330.0);
                    if !(known.is_none() && needed.contains(&i)) && !ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), h)).expand(300.0)) {
                        ui.allocate_space(Vec2::new(ui.available_width(), h));
                        self.extents[i] = scroller::Extent { row: m.rowid, count: alb, size: ui.cursor().min.y - y_start, top: y0 - y_start, height: h, guess: known.is_none() };
                        rows.extend(msgs[i..i + alb].iter().map(|x| (x.rowid, y0 - origin, h)));
                        continue;
                    }
                    ui.add_space(8.0);
                    self.album_ui(ui, &ctx, &msgs[i..i + alb], is_group, &mut actions);
                    for x in &msgs[i..i + alb] {
                        self.reactions_row_for(ui, &ctx, x, &mut actions);
                    }
                    ui.add_space(2.0);
                    let h = (ui.cursor().min.y - y0 - ui.spacing().item_spacing.y).max(0.0);
                    self.row_h.insert(m.id.clone(), (key, h));
                    self.extents[i] = scroller::Extent { row: m.rowid, count: alb, size: ui.cursor().min.y - y_start, top: y0 - y_start, height: h, guess: false };
                    rows.extend(msgs[i..i + alb].iter().map(|x| (x.rowid, y0 - origin, h)));
                    continue;
                }
                // off-screen messages just take up their (remembered) height: only what you
                // can see gets laid out, so long chats stay smooth
                let key = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (m.rowid, first, m.media_path.is_some(), m.thumb.is_some(), m.status, self.reactions.get(&m.id).map(|r| r.len()).unwrap_or(0), ui.available_width() as i32, self.zoom.to_bits(), self.ai.height_key(&m.id)).hash(&mut h);
                    h.finish()
                };
                let known = self.row_h.get(&m.id).filter(|(k, _)| *k == key).map(|k| k.1);
                let y0 = ui.cursor().min.y;
                // never seen: a guess will do as long as it's far away (the scroller makes up for
                // the difference once it's laid out)
                let h = known.unwrap_or_else(|| scroller::guess(m, first));
                if !(known.is_none() && needed.contains(&i)) && !ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), h)).expand(300.0)) {
                    ui.allocate_space(Vec2::new(ui.available_width(), h));
                    self.extents[i] = scroller::Extent { row: m.rowid, count: 1, size: ui.cursor().min.y - y_start, top: y0 - y_start, height: h, guess: known.is_none() };
                    rows.push((m.rowid, y0 - origin, h));
                    continue;
                }
                let sized = self.bubble_w.contains_key(&m.id) || !m.from_me;
                ui.add_space(if first { if self.compact { 4.0 } else { 8.0 } } else { if self.compact { 0.0 } else { 1.0 } });
                self.bubble(ui, &ctx, m, is_group, max_bubble, first, &mut actions);
                self.reactions_row_for(ui, &ctx, m, &mut actions);
                ui.add_space(2.0);
                let h = (ui.cursor().min.y - y0 - ui.spacing().item_spacing.y).max(0.0);
                rows.push((m.rowid, y0 - origin, h));
                match &self.vanish {
                    // deleted: the ones below close the gap as it fades
                    Some((_, id, t)) if *id == m.id => {
                        let k = motion::smoothstep(0.35, 1.0, t.secs() / self.anim_secs(0.3).max(0.001));
                        ui.add_space(-(h + ui.spacing().item_spacing.y) * k);
                    }
                    // (the first layout of an outgoing bubble uses a guessed width)
                    _ if sized => {
                        self.row_h.insert(m.id.clone(), (key, h));
                        self.extents[i] = scroller::Extent { row: m.rowid, count: 1, size: ui.cursor().min.y - y_start, top: y0 - y_start, height: h, guess: false };
                    }
                    _ => {}
                }
            }
            ui.add_space(skipped);
            // they're typing: a bubble with bouncing dots grows in at the bottom of the chat
            let typing_k = self.anim_bool(&ctx, ("typing_bubble", &chat), self.typing.contains_key(&chat), 0.24);
            if typing_k > 0.01 {
                // who: their name over the dots in groups (with their picture), like WhatsApp
                let typer = self.typing.get(&chat).map(|t| (t.1.clone(), t.2.clone(), t.3));
                if let Some(t) = &typer {
                    self.last_typer = Some((chat.clone(), t.clone()));
                }
                let typer = typer.or_else(|| self.last_typer.as_ref().filter(|x| x.0 == chat).map(|x| x.1.clone()));
                let (label, who_jid, audio) = typer.unwrap_or_default();
                let name = who_jid.as_ref().map(|j| self.who(j).unwrap_or_default().trim_start_matches("~ ").to_string());
                let name_g = name.as_ref().map(|n| ui.painter().layout_no_wrap(n.clone(), FontId::new(12.5, egui::FontFamily::Name("bold".into())), name_color(n)));
                let what = if audio { "recording audio…" } else { "typing…" };
                let what_g = ui.painter().layout_no_wrap(what.to_string(), FontId::proportional(13.0), MUTED());
                let _ = label;
                let bw = (14.0 + 30.0 + 8.0 + what_g.size().x + 14.0).max(name_g.as_ref().map(|g| g.size().x + 26.0).unwrap_or(0.0));
                let bh = if name_g.is_some() { 50.0 } else { 34.0 };
                let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), (bh + 10.0) * typing_k), Sense::hover());
                let left = row.left() + 14.0 + if is_group { 38.0 } else { 0.0 };
                let full = egui::Rect::from_min_size(egui::pos2(left, row.top() + 6.0), Vec2::new(bw, bh));
                if is_group && let Some(j) = &who_jid {
                    let pj = self.person_jid(j);
                    let n = name.clone().unwrap_or_default();
                    let a = typing_k.clamp(0.0, 1.0);
                    if a > 0.5 {
                        self.paint_avatar(ui, egui::pos2(row.left() + 14.0 + 16.0, full.top() + 15.0), 15.0, &pj, &n, false);
                    }
                }
                let k = motion::go(&ctx, egui::Id::unique(("typing_pop", &chat)), if self.typing.contains_key(&chat) { 1.0 } else { 0.0 }, Tuning::new(0.38, 0.62)).0.max(0.0);
                let r = egui::Rect::from_min_size(full.left_bottom() - Vec2::new(0.0, full.height() * k), full.size() * k.max(0.01));
                let p = ui.painter();
                let lk = look();
                let cr = CornerRadius::same(lk.bubble);
                if style::style() == 1 {
                    p.add(style::glass_bubble(r, cr, BUBBLE_IN()));
                } else if style::glossy() {
                    p.add(style::gloss_shape_cr(r, cr, BUBBLE_IN()));
                } else {
                    p.rect_filled(r, cr, BUBBLE_IN().gamma_multiply(typing_k));
                    if lk.outline > 0.0 {
                        p.rect_stroke(r, cr, Stroke::new(lk.outline, LINE().gamma_multiply(0.8)), egui::StrokeKind::Inside);
                    }
                }
                if typing_k > 0.6 {
                    let a = (typing_k - 0.6) / 0.4;
                    let line_y = if let Some(g) = name_g {
                        let c = name_color(name.as_deref().unwrap_or(""));
                        ui.painter().galley(r.left_top() + Vec2::new(12.0, 7.0), g, c.gamma_multiply(a));
                        r.top() + 34.0
                    } else {
                        r.center().y
                    };
                    let w = fx::typing_dots(ui, egui::pos2(r.left() + 14.0, line_y), ACCENT().gamma_multiply(a));
                    ui.painter().text(egui::pos2(r.left() + 14.0 + w + 6.0, line_y), Align2::LEFT_CENTER, what, FontId::proportional(13.0), MUTED().gamma_multiply(a));
                }
            }
            ui.add_space(10.0 + pad_bottom);
            });
        });
        ui.set_clip_rect(clip_before);
        // whatever changed its height, the message you're looking at stays where it is
        if self.scroller.laid(&rows, out.content_size.y, out.inner_rect.height(), out.state.clamped_offset().y, hands) {
            ctx.request_discard("message list position");
        }
        if self.scroller.moving() || wheel != 0.0 {
            ctx.request_repaint();
        }
        // older messages load long before you get to them
        let load_older = self.has_more && !ctx.will_discard() && self.scroller.wants_older();
        self.at_bottom = self.scroller.at_bottom();
        if self.at_bottom {
            self.new_below = 0;
        }
        if self.msg_menu.is_some() {
            self.msg_menu_ui(&ctx, &msgs, &mut actions);
        }
        // jump-to-bottom button
        let show_jump = self.anim_bool(&ctx, ("jump", &chat), !self.at_bottom, 0.2);
        if show_jump > 0.01 {
            let c = out.inner_rect.right_bottom() - Vec2::new(36.0, 30.0 - (1.0 - show_jump) * 20.0);
            let r = egui::Rect::from_center_size(c, Vec2::splat(42.0));
            let resp = ui.interact(r, egui::Id::unique(("jumpbtn", &chat)), Sense::click());
            let p = ui.painter();
            p.circle_filled(c + Vec2::new(0.0, 2.0), 21.0, Color32::from_black_alpha((60.0 * show_jump) as u8));
            p.circle_filled(c, 21.0, HEADER().gamma_multiply(show_jump));
            let col = MUTED().gamma_multiply(show_jump);
            p.line_segment([c + Vec2::new(-7.0, -3.0), c + Vec2::new(0.0, 4.0)], Stroke::new(2.0, col));
            p.line_segment([c + Vec2::new(7.0, -3.0), c + Vec2::new(0.0, 4.0)], Stroke::new(2.0, col));
            if self.new_below > 0 {
                let br = egui::Rect::from_center_size(c + Vec2::new(14.0, -16.0), Vec2::new(22.0, 18.0));
                p.rect_filled(br, 9.0, ACCENT());
                p.text(br.center(), Align2::CENTER_CENTER, self.new_below.to_string(), FontId::proportional(11.0), Color32::WHITE);
            }
            if resp.clicked() {
                self.scroll_bottom = true;
            }
        }
        self.msgs = msgs;
        if load_older {
            self.load_older();
            ctx.request_repaint();
        }
        self.run_actions(&ctx, &chat, actions);
    }

    fn reactions_row_for(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &MsgRow, actions: &mut Vec<Action>) {
        if !self.reactions.contains_key(&m.id) {
            return;
        }
        self.reactions_row(ui, ctx, m, actions);
    }

    #[allow(clippy::too_many_arguments)]
    fn bubble(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &MsgRow, is_group: bool, max_w: f32, first: bool, actions: &mut Vec<Action>) -> egui::Response {
        // Outgoing bubbles are right-aligned using last frame's measured width (egui is single-pass).
        let known_w = self.bubble_w.get(&m.id).copied();
        // incoming / other new messages: rise + fade in
        // new messages: they blow up like a drop out of their own corner
        let born = self.appear.get(&m.id).map(|t| t.secs()).filter(|t| *t < 1.5);
        let (appear, mut size) = match born {
            Some(t) => {
                ctx.request_repaint();
                let k = motion::curve(t, Tuning::new(0.42, 0.66));
                (motion::smoothstep(0.0, 0.5, k), 0.55 + 0.45 * k)
            }
            None => (1.0, 1.0),
        };
        // the message whose menu is open comes forward a little
        let lifted = self.msg_menu.as_ref().is_some_and(|x| x.id == m.id);
        if lifted || self.last_lifted.as_ref() == Some(&m.id) {
            if lifted {
                self.last_lifted = Some(m.id.clone());
            }
            size += 0.035 * motion::go(ctx, egui::Id::unique(("lifted", &m.id)), if lifted { 1.0 } else { 0.0 }, Tuning::new(0.36, 0.60)).0;
        }
        // own sent messages: fly out of the send button (see fx::fly_copy / fly_extras)
        let style = self.send_anim;
        let fly = self.fly.get(&m.rowid).cloned().filter(|_| self.anim != AnimLevel::Off);
        let fly_t = fly.as_ref().map(|l| l.at.secs());
        let flying = fly.as_ref().is_some_and(|l| l.at.secs() < l.secs(style));
        if !flying {
            self.fly.remove(&m.rowid);
        }
        let flash = self.flash.as_ref().filter(|(id, _)| *id == m.id).map(|(_, t)| t.elapsed().as_secs_f32());
        // groups: sender's picture next to their messages (on the first of a run, like WhatsApp)
        let gutter = if is_group && !m.from_me { 38.0 } else { 0.0 };
        let gone = match &self.vanish {
            Some((_, id, t)) if *id == m.id => {
                ctx.request_repaint();
                motion::smoothstep(0.0, 0.8, t.secs() / self.anim_secs(0.3).max(0.001))
            }
            _ => 0.0,
        };
        let r = ui.horizontal(|ui| {
            ui.set_opacity(if flying { 0.0 } else { appear * (1.0 - gone) });
            if gone > 0.0 {
                // slides off towards its own side while fading
                ui.add_space(if m.from_me { 40.0 * gone } else { -40.0 * gone });
            }
            let est = known_w.unwrap_or(max_w * 0.5);
            if m.from_me {
                ui.add_space((ui.available_width() - est - 18.0).max(16.0));
            } else {
                ui.add_space(14.0);
                if gutter > 0.0 {
                    let (ar, ares) = ui.allocate_exact_size(Vec2::new(gutter - 6.0, 30.0), Sense::click());
                    if first {
                        let c = egui::pos2(ar.center().x, ar.top() + 15.0);
                        self.paint_avatar(ui, c, 15.0, &m.sender, m.sender_name.trim_start_matches("~ "), false);
                        let ares = if m.sender_name.trim().is_empty() { ares } else { ares.on_hover_text(&m.sender_name) };
                        if ares.clicked() {
                            actions.push(Action::Person(m.sender.clone()));
                        }
                    }
                }
            }
            let inner = ui.vertical(|ui| {
                let corner = |r: &egui::InnerResponse<()>| if m.from_me { r.response.rect.right_bottom() } else { r.response.rect.left_bottom() };
                flow::scaled(ui, size, corner, |ui| self.bubble_frame(ui, ctx, m, is_group, max_w, first, flash, actions))
            });
            let r = inner.inner;
            let w = r.response.rect.width();
            if known_w.is_none_or(|k| (k - w).abs() > 0.5) {
                self.bubble_w.insert(m.id.clone(), w);
                // a new outgoing bubble is first laid out with a guessed width (taller than it will
                // be): redo the frame so that guess never reaches the screen and the list doesn't jump
                if known_w.is_none() && m.from_me {
                    ui.ctx().request_discard("outgoing bubble width");
                } else {
                    ui.ctx().request_repaint();
                }
            }
            // swipe right (two fingers on the touchpad, or Shift+wheel) over a message → reply
            if r.response.contains_pointer() && m.kind != "deleted" {
                let dx = ctx.input(|i| i.smooth_scroll_delta.x);
                if dx.abs() > 0.0 {
                    let acc = match &self.swipe {
                        Some((id, a, t)) if *id == m.id && t.elapsed() < Duration::from_millis(300) => *a,
                        _ => 0.0,
                    };
                    let acc = (acc + dx).max(0.0);
                    if acc >= 80.0 {
                        actions.push(Action::Reply(m.id.clone()));
                        self.swipe = Some((m.id.clone(), -10_000.0, Moment::now()));
                    } else if acc > -1.0 {
                        self.swipe = Some((m.id.clone(), acc, Moment::now()));
                    }
                }
            }
            if let Some((id, acc, t)) = &self.swipe
                && *id == m.id
                && *acc > 0.0
            {
                let k = (acc / 80.0).clamp(0.0, 1.0) * (1.0 - t.elapsed().as_secs_f32() / 0.3).clamp(0.0, 1.0);
                if k > 0.0 {
                    let rr = r.response.rect;
                    let c = egui::pos2(rr.left() - 22.0 + 10.0 * k, rr.center().y);
                    ui.painter().circle_filled(c, 15.0 * k, HEADER());
                    paint_icon(ui.painter(), c, icons::ARROW_BEND_UP_LEFT, 16.0 * k, ACCENT(), true);
                    ctx.request_repaint();
                }
            }
            if r.response.hovered() && m.kind != "deleted" && ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)) {
                actions.push(Action::Reply(m.id.clone()));
                // the double-click also selected a word: don't leave it highlighted
                ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().clear_selection();
            }
            // right-click (only) opens reactions + actions
            if r.response.contains_pointer() && ctx.input(|i| i.pointer.secondary_clicked()) {
                ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().clear_selection();
                let at = ctx.pointer_latest_pos().unwrap_or(r.response.rect.center());
                self.msg_menu = Some(msgops::MsgMenu { id: m.id.clone(), at, opened: Moment::now() });
            }
            r.response
        })
        .inner;
        self.bubble_rects.insert(m.rowid, r.rect);
        // the message under the mouse right now (for the hover keyboard shortcuts)
        if r.contains_pointer() {
            self.hover_msg_next = Some(m.id.clone());
        }
        // the flight: extra shapes on a foreground layer + a transformed copy of the bubble
        if let (Some(l), Some(t)) = (fly, fly_t)
            && flying
        {
            let fill = if m.from_me { BUBBLE_OUT() } else { BUBBLE_IN() };
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique(("fly_fx", m.rowid))));
            let media = self.media_rects.get(&m.id).copied().unwrap_or(r.rect);
            fx::fly_extras(&painter, style, t, &l, r.rect, media, fill);
            if let Some((xf, opacity)) = fx::fly_copy(style, t, &l, r.rect, media) {
                let layer = egui::Id::unique(("fly", m.rowid));
                let mut dummy = vec![];
                let area = egui::Area::new(layer).fixed_pos(r.rect.min).order(egui::Order::Foreground).interactable(false).show(ctx, |ui| {
                    ui.set_opacity(opacity);
                    ui.set_max_width(r.rect.width() + 2.0);
                    self.bubble_frame(ui, ctx, m, is_group, max_w, first, None, &mut dummy);
                });
                ctx.set_transform_layer(area.response.layer_id, xf);
            }
            ctx.request_repaint();
        }
        r
    }

    /// The bubble itself (also drawn on the flying layer).
    #[allow(clippy::too_many_arguments)]
    fn bubble_frame(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &MsgRow, is_group: bool, max_w: f32, first: bool, flash: Option<f32>, actions: &mut Vec<Action>) -> egui::InnerResponse<()> {
        let mut fill = if m.from_me { BUBBLE_OUT() } else { BUBBLE_IN() };
        if let Some(t) = flash {
            let k = ((t * std::f32::consts::TAU * 1.2).sin().abs() * (1.0 - t / 1.6).max(0.0)).min(1.0);
            fill = fill.lerp_to_gamma(ACCENT(), k * 0.55);
            if t < 1.6 {
                ctx.request_repaint();
            }
        }
        let sticker_only = m.kind == "sticker" && m.quote_id.is_none();
        // hover: the bubble lifts (deeper shadow) and brightens a touch
        let hovering = self.msg_menu.is_none()
            && self.bubble_rects.get(&m.rowid).is_some_and(|r| ctx.pointer_hover_pos().is_some_and(|p| r.contains(p)));
        let lift = self.anim_hover(ctx, ("lift", &m.id), hovering);
        if lift > 0.0 && style::style() != 1 {
            fill = fill.lerp_to_gamma(Color32::WHITE, lift * if light() { 0.3 } else { 0.04 });
        }
        // edited or deleted: the new content fades in
        let changed = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&m.kind, &m.text, m.edited).hash(&mut h);
            h.finish()
        };
        let swap = self.pop_in(ctx, ("content", &m.id, changed), 0.35).min(1.0);
        // (a message on its way in is all there from the start)
        let swap = if self.fly.contains_key(&m.rowid) { 1.0 } else { swap };
        let lk = look();
        let apple_style = style::style() == 5;
        let tail = (if apple_style { self.run_last } else { first }) && !sticker_only && lk.tails;
        // grouped runs: big radius outside, small radius on the side that touches the next bubble
        let mut cr = CornerRadius::same(lk.bubble);
        let join = if apple_style { lk.bubble } else { lk.bubble_join };
        // the corner the tail grows out of is tight, so tail and bubble read as one shape
        if m.from_me {
            cr.ne = if tail && !apple_style { 3 } else { join };
            cr.se = if apple_style && tail { 4 } else { join };
        } else {
            cr.nw = if tail && !apple_style { 3 } else { join };
            cr.sw = if apple_style && tail { 4 } else { join };
        }
        style::set_in_out_bubble(m.from_me);
        // text-only messages put the time inline on the last line (WhatsApp layout)
        let inline_time = matches!(m.kind.as_str(), "text" | "deleted");
        let footer = format!(
            "{}{}{}",
            if m.edited { "edited  " } else { "" },
            if m.starred { "★ " } else { "" },
            fmt_time(m.ts)
        );
        let footer_w = ui.painter().layout_no_wrap(footer.clone(), FontId::proportional(11.0), MUTED()).size().x + if m.from_me { 22.0 } else { 4.0 };
        // background is painted after layout (gradient + shadow), into these reserved slots
        let shadow_slot = ui.painter().add(egui::Shape::Noop);
        let bg_slot = ui.painter().add(egui::Shape::Noop);
        let r = egui::Frame::new()
            .inner_margin(if self.compact { Margin { left: 9, right: 9, top: 4, bottom: 3 } } else { Margin { left: 11, right: 11, top: 7, bottom: if inline_time { 6 } else { 5 } } })
            .show(ui, |ui| {
                ui.set_max_width(max_w);
                if swap < 1.0 {
                    ui.multiply_opacity(swap.max(0.0));
                }
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    if is_group && !m.from_me && first {
                        let name = self.sender_label(m);
                        let col = name_color(&name);
                        ui.add_space(1.0);
                        let r = ui.add(egui::Label::new(RichText::new(&name).font(namef(13.5)).color(col)).sense(Sense::click()).truncate());
                        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if r.hovered() {
                            ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 1.0, Stroke::new(1.0, col.gamma_multiply(0.7)));
                        }
                        if r.clicked() {
                            actions.push(Action::Person(m.sender.clone()));
                        }
                    }
                    if m.forwarded {
                        ui.label(RichText::new("↪ Forwarded").small().italics().color(MUTED()));
                    }
                    if self.quote_block(ui, m)
                        && let Some(q) = &m.quote_id
                    {
                        actions.push(Action::JumpTo(q.clone()));
                    }
                    if inline_time {
                        // room for the time at the end of the last line (space, not characters:
                        // those used to be selected and copied along with the message)
                        let tail = footer_w + 8.0;
                        if m.kind == "deleted" {
                            let r = ui.add(egui::Label::new(RichText::new("This message was deleted").italics().color(MUTED())).selectable(false));
                            ui.expand_to_include_rect(egui::Rect::from_min_size(r.rect.min, Vec2::new(r.rect.width() + tail, r.rect.height())));
                        } else {
                            self.link_card(ui, ctx, m);
                            let t = self.with_mentions(&m.text);
                            self.text_and_translation(ui, &m.id, t.trim_end(), tail);
                        }
                    } else {
                        self.bubble_body(ui, ctx, m, actions);
                        let content_w = ui.min_rect().width().max(footer_w);
                        ui.allocate_exact_size(Vec2::new(content_w, 13.0), Sense::hover());
                    }
                });
            });
        // footer painted in the bottom-right corner
        let rect = r.response.rect;
        let p = ui.painter();
        let base = egui::pos2(rect.right() - 9.0, rect.bottom() - 4.0);
        let mut x = base.x;
        let on_media = sticker_only || (m.kind == "image" && m.text.is_empty());
        let col = if on_media { Color32::WHITE } else { MUTED() };
        if on_media {
            let g = p.layout_no_wrap(footer.clone(), FontId::proportional(11.0), col);
            let bg = egui::Rect::from_min_max(egui::pos2(x - g.size().x - if m.from_me { 26.0 } else { 8.0 }, base.y - 17.0), egui::pos2(x + 3.0, base.y + 1.0));
            p.rect_filled(bg, 8.0, Color32::from_black_alpha(110));
        }
        if m.from_me && m.kind != "deleted" {
            let tick_pop = self.pop_in(ctx, ("tick", &m.id, m.status), 0.35);
            let p = ui.painter();
            paint_status_s(p, egui::pos2(x - 16.0, base.y - 7.0), m.status, on_media || style::white_on_out(), 0.6 + 0.4 * tick_pop);
            x -= 20.0;
        }
        p.text(egui::pos2(x, base.y), Align2::RIGHT_BOTTOM, footer, FontId::proportional(11.0), col);
        style::set_in_out_bubble(false);
        if !sticker_only {
            let painter = ui.painter();
            if style::style() == 1 {
                // liquid glass bubble (outgoing tinted with the accent): bends the chat background
                let tint = if flash.is_some() { fill } else if m.from_me { BUBBLE_OUT() } else { BUBBLE_IN() };
                // (glass doesn't fade by itself like everything else)
                let mut glass = style::glass_bubble(rect, cr, tint);
                let k = ui.opacity();
                if k < 0.995 {
                    flow::fade(&mut glass, k);
                }
                if k > 0.005 {
                    painter.set(bg_slot, glass);
                }
                return r;
            }
            if lk.hard_shadow > 0.0 {
                painter.set(shadow_slot, egui::Shape::Rect(egui::epaint::RectShape::filled(rect.translate(Vec2::splat(lk.hard_shadow * 0.75)), cr, LINE())));
            } else if style::shadows() {
                let base_a = (if light() { 30.0 } else { 60.0 }) * lk.soft.max(0.0);
                let sh = egui::epaint::Shadow {
                    offset: [0, 1 + (3.0 * lift) as i8],
                    blur: (if lk.soft > 0.5 { 1.0 } else { 6.0 } + 10.0 * lift) as u8,
                    spread: 0,
                    color: Color32::from_black_alpha((base_a + (if light() { 30.0 } else { 70.0 }) * lift) as u8),
                };
                painter.set(shadow_slot, sh.as_shape(rect, cr));
            }
            if lk.outline > 0.0 {
                painter.add(egui::Shape::Rect(egui::epaint::RectShape::stroke(rect, cr, Stroke::new(lk.outline * if style::style() == 4 { 0.8 } else { 1.0 }, if style::style() == 4 { LINE() } else { LINE().gamma_multiply(0.8) }), egui::StrokeKind::Inside)));
            }
            let shape = if style::glossy() {
                style::gloss_shape_cr(rect, cr, fill.lerp_to_gamma(if m.from_me { BUBBLE_OUT() } else { BUBBLE_IN() }, if flash.is_some() { 0.0 } else { 1.0 }))
            } else if m.from_me {
                let (top, bottom) = (BUBBLE_OUT(), BUBBLE_OUT2());
                let (top, bottom) = if flash.is_some() { (fill, fill) } else { (top, bottom) };
                gradient_shape(ctx, rect, cr, top, bottom)
            } else {
                egui::Shape::Rect(egui::epaint::RectShape::filled(rect, cr, fill))
            };
            painter.set(bg_slot, shape);
            // little curved tail on the first bubble of a run
            if tail {
                let tc = if m.from_me { BUBBLE_OUT() } else { fill };
                let tc = if flash.is_some() { fill } else { tc };
                // glossy bubbles are lighter at the top: match the tail to that
                let apple = style::style() == 5;
                let tc = if style::glossy() && !apple { tc.lerp_to_gamma(Color32::WHITE, if light() { 0.25 } else { 0.12 }) } else { tc };
                let s = if m.from_me { 1.0 } else { -1.0 };
                let o = match (m.from_me, apple) {
                    (true, false) => rect.right_top() + Vec2::new(-4.0, 0.0),
                    (false, false) => rect.left_top() + Vec2::new(4.0, 0.0),
                    (true, true) => rect.right_bottom() + Vec2::new(-12.0, 0.0),
                    (false, true) => rect.left_bottom() + Vec2::new(12.0, 0.0),
                };
                // fan from the inner corner `o` (the curve is star-shaped around it)
                let pts: Vec<egui::Pos2> = std::iter::once(o)
                    .chain((0..=10).map(|i| {
                        let t = i as f32 / 10.0;
                        // curve from the tip back into the bubble's side (Apple: upward from the bottom)
                        let x = s * ((if apple { 21.0 } else { 14.0 }) * (1.0 - t).powf(1.6));
                        let y = if apple { -16.0 * t * t } else { 12.0 * t * t };
                        o + Vec2::new(x, y)
                    }))
                    .collect();
                let edge: Vec<egui::Pos2> = pts.iter().skip(1).copied().filter(|q| if m.from_me { q.x > rect.right() - 0.5 } else { q.x < rect.left() + 0.5 }).collect();
                let top = pts.get(1).copied();
                painter.add(egui::Shape::convex_polygon(pts, tc, Stroke::NONE));
                // glossy / outlined bubbles have a dark rim: the tail gets it too
                if (style::glossy() || lk.outline > 0.0) && !apple && edge.len() > 1 {
                    let col = if style::glossy() { Color32::from_black_alpha(if light() { 50 } else { 110 }) } else { LINE().gamma_multiply(0.8) };
                    let w = if style::glossy() { 1.0 } else { lk.outline };
                    let mut path = vec![];
                    if let Some(t) = top {
                        path.push(egui::pos2(if m.from_me { rect.right() - 1.0 } else { rect.left() + 1.0 }, t.y + w / 2.0));
                    }
                    path.extend(edge);
                    painter.add(egui::Shape::line(path, Stroke::new(w, col)));
                }
            }
        }
        r
    }

    fn bubble_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &MsgRow, actions: &mut Vec<Action>) {
        let caption = |app: &mut App, ui: &mut egui::Ui, text: &str| {
            if !text.is_empty() {
                app.rich_text(ui, text, 14.5);
            }
        };
        match m.kind.as_str() {
            "image" | "sticker" => {
                let full_key = format!("full:{}", m.id);
                let max_px = if m.kind == "sticker" { 160 } else { 360 };
                let path = m.media_path.clone();
                let animated = match &path {
                    Some(p) if self.autoplay => self.anim_frame(ctx, &format!("anim:{}", m.id), p, max_px),
                    _ => None,
                };
                let tex = animated
                    .or_else(|| match &path {
                        Some(p) => {
                            let p = p.clone();
                            self.texture(ctx, &full_key, max_px, || std::fs::read(p).ok())
                        }
                        None => None,
                    })
                .or_else(|| {
                    let thumb = m.thumb.clone();
                    if m.kind == "image" {
                        // not downloaded: a soft, blurred preview (like WhatsApp), not a pixelated one
                        self.texture(ctx, &format!("blur:{}", m.id), 160, move || blurred(thumb?))
                    } else {
                        self.texture(ctx, &format!("thumb:{}", m.id), 96, || thumb)
                    }
                });
                let size = match &tex {
                    Some(t) => {
                        let s = t.size_vec2();
                        let target = if m.kind == "sticker" { 140.0 } else { 280.0f32.min(ui.available_width()) };
                        s * (target / s.x.max(s.y))
                    }
                    None => {
                        // keep the final size from the start so the list doesn't jump when the photo loads
                        let aspect = match self.aspect.get(&m.id) {
                            Some(a) => *a,
                            None => {
                                let a = m
                                    .thumb
                                    .as_deref()
                                    .and_then(|b| image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok())
                                    .map(|(w, h)| h as f32 / w.max(1) as f32)
                                    .unwrap_or(1.0);
                                self.aspect.insert(m.id.clone(), a);
                                a
                            }
                        };
                        if m.kind == "sticker" { Vec2::splat(140.0) } else { let w = 280.0f32.min(ui.available_width()); if aspect >= 1.0 { Vec2::new(280.0 / aspect, 280.0) } else { Vec2::new(w, w * aspect) } }
                    }
                };
                let resp = match &tex {
                    Some(t) => ui.add(egui::Image::new(t).fit_to_exact_size(size).corner_radius(6).sense(Sense::click())),
                    None => {
                        let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                        fx::shimmer(ui, r, 6.0);
                        resp
                    }
                };
                let auto = self.auto_dl_for(&m.chat);
                // not downloaded and not about to be: tap to download, with its size
                let waiting = m.kind == "image" && path.is_none() && m.has_media && !auto && !self.downloads.contains(&m.id);
                if waiting {
                    let sz = self.media_size(&m.id);
                    let label = sz.map(fmt_size).unwrap_or_default();
                    let p = ui.painter();
                    let font = FontId::new(13.0, egui::FontFamily::Name("bold".into()));
                    let tw = if label.is_empty() { 0.0 } else { p.layout_no_wrap(label.clone(), font.clone(), Color32::WHITE).size().x + 8.0 };
                    let pill = egui::Rect::from_center_size(resp.rect.center(), Vec2::new(40.0 + tw, 36.0));
                    let hov = resp.hovered();
                    p.rect_filled(pill, 18.0, Color32::from_black_alpha(if hov { 170 } else { 130 }));
                    paint_icon(p, pill.left_center() + Vec2::new(20.0, 0.0), icons::DOWNLOAD_SIMPLE, 18.0, Color32::WHITE, true);
                    if !label.is_empty() {
                        p.text(pill.left_center() + Vec2::new(36.0, 0.0), Align2::LEFT_CENTER, label, font, Color32::WHITE);
                    }
                }
                // Lazy: fetch full media only once it's scrolled into view.
                if path.is_none()
                    && m.has_media
                    && (auto || m.kind == "sticker")
                    && ui.is_rect_visible(resp.rect)
                    && !self.downloads.contains(&m.id)
                    && !self.failed_downloads.contains(&m.id)
                {
                    actions.push(Action::Download(m.id.clone(), false, false));
                }
                if path.is_none() && self.failed_downloads.contains(&m.id) && resp.clicked() {
                    self.failed_downloads.remove(&m.id);
                }
                if self.downloads.contains(&m.id) {
                    ui.put(egui::Rect::from_center_size(resp.rect.center(), Vec2::splat(24.0)), egui::Spinner::new());
                }
                self.media_rects.insert(m.id.clone(), resp.rect);
                let sound = (m.kind == "sticker").then(|| m.text.split_once(crate::backend::SOUND_MARK)).flatten().map(|(_, t)| t.trim().to_string());
                let heard = sound.is_some_and(|t| self.sticker_speaker(ui, resp.rect, &m.chat, &m.id, &t));
                if resp.clicked() && !heard {
                    if waiting {
                        actions.push(Action::Download(m.id.clone(), false, true));
                    } else if m.kind == "image" {
                        actions.push(Action::ViewImage(m.id.clone()));
                    } else if m.kind == "sticker" {
                        // sticker: WhatsApp-style info card (Open in Photos is in the right-click menu)
                        actions.push(Action::StickerInfo(m.id.clone()));
                    } else if let Some(p) = path {
                        actions.push(Action::Open(p));
                    }
                }
                if m.kind != "sticker" {
                    caption(self, ui, &m.text);
                }
            }
            "voice" => self.voice_player_ui(ui, m, actions),
            "video" => {
                let busy = self.downloads.contains(&m.id);
                let is_gif = self.gif_ids.contains(&m.id);
                // GIFs download on sight and loop silently, like WhatsApp
                if is_gif && m.media_path.is_none() && m.has_media && !busy && !self.failed_downloads.contains(&m.id) && ui.is_rect_visible(ui.max_rect()) {
                    actions.push(Action::Download(m.id.clone(), false, false));
                }
                let live = match (&m.media_path, is_gif) {
                    (Some(p), true) if self.autoplay => self.gif_frame(ctx, &m.id, p),
                    _ => None,
                };
                let tex = live.clone().or_else(|| self.texture(ctx, &format!("thumb:{}", m.id), 96, { let th = m.thumb.clone(); move || th }));
                let size = match &tex {
                    Some(t) => {
                        let s = t.size_vec2();
                        let w = 280.0f32.min(ui.available_width());
                        let sz = s * (w / s.x.max(1.0));
                        if sz.y > 340.0 { sz * (340.0 / sz.y) } else { sz }
                    }
                    None => Vec2::new(260.0, 160.0),
                };
                let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                match &tex {
                    Some(t) => {
                        egui::Image::new(t).corner_radius(10).paint_at(ui, r);
                    }
                    None => {
                        ui.painter().rect_filled(r, 10.0, Color32::from_gray(25));
                    }
                }
                if is_gif {
                    let p = ui.painter();
                    let badge = egui::Rect::from_min_size(r.left_bottom() + Vec2::new(8.0, -26.0), Vec2::new(34.0, 18.0));
                    p.rect_filled(badge, 5.0, Color32::from_black_alpha(130));
                    p.text(badge.center(), Align2::CENTER_CENTER, "GIF", FontId::new(11.0, egui::FontFamily::Name("bold".into())), Color32::WHITE);
                    if live.is_none() && busy {
                        egui::Spinner::new().size(24.0).color(Color32::WHITE).paint_at(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(24.0)));
                    }
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                        && let Some(p) = &m.media_path
                    {
                        actions.push(Action::Open(p.clone()));
                    }
                    caption(self, ui, &m.text);
                    return;
                }
                let hov = self.anim_bool(ctx, ("vplay", &m.id), resp.hovered(), 0.12);
                let p = ui.painter();
                p.circle_filled(r.center(), 26.0 + 3.0 * hov, Color32::from_black_alpha(140));
                if busy {
                    egui::Spinner::new().size(28.0).color(Color32::WHITE).paint_at(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(28.0)));
                } else {
                    let g = if m.media_path.is_some() { icons::PLAY } else { icons::DOWNLOAD_SIMPLE };
                    paint_icon(p, r.center() + Vec2::new(if m.media_path.is_some() { 2.0 } else { 0.0 }, 0.0), g, 24.0 + 2.0 * hov, Color32::WHITE, true);
                }
                p.text(r.left_bottom() + Vec2::new(10.0, -10.0), Align2::LEFT_BOTTOM, icons::VIDEO_CAMERA, icof(15.0), Color32::WHITE);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !busy {
                    match &m.media_path {
                        Some(p) => actions.push(Action::Open(p.clone())),
                        None if m.has_media => actions.push(Action::Download(m.id.clone(), true, true)),
                        None => {}
                    }
                }
                caption(self, ui, &m.text);
            }
            "audio" | "document" => {
                let busy = self.downloads.contains(&m.id);
                if m.kind == "audio" && m.media_path.as_deref().is_some_and(|p| p.ends_with(".ogg") || p.ends_with(".opus")) {
                    self.voice_player_ui(ui, m, actions);
                    return;
                }
                let name = if m.kind == "audio" { format!("Audio {}", m.text) } else { m.text.lines().next().unwrap_or("Document").to_string() };
                let ext = name.rsplit('.').next().filter(|e| e.len() <= 5 && *e != name).unwrap_or("").to_uppercase();
                let (r, resp) = ui.allocate_exact_size(Vec2::new(260.0f32.min(ui.available_width()), 58.0), Sense::click());
                let p = ui.painter();
                p.rect_filled(r, 10.0, Color32::from_black_alpha(if light() { 12 } else { 45 }));
                let ic = egui::Rect::from_center_size(r.left_center() + Vec2::new(28.0, 0.0), Vec2::new(36.0, 42.0));
                p.rect_filled(ic, 6.0, ACCENT().gamma_multiply(0.85));
                paint_icon(p, ic.center() - Vec2::new(0.0, 4.0), if m.kind == "audio" { icons::HEADPHONES } else { icons::FILE_TEXT }, 18.0, Color32::WHITE, true);
                if !ext.is_empty() {
                    p.text(ic.center_bottom() - Vec2::new(0.0, 6.0), Align2::CENTER_CENTER, &ext, FontId::new(8.5, egui::FontFamily::Name("bold".into())), Color32::WHITE);
                }
                let g = one_line_font(p, &name, r.width() - 110.0, FontId::proportional(14.0), TEXT());
                p.galley(egui::pos2(r.left() + 56.0, r.center().y - g.size().y / 2.0), g, TEXT());
                let ab = egui::Rect::from_center_size(r.right_center() - Vec2::new(26.0, 0.0), Vec2::splat(34.0));
                if busy {
                    egui::Spinner::new().size(20.0).paint_at(ui, egui::Rect::from_center_size(ab.center(), Vec2::splat(20.0)));
                } else {
                    let g = if m.media_path.is_some() { if m.kind == "audio" { icons::PLAY } else { icons::FILE } } else { icons::DOWNLOAD_SIMPLE };
                    p.circle_stroke(ab.center(), 15.0, Stroke::new(1.5, MUTED()));
                    paint_icon(p, ab.center(), g, 16.0, if resp.hovered() { ACCENT() } else { MUTED() }, false);
                }
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !busy {
                    match &m.media_path {
                        Some(p) => actions.push(Action::Open(p.clone())),
                        None if m.has_media => actions.push(Action::Download(m.id.clone(), true, true)),
                        None => {}
                    }
                }
                if m.kind == "document" {
                    let rest: String = m.text.lines().skip(1).collect::<Vec<_>>().join("\n");
                    caption(self, ui, &rest);
                }
            }
            "deleted" => {
                ui.label(RichText::new(format!("{} This message was deleted", icons::PROHIBIT)).italics().color(MUTED()));
            }
            "poll" => self.poll_ui(ui, m),
            "vo_image" | "vo_video" => self.view_once_ui(ui, m, actions),
            _ => caption(self, ui, &m.text),
        }
    }
}

/// Text about to go to the clipboard: names in mentions are held together by non-breaking
/// spaces, which other apps should get as normal ones; and a selection of nothing but blanks
/// must not wipe what you copied before.
struct CleanCopies;

impl egui::Plugin for CleanCopies {
    fn debug_name(&self) -> &'static str {
        "litewa clean copies"
    }

    // (selected text is only put on the clipboard after the whole frame was drawn)
    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        output.platform_output.commands.retain_mut(|c| match c {
            egui::OutputCommand::CopyText(t) => {
                if t.contains('\u{a0}') {
                    *t = t.replace('\u{a0}', " ");
                }
                t.truncate(t.trim_end().len());
                #[cfg(feature = "demo")]
                eprintln!("COPY {t:?}");
                // the demo must not touch the real clipboard
                !t.is_empty() && !cfg!(feature = "demo")
            }
            _ => true,
        });
    }
}

/// Image on the clipboard → temporary PNG for the attachment preview.
fn paste_image() -> Option<PathBuf> {
    let mut cb = arboard::Clipboard::new().ok()?;
    let img = cb.get_image().ok()?;
    let buf = image::RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())?;
    let dir = dirs::data_dir()?.join("LiteWA").join("media");
    let path = dir.join(format!("pasted-{}.png", chrono::Utc::now().timestamp_millis()));
    buf.save(&path).ok()?;
    Some(path)
}

fn date_chip(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
    let fill = if style::style() == 1 { CARD().to_opaque().gamma_multiply(0.9) } else { HEADER() };
    let col = readable(MUTED(), fill.to_opaque());
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::new(12.0, egui::FontFamily::Name("bold".into())), col);
    let chip = egui::Rect::from_center_size(rect.center(), g.size() + Vec2::new(24.0, 10.0));
    ui.painter().rect_filled(chip.translate(Vec2::new(0.0, 1.0)), 14.0, Color32::from_black_alpha(30));
    ui.painter().rect_filled(chip, look().pill.min(14), fill);
    ui.painter().galley(chip.center() - g.size() / 2.0, g, col);
}

/// Ticks drawn at a position (used by the inline bubble footer).
/// Ticks, scaled by `s` around their centre (they pop when they change).
fn paint_status_s(p: &egui::Painter, left_center: egui::Pos2, status: i64, on_media: bool, s: f32) {
    let grey = if on_media { Color32::WHITE } else { MUTED() };
    let mid = left_center + Vec2::new(7.0, 0.0);
    let at = |v: egui::Pos2| mid + (v - mid) * s;
    let tick = |dx: f32, c: Color32| {
        let o = left_center + Vec2::new(dx, 0.0);
        p.line_segment([at(o + Vec2::new(0.0, 0.5)), at(o + Vec2::new(3.0, 3.5))], Stroke::new(1.4, c));
        p.line_segment([at(o + Vec2::new(3.0, 3.5)), at(o + Vec2::new(9.0, -3.5))], Stroke::new(1.4, c));
    };
    match status {
        db::ST_PENDING => {
            let c = left_center + Vec2::new(6.0, 0.0);
            p.circle_stroke(c, 4.5, Stroke::new(1.2, grey));
            p.line_segment([c, c + Vec2::new(0.0, -3.0)], Stroke::new(1.2, grey));
            p.line_segment([c, c + Vec2::new(2.2, 0.0)], Stroke::new(1.2, grey));
        }
        db::ST_FAILED => {
            p.text(left_center + Vec2::new(6.0, 0.0), Align2::CENTER_CENTER, "!", FontId::proportional(13.0), Color32::from_rgb(0xf1, 0x5c, 0x6d));
        }
        db::ST_SENT => tick(3.0, grey),
        db::ST_DELIVERED => {
            tick(1.0, grey);
            tick(6.0, grey);
        }
        _ => {
            tick(1.0, READ_BLUE());
            tick(6.0, READ_BLUE());
        }
    }
}


enum Action {
    Remind(String),
    CopyImage(String),
    Info(String),
    Pin(String, bool),
    SaveSticker(String),
    SaveAs(String),
    Reply(String),
    React(String, String, egui::Pos2),
    Edit(String),
    Delete(String, bool),
    Forward(String),
    Star(String, bool),
    JumpTo(String),
    ViewImage(String),
    Download(String, bool, bool),
    Open(String),
    Copy(String),
    Translate(String),
    HideTranslation(String),
    /// open a chat with this person (sender name / avatar clicked)
    Person(String),
    StickerInfo(String),
}

// ───────────── helpers ─────────────

fn now() -> i64 {
    crate::backend::now()
}

fn one_line_font(p: &egui::Painter, text: &str, width: f32, font: FontId, color: Color32) -> Arc<egui::Galley> {
    let first = text.lines().next().unwrap_or("");
    let mut job = LayoutJob::single_section(first.to_string(), egui::TextFormat::simple(font, color));
    job.wrap = TextWrapping::truncate_at_width(width.max(10.0));
    p.layout_job(job)
}

fn one_line(p: &egui::Painter, text: &str, width: f32, size: f32, color: Color32) -> Arc<egui::Galley> {
    let first = text.lines().next().unwrap_or("");
    let mut job = LayoutJob::single_section(first.to_string(), egui::TextFormat::simple(FontId::proportional(size), color));
    job.wrap = TextWrapping::truncate_at_width(width.max(10.0));
    p.layout_job(job)
}

fn color_for(s: &str) -> Color32 {
    const COLORS: [Color32; 8] = [
        Color32::from_rgb(0x6b, 0x4f, 0xbb),
        Color32::from_rgb(0x00, 0x8f, 0x7a),
        Color32::from_rgb(0xc2, 0x4e, 0x6b),
        Color32::from_rgb(0x2f, 0x7f, 0xc1),
        Color32::from_rgb(0xb8, 0x6e, 0x1f),
        Color32::from_rgb(0x55, 0x8b, 0x2f),
        Color32::from_rgb(0x8e, 0x44, 0xad),
        Color32::from_rgb(0x1f, 0x8a, 0xa8),
    ];
    let h = s.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    COLORS[(h % COLORS.len() as u32) as usize]
}

/// Blur a small preview picture (returned as PNG bytes for the texture loader).
pub(super) fn blurred(thumb: Vec<u8>) -> Option<Vec<u8>> {
    let img = image::load_from_memory(&thumb).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let k = 120.0 / w.max(h).max(1) as f32;
    let big = image::imageops::resize(&img, ((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1), image::imageops::FilterType::Triangle);
    let b = image::imageops::blur(&big, 4.0);
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(b).write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

fn fmt_size(b: u64) -> String {
    if b >= 1_000_000 { format!("{:.1} MB", b as f64 / 1e6) } else { format!("{} kB", (b / 1000).max(1)) }
}

fn fmt_time(ts: i64) -> String {
    Local.timestamp_opt(ts, 0).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default()
}

fn fmt_day(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let Some(d) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local.timestamp_opt(now(), 0).single().map(|d| d.date_naive()).unwrap_or_else(|| Local::now().date_naive());
    let day = d.date_naive();
    if day == today {
        d.format("%H:%M").to_string()
    } else if today.signed_duration_since(day).num_days() == 1 {
        "Yesterday".into()
    } else if today.signed_duration_since(day).num_days() < 7 {
        d.format("%A").to_string()
    } else {
        d.format("%d.%m.%Y").to_string()
    }
}

fn fmt_last_seen(ts: i64) -> String {
    let Some(d) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local.timestamp_opt(now(), 0).single().map(|d| d.date_naive()).unwrap_or_else(|| Local::now().date_naive());
    match today.signed_duration_since(d.date_naive()).num_days() {
        0 => format!("today at {}", d.format("%H:%M")),
        1 => format!("yesterday at {}", d.format("%H:%M")),
        _ => d.format("%d.%m.%Y %H:%M").to_string(),
    }
}

fn fmt_date(ts: i64) -> String {
    let Some(d) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local.timestamp_opt(now(), 0).single().map(|d| d.date_naive()).unwrap_or_else(|| Local::now().date_naive());
    let day = d.date_naive();
    if day == today {
        "Today".into()
    } else if today.signed_duration_since(day).num_days() == 1 {
        "Yesterday".into()
    } else if day.year() == today.year() {
        d.format("%e %B").to_string()
    } else {
        d.format("%e %B %Y").to_string()
    }
}

fn qr_texture(ctx: &egui::Context, code: &str) -> TextureHandle {
    let qr = qrcode::QrCode::new(code.as_bytes()).expect("qr");
    let w = qr.width();
    let colors = qr.to_colors();
    let scale = 8;
    let size = w * scale;
    let mut img = egui::ColorImage::filled([size, size], Color32::WHITE);
    for y in 0..size {
        for x in 0..size {
            if colors[(y / scale) * w + x / scale] == qrcode::Color::Dark {
                img.pixels[y * size + x] = Color32::BLACK;
            }
        }
    }
    ctx.load_texture("qr", img, TextureOptions::NEAREST)
}

fn setup_style(ctx: &egui::Context) {
    setup_fonts(ctx, 1.0);
    apply_visuals(ctx);
}

/// OS UI font (hinted, so it isn't thin/blurry), a semibold face for names and headers,
/// colour-capable emoji fallbacks, and a global text scale from Settings.
pub(crate) fn setup_fonts(ctx: &egui::Context, scale: f32) {
    let mut fonts = egui::FontDefinitions::default();
    let (regular, bold, extra): (&[&str], &[&str], &[&str]) = if cfg!(windows) {
        (
            &["C:\\Windows\\Fonts\\segoeui.ttf"],
            &["C:\\Windows\\Fonts\\seguisb.ttf", "C:\\Windows\\Fonts\\segoeuib.ttf"],
            &["C:\\Windows\\Fonts\\seguiemj.ttf", "C:\\Windows\\Fonts\\seguisym.ttf"],
        )
    } else {
        (
            &["/usr/share/fonts/noto/NotoSans-Regular.ttf", "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf"],
            &["/usr/share/fonts/noto/NotoSans-SemiBold.ttf", "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf"],
            &[],
        )
    };
    let load = |paths: &[&str]| paths.iter().find_map(|p| std::fs::read(p).ok());
    let mk = |bytes: Vec<u8>, s: f32| {
        let mut fd = egui::FontData::from_owned(bytes);
        fd.tweak.scale = s;
        fd.tweak.hinting = Some(true);
        Arc::new(fd)
    };
    // egui's bundled font gets the same scale
    if let Some(fd) = fonts.font_data.get_mut("Ubuntu-Light") {
        let mut f = (**fd).clone();
        f.tweak.scale = scale;
        *fd = Arc::new(f);
    }
    let prop = fonts.families.entry(egui::FontFamily::Proportional).or_default().clone();
    if let Some(b) = load(regular) {
        fonts.font_data.insert("ui".into(), mk(b, scale));
        fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().insert(0, "ui".into());
    }
    let mut bold_fam = vec![];
    if let Some(b) = load(bold) {
        fonts.font_data.insert("ui-bold".into(), mk(b, scale));
        bold_fam.push("ui-bold".to_string());
    }
    bold_fam.extend(fonts.families[&egui::FontFamily::Proportional].iter().filter(|&n| n != "ui-bold").cloned());
    for (i, p) in extra.iter().enumerate() {
        if let Ok(b) = std::fs::read(p) {
            let name = format!("extra{i}");
            fonts.font_data.insert(name.clone(), mk(b, scale));
            fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().push(name.clone());
            bold_fam.push(name);
        }
    }
    let _ = prop;
    // user-picked fonts: app text, messages and names are chosen separately
    let [mut f_ui, mut f_msg, mut f_name] = fonts::picked();
    // a style can bring its own fonts (Terminal: monospace, Paper: serif…) unless you picked yours
    let (s_ui, s_msg, s_name) = style::style_fonts();
    let first = |l: &[&str]| l.iter().find(|p| std::path::Path::new(p).exists()).map(|p| p.to_string());
    if f_ui.is_none() {
        f_ui = first(s_ui);
    }
    if f_msg.is_none() {
        f_msg = first(s_msg);
    }
    if f_name.is_none() {
        f_name = first(s_name);
    }
    let custom = |fonts: &mut egui::FontDefinitions, key: &str, path: &Option<String>| -> bool {
        match path.as_ref().and_then(|p| std::fs::read(p).ok()) {
            Some(b) => {
                fonts.font_data.insert(key.into(), mk(b, scale));
                true
            }
            None => false,
        }
    };
    if custom(&mut fonts, "user-ui", &f_ui) {
        fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().insert(0, "user-ui".into());
    }
    let mut msg_fam: Vec<String> = fonts.families[&egui::FontFamily::Proportional].clone();
    if custom(&mut fonts, "user-msg", &f_msg) {
        msg_fam.insert(0, "user-msg".into());
    }
    fonts.families.insert(egui::FontFamily::Name("msg".into()), msg_fam);
    // headings follow the app font; only people's names use the "Names" font
    if f_ui.is_some() && fonts.font_data.contains_key("user-ui") {
        bold_fam.insert(0, "user-ui".into());
        // the same font's bold file, if it has one (else headings and *bold* came out regular)
        if custom(&mut fonts, "user-ui-bold", &f_ui.as_deref().and_then(bold_sibling)) {
            bold_fam.insert(0, "user-ui-bold".into());
        }
    }
    let mut name_fam = bold_fam.clone();
    if custom(&mut fonts, "user-name", &f_name) {
        name_fam.insert(0, "user-name".into());
    }
    fonts.families.insert(egui::FontFamily::Name("bold".into()), bold_fam);
    fonts.families.insert(egui::FontFamily::Name("name".into()), name_fam);
    // Phosphor icons (MIT): regular + filled
    for (name, bytes) in [("ph", &include_bytes!("../assets/Phosphor.ttf")[..]), ("phf", &include_bytes!("../assets/Phosphor-Fill.ttf")[..])] {
        let mut fd = egui::FontData::from_static(bytes);
        fd.tweak.y_offset_factor = 0.0;
        fonts.font_data.insert(name.into(), Arc::new(fd));
        fonts.families.insert(egui::FontFamily::Name(name.into()), vec![name.into()]);
    }
    // icons also usable inline in normal text (as a last fallback)
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Name("bold".into()), egui::FontFamily::Name("name".into()), egui::FontFamily::Name("msg".into())] {
        if let Some(v) = fonts.families.get_mut(&fam) {
            v.push("ph".into());
        }
    }
    ctx.set_fonts(fonts);
}

/// "arial.ttf" → "arialbd.ttf", "Inter-Regular.ttf" → "Inter-Bold.ttf", …
fn bold_sibling(path: &str) -> Option<String> {
    let p = std::path::Path::new(path);
    let (stem, ext) = (p.file_stem()?.to_str()?, p.extension()?.to_str()?);
    let base = stem.trim_end_matches("Regular").trim_end_matches("regular").trim_end_matches(['-', '_', ' ']);
    ["bd", "b", "-SemiBold", "-Bold", "-bold", "_bold", " Bold", "Bold"]
        .iter()
        .map(|end| p.with_file_name(format!("{base}{end}.{ext}")))
        .find(|q| q.is_file())
        .map(|q| q.to_string_lossy().to_string())
}

/// Font for message text (can differ from the app font).
pub(crate) fn msgf(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("msg".into()))
}

/// Semibold font for names and headings.
pub(crate) fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

/// Font for people's names (Settings → Fonts → Names).
pub(crate) fn namef(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("name".into()))
}

/// Re-applied when the theme or accent changes.
fn apply_visuals(ctx: &egui::Context) {
    let mut v = if light() { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = BG();
    let lk = look();
    // menus and dialogs stay opaque (Glass panels are see-through, menus mustn't be)
    v.window_fill = style::popup_fill();
    v.window_stroke = Stroke::new(lk.outline.max(1.0), LINE());
    v.window_corner_radius = CornerRadius::same(lk.card.max(4) + 2);
    if lk.hard_shadow > 0.0 {
        v.window_shadow = egui::epaint::Shadow { offset: [lk.hard_shadow as i8 + 2, lk.hard_shadow as i8 + 2], blur: 0, spread: 0, color: LINE() };
        v.popup_shadow = egui::epaint::Shadow { offset: [lk.hard_shadow as i8, lk.hard_shadow as i8], blur: 0, spread: 0, color: LINE() };
    } else {
        v.window_shadow = egui::epaint::Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(if light() { 40 } else { 120 }) };
        v.popup_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if light() { 30 } else { 100 }) };
    }
    v.menu_corner_radius = CornerRadius::same(lk.card.min(14));
    if !style::shadows() {
        v.window_shadow = egui::epaint::Shadow::NONE;
        v.popup_shadow = egui::epaint::Shadow::NONE;
    }
    v.extreme_bg_color = CARD();
    v.faint_bg_color = CARD();
    v.code_bg_color = CARD();
    v.selection.bg_fill = ACCENT().gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.5, ACCENT());
    v.hyperlink_color = READ_BLUE();
    v.override_text_color = Some(TEXT());
    v.text_cursor.stroke = Stroke::new(2.0, ACCENT());
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, LINE());
    w.noninteractive.bg_fill = HEADER();
    for (st, fill) in [(&mut w.inactive, CARD()), (&mut w.hovered, SELECTED()), (&mut w.active, ACCENT().gamma_multiply(0.6)), (&mut w.open, SELECTED())] {
        st.corner_radius = CornerRadius::same(if style::style() == 0 { 10 } else { lk.pill.min(16) });
        st.bg_fill = fill;
        st.weak_bg_fill = fill;
        // a visible edge on every button / dropdown, so they read as clickable
        st.bg_stroke = Stroke::new(lk.outline.clamp(1.0, 2.0), LINE());
        st.fg_stroke = Stroke::new(1.5, TEXT());
        st.expansion = 0.0;
    }
    // buttons grow a hair on hover and squish while pressed
    w.active.expansion = -1.0;
    w.hovered.bg_stroke = if lk.outline > 0.0 { Stroke::new(lk.outline.min(2.0), ACCENT()) } else { Stroke::new(1.0, ACCENT().gamma_multiply(0.5)) };
    w.inactive.fg_stroke = Stroke::new(1.5, TEXT());
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.slider_rail_height = 6.0;
        s.spacing.menu_margin = Margin::same(6);
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.5));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.5));
        s.interaction.selectable_labels = true;
        // egui's own transitions (menus, scroll-to, collapsing) a little slower and softer
        s.animation_time = 0.16;
    });
}

fn list_title(ui: &mut egui::Ui, t: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        ui.label(RichText::new(t).font(bold(13.0)).color(MUTED()));
    });
    ui.add_space(2.0);
}

/// Put text on the system clipboard (outside of a frame's context).
fn ui_ctx_copy(text: &str) {
    if let Ok(mut c) = arboard::Clipboard::new() {
        let _ = c.set_text(text.to_string());
    }
}

/// Image decoding runs on three background threads (not one thread per picture), newest
/// requests first, so scrolling through a media-heavy chat doesn't swamp the CPU.
fn decode_pool(job: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    static Q: std::sync::OnceLock<(std::sync::Mutex<Vec<Job>>, std::sync::Condvar)> = std::sync::OnceLock::new();
    let q = Q.get_or_init(|| {
        for i in 0..3 {
            std::thread::Builder::new()
                .name(format!("decode{i}"))
                .spawn(|| {
                    let (m, cv) = loop {
                        if let Some(q) = Q.get() {
                            break q;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    };
                    loop {
                        let job = {
                            let mut g = m.lock().unwrap();
                            while g.is_empty() {
                                g = cv.wait(g).unwrap();
                            }
                            g.pop().unwrap()
                        };
                        job();
                    }
                })
                .ok();
        }
        (std::sync::Mutex::new(Vec::new()), std::sync::Condvar::new())
    });
    q.0.lock().unwrap().push(Box::new(job));
    q.1.notify_one();
}

static BG_TOASTS: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());

/// Show a toast from a background thread.
pub(crate) fn bg_toast(msg: &str) {
    BG_TOASTS.lock().push(msg.to_string());
}

/// A top/bottom bar: a normal panel, or (overlay) a floating bar on its own layer above the
/// content, so the content can scroll underneath it (liquid glass needs something to bend).
fn dock<R>(ui: &mut egui::Ui, top: bool, id: &str, overlay: bool, frame: egui::Frame, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if !overlay {
        let p = if top { egui::Panel::top(id.to_string()) } else { egui::Panel::bottom(id.to_string()) };
        return p.frame(frame).show(ui, add).inner;
    }
    let full = ui.available_rect_before_wrap();
    let h = dock_height(ui.ctx(), id);
    let rect = if top {
        egui::Rect::from_min_size(full.min, Vec2::new(full.width(), h.max(1.0)))
    } else {
        egui::Rect::from_min_max(egui::pos2(full.left(), full.bottom() - h), full.max)
    };
    let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique(("dock", id)));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.with_max_y(rect.top() + 2000.0)).layer_id(layer).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(full);
    let r = frame.show(&mut child, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    let used = r.response.rect.height();
    if (used - h).abs() > 0.5 {
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(("dock_h", id)), used));
        ui.ctx().request_repaint();
    }
    r.inner
}

fn dock_height(ctx: &egui::Context, id: &str) -> f32 {
    ctx.data(|d| d.get_temp::<f32>(egui::Id::unique(("dock_h", id)))).unwrap_or(if id == "composer" { 70.0 } else { 66.0 })
}
