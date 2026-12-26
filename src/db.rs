//! Local cache of chats/messages/contacts, separate from the protocol session store.
//! The backend writes, the UI reads (WAL mode, two connections).

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

pub const ST_PENDING: i64 = 0;
pub const ST_SENT: i64 = 1;
pub const ST_DELIVERED: i64 = 2;
pub const ST_READ: i64 = 3;
pub const ST_FAILED: i64 = -1;

const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
PRAGMA synchronous=NORMAL;
CREATE TABLE IF NOT EXISTS chats(
    jid TEXT PRIMARY KEY,
    raw_jid TEXT,
    name TEXT,
    is_group INTEGER NOT NULL DEFAULT 0,
    last_ts INTEGER NOT NULL DEFAULT 0,
    last_preview TEXT,
    unread INTEGER NOT NULL DEFAULT 0,
    muted_until INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS contacts(
    jid TEXT PRIMARY KEY,
    name TEXT,
    push_name TEXT
);
CREATE TABLE IF NOT EXISTS messages(
    chat TEXT NOT NULL,
    id TEXT NOT NULL,
    sender TEXT,
    sender_raw TEXT,
    sender_name TEXT,
    from_me INTEGER NOT NULL,
    ts INTEGER NOT NULL,
    kind TEXT NOT NULL,
    text TEXT,
    media BLOB,
    thumb BLOB,
    media_path TEXT,
    status INTEGER NOT NULL DEFAULT 1,
    ftext TEXT,
    PRIMARY KEY(chat, id)
);
CREATE TABLE IF NOT EXISTS avatars(
    jid TEXT PRIMARY KEY,
    pic_id TEXT,
    path TEXT,
    checked INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS messages_chat_ts ON messages(chat, ts);
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    ftext, content='messages', content_rowid='rowid', tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
  INSERT INTO messages_fts(rowid, ftext) VALUES (new.rowid, new.ftext);
END;
CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, ftext) VALUES('delete', old.rowid, old.ftext);
END;
CREATE TRIGGER IF NOT EXISTS messages_au AFTER UPDATE OF ftext ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, ftext) VALUES('delete', old.rowid, old.ftext);
  INSERT INTO messages_fts(rowid, ftext) VALUES (new.rowid, new.ftext);
END;
"#;

/// Search folding: lowercase + Turkish letters that aren't plain diacritics (ı, İ) mapped to ASCII,
/// so "cinar" finds "Çınar" and "nasil" finds "nasılsın".
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            'ı' | 'İ' | 'I' => vec!['i'],
            'ş' | 'Ş' => vec!['s'],
            'ğ' | 'Ğ' => vec!['g'],
            'ç' | 'Ç' => vec!['c'],
            'ö' | 'Ö' => vec!['o'],
            'ü' | 'Ü' => vec!['u'],
            c => c.to_lowercase().collect(),
        })
        .collect()
}

const SCHEMA_V2: &str = r#"
CREATE TABLE IF NOT EXISTS stickers(
    sha TEXT PRIMARY KEY,
    proto BLOB NOT NULL,
    path TEXT,
    last_used INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS calls(
    id TEXT PRIMARY KEY,
    chat TEXT NOT NULL,
    incoming INTEGER NOT NULL,
    video INTEGER NOT NULL,
    ts INTEGER NOT NULL,
    result TEXT NOT NULL,
    duration INTEGER NOT NULL DEFAULT 0,
    seen INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS statuses(
    id TEXT PRIMARY KEY,
    sender TEXT NOT NULL,
    ts INTEGER NOT NULL,
    kind TEXT NOT NULL,
    text TEXT,
    bg INTEGER,
    media BLOB,
    thumb BLOB,
    media_path TEXT,
    viewed INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v TEXT);
"#;

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch(SCHEMA)?;
    conn.execute_batch(SCHEMA_V2)?;
    conn.execute_batch(crate::db_extra::SCHEMA_V3)?;
    crate::db_extra::fix_group_ticks(&conn);
    // Columns added after v0.1 (ignore "duplicate column" on existing DBs).
    for sql in [
        "ALTER TABLE chats ADD COLUMN parent TEXT",
        "ALTER TABLE chats ADD COLUMN is_community INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE chats ADD COLUMN description TEXT",
        "ALTER TABLE messages ADD COLUMN quote_id TEXT",
        "ALTER TABLE messages ADD COLUMN quote_sender TEXT",
        "ALTER TABLE messages ADD COLUMN quote_text TEXT",
        "ALTER TABLE messages ADD COLUMN edited INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE messages ADD COLUMN starred INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE messages ADD COLUMN forwarded INTEGER NOT NULL DEFAULT 0",
        "CREATE TABLE IF NOT EXISTS reactions(chat TEXT NOT NULL, msg_id TEXT NOT NULL, sender TEXT NOT NULL, emoji TEXT NOT NULL, ts INTEGER NOT NULL, PRIMARY KEY(chat, msg_id, sender))",
        "ALTER TABLE stickers ADD COLUMN origin_chat TEXT",
        "ALTER TABLE stickers ADD COLUMN origin_id TEXT",
        "ALTER TABLE stickers ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE stickers ADD COLUMN broken INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE stickers ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE stickers ADD COLUMN my_last INTEGER NOT NULL DEFAULT 0",
    ] {
        let _ = conn.execute(sql, []);
    }
    // v0.6: the picker only shows stickers *you* sent. Back-fill from what we know: stickers whose
    // origin message is yours, plus ones with no origin (your WhatsApp "recent stickers" / made here).
    if kv_get(&conn, "stk_mine_v1").is_none() {
        let _ = conn.execute(
            "UPDATE stickers SET my_last = last_used WHERE my_last = 0 AND (origin_chat IS NULL OR EXISTS(
                SELECT 1 FROM messages m WHERE m.chat = stickers.origin_chat AND m.id = stickers.origin_id AND m.from_me = 1))",
            [],
        );
        let _ = kv_set(&conn, "stk_mine_v1", "1");
    }
    Ok(conn)
}

