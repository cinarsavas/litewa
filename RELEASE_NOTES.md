# LiteWA 0.10.1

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
