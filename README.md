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

## Why LiteWA

- **Native and light.** A Rust app drawn with [egui](https://github.com/emilk/egui) on the GPU. It only redraws when something changes, so an idle window costs nothing.
- **No install, no browser.** One `.exe`. Your phone stays the main device; LiteWA is a linked device, like WhatsApp Web.
- **End-to-end encrypted.** Messages are encrypted with the Signal protocol, as in the official apps. Everything is stored on your PC.
- **Yours to style.** Nine complete styles, each in dark and light, plus wallpapers, accent colours, fonts, emoji sets and sounds.
- **Smooth.** Spring animations in step with your monitor's refresh rate, and real liquid glass, with a switch for each effect if your PC is slow.

## Features

| | |
|---|---|
| **Messages** | Text, photos (crop, draw, write, blur and filter them before sending), videos, voice notes (real sound wave, 1×/1.5×/2×, seekable), documents, stickers and GIFs (animated), polls, link previews, replies, reactions, edits, deletes, view-once, disappearing messages, pinned messages, starred messages, photo albums |
| **Read receipts that work** | Ticks go blue in groups only once everyone has read it. **Message info** shows who it was delivered to and read by, with times |
| **Chats & groups** | Create and manage groups (members, admins, invite links), mute, archive, pin, block, export to .txt, pop a chat out into a small always-on-top window |
| **Emoji & stickers** | A picker with frequently used emoji (from what you really send), skin tones and search, plus sticker favourites, recents and packs. Import sticker packs, use your own emoji images (on photos too), or **turn a colour emoji font into your emoji** (e.g. Apple Color Emoji) |
| **Sticker maker** | From photos, GIFs and videos: automatic cut-out, magic eraser, lasso, text in nine fonts, emoji, drawings, shapes, outlines, shadows and filters. Stickers can move, and carry your voice or any sound |
| **Organise** | Chat folders, scheduled messages, reminders, quick replies (`/shortcut` + Tab), compact mode, a bubble colour per chat |
| **Look** | 9 styles (below), accent colours with a colour picker, wallpapers for the app and per chat (fit, blur, dim), separate fonts for app text, messages and names |
| **Sounds** | 10 message sounds, 10 ringtones, or your own files (mp3, wav, ogg, flac, m4a) |
| **Everyday stuff** | Paste images and files with <kbd>Ctrl</kbd>+<kbd>V</kbd>, drag & drop, Turkish + English spell check, a photo viewer with zoom/rotate/save, full-text search, notifications that skip messages you've already read on your phone |
| **Calls** | Voice and video, 1:1 and in groups, screen sharing, echo cancellation and noise removal |
| **Text helpers** | Voice messages to text on your PC; optional chat summaries and translation with Claude (your own API key) |
| **Privacy** | Choose when you appear online (window focused / app open / never), WhatsApp's privacy settings, an optional PIN lock, multiple accounts |

<p align="center">
  <img src="docs/screenshots/picker.png" width="49%" alt="Emoji and sticker picker">
  <img src="docs/screenshots/settings.png" width="34%" alt="Settings">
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

`vendor/` holds lightly patched copies of `whatsapp-rust`, `wacore` and `waproto` (favourite-sticker sync, call voice, stickers with sound); Cargo picks them up automatically. Releases are cross-compiled from Linux with MinGW (`x86_64-pc-windows-gnu`); `build.rs` embeds the icon and links the C++ runtime statically, so the `.exe` needs no extra DLLs. `publish.ps1` creates a GitHub release with the `.exe` attached.

## Credits and license

LiteWA is released under the **MIT license** (see [LICENSE](LICENSE)).

It's built on [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) (MIT), [egui / eframe](https://github.com/emilk/egui), [SQLite](https://sqlite.org) via rusqlite, [rust-glass](https://github.com/MasterKPG/rust-glass) (MIT, the Liquid Glass material, springs and liquid shapes), [nnnoiseless](https://github.com/jneem/nnnoiseless) (BSD, call noise suppression), [sonora](https://github.com/dignifiedquire/sonora) (BSD, WebRTC's echo cancellation), [windows-capture](https://github.com/NiiightmareXD/windows-capture) (screen sharing), [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (MIT, voice messages to text), [spellbook](https://github.com/helix-editor/spellbook) with Hunspell dictionaries, [symphonia](https://github.com/pdeljanov/Symphonia) for audio, [rustybuzz](https://github.com/harfbuzz/rustybuzz) and [Phosphor icons](https://phosphoricons.com). Emoji images come from Noto Emoji, Microsoft Fluent Emoji, Twemoji and OpenMoji, under their own licenses.

WhatsApp is a trademark of Meta Platforms, Inc. LiteWA is an independent project and isn't affiliated with WhatsApp or Meta.