#[derive(Clone, Debug)]
pub struct ChatRow {
    pub jid: String,
    pub name: String,
    pub is_group: bool,
    pub last_ts: i64,
    pub last_preview: String,
    pub unread: i64,
    pub muted: bool,
    pub pinned: bool,
    pub archived: bool,
    pub parent: Option<String>,
    pub is_community: bool,
    /// the newest stored message: (from_me, status, kind, text, sender jid)
    pub last: Option<(bool, i64, String, String, String)>,
}

impl ChatRow {
    pub fn is_channel(&self) -> bool {
        self.jid.ends_with("@newsletter")
    }
    /// A channel whose real name we know (WhatsApp sometimes refuses to tell us).
    pub fn named_channel(&self) -> bool {
        self.is_channel() && !self.name.trim().is_empty() && !self.name.contains("@newsletter") && !self.name.chars().all(|c| c.is_ascii_digit())
    }
}

#[derive(Clone, Debug)]
pub struct MsgRow {
    pub rowid: i64,
    pub chat: String,
    pub id: String,
    pub sender_name: String,
    /// sender JID (groups)
    pub sender: String,
    pub from_me: bool,
    pub ts: i64,
    pub kind: String,
    pub text: String,
    pub thumb: Option<Vec<u8>>,
    pub media_path: Option<String>,
    pub has_media: bool,
    pub status: i64,
    pub quote_id: Option<String>,
    pub quote_sender: String,
    pub quote_text: String,
    pub edited: bool,
    pub starred: bool,
    pub forwarded: bool,
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub chat: String,
    pub chat_name: String,
    pub id: String,
    pub ts: i64,
    pub snippet: String,
}

/// SQL expression for a chat's display name.
/// Saved contacts show their name; people you haven't saved show "~ their WhatsApp name"
/// (like the phone app); otherwise the phone number.
const NAME_EXPR: &str = "COALESCE(NULLIF(c.name,''), NULLIF(ct.name,''), '~ ' || NULLIF(ct.push_name,''), \
     CASE WHEN c.jid LIKE '%@s.whatsapp.net' THEN '+' || substr(c.jid, 1, instr(c.jid,'@')-1) ELSE c.jid END)";

