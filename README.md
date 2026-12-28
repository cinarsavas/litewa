<p align="center">
  <img src="docs/logo.png" width="96" alt="LiteWA logo">
</p>

<h1 align="center">LiteWA</h1>

<p align="center">
  A small, native <b>WhatsApp client for Windows</b>, written in Rust.<br>
  No Electron, no web view, no browser tab: one <code>.exe</code> that draws its own UI on the GPU and sits idle at 0% CPU.
</p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/cinarsavas/litewa?label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license">
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11-informational" alt="Windows 10/11">
  <img src="https://img.shields.io/badge/made%20with-Rust-orange" alt="Made with Rust">
  <img src="https://img.shields.io/badge/vibecoded-100%25-ff69b4" alt="Vibecoded">
</p>

<p align="center">
  <img src="docs/screenshots/hero.png" alt="LiteWA with the Liquid Glass style" width="820">
</p>

> **Vibecoded.** LiteWA was built by vibecoding: the code was written by AI (Claude) while I directed it, tested every build and use it as my everyday WhatsApp. It works well for me, but expect rough edges, and please [open an issue](../../issues/new) when something breaks.

> **Unofficial.** LiteWA isn't made, approved or supported by WhatsApp or Meta. It links to your account as a *linked device* (like WhatsApp Web) through the open-source [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) library. Unofficial clients are against WhatsApp's terms, and accounts using them can be restricted. **Use it at your own risk**, preferably not on an account you can't afford to lose.

