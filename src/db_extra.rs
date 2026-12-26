//! Tables for v0.7 features: polls, pins, link previews, disappearing timers, blocks,
//! sticker packs, view-once state.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

pub const SCHEMA_V3: &str = "
CREATE TABLE IF NOT EXISTS polls(
    chat TEXT NOT NULL, id TEXT NOT NULL, creator TEXT NOT NULL, name TEXT NOT NULL,
    options TEXT NOT NULL, selectable INTEGER NOT NULL DEFAULT 1, secret BLOB,
    PRIMARY KEY(chat, id));
CREATE TABLE IF NOT EXISTS poll_votes(
    chat TEXT NOT NULL, poll_id TEXT NOT NULL, voter TEXT NOT NULL, ts INTEGER NOT NULL,
    enc_payload BLOB NOT NULL, enc_iv BLOB NOT NULL,
    PRIMARY KEY(chat, poll_id, voter));
CREATE TABLE IF NOT EXISTS poll_results(
    chat TEXT NOT NULL, poll_id TEXT NOT NULL, option TEXT NOT NULL, voters TEXT NOT NULL,
    PRIMARY KEY(chat, poll_id, option));
CREATE TABLE IF NOT EXISTS pins(
    chat TEXT NOT NULL, msg_id TEXT NOT NULL, ts INTEGER NOT NULL, PRIMARY KEY(chat, msg_id));
CREATE TABLE IF NOT EXISTS link_previews(
    chat TEXT NOT NULL, id TEXT NOT NULL, url TEXT NOT NULL, title TEXT, descr TEXT, thumb BLOB,
    PRIMARY KEY(chat, id));
