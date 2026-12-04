# LiteWA

A lightweight native WhatsApp desktop client written in Rust. It has no Electron and no webview.

- **Protocol:** [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) 0.7 (a pure-Rust port of whatsmeow and Baileys), using the Signal protocol with end-to-end encryption.
- **UI:** egui with the `glow` (OpenGL) backend. It only redraws on input or when a new event arrives, so it uses 0% CPU while idle.
- **Storage:** two SQLite files under `%APPDATA%\LiteWA\` (`~/.local/share/LiteWA/` on Linux):
  - `session.db`: the protocol session (keys, devices). **Treat it like a password.**
  - `cache.db`: chats, messages and contacts, with FTS5 full-text search.
  - `media/`: downloaded media.
  - `litewa.log`: the log.

## New in 0.7

- **Messages**: clickable links with previews (also while typing), poll voting with live results, pinned messages (banner on top), view-once photos/videos, disappearing-message timers, photo albums (4+ photos become a grid), message info (who it was delivered to / read by, with times), swipe right on a touchpad (or Shift+wheel) to reply.
- **Media**: animated stickers and GIFs play inline, sticker pack import (folder / .zip / .wastickers), Favorites are back in the sticker tab, failed stickers can be retried, voice notes have 1× / 1.5× / 2× speed and a draggable waveform, Media / Links / Docs tabs in chat info.
- **Chats & groups**: create groups, edit name / description / photo, add / remove / promote members, admin-only settings, invite links, leave; block / unblock; export a chat to .txt; mark all as read; pop a chat out into a small always-on-top window.
- **App**: app lock with a PIN (off by default, optional auto-lock), privacy settings, change or remove your own profile photo, mic / speaker / camera selection, spell check (Turkish + English) with suggestions on right-click, Ctrl+Alt+W shows/hides LiteWA from anywhere, multiple accounts (each opens in its own window).
- **Pasting**: Ctrl+V pastes text, images (screenshots, copied pictures) and files copied in Explorer.
- **Scrolling**: smooth wheel scrolling, older messages load by themselves at the top without the view jumping.
- **Emoji sets**: Noto (default), 3D, Fluent flat, Twemoji, OpenMoji, or your own folder.
- **Styles**: Classic, Liquid Glass (GPU glass that bends what's behind it), Skeuo, Material You, Mocha, Apple, Luna, Paper and Terminal, each in dark and light (Settings → Appearance).
- **Organise**: chat folders, scheduled messages, reminders, quick replies (/shortcuts), compact mode, bubble colour per chat.
- **Wallpapers** for the app and per chat (blur, dim), **custom fonts** for app text / messages / names, **10 + 10 sounds** or your own files.
- **Fixes**: read receipts for every message, notifications skip your own / already-read messages, search runs in the background, only visible messages are laid out, copy images and select text.
- New logo (also the .exe icon).
- Your real name and About are used (LiteWA no longer overwrites your name with "LiteWA").

## New in 0.6

- **Redesign**: Phosphor icons, rounded chat cards, filter chips (All / Unread / Groups), doodle wallpaper, gradient bubbles with grouped corners and curved tails, floating composer, round mic/send button, new settings page.
- **One "Size" setting** (Ctrl + / − / 0) scales text and layout together; the separate text size is gone.
- **Send animations**, rebuilt: Paper plane, Glide, Morph, Spring, Slingshot, Soap bubble and Fade up. All start at the send button, none leave a trail, and Settings shows a live preview.
- **Reactions only on right-click**: one popup with quick reactions (plus "+" for any emoji) and the message actions.
- **3D emoji** (Microsoft Fluent, MIT) everywhere, including the chat list and headers. The old flat Twemoji set is still in Settings.
- **Groups**: sender profile pictures next to their messages, and "Bora is typing…" instead of just "typing…".
- **In-app video player** (H.264 + AAC MP4) for chat videos and Status, with play/pause, seeking and sound.
- **Status viewer**, rewritten: full-size photos, auto-playing videos, segmented rings, hold to pause, arrows, and it moves on to the next person.
- **Stickers tab** shows only the stickers *you* send, most recent first, plus a Create tile.
- **Sticker maker**, rebuilt: AI subject cut-out (U²-Net-p running locally on the CPU), a magic eraser that follows gradients and removes specks, a lasso, erase/restore brushes, a pen, draggable text and emoji, shapes and a white outline. It has undo/redo and is much faster.
- **Channels**: names are fetched one by one when WhatsApp rejects the bulk query. Channels whose names can't be fetched are hidden; if none can, the tab is hidden too.
- Profile pictures that failed while LiteWA was still connecting are requested again once it's online.

## Features (v1)

- Link by QR code or by **phone-number pair code**
- Chat list with pinned chats, muted chats, an archived folder, unread badges and typing indicators. The list is virtualized, so thousands of chats stay smooth.
- 1:1 and group text messages, with sender names in groups, edits, deletes, and sent/delivered/read ticks
- History sync from your phone on first link
- Images and stickers show their inline thumbnail right away. The full image downloads once you scroll to it, and clicking it opens the image in your system viewer.
- Video, voice notes, audio and documents download when you click them and open in your default player or app
- Send images and any other file with the 📎 button or by **dragging and dropping onto the window**
- Desktop notifications, which respect mute and are skipped when the chat is already open and focused
- System tray (Windows): the close button hides the app to the tray, and the tray icon gets a red dot when you have unread messages. Use the tray's right-click menu to quit.
- **Profile pictures** for chats and groups. They load lazily for rows on screen, are cached on disk for 3 days, and refresh when someone changes theirs.
- **Video calls (1:1).** The webcam is encoded to H.264 with OpenH264 (built from source, no DLLs needed). The call screen shows the other person full-size with your own picture in a corner, and you can turn the camera on or off mid-call or accept their "switch to video" request.
- **1:1 voice calls**, both incoming and outgoing. The pure-Rust MLOW codec means no libopus or CMake is needed. You get an accept/decline banner (it also pops the window out of the tray), mute, hang-up and a call timer, using your default microphone and speakers.
- **Messages like the phone app**: reply/quote (double-click or the ↩ button, then click a quote to jump to it), reactions (right-click a message; click a chip to toggle, hover it to see who reacted), edit your own messages for 15 minutes, delete for me or for everyone, forward to several chats, star (with a Starred messages list), @mentions with autocomplete in groups, per-chat drafts, an "N unread messages" divider, a jump-to-bottom button with a new-message count, and search inside a chat (Ctrl+F).
- **Chat list actions** (right-click a chat): pin, mute (8 h / 1 week / always), archive, and mark read/unread. They sync with your phone.
- **Presence**: online / last seen in the header, and the other side sees you typing.
- **Photo viewer**: zoom with the mouse wheel, drag to pan, ←/→ to browse, save, forward.
- **Paste and drop**: Ctrl+V an image or drag files in to get a preview with a caption before sending.
- **Look & feel**: dark/light theme, 6 accent colours, zoom (Ctrl +/−), and animations (sliding/fading panels, message entrance, hover effects, ripples, particle bursts on send, floating emoji on reactions, shimmer placeholders, typing dots), with Full / Reduced / Off levels.
- **Sounds**: message pop, ringtone, ringback (generated, no sound files).
- **Start with Windows**, minimized to the tray.
- **Keyboard shortcuts**: listed in Settings.
- **Navigation rail** like WhatsApp Desktop: Chats, Calls (call log with missed-call badge, call back), Status (view contacts' 24h statuses, post a text status), Channels, Communities, and Settings with your profile.
- **Emoji picker** with categories, search and recents, plus **colour emoji** (Twemoji) in messages. Emoji-only messages are shown big.
- **Stickers tab**: every sticker you've sent or received, plus your phone's recent stickers. Click one to send it; it reuses the CDN copy, so nothing is uploaded.
- **Voice messages**: record with the mic button, then send or cancel. They're encoded as Ogg/Opus with a pure-Rust codec, the same format the phone uses, and voice notes play back in-app with a progress bar.
- **Contact/group info panel**: large picture, about/description, media gallery, the member list with admin badges, and call buttons.
- **Expired media** (the `403` errors) is fixed: LiteWA asks the sender's phone to re-upload it, the same way WhatsApp's own "media retry" works.
- **Settings**: name and about, notifications on/off, message previews, close-to-tray, auto-download, media storage usage and cleanup, and log out.
- Search across chat names **and all message text**, with Turkish-aware matching (`cinar` finds `Çınar`, `nasil` finds `nasılsın`). Click a result to jump to that message.

Not yet: group calls (you get a notification to answer on your phone), the GIF tab (it needs a GIPHY API key), replying/quoting from the UI, a reactions UI, and posting photo statuses.

## Build (Windows)

You need Rust stable (1.94 or newer) and the MSVC Build Tools (the same setup as any other Rust project; the bundled SQLite gets compiled with it).

```powershell
cargo run --release          # build + run
```

The **first** build compiles every dependency (WhatsApp protocol, WebRTC, egui), so it takes a while; Cargo then caches them.
After that, changing LiteWA's own code only rebuilds LiteWA itself (`opt-level = 2`, incremental); dependencies stay cached at `opt-level = 3`.

For a smaller, fully optimized exe to share, use `cargo build --profile dist`, which is slow. Its output goes to `target\dist\litewa.exe`.

For calls and voice messages on Windows, make sure **Settings → Privacy & security → Microphone** (and **Camera** for video calls) allow desktop apps.

The release build is a GUI-subsystem exe, so no console window appears. Logs go to `%APPDATA%\LiteWA\litewa.log`.
Set `RUST_LOG=debug` to get more detail.


## Build (Linux)

```sh
sudo pacman -S gtk3 xdotool libayatana-appindicator alsa-lib v4l-utils clang   # Arch; on Debian/Ubuntu: libgtk-3-dev libxdo-dev libayatana-appindicator3-dev libasound2-dev
cargo build --release
```

On Linux the close button quits the app (there is no tray).

## Notes

- `whatsapp-rust`'s default `simd` feature needs nightly Rust, so it is turned off. Everything else uses the stock stack (Tokio WebSocket, ureq, SQLite, rustls/ring).
- `rusqlite` is pinned to `=0.39` because it has to link the same `libsqlite3-sys` as the session store.
- **This is an unofficial client.** Using it may violate WhatsApp's Terms of Service, and accounts *can* get banned. Normal personal use is low risk, but test with a secondary number first.

## Layout

```
src/main.rs     window setup, data dir, logging
src/backend.rs  whatsapp-rust client on its own tokio runtime; events → cache.db → UI
src/db.rs       cache schema, queries, FTS search (+ unit test)
src/ui.rs       egui UI (chat list, chat view, login, composer)
src/tray.rs     system tray + generated icon
src/audio.rs    mic/speaker for calls (cpal, resampling to 16 kHz)
src/player.rs   MP4 video player (mp4 demux, OpenH264, Symphonia AAC, cpal)
src/ui/widgets.rs  design system: icons, chips, switches, gradients, wallpaper
src/ui/video_ui.rs video overlay + controls
assets/         Phosphor icon fonts (MIT), Fluent 3D emoji pack (MIT), U²-Net-p model (Apache-2.0)
src/video.rs    webcam → H.264 and H.264 → frames for video calls
src/voice.rs    voice notes: record → Ogg/Opus, decode + playback
src/ui/         rail + panels, emoji/sticker picker, call screen
```