**[Download](../../releases/latest)** · [What it does](#what-it-does) · [Styles](#styles) · [Install](#install) · [Shortcuts](#keyboard-shortcuts) · [Your data](#your-data) · [FAQ](#faq)

## It moves

Everything runs on springs, in step with your monitor at 60, 144, 180 or 240 Hz.

<p align="center">
  <img src="docs/screenshots/send.gif" width="760" alt="A typed message lifts out of the message box and becomes a bubble">
</p>

| | | |
|:-:|:-:|:-:|
| <img src="docs/screenshots/photo.gif" alt="A photo shrinks from the editor into its bubble in the chat"><br>Photos fly into the chat | <img src="docs/screenshots/menu.gif" alt="The attach menu pours out of its button and flows back"><br>Menus pour out of what you click | <img src="docs/screenshots/moving-sticker.gif" alt="A cat sticker wobbles while its text swings"><br>Your stickers can move too |

There are eight sending animations to pick from. If your PC is slow, you can turn each effect down or off.

## Why LiteWA

- **Native and light.** A Rust app drawn with [egui](https://github.com/emilk/egui) on the GPU. It only redraws when something changes, so an idle window costs nothing.
- **No install, no browser.** One `.exe`. Your phone stays the main device; LiteWA is a linked device, like WhatsApp Web.
- **End-to-end encrypted.** Messages are encrypted with the Signal protocol, as in the official apps. Everything is stored on your PC.
- **Yours to style.** Nine complete styles, each in dark and light, plus wallpapers, accent colours, fonts, emoji sets and sounds.

## What it does

### Photos, edited before they go

<p align="center">
  <img src="docs/screenshots/editor.png" width="820" alt="The photo editor with text and a neon circle drawn on a photo">
</p>

Pick, paste or drop photos and they fill the chat, with the message box as their caption.

- **Crop, rotate, straighten, mirror.** Free or in fixed shapes like 1:1 and 16:9.
- **Draw** with a pen, highlighter or neon, and add arrows and shapes.
- **Blur or pixelate** faces, numbers and anything else that's private.
- **Text** in nine fonts, **emoji** (your own images too), **stickers** and **filters**.
- **iPhone photos (HEIC)** and AVIF work like any other.
- Send several at once, in HD or standard quality, or as view once. Everything can be undone.

### Stickers, made by you

<p align="center">
  <img src="docs/screenshots/sticker-maker.png" width="760" alt="The sticker maker with a cut-out cat that wobbles">
</p>

- **From photos, GIFs and videos.** The subject is cut out for you, in videos too, on your own PC. A magic eraser, a lasso and brushes do the fine work.
- **Text, emoji, drawings and shapes**, coloured outlines, shadows, filters, and round, heart or star stickers.
- **Moving stickers.** Trim a video, change its speed or loop it back and forth, or make a still picture shake, bounce or spin. Up to 30 seconds; WhatsApp recommends 10, and longer ones get softer to fit its 500 KB.
- **Stickers with sound.** Record your voice or use any sound, and tap a sticker in a chat to hear it. WhatsApp is still rolling this out, so people on older versions may not see these.

### Chats and calls

| | |
|---|---|
| **Messages** | Text, photos, videos, documents, GIFs, polls, events, contacts, link previews, replies, reactions, edits, deletes, view once, disappearing, pinned and starred messages, photo albums |
| **Video formats** | H.264, HEVC, AV1, VP9, VP8, MPEG and WMV, in MP4, MKV, WebM, AVI, MOV and more, with the codecs Windows has. Videos phones can't play are converted when you send them |
| **Voice messages** | Their real sound wave, 1×, 1.5× and 2× speed, and jumping to any spot. LiteWA can turn them into text on your PC |
| **Calls** | Voice and video, one to one and in groups, with screen sharing, echo cancellation and noise removal. Group calls are new and lightly tested |
| **Read receipts that work** | Chats you read on your phone are read here too. In groups, ticks go blue once everyone has read a message, and **Message info** shows who and when |
| **Groups** | Create and manage them: members, admins, invite links. Mute, archive, pin, block, or export a chat to .txt |
| **Emoji & stickers** | Emoji you really use come first, with skin tones and search. Sticker favourites, recents and packs. Use your own emoji images, or **turn a colour emoji font into your emoji** (like Apple Color Emoji) |

### Everyday help

| | |
|---|---|
| **Organise** | Chat folders, scheduled messages, reminders, quick replies (`/shortcut` + Tab), compact mode, a bubble colour per chat, and a small always-on-top window for one chat |
| **Find and write** | Full-text search, Turkish and English spell check, paste and drag & drop for pictures and files, a photo viewer with zoom, rotate and save |
| **Claude, if you want it** | Chat summaries and translation with your own Anthropic API key. Off by default |
| **Look and sound** | Accent colours, wallpapers for the app and per chat, separate fonts for app, messages and names, 10 message sounds and 10 ringtones, or your own files |
| **Privacy** | Choose when you appear online, change WhatsApp's privacy settings, lock LiteWA with a PIN, use several accounts |

<p align="center">
  <img src="docs/screenshots/picker.png" width="52%" alt="Emoji and sticker picker">
  <img src="docs/screenshots/settings.png" width="23%" alt="Settings">
</p>

## Styles

Pick one in **Settings → Look**. Every style comes in dark and light.

| | | |
|:-:|:-:|:-:|
| <img src="docs/screenshots/glass-light.png" alt="Liquid Glass"><br>**Liquid Glass**: GPU glass that bends what's behind it | <img src="docs/screenshots/skeuo.png" alt="Skeuo"><br>**Skeuo**: glossy iOS 6 | <img src="docs/screenshots/luna.png" alt="Luna"><br>**Luna**: Windows XP |
| <img src="docs/screenshots/mocha.png" alt="Mocha"><br>**Mocha**: soft pastels (Catppuccin) | <img src="docs/screenshots/paper.png" alt="Paper"><br>**Paper**: calm serif | <img src="docs/screenshots/terminal.png" alt="Terminal"><br>**Terminal**: phosphor monospace |
| <img src="docs/screenshots/apple.png" alt="Apple"><br>**Apple**: Messages-style | <img src="docs/screenshots/material.png" alt="Material You"><br>**Material You** | <img src="docs/screenshots/classic.png" alt="Classic"><br>**Classic**: WhatsApp's own look |

<sub>Screenshots use made-up chats.</sub>

## Install

1. Download **`LiteWA.exe`** from the [latest release](../../releases/latest).
2. Run it. There's no installer; put it anywhere you like.
3. Link it like WhatsApp Web: on your phone, open **WhatsApp → Settings → Linked devices → Link a device** and scan the QR code. You can also link with your phone number instead.

Windows SmartScreen may warn about a new, unsigned app: click **More info → Run anyway**.

**Requirements:** Windows 10 or 11, 64-bit, with any GPU or integrated graphics from the last decade.

## Keyboard shortcuts

| | |
|---|---|
| Search chats | <kbd>Ctrl</kbd>+<kbd>K</kbd> |
| Search in this chat | <kbd>Ctrl</kbd>+<kbd>F</kbd> |
| Emoji & stickers | <kbd>Ctrl</kbd>+<kbd>E</kbd> |
| Previous / next chat | <kbd>Alt</kbd>+<kbd>↑</kbd> / <kbd>↓</kbd> |
| Switch tabs | <kbd>Ctrl</kbd>+<kbd>1</kbd>…<kbd>5</kbd> |
| Settings | <kbd>Ctrl</kbd>+<kbd>,</kbd> |
| Bigger / smaller / reset size | <kbd>Ctrl</kbd>+<kbd>+</kbd> / <kbd>−</kbd> / <kbd>0</kbd> |
| Show / hide LiteWA from anywhere | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>W</kbd> |
| Reply | double-click a message, or swipe right on a touchpad |

In the photo editor and sticker maker:

| | |
|---|---|
| Undo / redo | <kbd>Ctrl</kbd>+<kbd>Z</kbd> / <kbd>Ctrl</kbd>+<kbd>Y</kbd> |
| Copy / delete the selected item | <kbd>Ctrl</kbd>+<kbd>D</kbd> / <kbd>Del</kbd> |
| Nudge it | arrow keys, with <kbd>Shift</kbd> for bigger steps |
| Bigger, smaller / turn | mouse wheel / <kbd>Shift</kbd> + wheel |
| Bring forward / send back | <kbd>Ctrl</kbd>+<kbd>↑</kbd> / <kbd>↓</kbd> |

Right-click a message to react, reply, forward, copy, pin, star, see its info or set a reminder. Right-click the send button to schedule a message.

## Your data

Everything stays on your PC, in `%APPDATA%\LiteWA`:

- `session-*.db`: your link to WhatsApp (encryption keys). **Treat it like a password**: anyone with it can read your messages.
- `cache.db`: chats, messages and contacts, with full-text search.
- `litewa.log`: the log, useful when reporting a bug.

Downloaded photos, videos and files go to your temp folder, not your documents. Use **Save as…** to keep one. To unlink, remove LiteWA under **Linked devices** on your phone and delete the folder.

LiteWA has no telemetry, account or server of its own. It talks to WhatsApp and to the websites you send links to, which it opens to build link previews (you can turn that off). Two features go further, and only when you use them: turning voice messages into text downloads a speech recognizer once from GitHub and Hugging Face (it then runs on your PC), and Claude, which is off by default, gets the messages you ask it to summarize or translate. Your Anthropic API key is stored encrypted for your Windows account.

## FAQ

**Can my account get banned?** It's possible. LiteWA behaves like a normal linked device, but WhatsApp doesn't allow unofficial clients, so there's always some risk. See the note at the top.

**Old favourite stickers don't show up.** Press the circular-arrow button in the sticker tab (**Get favourites from my phone**). Stickers you star from now on sync either way.

**It's slow on my PC.** Open **Settings → Speed**: turn off *Real glass*, set animations to *Reduced* or *Off*, and turn off animated stickers.

**My friend doesn't see my sticker with sound.** WhatsApp introduced these in late 2026 and is still handing them out. Ask them to update WhatsApp, or send the sticker without the sound.

**The other side of a call is silent.** Update to 0.10.1 or newer: older versions dropped the voice on weak connections and with a camera on.

**A video says a codec is missing.** LiteWA uses the codecs Windows has. HEVC, AV1 and VP9 are extensions in the Microsoft Store that many PCs already have. Until then the video opens in your own player.

**The notification sound didn't play.** Check **Settings → Sounds**. If it still happens, `litewa.log` has a line starting with `sound:` saying why.

**Can I use two WhatsApp accounts?** Yes: **Settings → Accounts**. Each account opens in its own window.

## Build from source

```powershell
# Windows, Rust stable with the MSVC toolchain
git clone https://github.com/cinarsavas/litewa
cd litewa
cargo run --release              # build and run
cargo build --profile dist       # the slower, fully optimised build used for releases
```

`vendor/` holds lightly patched copies of `whatsapp-rust`, `wacore` and `waproto` (favourite-sticker sync, call voice, stickers with sound); Cargo picks them up automatically. Releases are built on Windows with the C runtime linked in (`RUSTFLAGS="-C target-feature=+crt-static"`), so the `.exe` needs no extra DLLs. `publish.ps1` creates a GitHub release with the `.exe` attached.

## Credits and license

LiteWA is released under the **MIT license** (see [LICENSE](LICENSE)).

It's built on [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) (MIT), [egui / eframe](https://github.com/emilk/egui), [SQLite](https://sqlite.org) via rusqlite, [rust-glass](https://github.com/MasterKPG/rust-glass) (MIT, the Liquid Glass material, springs and liquid shapes), [nnnoiseless](https://github.com/jneem/nnnoiseless) (BSD, call noise suppression), [sonora](https://github.com/dignifiedquire/sonora) (BSD, WebRTC's echo cancellation), [windows-capture](https://github.com/NiiightmareXD/windows-capture) (screen sharing), [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (MIT, voice messages to text), [spellbook](https://github.com/helix-editor/spellbook) with Hunspell dictionaries, [symphonia](https://github.com/pdeljanov/Symphonia) for audio, [rustybuzz](https://github.com/harfbuzz/rustybuzz) and [Phosphor icons](https://phosphoricons.com). Emoji images come from Noto Emoji, Microsoft Fluent Emoji, Twemoji and OpenMoji, under their own licenses.

WhatsApp is a trademark of Meta Platforms, Inc. LiteWA is an independent project and isn't affiliated with WhatsApp or Meta.
