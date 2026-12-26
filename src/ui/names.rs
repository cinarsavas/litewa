//! Who is this? One place that turns any WhatsApp id (phone number, `@lid` id, our own) into
//! the name to show: your saved name, else their WhatsApp name, else the name they used in
//! their messages, else the number. Cached; dropped when contacts or the lid map change.

use super::*;

impl App {
    /// The name to show for `jid`. `None` only for an empty id.
    pub(super) fn who(&mut self, jid: &str) -> Option<String> {
        if jid.is_empty() {
            return None;
        }
        if let Some(n) = self.names.get(jid) {
            return Some(n.clone());
        }
        let n = self.resolve_name(jid);
        self.names.insert(jid.to_string(), n.clone());
        Some(n)
    }

    fn resolve_name(&self, jid: &str) -> String {
        let user = |j: &str| j.split('@').next().unwrap_or(j).split(':').next().unwrap_or("").to_string();
        let u = user(jid);
        // ourselves (by number or by lid)
        let me_pn = self.me.as_ref().map(|m| user(&m.0)).unwrap_or_default();
        let me_lid = db::kv_get(&self.db, "me_lid").map(|l| user(&l)).unwrap_or_default();
        if !u.is_empty() && (u == me_pn || u == me_lid) {
            return "You".into();
        }
        // the same person under their other id
        let mut ids = vec![jid.to_string()];
        if jid.ends_with("@lid") {
            if let Some(pn) = crate::db_extra::lid_to_pn(&self.db, jid) {
                ids.push(pn);
            }
        } else if jid.ends_with("@s.whatsapp.net") {
            if let Ok(lid) = self.db.query_row("SELECT lid FROM lid_map WHERE pn = ?1", rusqlite::params![jid], |r| r.get::<_, String>(0)) {
                ids.push(lid);
            }
        }
        // saved name first, then WhatsApp name
        for id in &ids {
            if let Ok(Some(n)) = self.db.query_row(
                "SELECT COALESCE(NULLIF(name,''), '~ ' || NULLIF(push_name,'')) FROM contacts WHERE jid = ?1",
                rusqlite::params![id],
                |r| r.get::<_, Option<String>>(0),
            ) {
                return n;
            }
        }
        // the name they had on a message they sent
        for id in &ids {
            if let Ok(n) = self.db.query_row(
                "SELECT sender_name FROM messages WHERE sender = ?1 AND sender_name IS NOT NULL AND sender_name != '' ORDER BY ts DESC LIMIT 1",
                rusqlite::params![id],
                |r| r.get::<_, String>(0),
            ) {
                return format!("~ {n}");
            }
        }
        // a phone number at least
        if let Some(pn) = ids.iter().find(|i| i.ends_with("@s.whatsapp.net")) {
            return format!("+{}", user(pn));
        }
        "Unknown".into()
    }