pub fn load_chats(conn: &Connection, now: i64) -> Result<Vec<ChatRow>> {
    let sql = format!(
        "SELECT c.jid, {NAME_EXPR}, c.is_group, c.last_ts, COALESCE(c.last_preview,''), c.unread,
                c.muted_until, c.pinned, c.archived, c.parent, c.is_community,
                lm.from_me, lm.status, lm.kind, lm.text, COALESCE(lm.sender,''), lm.ts
         FROM chats c LEFT JOIN contacts ct ON ct.jid = c.jid
         LEFT JOIN messages lm ON lm.rowid = (SELECT rowid FROM messages WHERE chat = c.jid AND kind != 'reaction' ORDER BY ts DESC, rowid DESC LIMIT 1)
         WHERE c.last_ts > 0 OR c.is_group = 1 OR c.jid LIKE '%@newsletter'
         ORDER BY c.pinned DESC, c.last_ts DESC"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st
        .query_map([], |r| {
            let muted_until: i64 = r.get(6)?;
            Ok(ChatRow {
                jid: r.get(0)?,
                name: r.get(1)?,
                is_group: r.get::<_, i64>(2)? != 0,
                last_ts: r.get(3)?,
                last_preview: r.get(4)?,
                unread: r.get(5)?,
                muted: muted_until == -1 || muted_until > now,
                pinned: r.get::<_, i64>(7)? != 0,
                archived: r.get::<_, i64>(8)? != 0,
                parent: r.get(9)?,
                is_community: r.get::<_, i64>(10)? != 0,
                last: match (r.get::<_, Option<i64>>(11)?, r.get::<_, Option<i64>>(16)?) {
                    (Some(fm), Some(ts)) if ts >= r.get::<_, i64>(3)? - 1 => Some((
                        fm != 0,
                        r.get::<_, Option<i64>>(12)?.unwrap_or(0),
                        r.get::<_, Option<String>>(13)?.unwrap_or_default(),
                        r.get::<_, Option<String>>(14)?.unwrap_or_default(),
                        r.get(15)?,
                    )),
                    _ => None,
                },
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn map_msg(r: &rusqlite::Row) -> rusqlite::Result<MsgRow> {
    Ok(MsgRow {
        rowid: r.get(0)?,
        chat: r.get(1)?,
        id: r.get(2)?,
        sender_name: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
        from_me: r.get::<_, i64>(4)? != 0,
        ts: r.get(5)?,
        kind: r.get(6)?,
        text: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
        thumb: r.get(8)?,
        // media lives in the temp folder now: a cleaned-up file just means 'download again'
        media_path: r.get::<_, Option<String>>(9)?.filter(|p| std::path::Path::new(p).exists()),
        has_media: r.get::<_, i64>(10)? != 0,
        status: r.get(11)?,
        quote_id: r.get(12)?,
        quote_sender: r.get::<_, Option<String>>(13)?.unwrap_or_default(),
        quote_text: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
        edited: r.get::<_, i64>(15)? != 0,
        starred: r.get::<_, i64>(16)? != 0,
        forwarded: r.get::<_, i64>(17)? != 0,
        sender: r.get(18)?,
    })
}

const MSG_COLS: &str = "m.rowid, m.chat, m.id,
    COALESCE(NULLIF(ct.name,''), '~ ' || NULLIF(ct.push_name,''), '~ ' || NULLIF(m.sender_name,''),
             CASE WHEN m.sender LIKE '%@s.whatsapp.net' THEN '+' || substr(m.sender,1,instr(m.sender,'@')-1) ELSE m.sender END),
    m.from_me, m.ts, m.kind, m.text, m.thumb, m.media_path, m.media IS NOT NULL, m.status,
    m.quote_id,
    CASE WHEN m.quote_id IS NULL THEN NULL ELSE COALESCE(NULLIF(m.quote_sender,''),
        (SELECT CASE WHEN q.from_me THEN 'me' ELSE q.sender END FROM messages q WHERE q.id = m.quote_id AND q.chat = m.chat LIMIT 1), '') END,
    m.quote_text, m.edited, m.starred, m.forwarded, COALESCE(m.sender, '')";

/// Newest `limit` messages strictly older than `before_ts` (or newest overall), returned oldest-first.
pub fn load_messages(conn: &Connection, chat: &str, before: Option<(i64, i64)>, limit: i64) -> Result<Vec<MsgRow>> {
    let (ts, rowid) = before.unwrap_or((i64::MAX, i64::MAX));
    let sql = format!(
        "SELECT {MSG_COLS} FROM messages m LEFT JOIN contacts ct ON ct.jid = m.sender
         WHERE m.chat = ?1 AND (m.ts < ?2 OR (m.ts = ?2 AND m.rowid < ?3))
         ORDER BY m.ts DESC, m.rowid DESC LIMIT ?4"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let mut rows = st
        .query_map(params![chat, ts, rowid, limit], map_msg)?
        .collect::<Result<Vec<_>, _>>()?;
    rows.reverse();
    Ok(rows)
}

/// Everything from `from_ts` to now (used when jumping to a search hit).
pub fn load_messages_since(conn: &Connection, chat: &str, from_ts: i64) -> Result<Vec<MsgRow>> {
    let sql = format!(
        "SELECT {MSG_COLS} FROM messages m LEFT JOIN contacts ct ON ct.jid = m.sender
         WHERE m.chat = ?1 AND m.ts >= ?2 ORDER BY m.ts ASC, m.rowid ASC LIMIT 5000"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map(params![chat, from_ts], map_msg)?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn get_message(conn: &Connection, chat: &str, id: &str) -> Result<Option<MsgRow>> {
    let sql = format!(
        "SELECT {MSG_COLS} FROM messages m LEFT JOIN contacts ct ON ct.jid = m.sender
         WHERE m.chat = ?1 AND m.id = ?2"
    );
    Ok(conn.query_row(&sql, params![chat, id], map_msg).optional()?)
}

pub fn search(conn: &Connection, query: &str, limit: i64) -> Result<Vec<SearchHit>> {
    // Build a safe FTS5 prefix query: every token quoted, last one as prefix.
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| format!("\"{}\"", fold(t).replace('"', "")))
        .filter(|t| t.len() > 2)
        .collect();
    if tokens.is_empty() {
        return Ok(vec![]);
    }
    let fts = format!("{}*", tokens.join(" "));
    let sql = format!(
        "SELECT m.chat, {NAME_EXPR}, m.id, m.ts, m.text
         FROM messages_fts f
         JOIN messages m ON m.rowid = f.rowid
         LEFT JOIN chats c ON c.jid = m.chat
         LEFT JOIN contacts ct ON ct.jid = m.chat
         WHERE messages_fts MATCH ?1
         ORDER BY m.ts DESC LIMIT ?2"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st
        .query_map(params![fts, limit], |r| {
            Ok(SearchHit {
                chat: r.get(0)?,
                chat_name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                id: r.get(2)?,
                ts: r.get(3)?,
                snippet: r.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

// ───────────── writes (backend) ─────────────

pub struct NewMsg<'a> {
    pub chat: &'a str,
    pub id: &'a str,
    pub sender: &'a str,
    pub sender_raw: &'a str,
    pub sender_name: &'a str,
    pub from_me: bool,
    pub ts: i64,
    pub kind: &'a str,
    pub text: &'a str,
    pub media: Option<&'a [u8]>,
    pub thumb: Option<&'a [u8]>,
    pub media_path: Option<&'a str>,
    pub status: i64,
}

pub fn insert_message(conn: &Connection, m: &NewMsg) -> Result<bool> {
    let n = conn.execute(
        "INSERT INTO messages(chat,id,sender,sender_raw,sender_name,from_me,ts,kind,text,media,thumb,media_path,status,ftext)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
         ON CONFLICT(chat,id) DO NOTHING",
        params![
            m.chat, m.id, m.sender, m.sender_raw, m.sender_name, m.from_me as i64, m.ts, m.kind, m.text,
            m.media, m.thumb, m.media_path, m.status, fold(m.text)
        ],
    )?;
    Ok(n > 0)
}

pub fn ensure_chat(conn: &Connection, jid: &str, raw_jid: &str, is_group: bool) -> Result<()> {
    conn.execute(
        "INSERT INTO chats(jid, raw_jid, is_group) VALUES(?1, ?2, ?3)
         ON CONFLICT(jid) DO UPDATE SET raw_jid = excluded.raw_jid",
        params![jid, raw_jid, is_group as i64],
    )?;
    Ok(())
}

pub fn touch_chat(conn: &Connection, jid: &str, ts: i64, preview: &str, add_unread: i64) -> Result<()> {
    conn.execute(
        "UPDATE chats SET
            last_preview = CASE WHEN ?2 >= last_ts THEN ?3 ELSE last_preview END,
            last_ts = MAX(last_ts, ?2),
            unread = unread + ?4
         WHERE jid = ?1",
        params![jid, ts, preview, add_unread],
    )?;
    Ok(())
}

pub fn set_chat_name(conn: &Connection, jid: &str, name: &str) -> Result<()> {
    conn.execute("UPDATE chats SET name = ?2 WHERE jid = ?1", params![jid, name])?;
    Ok(())
}

pub fn newsletter_jids(conn: &Connection) -> Result<Vec<String>> {
    let mut st = conn.prepare("SELECT jid FROM chats WHERE jid LIKE '%@newsletter'")?;
    let v = st.query_map([], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
    Ok(v)
}

pub fn set_unread(conn: &Connection, jid: &str, n: i64) -> Result<()> {
    conn.execute("UPDATE chats SET unread = ?2 WHERE jid = ?1", params![jid, n])?;
    Ok(())
}

pub fn set_flag(conn: &Connection, jid: &str, col: &str, v: i64) -> Result<()> {
    debug_assert!(matches!(col, "muted_until" | "pinned" | "archived"));
    conn.execute(&format!("UPDATE chats SET {col} = ?2 WHERE jid = ?1"), params![jid, v])?;
    Ok(())
}

pub fn upsert_contact_name(conn: &Connection, jid: &str, name: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO contacts(jid, name) VALUES(?1, ?2) ON CONFLICT(jid) DO UPDATE SET name = excluded.name",
        params![jid, name],
    )?;
    Ok(())
}

pub fn upsert_push_name(conn: &Connection, jid: &str, name: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO contacts(jid, push_name) VALUES(?1, ?2) ON CONFLICT(jid) DO UPDATE SET push_name = excluded.push_name",
        params![jid, name],
    )?;
    Ok(())
}

pub fn update_status(conn: &Connection, chat: &str, ids: &[String], status: i64) -> Result<()> {
    let mut st = conn.prepare_cached(
        "UPDATE messages SET status = MAX(status, ?3) WHERE chat = ?1 AND id = ?2 AND from_me = 1",
    )?;
    for id in ids {
        st.execute(params![chat, id, status])?;
    }
    Ok(())
}

pub fn replace_pending(conn: &Connection, chat: &str, tmp_id: &str, real_id: Option<&str>, status: i64) -> Result<()> {
    match real_id {
        Some(real) => {
            // If the server echoed our message back first, the real row already exists:
            // the UPDATE is then ignored and the placeholder deleted.
            conn.execute(
                "UPDATE OR IGNORE messages SET id = ?3, status = MAX(status, ?4) WHERE chat = ?1 AND id = ?2",
                params![chat, tmp_id, real, status],
            )?;
            conn.execute("DELETE FROM messages WHERE chat = ?1 AND id = ?2", params![chat, tmp_id])?
        }
        None => conn.execute(
            "UPDATE messages SET status = ?3 WHERE chat = ?1 AND id = ?2",
            params![chat, tmp_id, status],
        )?,
    };
    Ok(())
}

pub fn edit_text(conn: &Connection, chat: &str, id: &str, kind: Option<&str>, text: &str) -> Result<()> {
    conn.execute(
        "UPDATE messages SET text = ?3, kind = COALESCE(?4, kind), ftext = ?5 WHERE chat = ?1 AND id = ?2",
        params![chat, id, text, kind, fold(text)],
    )?;
    Ok(())
}

pub fn set_media_path(conn: &Connection, chat: &str, id: &str, path: &str) -> Result<()> {
    conn.execute(
        "UPDATE messages SET media_path = ?3 WHERE chat = ?1 AND id = ?2",
        params![chat, id, path],
    )?;
    Ok(())
}

pub fn get_media_blob(conn: &Connection, chat: &str, id: &str) -> Result<Option<(String, Vec<u8>)>> {
    Ok(conn
        .query_row(
            "SELECT kind, media FROM messages WHERE chat = ?1 AND id = ?2 AND media IS NOT NULL",
            params![chat, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// Unread incoming messages for read receipts: (id, sender_raw).
pub fn chat_info(conn: &Connection, jid: &str) -> Result<Option<(String, i64, bool)>> {
    // (raw_jid, muted_until, is_group)
    Ok(conn
        .query_row(
            "SELECT COALESCE(raw_jid, jid), muted_until, is_group FROM chats WHERE jid = ?1",
            params![jid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
        )
        .optional()?)
}

pub fn display_name(conn: &Connection, jid: &str) -> String {
    let sql = format!("SELECT {NAME_EXPR} FROM chats c LEFT JOIN contacts ct ON ct.jid = c.jid WHERE c.jid = ?1");
    conn.query_row(&sql, params![jid], |r| r.get::<_, String>(0))
        .ok()
        .unwrap_or_else(|| jid.split('@').next().unwrap_or(jid).to_string())
}

/// The push name WhatsApp's contact sync gave for our own number.
pub fn own_push_name(conn: &Connection, jid: &str) -> Option<String> {
    conn.query_row("SELECT NULLIF(push_name,'') FROM contacts WHERE jid = ?1", params![jid], |r| r.get::<_, Option<String>>(0)).ok().flatten()
}

pub fn contact_name(conn: &Connection, jid: &str) -> Option<String> {
    conn.query_row(
        "SELECT COALESCE(NULLIF(name,''), '~ ' || NULLIF(push_name,'')) FROM contacts WHERE jid = ?1",
        params![jid],
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_search() {
        let dir = std::env::temp_dir().join(format!("litewa-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = open(&dir.join("t.db")).unwrap();
        ensure_chat(&c, "905551112233@s.whatsapp.net", "905551112233@s.whatsapp.net", false).unwrap();
        ensure_chat(&c, "123@g.us", "123@g.us", true).unwrap();
        set_chat_name(&c, "123@g.us", "Arkadaşlar").unwrap();
        upsert_push_name(&c, "905551112233@s.whatsapp.net", "Çınar").unwrap();
        for (i, t) in ["selam nasılsın", "yarın Ankara'ya gidiyorum", "tamam görüşürüz"].iter().enumerate() {
            let id = format!("m{i}");
            insert_message(&c, &NewMsg {
                chat: "905551112233@s.whatsapp.net", id: &id, sender: "905551112233@s.whatsapp.net", sender_raw: "",
                sender_name: "Çınar", from_me: i == 1, ts: 1000 + i as i64, kind: "text", text: t,
                media: None, thumb: None, media_path: None, status: ST_SENT,
            }).unwrap();
            touch_chat(&c, "905551112233@s.whatsapp.net", 1000 + i as i64, t, 1).unwrap();
        }
        // duplicate insert is ignored
        assert!(!insert_message(&c, &NewMsg {
            chat: "905551112233@s.whatsapp.net", id: "m0", sender: "", sender_raw: "", sender_name: "", from_me: false,
            ts: 1, kind: "text", text: "dup", media: None, thumb: None, media_path: None, status: ST_SENT,
        }).unwrap());

        let chats = load_chats(&c, 0).unwrap();
        assert_eq!(chats.len(), 2);
        let dm = chats.iter().find(|x| !x.is_group).unwrap();
        assert_eq!(dm.name, "~ Çınar");
        assert_eq!(dm.unread, 3);
        assert_eq!(dm.last_preview, "tamam görüşürüz");
        assert_eq!(chats.iter().find(|x| x.is_group).unwrap().name, "Arkadaşlar");

        // diacritic-insensitive prefix search
        let hits = search(&c, "nasil", 10).unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].chat_name, "~ Çınar");
        assert_eq!(search(&c, "ankara", 10).unwrap().len(), 1);

        // edit keeps FTS in sync
        edit_text(&c, "905551112233@s.whatsapp.net", "m0", None, "merhaba (edited)").unwrap();
        assert_eq!(search(&c, "nasil", 10).unwrap().len(), 0);
        assert_eq!(search(&c, "merhaba", 10).unwrap().len(), 1);

        // pending -> real id
        replace_pending(&c, "905551112233@s.whatsapp.net", "m2", Some("REAL"), ST_SENT).unwrap();
        update_status(&c, "905551112233@s.whatsapp.net", &["m1".into()], ST_READ).unwrap();
        let msgs = load_messages(&c, "905551112233@s.whatsapp.net", None, 2).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].id, "m1");
        assert_eq!(msgs[0].status, ST_READ);
        assert_eq!(msgs[1].id, "REAL");
        let older = load_messages(&c, "905551112233@s.whatsapp.net", Some((msgs[0].ts, msgs[0].rowid)), 10).unwrap();
        assert_eq!(older.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}

// ───────────── avatars ─────────────

/// (pic_id, path, checked_at)
pub fn get_avatar(conn: &Connection, jid: &str) -> Result<Option<(Option<String>, Option<String>, i64)>> {
    Ok(conn
        .query_row("SELECT pic_id, path, checked FROM avatars WHERE jid = ?1", params![jid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?)
}

pub fn set_avatar(conn: &Connection, jid: &str, pic_id: Option<&str>, path: Option<&str>, checked: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO avatars(jid, pic_id, path, checked) VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(jid) DO UPDATE SET pic_id = excluded.pic_id, path = excluded.path, checked = excluded.checked",
        params![jid, pic_id, path, checked],
    )?;
    Ok(())
}

pub fn expire_avatar(conn: &Connection, jid: &str) -> Result<()> {
    conn.execute("UPDATE avatars SET checked = 0 WHERE jid = ?1", params![jid])?;
    Ok(())
}

pub fn all_avatars(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut st = conn.prepare("SELECT jid, path FROM avatars WHERE path IS NOT NULL")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

// ───────────── settings (kv) ─────────────

pub fn kv_get(conn: &Connection, k: &str) -> Option<String> {
    conn.query_row("SELECT v FROM kv WHERE k = ?1", params![k], |r| r.get(0)).ok()
}

pub fn kv_set(conn: &Connection, k: &str, v: &str) -> Result<()> {
    conn.execute("INSERT INTO kv(k, v) VALUES(?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v", params![k, v])?;
    Ok(())
}

pub fn set_group_meta(conn: &Connection, jid: &str, parent: Option<&str>, is_community: bool, description: Option<&str>) -> Result<()> {
    conn.execute(
        "UPDATE chats SET parent = ?2, is_community = ?3, description = COALESCE(?4, description) WHERE jid = ?1",
        params![jid, parent, is_community as i64, description],
    )?;
    Ok(())
}

pub fn chat_description(conn: &Connection, jid: &str) -> Option<String> {
    conn.query_row("SELECT description FROM chats WHERE jid = ?1", params![jid], |r| r.get(0)).ok().flatten()
}

// ───────────── stickers ─────────────

#[derive(Clone, Debug)]
pub struct StickerRow {
    pub sha: String,
    pub path: Option<String>,
    pub favorite: bool,
}

/// Remember a sticker. `origin` is a message that carries it: needed to ask the sender's phone
/// for a re-upload once the CDN copy expires. A newer, still-fresh proto replaces an old one.
pub fn upsert_sticker(conn: &Connection, sha: &str, proto: &[u8], used: i64, origin: Option<(&str, &str)>, mine: bool) -> Result<()> {
    let (oc, oi) = origin.unzip();
    let my = if mine { used.max(1) } else { 0 };
    conn.execute(
        "INSERT INTO stickers(sha, proto, last_used, origin_chat, origin_id, my_last) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(sha) DO UPDATE SET
            proto = CASE WHEN excluded.last_used >= last_used THEN excluded.proto ELSE proto END,
            origin_chat = CASE WHEN excluded.origin_chat IS NOT NULL AND excluded.last_used >= last_used THEN excluded.origin_chat ELSE COALESCE(origin_chat, excluded.origin_chat) END,
            origin_id = CASE WHEN excluded.origin_id IS NOT NULL AND excluded.last_used >= last_used THEN excluded.origin_id ELSE COALESCE(origin_id, excluded.origin_id) END,
            broken = CASE WHEN excluded.last_used > last_used THEN 0 ELSE broken END,
            my_last = MAX(my_last, excluded.my_last),
            last_used = MAX(last_used, excluded.last_used)",
        params![sha, proto, used, oc, oi, my],
    )?;
    Ok(())
}

/// Favourites, then stickers you sent (newest first), like the phone. Broken / removed ones are left out.
pub fn list_stickers(conn: &Connection, limit: i64) -> Result<Vec<StickerRow>> {
    let mut st = conn.prepare_cached(
        "SELECT sha, path, favorite FROM stickers WHERE broken = 0 AND (favorite = 1 OR (hidden = 0 AND my_last > 0))
         ORDER BY favorite DESC, my_last DESC LIMIT ?1",
    )?;
    let rows = st
        .query_map(params![limit], |r| Ok(StickerRow { sha: r.get(0)?, path: r.get(1)?, favorite: r.get::<_, i64>(2)? != 0 }))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn sticker_origin(conn: &Connection, sha: &str) -> Option<(String, String)> {
    conn.query_row(
        "SELECT origin_chat, origin_id FROM stickers WHERE sha = ?1 AND origin_chat IS NOT NULL AND origin_id IS NOT NULL",
        params![sha],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .ok()
}

pub fn sticker_path(conn: &Connection, sha: &str) -> Option<String> {
    conn.query_row("SELECT path FROM stickers WHERE sha = ?1", params![sha], |r| r.get(0)).ok().flatten()
}

pub fn set_sticker_flag(conn: &Connection, sha: &str, col: &str, v: bool) -> Result<()> {
    debug_assert!(matches!(col, "favorite" | "broken" | "hidden"));
    conn.execute(&format!("UPDATE stickers SET {col} = ?2 WHERE sha = ?1"), params![sha, v as i64])?;
    Ok(())
}

pub fn set_sticker_proto(conn: &Connection, sha: &str, proto: &[u8]) -> Result<()> {
    conn.execute("UPDATE stickers SET proto = ?2, broken = 0 WHERE sha = ?1", params![sha, proto])?;
    Ok(())
}

pub fn sticker_proto(conn: &Connection, sha: &str) -> Result<Option<Vec<u8>>> {
    Ok(conn.query_row("SELECT proto FROM stickers WHERE sha = ?1", params![sha], |r| r.get(0)).optional()?)
}

pub fn set_sticker_path(conn: &Connection, sha: &str, path: &str) -> Result<()> {
    conn.execute("UPDATE stickers SET path = ?2 WHERE sha = ?1", params![sha, path])?;
    Ok(())
}

pub fn touch_sticker(conn: &Connection, sha: &str, ts: i64) -> Result<()> {
    conn.execute("UPDATE stickers SET last_used = ?2, my_last = ?2, hidden = 0 WHERE sha = ?1", params![sha, ts])?;
    Ok(())
}

// ───────────── call log ─────────────

#[derive(Clone, Debug)]
pub struct CallRow {
    pub id: String,
    pub chat: String,
    pub name: String,
    pub incoming: bool,
    pub video: bool,
    pub ts: i64,
    pub result: String,
    pub duration: i64,
}

pub fn log_call(conn: &Connection, id: &str, chat: &str, incoming: bool, video: bool, ts: i64, result: &str, duration: i64) -> Result<()> {
    let seen = !(incoming && result == "missed");
    conn.execute(
        "INSERT INTO calls(id, chat, incoming, video, ts, result, duration, seen) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(id) DO UPDATE SET result = excluded.result, duration = MAX(duration, excluded.duration),
            seen = MIN(seen, excluded.seen)",
        params![id, chat, incoming as i64, video as i64, ts, result, duration, seen as i64],
    )?;
    // make sure the contact has a chat row so its name resolves
    conn.execute("INSERT OR IGNORE INTO chats(jid, raw_jid, is_group) VALUES(?1, ?1, 0)", params![chat])?;
    Ok(())
}

pub fn list_calls(conn: &Connection, limit: i64) -> Result<Vec<CallRow>> {
    let sql = format!(
        "SELECT k.id, k.chat, {NAME_EXPR}, k.incoming, k.video, k.ts, k.result, k.duration
         FROM calls k LEFT JOIN chats c ON c.jid = k.chat LEFT JOIN contacts ct ON ct.jid = k.chat
         ORDER BY k.ts DESC LIMIT ?1"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st
        .query_map(params![limit], |r| {
            Ok(CallRow {
                id: r.get(0)?,
                chat: r.get(1)?,
                name: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                incoming: r.get::<_, i64>(3)? != 0,
                video: r.get::<_, i64>(4)? != 0,
                ts: r.get(5)?,
                result: r.get(6)?,
                duration: r.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn unseen_missed_calls(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM calls WHERE seen = 0", [], |r| r.get(0)).unwrap_or(0)
}

pub fn mark_calls_seen(conn: &Connection) -> Result<()> {
    conn.execute("UPDATE calls SET seen = 1 WHERE seen = 0", [])?;
    Ok(())
}

// ───────────── statuses ─────────────

#[derive(Clone, Debug)]
pub struct StatusRow {
    pub id: String,
    pub sender: String,
    pub name: String,
    pub ts: i64,
    pub kind: String,
    pub text: String,
    pub bg: Option<i64>,
    pub thumb: Option<Vec<u8>>,
    pub media_path: Option<String>,
    pub has_media: bool,
    pub viewed: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn insert_status(conn: &Connection, id: &str, sender: &str, ts: i64, kind: &str, text: &str, bg: Option<i64>, media: Option<&[u8]>, thumb: Option<&[u8]>) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO statuses(id, sender, ts, kind, text, bg, media, thumb) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![id, sender, ts, kind, text, bg, media, thumb],
    )?;
    conn.execute("INSERT OR IGNORE INTO chats(jid, raw_jid, is_group) VALUES(?1, ?1, 0)", params![sender])?;
    Ok(())
}

pub fn delete_status(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM statuses WHERE id = ?1", params![id])?;
    Ok(())
}

/// Statuses from the last 24h, newest sender first, each sender's items oldest-first.
pub fn list_statuses(conn: &Connection, now: i64) -> Result<Vec<StatusRow>> {
    conn.execute("DELETE FROM statuses WHERE ts < ?1", params![now - 24 * 3600])?;
    let sql = format!(
        "SELECT s.id, s.sender, {NAME_EXPR}, s.ts, s.kind, COALESCE(s.text,''), s.bg, s.thumb, s.media_path,
                s.media IS NOT NULL, s.viewed,
                (SELECT MAX(ts) FROM statuses x WHERE x.sender = s.sender) AS latest
         FROM statuses s LEFT JOIN chats c ON c.jid = s.sender LEFT JOIN contacts ct ON ct.jid = s.sender
         ORDER BY latest DESC, s.sender, s.ts ASC"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st
        .query_map([], |r| {
            Ok(StatusRow {
                id: r.get(0)?,
                sender: r.get(1)?,
                name: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                ts: r.get(3)?,
                kind: r.get(4)?,
                text: r.get(5)?,
                bg: r.get(6)?,
                thumb: r.get(7)?,
                media_path: r.get(8)?,
                has_media: r.get::<_, i64>(9)? != 0,
                viewed: r.get::<_, i64>(10)? != 0,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn mark_status_viewed(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("UPDATE statuses SET viewed = 1 WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn status_media(conn: &Connection, id: &str) -> Result<Option<Vec<u8>>> {
    Ok(conn.query_row("SELECT media FROM statuses WHERE id = ?1 AND media IS NOT NULL", params![id], |r| r.get(0)).optional()?)
}

pub fn set_status_path(conn: &Connection, id: &str, path: &str) -> Result<()> {
    conn.execute("UPDATE statuses SET media_path = ?2 WHERE id = ?1", params![id, path])?;
    Ok(())
}

/// Media messages of a chat for the info panel gallery: (id, kind, thumb, path)
pub fn chat_media(conn: &Connection, chat: &str, limit: i64) -> Result<Vec<(String, String, Option<Vec<u8>>, Option<String>)>> {
    let mut st = conn.prepare_cached(
        "SELECT id, kind, thumb, media_path FROM messages WHERE chat = ?1 AND kind IN ('image','video')
         ORDER BY ts DESC LIMIT ?2",
    )?;
    let rows = st.query_map(params![chat, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn chat_media_count(conn: &Connection, chat: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE chat = ?1 AND kind IN ('image','video','document')",
        params![chat],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

pub fn update_media_proto(conn: &Connection, chat: &str, id: &str, proto: &[u8]) -> Result<()> {
    conn.execute("UPDATE messages SET media = ?3 WHERE chat = ?1 AND id = ?2", params![chat, id, proto])?;
    Ok(())
}

pub fn message_sender_raw(conn: &Connection, chat: &str, id: &str) -> Option<(bool, String)> {
    conn.query_row(
        "SELECT from_me, COALESCE(sender_raw, '') FROM messages WHERE chat = ?1 AND id = ?2",
        params![chat, id],
        |r| Ok((r.get::<_, i64>(0)? != 0, r.get(1)?)),
    )
    .ok()
}

// ───────────── replies, reactions, edits, stars ─────────────

pub fn set_quote(conn: &Connection, chat: &str, id: &str, qid: &str, qsender: &str, qtext: &str, forwarded: bool) -> Result<()> {
    conn.execute(
        "UPDATE messages SET quote_id = NULLIF(?3,''), quote_sender = NULLIF(?4,''), quote_text = NULLIF(?5,''), forwarded = ?6
         WHERE chat = ?1 AND id = ?2",
        params![chat, id, qid, qsender, qtext, forwarded as i64],
    )?;
    Ok(())
}

pub fn mark_edited(conn: &Connection, chat: &str, id: &str, text: &str) -> Result<()> {
    conn.execute(
        "UPDATE messages SET text = ?3, ftext = ?4, edited = 1 WHERE chat = ?1 AND id = ?2",
        params![chat, id, text, fold(text)],
    )?;
    Ok(())
}

pub fn set_reaction(conn: &Connection, chat: &str, msg_id: &str, sender: &str, emoji: &str, ts: i64) -> Result<()> {
    if emoji.is_empty() {
        conn.execute("DELETE FROM reactions WHERE chat = ?1 AND msg_id = ?2 AND sender = ?3", params![chat, msg_id, sender])?;
    } else {
        conn.execute(
            "INSERT INTO reactions(chat, msg_id, sender, emoji, ts) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(chat, msg_id, sender) DO UPDATE SET emoji = excluded.emoji, ts = excluded.ts",
            params![chat, msg_id, sender, emoji, ts],
        )?;
    }
    Ok(())
}

/// msg_id -> [(emoji, sender)]
pub fn chat_reactions(conn: &Connection, chat: &str) -> Result<std::collections::HashMap<String, Vec<(String, String)>>> {
    let mut st = conn.prepare_cached("SELECT msg_id, emoji, sender FROM reactions WHERE chat = ?1 ORDER BY ts")?;
    let mut out: std::collections::HashMap<String, Vec<(String, String)>> = Default::default();
    for r in st.query_map(params![chat], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
        let (m, e, s) = r?;
        out.entry(m).or_default().push((e, s));
    }
    Ok(out)
}

pub fn set_starred(conn: &Connection, chat: &str, id: &str, on: bool) -> Result<()> {
    conn.execute("UPDATE messages SET starred = ?3 WHERE chat = ?1 AND id = ?2", params![chat, id, on as i64])?;
    Ok(())
}

pub fn delete_message(conn: &Connection, chat: &str, id: &str) -> Result<()> {
    conn.execute("DELETE FROM messages WHERE chat = ?1 AND id = ?2", params![chat, id])?;
    conn.execute("DELETE FROM reactions WHERE chat = ?1 AND msg_id = ?2", params![chat, id])?;
    Ok(())
}

/// Full info needed to address a message on the wire: (from_me, sender_raw, ts, text, kind)
pub fn message_ref(conn: &Connection, chat: &str, id: &str) -> Option<(bool, String, i64, String, String)> {
    conn.query_row(
        "SELECT from_me, COALESCE(sender_raw,''), ts, COALESCE(text,''), kind FROM messages WHERE chat = ?1 AND id = ?2",
        params![chat, id],
        |r| Ok((r.get::<_, i64>(0)? != 0, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
    .ok()
}

/// Message ids in a chat matching a search (newest first)
pub fn search_in_chat(conn: &Connection, chat: &str, query: &str) -> Result<Vec<(String, i64)>> {
    let tokens: Vec<String> = query.split_whitespace().map(|t| format!("\"{}\"", fold(t).replace('"', ""))).collect();
    if tokens.is_empty() {
        return Ok(vec![]);
    }
    let fts = format!("{}*", tokens.join(" "));
    let mut st = conn.prepare_cached(
        "SELECT m.id, m.ts FROM messages_fts f JOIN messages m ON m.rowid = f.rowid
         WHERE messages_fts MATCH ?1 AND m.chat = ?2 ORDER BY m.ts DESC LIMIT 500",
    )?;
    let rows = st.query_map(params![fts, chat], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn starred_messages(conn: &Connection) -> Result<Vec<MsgRow>> {
    let sql = format!(
        "SELECT {MSG_COLS} FROM messages m LEFT JOIN contacts ct ON ct.jid = m.sender
         WHERE m.starred = 1 ORDER BY m.ts DESC LIMIT 500"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map([], map_msg)?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Image messages of a chat in order (for the viewer's next/previous).
pub fn chat_images(conn: &Connection, chat: &str) -> Result<Vec<(String, Option<String>)>> {
    let mut st = conn.prepare_cached("SELECT id, media_path FROM messages WHERE chat = ?1 AND kind = 'image' ORDER BY ts, rowid")?;
    // (the viewer looks whether the file is still there: asking for thousands of them here took
    // longer than the photo took to open)
    let rows = st.query_map(params![chat], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Saved-contact flag + numbers, for the attach → Contact picker: (jid, display name)
pub fn contact_list(conn: &Connection) -> Result<Vec<(String, String)>> {
    let sql = format!(
        "SELECT c.jid, {NAME_EXPR} FROM chats c LEFT JOIN contacts ct ON ct.jid = c.jid
         WHERE c.jid LIKE '%@s.whatsapp.net' ORDER BY (ct.name IS NULL), 2 COLLATE NOCASE"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
