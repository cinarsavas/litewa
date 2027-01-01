# LiteWA 0.12.1

- **Chats stay where they open.** Going back to a chat could send it racing up through its whole history by itself, sometimes to the very first message, sometimes back down again, loading everything on the way. Now only you move the list.

New in 0.12.0:

- **Plays nearly every video:** HEVC (H.265), AV1, VP9, VP8, MPEG and WMV, in MKV, WebM, AVI, MOV, TS and more, right in LiteWA. It uses the codecs Windows has, so the download stays the same size. If Windows is missing one, LiteWA names it and opens the video in your own player.
- **Videos you send play on every phone.** What WhatsApp can't play is turned into H.264 and AAC first; MP4s that are fine already are sent untouched. If a video can't be converted it goes as a file.
- **The sound of TikTok videos is right.** Many of them use a high-efficiency kind of AAC that LiteWA played at double speed, also on stickers. Picture and sound also start exactly together now.
- **Sounds on stickers are in full quality:** stereo at 48 kHz instead of phone-call quality.
- **More sounds:** WMA, AMR, AIFF, Apple Lossless and the sound of any video, for stickers and your own ringtones. WAV and FLAC are sent as AAC, so they play in the chat.
- **iPhone photos (HEIC) and AVIF** can be edited, sent and made into stickers.
- Moving stickers can be made from all these videos too.

New in 0.11.1:

- **Bold, italic, strikethrough and code work across several words**, the way WhatsApp does it: `*two words*`, `_so is this_`, nested ones, and code blocks. Signs in web addresses and in things like `2*3*4` are left alone.
- **Windows are no longer covered by the chat's own bars.** In a short window the top and bottom bars were drawn over the edges of the sticker maker, polls, forwarding and others.

New in 0.11.0:

- **Photos go through the message box, like on WhatsApp Web.** Pick, paste or drop them and they fill the chat, with your message box as the caption, small pictures to switch between and reorder, HD and view once. Photos and videos can answer a message now.
- **Edit photos before sending:** crop, rotate, straighten and mirror; pens, highlighter and neon; blur or pixelate anything private; arrows and shapes; text in nine fonts; emoji and stickers; filters and light. With undo, and the arrow keys to nudge things.
- **A new sticker maker.** Start from a photo, GIF or video. The subject can be cut out by itself, in videos too. Text, emoji, drawings, shapes, coloured outlines, shadows, filters, heart and star shapes, pack name and emoji.
- **Stickers that move:** trim a video, change its speed or loop it back and forth, or give a still sticker (or just its text) a shake, bounce, spin and more. Up to 30 seconds; long ones are squeezed harder to fit WhatsApp's 500 KB.
- **Stickers with sound:** record your voice or use any sound or video, and tap a sticker in a chat to hear it. This is WhatsApp's own new format, which it is still rolling out, so people on older versions may not see these stickers.
- **Your own emoji work on photos and stickers**, with a switch in Settings.
- **New sending animations.** What you type lifts out of the message box and becomes the bubble, photos and stickers fly from where they are into the chat, and the other seven are rebuilt.
- The attach menu no longer covers its button.
- Camera photos (JPEG) are sent without hidden data such as where they were taken. Videos show a preview before they're downloaded.
- Fixed wrong icons on some buttons and hard-to-see switches in light themes.

New in 0.10.1:

- **You can hear the other side again.** On a weak connection WhatsApp phones switch to a low-bandwidth voice mode, and with a camera on they send their voice inside the video. LiteWA dropped both, so the call was connected but silent. Phones that send plain Opus are heard now too.
- **The call bar grows into the camera view** and shrinks back into it, drops in when a call starts, and slips away when it ends.
- Video calls need less work: pictures are only copied when there's a new one.

New in 0.10.0:

- **Read on your phone means read here.** Chats you read on your phone stayed unread in LiteWA, and in groups you were counted as a reader of your own messages. Fixed, and the old wrong state is repaired once after updating. Your own messages also get the ticks they were missing.
- **Chats open where they should:** at the first unread message or the newest one. They could land days away. Loading older messages or pictures no longer moves what you're reading.
- **Every animation is new.** They run in step with your monitor, at 60, 144, 180 or 240 Hz. Menus pour out of the spot you click and flow back into it, selections travel like drops, photos grow out of the chat, new messages spring in, and lists give at their ends.
- **More of rust-glass:** its springs, liquid shapes that melt together, and clear drops for selections and switches.
- **Voice messages show their real sound**, and so does the bar while you record.
- Several stalls are gone (opening Settings, photos and long chats).

New in 0.9.0:

- **Group calls**, voice and video, with a tile for everyone in the call. LiteWA asks before it rings a whole group. New and lightly tested: tell us what breaks.
- **Screen sharing:** share your screen or one window during a call. Windows draws a border around what's being shared.
- **Echo cancellation:** calls work on speakers without the other side hearing themselves (WebRTC's echo canceller).
- **Voice messages to text**, on your PC. A one-time 200 MB download when you first use it; your voice messages aren't sent anywhere.
- **Summaries and translation with Claude** (off by default, needs an Anthropic API key): summarize a chat from its header, translate a message from its right-click menu. Those messages are sent to Anthropic, and only when you press the button.
- Calls can be put aside to go back to your chats, and the call buttons are easier to hit.

New since 0.7.7 as well:

- **New Liquid Glass**, using the glass material of [rust-glass](https://github.com/MasterKPG/rust-glass): it bends, blurs and tints what's behind it. Menus, dialogs, cards and the info panel are real glass now too, and glass lights up where you press it.
- **Clearer calls.** Background noise is removed from your microphone (Settings has a switch), quiet voices are brought up, lost and late packets are covered up instead of leaving holes, and there is less delay.
- **Sharper video calls:** up to 720p at 20 fps (was 360p at 15), stepping down by itself when the connection can't take it.
- **Smoother motion:** scrolling, selections and tabs move on springs, at any refresh rate.
- **Emoji picker:** "Frequently used" keeps its order while the picker is open, so you can click the same emoji again. Emoji go in where your cursor is.
- **Copying a message gives exactly its text.** The blank space around the time is no longer selected, and emoji are copied too.
- **Emoji in the message box** no longer overlap.
- **The info panel no longer squashes the chat** in narrow windows; it slides over it instead.
- **Menus are only as wide as their text.**
- *Bold* text and headings are really bold in Skeuo, Luna and Terminal.

*LiteWA is vibecoded: built with AI help. Not affiliated with WhatsApp or Meta.*