    /// Replace `@123456789…` mentions (numbers or lid ids) with `@Name`.
    pub(super) fn with_mentions(&mut self, text: &str) -> String {
        if !text.contains('@') {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(i) = rest.find('@') {
            out.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.len() >= 8 {
                let mut name = None;
                for j in [format!("{digits}@lid"), format!("{digits}@s.whatsapp.net")] {
                    let n = self.who(&j).unwrap_or_default();
                    if n != "Unknown" && !n.starts_with('+') {
                        name = Some(n);
                        break;
                    }
                }
                match name {
                    Some(n) => {
                        out.push('@');
                        out.push_str(&n.trim_start_matches("~ ").replace(' ', "\u{a0}"));
                    }
                    None => {
                        out.push('@');
                        out.push_str(&digits);
                    }
                }
                rest = &after[digits.len()..];
            } else {
                out.push('@');
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }

    /// Group sender name for a message: the stored one unless it's a bare number / id.
    pub(super) fn sender_label(&mut self, m: &MsgRow) -> String {
        let n = m.sender_name.trim();
        let raw = n.is_empty() || n.contains('@') || n.starts_with('+') || n.chars().all(|c| c.is_ascii_digit());
        if raw && !m.sender.is_empty() {
            let w = self.who(&m.sender).unwrap_or_default();
            if w != "Unknown" {
                return w;
            }
        }
        m.sender_name.clone()
    }

    /// The person's phone-number chat id when we know it (lid ids don't make good chats).
    pub(super) fn person_jid(&self, jid: &str) -> String {
        let bare = jid.split('@').next().unwrap_or("").split(':').next().unwrap_or("");
        let server = jid.split('@').nth(1).unwrap_or("s.whatsapp.net");
        let j = format!("{bare}@{server}");
        if server == "lid" {
            if let Some(pn) = crate::db_extra::lid_to_pn(&self.db, &j) {
                return pn;
            }
        }
        j
    }

    /// Sender name / avatar clicked: open (or start) the chat with them.
    pub(super) fn open_person(&mut self, jid: &str) {
        if jid.is_empty() {
            return;
        }
        let j = self.person_jid(jid);
        if self.me.as_ref().is_some_and(|m| m.0 == j) {
            return;
        }
        self.open_chat(&j, None);
    }

    /// Chat list second line: (ticks to show for your own last message, text).
    pub(super) fn chat_preview(&mut self, c: &db::ChatRow) -> (Option<i64>, String) {
        let Some((mine, status, kind, text, sender)) = c.last.clone() else {
            return (None, self.with_mentions(&c.last_preview));
        };
        if kind == "system" {
            return (None, text);
        }
        if kind == "deleted" {
            let t = if mine { "🚫 You deleted this message" } else { "🚫 This message was deleted" };
            return (None, t.into());
        }
        let body = self.msg_summary(&kind, &text);
        if mine {
            return (Some(status), body);
        }
        if c.is_group && !sender.is_empty() {
            let who = self.who(&sender).unwrap_or_default();
            let who = who.trim_start_matches("~ ");
            let short = if who.starts_with('+') { who } else { who.split_whitespace().next().unwrap_or(who) };
            if !short.is_empty() && short != "Unknown" {
                return (None, format!("{short}: {body}"));
            }
        }
        (None, body)
    }

    /// One friendly line for a message: "📷 Photo", "🎥 View once video", the text…
    pub(super) fn msg_summary(&mut self, kind: &str, text: &str) -> String {
        let first = self.with_mentions(text.lines().next().unwrap_or(""));
        match kind {
            "vo_image" => "📷 View once photo".to_string(),
            "vo_video" => "🎥 View once video".to_string(),
            "image" => if first.is_empty() { "📷 Photo".into() } else { format!("📷 {first}") },
            "video" => if first.is_empty() { "🎥 Video".into() } else { format!("🎥 {first}") },
            "gif" => "🎞 GIF".into(),
            "sticker" => "Sticker".into(),
            "voice" => "🎤 Voice message".into(),
            "audio" => "🎵 Audio".into(),
            "document" => if first.is_empty() { "📄 Document".into() } else { format!("📄 {first}") },
            "poll" => format!("📊 {first}"),
            "deleted" => "🚫 This message was deleted".into(),
            _ => first,
        }
    }

    /// Show someone's (or a group's) profile picture big: the small one at once, the full one
    /// as soon as it arrives.
    pub(super) fn view_avatar(&mut self, ctx: &egui::Context, jid: &str) {
        let Some(path) = self.avatars.get(jid).cloned().flatten() else {
            self.toast("No profile photo".into());
            return;
        };
        let chat = self.open.clone().unwrap_or_default();
        self.viewer = Some(msgops::Viewer { chat, items: vec![(format!("avatar:{jid}"), Some(path))], idx: 0, zoom: 1.0, pan: Vec2::ZERO, from: ctx.pointer_latest_pos().map(|p| egui::Rect::from_center_size(p, Vec2::splat(90.0))), grow: Spring::new(0.0), at: 0.0, closing: false, rot: 0 });
        let _ = self.cmd.send(Cmd::FullAvatar(jid.to_string()));
    }

    /// The full-size picture arrived: swap it in if that picture is still being looked at.
    pub(super) fn full_avatar_ready(&mut self, jid: &str, path: Option<String>) {
        let key = format!("avatar:{jid}");
        if let (Some(v), Some(p)) = (self.viewer.as_mut(), path)
            && v.items.len() == 1
            && v.items[0].0 == key
        {
            v.items[0] = (format!("{key}:full"), Some(p));
        }
    }

    /// Should photos in this chat download by themselves?
    pub(super) fn auto_dl_for(&self, chat: &str) -> bool {
        match self.auto_dl {
            0 => false,
            1 => true,
            _ => !chat.ends_with("@g.us") && !chat.ends_with("@newsletter"),
        }
    }

    pub(super) fn media_size(&mut self, id: &str) -> Option<u64> {
        if let Some(s) = self.media_sizes.get(id) {
            return *s;
        }
        let s = self
            .db
            .query_row("SELECT media FROM messages WHERE id = ?1 AND media IS NOT NULL", rusqlite::params![id], |r| r.get::<_, Vec<u8>>(0))
            .ok()
            .and_then(|b| crate::backend::media_size(&b));
        self.media_sizes.insert(id.to_string(), s);
        s
    }
}