CREATE TABLE IF NOT EXISTS chat_timers(
    chat TEXT PRIMARY KEY, secs INTEGER NOT NULL, since INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS blocked(jid TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS msg_receipts(
    chat TEXT NOT NULL, id TEXT NOT NULL, who TEXT NOT NULL, delivered INTEGER, read INTEGER, played INTEGER,
    PRIMARY KEY(chat, id, who));
CREATE TABLE IF NOT EXISTS lid_map(lid TEXT PRIMARY KEY, pn TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS group_size(jid TEXT PRIMARY KEY, n INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS read_mark(chat TEXT PRIMARY KEY, rowid INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS read_upto(chat TEXT PRIMARY KEY, ts INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS folders(name TEXT PRIMARY KEY, pos INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS chat_folders(chat TEXT NOT NULL, folder TEXT NOT NULL, PRIMARY KEY(chat, folder));
CREATE TABLE IF NOT EXISTS scheduled(id INTEGER PRIMARY KEY AUTOINCREMENT, chat TEXT NOT NULL, text TEXT NOT NULL, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS reminders(id INTEGER PRIMARY KEY AUTOINCREMENT, chat TEXT NOT NULL, msg_id TEXT NOT NULL, text TEXT NOT NULL, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS quick_replies(key TEXT PRIMARY KEY, text TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS gif_msgs(chat TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(chat, id));
CREATE TABLE IF NOT EXISTS sticker_packs(
    id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, added INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS pack_items(
    pack INTEGER NOT NULL, path TEXT NOT NULL, PRIMARY KEY(pack, path));
CREATE TABLE IF NOT EXISTS view_once_opened(chat TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(chat, id));
";

pub struct Poll {
    pub creator: String,
    pub name: String,
    pub options: Vec<String>,
    pub selectable: u32,
    pub secret: Option<Vec<u8>>,
}

pub fn save_poll(conn: &Connection, chat: &str, id: &str, creator: &str, name: &str, options: &[String], selectable: u32, secret: Option<&[u8]>) -> Result<()> {
    conn.execute(
        "INSERT INTO polls(chat, id, creator, name, options, selectable, secret) VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(chat, id) DO UPDATE SET secret = COALESCE(excluded.secret, secret)",
        params![chat, id, creator, name, options.join("\n"), selectable, secret],
    )?;
    Ok(())
}

pub fn get_poll(conn: &Connection, chat: &str, id: &str) -> Option<Poll> {
    conn.query_row("SELECT creator, name, options, selectable, secret FROM polls WHERE chat = ?1 AND id = ?2", params![chat, id], |r| {
        Ok(Poll {
            creator: r.get(0)?,
            name: r.get(1)?,
            options: r.get::<_, String>(2)?.split('\n').map(str::to_string).collect(),
            selectable: r.get::<_, i64>(3)? as u32,
            secret: r.get(4)?,
        })
    })
    .optional()
    .ok()
    .flatten()
}

pub fn save_vote(conn: &Connection, chat: &str, poll_id: &str, voter: &str, ts: i64, payload: &[u8], iv: &[u8]) -> Result<()> {
    conn.execute(
        "INSERT INTO poll_votes(chat, poll_id, voter, ts, enc_payload, enc_iv) VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(chat, poll_id, voter) DO UPDATE SET ts = excluded.ts, enc_payload = excluded.enc_payload, enc_iv = excluded.enc_iv
         WHERE excluded.ts >= ts",
        params![chat, poll_id, voter, ts, payload, iv],
    )?;
    Ok(())
}

/// (voter, payload, iv), oldest first
pub fn votes(conn: &Connection, chat: &str, poll_id: &str) -> Result<Vec<(String, Vec<u8>, Vec<u8>)>> {
    let mut st = conn.prepare("SELECT voter, enc_payload, enc_iv FROM poll_votes WHERE chat = ?1 AND poll_id = ?2 ORDER BY ts")?;
    let v = st.query_map(params![chat, poll_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(v)
}

pub fn set_results(conn: &Connection, chat: &str, poll_id: &str, results: &[(String, Vec<String>)]) -> Result<()> {
    conn.execute("DELETE FROM poll_results WHERE chat = ?1 AND poll_id = ?2", params![chat, poll_id])?;
    for (opt, voters) in results {
        conn.execute("INSERT INTO poll_results(chat, poll_id, option, voters) VALUES(?1,?2,?3,?4)", params![chat, poll_id, opt, voters.join(",")])?;
    }
    Ok(())
}

/// option → voter JIDs
pub fn results(conn: &Connection, chat: &str, poll_id: &str) -> Vec<(String, Vec<String>)> {
    let Ok(mut st) = conn.prepare_cached("SELECT option, voters FROM poll_results WHERE chat = ?1 AND poll_id = ?2") else { return vec![] };
    st.query_map(params![chat, poll_id], |r| {
        let v: String = r.get(1)?;
        Ok((r.get(0)?, v.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect()))
    })
    .map(|it| it.filter_map(|r| r.ok()).collect())
    .unwrap_or_default()
}

pub fn set_pin(conn: &Connection, chat: &str, msg_id: &str, on: bool, ts: i64) -> Result<()> {
    if on {
        conn.execute("INSERT OR REPLACE INTO pins(chat, msg_id, ts) VALUES(?1,?2,?3)", params![chat, msg_id, ts])?;
    } else {
        conn.execute("DELETE FROM pins WHERE chat = ?1 AND msg_id = ?2", params![chat, msg_id])?;
    }
    Ok(())
}

/// newest first
pub fn pins(conn: &Connection, chat: &str) -> Vec<String> {
    // a pin whose message lives in another chat was filed under the wrong chat (it showed a
    // group's pinned message in a personal chat): leave those out
    let Ok(mut st) = conn.prepare_cached(
        "SELECT p.msg_id FROM pins p WHERE p.chat = ?1
           AND (EXISTS (SELECT 1 FROM messages m WHERE m.chat = ?1 AND m.id = p.msg_id)
                OR NOT EXISTS (SELECT 1 FROM messages m WHERE m.id = p.msg_id AND m.chat != ?1))
         ORDER BY p.ts DESC",
    ) else {
        return vec![];
    };
    st.query_map(params![chat], |r| r.get(0)).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default()
}

pub struct LinkPreview {
    pub url: String,
    pub title: String,
    pub descr: String,
    pub thumb: Option<Vec<u8>>,
}

pub fn save_preview(conn: &Connection, chat: &str, id: &str, p: &LinkPreview) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO link_previews(chat, id, url, title, descr, thumb) VALUES(?1,?2,?3,?4,?5,?6)",
        params![chat, id, p.url, p.title, p.descr, p.thumb],
    )?;
    Ok(())
}

pub fn preview(conn: &Connection, chat: &str, id: &str) -> Option<LinkPreview> {
    conn.query_row("SELECT url, title, descr, thumb FROM link_previews WHERE chat = ?1 AND id = ?2", params![chat, id], |r| {
        Ok(LinkPreview { url: r.get(0)?, title: r.get::<_, Option<String>>(1)?.unwrap_or_default(), descr: r.get::<_, Option<String>>(2)?.unwrap_or_default(), thumb: r.get(3)? })
    })
    .optional()
    .ok()
    .flatten()
}

pub fn set_timer(conn: &Connection, chat: &str, secs: u32, since: i64) -> Result<()> {
    if secs == 0 {
        conn.execute("DELETE FROM chat_timers WHERE chat = ?1", params![chat])?;
    } else {
        conn.execute("INSERT OR REPLACE INTO chat_timers(chat, secs, since) VALUES(?1,?2,?3)", params![chat, secs, since])?;
    }
    Ok(())
}

pub fn timer(conn: &Connection, chat: &str) -> u32 {
    conn.query_row("SELECT secs FROM chat_timers WHERE chat = ?1", params![chat], |r| r.get::<_, i64>(0)).map(|v| v as u32).unwrap_or(0)
}

/// Delete messages that have outlived their chat's disappearing timer. Returns affected chats.
pub fn expire_messages(conn: &Connection, now: i64) -> Result<Vec<String>> {
    let mut st = conn.prepare("SELECT chat, secs, since FROM chat_timers")?;
    let timers: Vec<(String, i64, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.filter_map(|r| r.ok()).collect();
    let mut changed = vec![];
    for (chat, secs, since) in timers {
        let n = conn.execute("DELETE FROM messages WHERE chat = ?1 AND ts >= ?2 AND ts < ?3 AND starred = 0", params![chat, since, now - secs])?;
        if n > 0 {
            changed.push(chat);
        }
    }
    Ok(changed)
}

pub fn set_blocked(conn: &Connection, jid: &str, on: bool) -> Result<()> {
    if on {
        conn.execute("INSERT OR IGNORE INTO blocked(jid) VALUES(?1)", params![jid])?;
    } else {
        conn.execute("DELETE FROM blocked WHERE jid = ?1", params![jid])?;
    }
    Ok(())
}

pub fn replace_blocked(conn: &Connection, jids: &[String]) -> Result<()> {
    conn.execute("DELETE FROM blocked", [])?;
    for j in jids {
        conn.execute("INSERT OR IGNORE INTO blocked(jid) VALUES(?1)", params![j])?;
    }
    Ok(())
}

pub fn blocked(conn: &Connection) -> Vec<String> {
    let Ok(mut st) = conn.prepare("SELECT jid FROM blocked") else { return vec![] };
    st.query_map([], |r| r.get(0)).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default()
}

pub fn add_pack(conn: &Connection, name: &str, paths: &[String], now: i64) -> Result<i64> {
    conn.execute("INSERT INTO sticker_packs(name, added) VALUES(?1, ?2)", params![name, now])?;
    let id = conn.last_insert_rowid();
    for p in paths {
        conn.execute("INSERT OR IGNORE INTO pack_items(pack, path) VALUES(?1, ?2)", params![id, p])?;
    }
    Ok(id)
}

pub fn remove_pack(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM pack_items WHERE pack = ?1", params![id])?;
    conn.execute("DELETE FROM sticker_packs WHERE id = ?1", params![id])?;
    Ok(())
}

/// (pack id, name, sticker file paths)
pub fn packs(conn: &Connection) -> Vec<(i64, String, Vec<String>)> {
    let Ok(mut st) = conn.prepare("SELECT id, name FROM sticker_packs ORDER BY added DESC") else { return vec![] };
    let packs: Vec<(i64, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default();
    packs
        .into_iter()
        .map(|(id, name)| {
            let items = conn
                .prepare("SELECT path FROM pack_items WHERE pack = ?1 ORDER BY rowid")
                .and_then(|mut s| s.query_map(params![id], |r| r.get(0)).map(|it| it.filter_map(|r| r.ok()).collect()))
                .unwrap_or_default();
            (id, name, items)
        })
        .collect()
}

pub fn mark_view_once_opened(conn: &Connection, chat: &str, id: &str) -> Result<()> {
    conn.execute("INSERT OR IGNORE INTO view_once_opened(chat, id) VALUES(?1, ?2)", params![chat, id])?;
    Ok(())
}

pub fn view_once_opened(conn: &Connection, chat: &str, id: &str) -> bool {
    conn.query_row("SELECT 1 FROM view_once_opened WHERE chat = ?1 AND id = ?2", params![chat, id], |_| Ok(())).is_ok()
}

/// All messages of a chat as text lines ("[dd.mm.yyyy hh:mm] Name: text"), oldest first.
pub fn export_lines(conn: &Connection, chat: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare(
        "SELECT m.ts, m.from_me, COALESCE(NULLIF(c.name,''), NULLIF(m.sender_name,''), m.sender, ''), m.kind, COALESCE(m.text,'')
         FROM messages m LEFT JOIN contacts c ON c.jid = m.sender WHERE m.chat = ?1 ORDER BY m.ts, m.rowid",
    )?;
    let rows = st.query_map(params![chat], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? != 0, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?)))?;
    let mut out = vec![];
    for r in rows.flatten() {
        let (ts, me, who, kind, text) = r;
        let when = chrono::DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string()).unwrap_or_default();
        let who = if me { "You".to_string() } else { who.split('@').next().unwrap_or("").to_string() };
        let body = match kind.as_str() {
            "text" => text,
            "deleted" => "<deleted>".into(),
            k => if text.is_empty() { format!("<{k}>") } else { format!("<{k}> {text}") },
        };
        out.push(format!("[{when}] {who}: {body}"));
    }
    Ok(out)
}

/// Videos sent as GIFs (gif_playback): they loop silently inline.
pub fn mark_gif(conn: &Connection, chat: &str, id: &str) {
    let _ = conn.execute("INSERT OR IGNORE INTO gif_msgs(chat, id) VALUES(?1, ?2)", params![chat, id]);
}

pub fn gifs(conn: &Connection, chat: &str) -> std::collections::HashSet<String> {
    let Ok(mut st) = conn.prepare_cached("SELECT id FROM gif_msgs WHERE chat = ?1") else { return Default::default() };
    st.query_map(params![chat], |r| r.get(0)).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default()
}

/// Per-person receipt for one of our messages. `kind`: 0 delivered, 1 read, 2 played.
pub fn save_receipt(conn: &Connection, chat: &str, ids: &[String], who: &str, kind: u8, ts: i64) {
    let col = match kind {
        0 => "delivered",
        1 => "read",
        _ => "played",
    };
    let sql = format!("INSERT INTO msg_receipts(chat, id, who, {col}) VALUES(?1, ?2, ?3, ?4) ON CONFLICT(chat, id, who) DO UPDATE SET {col} = COALESCE({col}, ?4)");
    for id in ids {
        let _ = conn.execute(&sql, params![chat, id, who, ts]);
    }
}

/// (who, delivered, read, played) for a message.
pub fn receipts(conn: &Connection, chat: &str, id: &str) -> Vec<(String, Option<i64>, Option<i64>, Option<i64>)> {
    let Ok(mut st) = conn.prepare_cached("SELECT who, delivered, read, played FROM msg_receipts WHERE chat = ?1 AND id = ?2") else { return vec![] };
    st.query_map(params![chat, id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default()
}

pub fn save_lid(conn: &Connection, lid: &str, pn: &str) {
    let _ = conn.execute("INSERT OR REPLACE INTO lid_map(lid, pn) VALUES(?1, ?2)", params![lid, pn]);
}

pub fn lid_to_pn(conn: &Connection, lid: &str) -> Option<String> {
    conn.query_row("SELECT pn FROM lid_map WHERE lid = ?1", params![lid], |r| r.get(0)).optional().ok().flatten()
}

pub fn set_group_size(conn: &Connection, jid: &str, n: usize) {
    let _ = conn.execute("INSERT OR REPLACE INTO group_size(jid, n) VALUES(?1, ?2)", params![jid, n as i64]);
}

pub fn group_size(conn: &Connection, jid: &str) -> Option<usize> {
    conn.query_row("SELECT n FROM group_size WHERE jid = ?1", params![jid], |r| r.get::<_, i64>(0)).optional().ok().flatten().map(|n| n as usize)
}

/// How many people have read / played one of our messages.
pub fn read_count(conn: &Connection, chat: &str, id: &str) -> usize {
    conn.query_row("SELECT COUNT(*) FROM msg_receipts WHERE chat = ?1 AND id = ?2 AND (read IS NOT NULL OR played IS NOT NULL)", params![chat, id], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
}

/// Best display name for someone in a chat: contact name, else the name on their messages.
pub fn person_name(conn: &Connection, chat: &str, who: &str) -> String {
    let who = lid_to_pn(conn, who).unwrap_or_else(|| who.to_string());
    if let Some(n) = crate::db::contact_name(conn, &who) {
        return n;
    }
    let from_msgs: Option<String> = conn
        .query_row("SELECT sender_name FROM messages WHERE chat = ?1 AND sender = ?2 AND sender_name != '' ORDER BY ts DESC LIMIT 1", params![chat, who], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    from_msgs.map(|n| n.trim_start_matches("~ ").to_string()).unwrap_or_else(|| {
        let num = who.split('@').next().unwrap_or("");
        if who.ends_with("@lid") { "Someone (hidden number)".to_string() } else { format!("+{num}") }
    })
}

/// Group messages that were marked read when only one person had read them: back to delivered.
pub fn fix_group_ticks(conn: &Connection) {
    // Older builds stored the *group* as the reader of group messages (and turned the ticks
    // blue on the first receipt). Drop those rows and put those messages back to grey.
    let _ = conn.execute(
        "UPDATE messages SET status = 2 WHERE from_me = 1 AND status = 3 AND chat LIKE '%@g.us'
           AND EXISTS (SELECT 1 FROM msg_receipts r WHERE r.chat = messages.chat AND r.id = messages.id AND r.who = r.chat)",
        [],
    );
    let _ = conn.execute("DELETE FROM msg_receipts WHERE who = chat AND chat LIKE '%@g.us'", []);
    let _ = conn.execute(
        "UPDATE messages SET status = 2 WHERE from_me = 1 AND status = 3 AND chat IN (SELECT jid FROM group_size)
           AND EXISTS (SELECT 1 FROM msg_receipts r WHERE r.chat = messages.chat AND r.id = messages.id)
           AND (SELECT COUNT(*) FROM msg_receipts r WHERE r.chat = messages.chat AND r.id = messages.id AND (r.read IS NOT NULL OR r.played IS NOT NULL))
               < (SELECT MAX(n - 1, 1) FROM group_size g WHERE g.jid = messages.chat)",
        [],
    );
}

/// Incoming messages we haven't sent a read receipt for yet: (rowid, id, sender_raw).
/// Without a mark yet, only the newest `fallback` are taken (never the whole history).
pub fn unreceipted(conn: &Connection, chat: &str, fallback: i64) -> Vec<(i64, String, String)> {
    let mark: Option<i64> = conn.query_row("SELECT rowid FROM read_mark WHERE chat = ?1", params![chat], |r| r.get(0)).optional().ok().flatten();
    let (sql, arg) = match mark {
        Some(m) => ("SELECT rowid, id, COALESCE(sender_raw, sender, '') FROM messages WHERE chat = ?1 AND from_me = 0 AND rowid > ?2 AND kind != 'system' ORDER BY rowid DESC LIMIT 300", m),
        None => ("SELECT rowid, id, COALESCE(sender_raw, sender, '') FROM messages WHERE chat = ?1 AND from_me = 0 AND kind != 'system' ORDER BY rowid DESC LIMIT ?2", fallback),
    };
    let Ok(mut st) = conn.prepare_cached(sql) else { return vec![] };
    st.query_map(params![chat, arg], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default()
}

/// When the newest message you've read in `chat` was sent (0: unknown).
pub fn read_upto_ts(conn: &Connection, chat: &str) -> i64 {
    conn.query_row("SELECT ts FROM read_upto WHERE chat = ?1", params![chat], |r| r.get(0)).unwrap_or(0)
}

/// You've read `chat` up to `ts`, here or on another device. What's left unread is counted from
/// the messages themselves, so the order in which receipts and messages arrive doesn't matter,
/// and news from the past never marks something newer as read. It never adds unread ones: what
/// was read here before this mark existed stays read.
pub fn read_upto(conn: &Connection, chat: &str, ts: i64) -> Result<()> {
    if ts < read_upto_ts(conn, chat) {
        return Ok(());
    }
    conn.execute("INSERT OR REPLACE INTO read_upto(chat, ts) VALUES(?1, ?2)", params![chat, ts])?;
    conn.execute(
        "UPDATE chats SET unread = MIN(unread, (SELECT COUNT(*) FROM messages WHERE chat = ?1 AND from_me = 0 AND kind != 'system' AND ts > ?2)) WHERE jid = ?1",
        params![chat, ts],
    )?;
    // those messages have their receipts already (sent by the device that read them)
    conn.execute(
        "INSERT INTO read_mark(chat, rowid) SELECT ?1, COALESCE(MAX(rowid), 0) FROM messages WHERE chat = ?1 AND ts <= ?2
         ON CONFLICT(chat) DO UPDATE SET rowid = MAX(rowid, excluded.rowid)",
        params![chat, ts],
    )?;
    Ok(())
}

/// When the newest message in `chat` was sent.
pub fn newest_ts(conn: &Connection, chat: &str) -> i64 {
    conn.query_row("SELECT COALESCE(MAX(ts), 0) FROM messages WHERE chat = ?1", params![chat], |r| r.get(0)).unwrap_or(0)
}

/// The ticks of one of our messages, from the receipts that came before the message itself
/// (sent on the phone while this computer was off, for instance).
pub fn settle_ticks(conn: &Connection, chat: &str, id: &str) {
    let (any, read): (i64, i64) = conn
        .query_row("SELECT COUNT(*), COUNT(COALESCE(read, played)) FROM msg_receipts WHERE chat = ?1 AND id = ?2", params![chat, id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap_or((0, 0));
    if any == 0 {
        return;
    }
    let need = if chat.ends_with("@g.us") { group_size(conn, chat).map_or(i64::MAX, |n| (n as i64 - 1).max(1)) } else { 1 };
    let _ = crate::db::update_status(conn, chat, &[id.to_string()], if read >= need { crate::db::ST_READ } else { crate::db::ST_DELIVERED });
}

/// In a direct chat, whoever read a message has read the ones before it as well.
pub fn read_before(conn: &Connection, chat: &str, ids: &[String]) {
    for id in ids {
        let _ = conn.execute(
            "UPDATE messages SET status = 3 WHERE chat = ?1 AND from_me = 1 AND status IN (1, 2)
               AND ts <= (SELECT ts FROM messages WHERE chat = ?1 AND id = ?2 AND from_me = 1)",
            params![chat, id],
        );
    }
}

/// Once, after updating: builds before 0.10 took receipts from your own phone for someone
/// else's. Put them where they belong, and give your messages the ticks that got lost.
pub fn repair_reads(conn: &Connection, me: &[String]) -> Result<(usize, usize)> {
    conn.execute_batch("CREATE TEMP TABLE IF NOT EXISTS own(jid TEXT PRIMARY KEY)")?;
    for m in me {
        conn.execute("INSERT OR IGNORE INTO own VALUES(?1)", params![m])?;
    }
    let seen: Vec<(String, i64)> = conn
        .prepare(
            "SELECT m.chat, MAX(m.ts) FROM msg_receipts r JOIN messages m ON m.id = r.id
             WHERE r.who IN (SELECT jid FROM own) AND (r.read IS NOT NULL OR r.played IS NOT NULL) AND m.from_me = 0
               AND (m.chat = r.chat OR r.chat IN (SELECT jid FROM own))
             GROUP BY m.chat",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (chat, ts) in &seen {
        read_upto(conn, chat, *ts)?;
    }
    // whatever you answered, you had read
    let answered: Vec<(String, i64)> =
        conn.prepare("SELECT chat, MAX(ts) FROM messages WHERE from_me = 1 GROUP BY chat")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    for (chat, ts) in &answered {
        read_upto(conn, chat, *ts)?;
    }
    conn.execute("DELETE FROM msg_receipts WHERE who IN (SELECT jid FROM own)", [])?;
    fix_group_ticks(conn);
    let mut ticks = conn.execute(
        "UPDATE messages SET status = 3 WHERE from_me = 1 AND status IN (1, 2) AND chat NOT LIKE '%@g.us'
           AND EXISTS (SELECT 1 FROM msg_receipts r WHERE r.chat = messages.chat AND r.id = messages.id AND (r.read IS NOT NULL OR r.played IS NOT NULL))",
        [],
    )?;
    let last: Vec<(String, i64)> = conn
        .prepare("SELECT chat, MAX(ts) FROM messages WHERE from_me = 1 AND status = 3 AND chat NOT LIKE '%@g.us' GROUP BY chat")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (chat, ts) in &last {
        ticks += conn.execute("UPDATE messages SET status = 3 WHERE chat = ?1 AND from_me = 1 AND status IN (1, 2) AND ts <= ?2", params![chat, ts])?;
    }
    let mut early: Vec<(String, String)> = conn
        .prepare("SELECT m.chat, m.id FROM messages m WHERE m.from_me = 1 AND m.status IN (1, 2) AND EXISTS (SELECT 1 FROM msg_receipts r WHERE r.chat = m.chat AND r.id = m.id)")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (chat, id) in early.drain(..) {
        settle_ticks(conn, &chat, &id);
    }
    Ok((seen.len(), ticks))
}

/// Everything in the chat up to now counts as read (receipts sent, or read on another device).
pub fn set_read_mark(conn: &Connection, chat: &str) {
    let _ = conn.execute("INSERT OR REPLACE INTO read_mark(chat, rowid) SELECT ?1, COALESCE(MAX(rowid), 0) FROM messages WHERE chat = ?1", params![chat]);
}

/// The emoji you use most, from what you actually sent (on any device) and your reactions:
/// counted over your last few thousand messages, recent use weighing more.
pub fn emoji_usage(conn: &Connection, me: &str, is_emoji: impl Fn(&str) -> bool) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut score: std::collections::HashMap<String, f32> = std::collections::HashMap::new();
    if let Ok(mut st) = conn.prepare("SELECT text FROM messages WHERE from_me = 1 AND text IS NOT NULL AND text != '' ORDER BY ts DESC LIMIT 4000") {
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map(|it| it.filter_map(|r| r.ok()).collect::<Vec<_>>()).unwrap_or_default();
        for (i, t) in rows.iter().enumerate() {
            let w = 1.0 / (1.0 + i as f32 / 400.0);
            for g in t.graphemes(true) {
                if !g.is_ascii() && is_emoji(g) {
                    *score.entry(g.to_string()).or_default() += w;
                }
            }
        }
    }
    if let Ok(mut st) = conn.prepare("SELECT emoji FROM reactions WHERE sender = 'me' OR sender = ?1 ORDER BY ts DESC LIMIT 2000") {
        let rows = st.query_map(params![me], |r| r.get::<_, String>(0)).map(|it| it.filter_map(|r| r.ok()).collect::<Vec<_>>()).unwrap_or_default();
        for (i, e) in rows.iter().enumerate() {
            *score.entry(e.clone()).or_default() += 1.0 / (1.0 + i as f32 / 200.0);
        }
    }
    let mut v: Vec<(String, f32)> = score.into_iter().collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    v.into_iter().take(36).map(|x| x.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_receipts_cover_every_unread_message() {
        let p = std::env::temp_dir().join(format!("lw-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let c = crate::db::open(&p).unwrap();
        let ins = |id: &str, me: i64| {
            c.execute("INSERT INTO messages(chat, id, sender, from_me, ts, kind, text) VALUES('a@s', ?1, 'a@s', ?2, 1, 'text', 'x')", params![id, me]).unwrap();
        };
        ins("1", 0);
        ins("2", 0);
        // no mark yet: only the newest `fallback`
        assert_eq!(unreceipted(&c, "a@s", 1).len(), 1);
        set_read_mark(&c, "a@s");
        assert!(unreceipted(&c, "a@s", 50).is_empty());
        ins("3", 0);
        ins("4", 1);
        ins("5", 0);
        let ids: Vec<String> = unreceipted(&c, "a@s", 50).into_iter().map(|r| r.1).collect();
        assert_eq!(ids, vec!["5".to_string(), "3".to_string()]);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn reading_on_the_phone_reads_here_in_any_order() {
        let p = std::env::temp_dir().join(format!("lw-test-reads-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let c = crate::db::open(&p).unwrap();
        crate::db::ensure_chat(&c, "a@s", "a@s", false).unwrap();
        let ins = |id: &str, me: i64, ts: i64| {
            c.execute("INSERT INTO messages(chat, id, sender, from_me, ts, kind, text, status) VALUES('a@s', ?1, 'a@s', ?2, ?3, 'text', 'x', 1)", params![id, me, ts]).unwrap();
        };
        let unread = || c.query_row("SELECT unread FROM chats WHERE jid = 'a@s'", [], |r| r.get::<_, i64>(0)).unwrap();
        ins("1", 0, 10);
        ins("2", 0, 20);
        ins("3", 0, 30);
        crate::db::set_unread(&c, "a@s", 3).unwrap();
        read_upto(&c, "a@s", 20).unwrap();
        assert_eq!(unread(), 1); // only the one that came after
        read_upto(&c, "a@s", 10).unwrap(); // old news, delivered late
        assert_eq!(unread(), 1);
        ins("mine", 1, 40); // your own message never counts
        read_upto(&c, "a@s", 30).unwrap();
        assert_eq!(unread(), 0);
        assert!(unreceipted(&c, "a@s", 9).is_empty());
        // read here long ago, no mark from then: an old receipt must not make it unread again
        ins("0", 0, 35);
        read_upto(&c, "a@s", 30).unwrap();
        assert_eq!(unread(), 0);

        // a receipt that beat its message; reading a message reads the ones before it
        let ticks = |id: &str| c.query_row("SELECT status FROM messages WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).unwrap();
        save_receipt(&c, "a@s", &["late".into()], "a@s", 1, 50);
        ins("late", 1, 50);
        settle_ticks(&c, "a@s", "late");
        assert_eq!(ticks("late"), 3);
        assert_eq!(ticks("mine"), 1);
        read_before(&c, "a@s", &["late".into()]);
        assert_eq!(ticks("mine"), 3);

        // the one-time repair: your own phone's receipts were kept as a chat with yourself
        ins("4", 0, 60);
        ins("5", 0, 70);
        crate::db::set_unread(&c, "a@s", 2).unwrap();
        save_receipt(&c, "me@s", &["4".into()], "me@s", 1, 61);
        repair_reads(&c, &["me@s".into()]).unwrap();
        assert_eq!(unread(), 1);
        assert_eq!(c.query_row("SELECT COUNT(*) FROM msg_receipts WHERE who = 'me@s'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let _ = std::fs::remove_file(&p);
    }
}

// ───────────── folders ─────────────

pub fn folders(conn: &Connection) -> Vec<String> {
    let Ok(mut st) = conn.prepare_cached("SELECT name FROM folders ORDER BY pos, name") else { return vec![] };
    st.query_map([], |r| r.get(0)).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default()
}

pub fn add_folder(conn: &Connection, name: &str) {
    let _ = conn.execute("INSERT OR IGNORE INTO folders(name, pos) VALUES(?1, (SELECT COALESCE(MAX(pos), 0) + 1 FROM folders))", params![name]);
}

pub fn rename_folder(conn: &Connection, old: &str, new: &str) {
    let _ = conn.execute("UPDATE folders SET name = ?2 WHERE name = ?1", params![old, new]);
    let _ = conn.execute("UPDATE chat_folders SET folder = ?2 WHERE folder = ?1", params![old, new]);
}

pub fn delete_folder(conn: &Connection, name: &str) {
    let _ = conn.execute("DELETE FROM folders WHERE name = ?1", params![name]);
    let _ = conn.execute("DELETE FROM chat_folders WHERE folder = ?1", params![name]);
}

/// chat → folders it's in
pub fn chat_folders(conn: &Connection) -> std::collections::HashMap<String, Vec<String>> {
    let mut m: std::collections::HashMap<String, Vec<String>> = Default::default();
    if let Ok(mut st) = conn.prepare_cached("SELECT chat, folder FROM chat_folders")
        && let Ok(it) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    {
        for (c, f) in it.flatten() {
            m.entry(c).or_default().push(f);
        }
    }
    m
}

pub fn set_chat_folder(conn: &Connection, chat: &str, folder: &str, on: bool) {
    let _ = if on {
        conn.execute("INSERT OR IGNORE INTO chat_folders(chat, folder) VALUES(?1, ?2)", params![chat, folder])
    } else {
        conn.execute("DELETE FROM chat_folders WHERE chat = ?1 AND folder = ?2", params![chat, folder])
    };
}

// ───────────── scheduled messages / reminders / quick replies ─────────────

pub fn schedule(conn: &Connection, chat: &str, text: &str, at: i64) {
    let _ = conn.execute("INSERT INTO scheduled(chat, text, at) VALUES(?1, ?2, ?3)", params![chat, text, at]);
}

/// (id, chat, text, at), soonest first; `chat` None = all chats
pub fn scheduled(conn: &Connection, chat: Option<&str>) -> Vec<(i64, String, String, i64)> {
    let Ok(mut st) = conn.prepare_cached("SELECT id, chat, text, at FROM scheduled WHERE (?1 IS NULL OR chat = ?1) ORDER BY at") else { return vec![] };
    st.query_map(params![chat], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default()
}

pub fn unschedule(conn: &Connection, id: i64) {
    let _ = conn.execute("DELETE FROM scheduled WHERE id = ?1", params![id]);
}

pub fn add_reminder(conn: &Connection, chat: &str, msg_id: &str, text: &str, at: i64) {
    let _ = conn.execute("INSERT INTO reminders(chat, msg_id, text, at) VALUES(?1, ?2, ?3, ?4)", params![chat, msg_id, text, at]);
}

/// Reminders that are due now (removed as they're returned): (chat, msg_id, text)
pub fn take_due_reminders(conn: &Connection, now: i64) -> Vec<(String, String, String)> {
    let Ok(mut st) = conn.prepare_cached("SELECT id, chat, msg_id, text FROM reminders WHERE at <= ?1") else { return vec![] };
    let rows: Vec<(i64, String, String, String)> = st.query_map(params![now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default();
    for r in &rows {
        let _ = conn.execute("DELETE FROM reminders WHERE id = ?1", params![r.0]);
    }
    rows.into_iter().map(|r| (r.1, r.2, r.3)).collect()
}

pub fn quick_replies(conn: &Connection) -> Vec<(String, String)> {
    let Ok(mut st) = conn.prepare_cached("SELECT key, text FROM quick_replies ORDER BY key") else { return vec![] };
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.filter_map(|r| r.ok()).collect()).unwrap_or_default()
}

pub fn set_quick_reply(conn: &Connection, key: &str, text: Option<&str>) {
    let _ = match text {
        Some(t) => conn.execute("INSERT OR REPLACE INTO quick_replies(key, text) VALUES(?1, ?2)", params![key, t]),
        None => conn.execute("DELETE FROM quick_replies WHERE key = ?1", params![key]),
    };
}
