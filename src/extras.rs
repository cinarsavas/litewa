//! Backend side of the v0.7 features: polls (store / vote / tally), pinned messages,
//! link previews, disappearing messages, blocking, groups (create / manage), privacy,
//! own profile picture and sticker-pack import.

use super::*;
use crate::db_extra as dx;
use whatsapp_rust::features::{GroupCreateOptions, GroupDescription, GroupParticipantOptions, GroupSubject, PollVoteCiphertext, PreviousDescription};

pub(super) enum Extra {
    PollVote { poll_id: String, payload: Vec<u8>, iv: Vec<u8> },
    Pin { id: String, on: bool },
    Timer(u32),
}

/// Message types that aren't shown as bubbles but change something.
pub(super) fn parse_extra(msg: &wa::Message) -> Option<Extra> {
    let m = msg.get_base_message();
    if let Some(u) = m.poll_update_message.as_option() {
        let poll_id = u.poll_creation_message_key.as_option().and_then(|k| k.id.clone())?;
        let v = u.vote.as_option()?;
        return Some(Extra::PollVote { poll_id, payload: v.enc_payload.clone()?, iv: v.enc_iv.clone()? });
    }
    if let Some(p) = m.pin_in_chat_message.as_option() {
        use wa::message::pin_in_chat_message::Type;
        let id = p.key.as_option().and_then(|k| k.id.clone())?;
        return Some(Extra::Pin { id, on: p.r#type != Some(Type::UnpinForAll) });
    }
    if let Some(p) = m.protocol_message.as_option() {
        use wa::message::protocol_message::Type;
        if p.r#type == Some(Type::EphemeralSetting) {
            return Some(Extra::Timer(p.ephemeral_expiration.unwrap_or(0)));
        }
    }
    None
}

pub(super) async fn handle_extra(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: &str, sender: &str, from_me: bool, ts: i64, extra: Extra) -> Result<()> {
    match extra {
        Extra::PollVote { poll_id, payload, iv } => {
            let voter = if from_me { my_jid(client) } else { sender.to_string() };
            dx::save_vote(&ctx.db.lock(), chat, &poll_id, &voter, ts, &payload, &iv)?;
            tally(ctx, client, chat, &poll_id).await?;
        }
        Extra::Pin { id, on } => {
            dx::set_pin(&ctx.db.lock(), chat, &id, on, ts)?;
            ctx.send(UiEvent::ChatChanged(chat.to_string()));
        }
        Extra::Timer(secs) => {
            dx::set_timer(&ctx.db.lock(), chat, secs, ts)?;
            system_line(ctx, chat, ts, &timer_text(secs, from_me))?;
        }
    }
    Ok(())
}

fn my_jid(client: &Arc<Client>) -> String {
    client.pn().map(|j| j.to_non_ad().to_string()).unwrap_or_default()
}

pub(super) fn timer_text(secs: u32, by_me: bool) -> String {
    let who = if by_me { "You" } else { "They" };
    if secs == 0 {
        format!("{who} turned off disappearing messages")
    } else {
        format!("{who} turned on disappearing messages: new messages disappear after {}", human_secs(secs))
    }
}

pub(crate) fn human_secs(secs: u32) -> String {
    match secs {
        0 => "off".into(),
        s if s % 86400 == 0 => format!("{} day{}", s / 86400, if s / 86400 == 1 { "" } else { "s" }),
        s if s % 3600 == 0 => format!("{} hours", s / 3600),
        s => format!("{} minutes", s / 60),
    }
}

/// A centred grey line in the chat ("… turned on disappearing messages").
fn system_line(ctx: &Arc<Ctx>, chat: &str, ts: i64, text: &str) -> Result<()> {
    let id = format!("sys-{ts}-{}", now());
    db::insert_message(
        &ctx.db.lock(),
        &NewMsg { chat, id: &id, sender: "", sender_raw: "", sender_name: "", from_me: false, ts, kind: "system", text, media: None, thumb: None, media_path: None, status: db::ST_SENT },
    )?;
    ctx.send(UiEvent::ChatChanged(chat.to_string()));
    Ok(())
}

/// Called after a visible message was stored: remember poll definitions, link previews and the
/// chat's disappearing timer (every message in such a chat carries it).
pub(super) fn store_extras(conn: &rusqlite::Connection, chat: &str, id: &str, creator: &str, ts: i64, msg: &wa::Message) {
    let m = msg.get_base_message();
    if let Some(p) = m.poll_creation_message.as_option().or(m.poll_creation_message_v3.as_option()) {
        let options: Vec<String> = p.options.iter().filter_map(|o| o.option_name.clone()).collect();
        let secret = msg
            .message_context_info
            .as_option()
            .and_then(|c| c.message_secret.clone())
            .or_else(|| m.message_context_info.as_option().and_then(|c| c.message_secret.clone()));
        let _ = dx::save_poll(conn, chat, id, creator, p.name.as_deref().unwrap_or(""), &options, p.selectable_options_count.unwrap_or(1), secret.as_deref());
    }
    if m.video_message.as_option().is_some_and(|v| v.gif_playback == Some(true)) {
        dx::mark_gif(conn, chat, id);
    }
    if let Some(x) = m.extended_text_message.as_option()
        && (x.title.is_some() || x.description.is_some())
    {
        let url = x.matched_text.clone().unwrap_or_default();
        let _ = dx::save_preview(
            conn,
            chat,
            id,
            &dx::LinkPreview { url, title: x.title.clone().unwrap_or_default(), descr: x.description.clone().unwrap_or_default(), thumb: x.jpeg_thumbnail.clone() },
        );
    }
    if let Some(exp) = context_info(m).and_then(|c| c.expiration)
        && exp > 0
        && dx::timer(conn, chat) != exp
    {
        let _ = dx::set_timer(conn, chat, exp, ts);
    }
}

/// Recount a poll from all stored (encrypted) votes, plus our own local choice.
pub(super) async fn tally(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: &str, poll_id: &str) -> Result<()> {
    let (poll, votes) = {
        let conn = ctx.db.lock();
        (dx::get_poll(&conn, chat, poll_id), dx::votes(&conn, chat, poll_id)?)
    };
    let Some(poll) = poll else { return Ok(()) };
    let mut results: Vec<(String, Vec<String>)> = poll.options.iter().map(|o| (o.clone(), vec![])).collect();
    if let Some(secret) = &poll.secret {
        let creator: Jid = poll.creator.parse().map_err(|e| anyhow!("{e:?}"))?;
        let jids: Vec<Jid> = votes.iter().filter_map(|(v, _, _)| v.parse().ok()).collect();
        let cts: Vec<(&Jid, PollVoteCiphertext<'_>)> = jids.iter().zip(votes.iter()).map(|(j, (_, p, iv))| (j, PollVoteCiphertext { enc_payload: p, enc_iv: iv })).collect();
        match client.polls().aggregate_votes(&poll.options, &cts, secret, poll_id, &creator).await {
            Ok(r) => {
                for o in r {
                    if let Some(slot) = results.iter_mut().find(|x| x.0 == o.name) {
                        slot.1 = o.voters;
                    }
                }
            }
            Err(e) => log::info!("poll {poll_id}: {e:?}"),
        }
    }
    // our own vote from this device (our sent vote never comes back to us)
    let me = my_jid(client);
    let mine = db::kv_get(&ctx.db.lock(), &format!("myvote:{chat}:{poll_id}"));
    if let Some(mine) = mine {
        let picks: Vec<&str> = mine.split('\n').filter(|s| !s.is_empty()).collect();
        for (opt, voters) in results.iter_mut() {
            voters.retain(|v| v.split('@').next() != me.split('@').next());
            if picks.contains(&opt.as_str()) {
                voters.push(me.clone());
            }
        }
    }
    dx::set_results(&ctx.db.lock(), chat, poll_id, &results)?;
    ctx.send(UiEvent::ChatChanged(chat.to_string()));
    Ok(())
}

pub(super) async fn vote(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, poll_id: String, options: Vec<String>) -> Result<()> {
    let poll = dx::get_poll(&ctx.db.lock(), &chat, &poll_id).ok_or_else(|| anyhow!("unknown poll"))?;
    let secret = poll.secret.clone().ok_or_else(|| anyhow!("this poll can't be voted on from here (missing its key)"))?;
    let creator: Jid = poll.creator.parse().map_err(|e| anyhow!("{e:?}"))?;
    let to: Jid = chat.parse().map_err(|e| anyhow!("{e:?}"))?;
    db::kv_set(&ctx.db.lock(), &format!("myvote:{chat}:{poll_id}"), &options.join("\n"))?;
    tally(ctx, client, &chat, &poll_id).await?;
    client.polls().vote(to, &poll_id, &creator, &secret, &options).await.map_err(|e| anyhow!("vote: {e:?}"))?;
    Ok(())
}

pub(super) async fn pin(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, id: String, on: bool, days: u32) -> Result<()> {
    let key = message_key(ctx, client, &chat, &id)?;
    let to: Jid = chat.parse().map_err(|e| anyhow!("{e:?}"))?;
    use wa::message::pin_in_chat_message::Type;
    let msg = wa::Message {
        pin_in_chat_message: MessageField::some(wa::message::PinInChatMessage {
            key: MessageField::some(key),
            r#type: Some(if on { Type::PinForAll } else { Type::UnpinForAll }),
            sender_timestamp_ms: Some(chrono::Utc::now().timestamp_millis()),
        }),
        message_context_info: MessageField::some(wa::MessageContextInfo { message_add_on_duration_in_secs: on.then_some(days.max(1) * 86400), ..Default::default() }),
        ..Default::default()
    };
    client.send_message(to, msg).await.map_err(|e| anyhow!("pin: {e}"))?;
    dx::set_pin(&ctx.db.lock(), &chat, &id, on, now())?;
    ctx.send(UiEvent::ChatChanged(chat));
    Ok(())
}

pub(super) async fn set_timer(ctx: &Arc<Ctx>, client: &Arc<Client>, chat: String, secs: u32) -> Result<()> {
    let to: Jid = chat.parse().map_err(|e| anyhow!("{e:?}"))?;
    if to.is_group() {
        client.groups().set_ephemeral(to, secs).await.map_err(|e| anyhow!("{e:?}"))?;
    } else {
        use wa::message::protocol_message::Type;
        let msg = wa::Message {
            protocol_message: MessageField::some(wa::message::ProtocolMessage { r#type: Some(Type::EphemeralSetting), ephemeral_expiration: Some(secs), ..Default::default() }),
            ..Default::default()
        };
        client.send_message(to, msg).await.map_err(|e| anyhow!("{e}"))?;
    }
    dx::set_timer(&ctx.db.lock(), &chat, secs, now())?;
    system_line(ctx, &chat, now(), &timer_text(secs, true))?;
    Ok(())
}

/// Delete expired disappearing messages every minute.
pub(super) fn spawn_expiry(ctx: Arc<Ctx>) {
    tokio::spawn(async move {
        loop {
            let changed = dx::expire_messages(&ctx.db.lock(), now()).unwrap_or_default();
            for c in changed {
                ctx.send(UiEvent::ChatChanged(c));
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
}

pub(super) async fn block(ctx: &Arc<Ctx>, client: &Arc<Client>, jid: String, on: bool) -> Result<()> {
    let j: Jid = jid.parse().map_err(|e| anyhow!("{e:?}"))?;
    if on {
        client.blocking().block(&j).await.map_err(|e| anyhow!("{e:?}"))?;
    } else {
        client.blocking().unblock(&j).await.map_err(|e| anyhow!("{e:?}"))?;
    }
    dx::set_blocked(&ctx.db.lock(), &jid, on)?;
    ctx.send(UiEvent::Blocked(dx::blocked(&ctx.db.lock())));
    ctx.send(UiEvent::Toast(if on { "Blocked".into() } else { "Unblocked".into() }));
    Ok(())
}

pub(super) async fn sync_blocklist(ctx: &Arc<Ctx>, client: &Arc<Client>) -> Result<()> {
    let list = client.blocking().get_blocklist().await.map_err(|e| anyhow!("{e:?}"))?;
    let mut jids = vec![];
    for e in list {
        jids.push(norm(client, &e.jid).await.to_non_ad().to_string());
    }
    dx::replace_blocked(&ctx.db.lock(), &jids)?;
    ctx.send(UiEvent::Blocked(jids));
    Ok(())
}

/// Square-crop + downscale to a JPEG WhatsApp accepts for profile pictures.
fn profile_jpeg(path: &Path) -> Result<Vec<u8>> {
    let img = image::open(path)?;
    let s = img.width().min(img.height());
    let img = img.crop_imm((img.width() - s) / 2, (img.height() - s) / 2, s, s).resize_exact(640, 640, image::imageops::FilterType::Lanczos3);
    let mut out = std::io::Cursor::new(vec![]);
    img.to_rgb8().write_to(&mut out, image::ImageFormat::Jpeg)?;
    Ok(out.into_inner())
}

pub(super) async fn set_my_photo(ctx: &Arc<Ctx>, client: &Arc<Client>, path: Option<PathBuf>) -> Result<()> {
    match path {
        Some(p) => {
            let jpg = tokio::task::spawn_blocking(move || profile_jpeg(&p)).await??;
            client.profile().set_profile_picture(jpg).await.map_err(|e| anyhow!("{e:?}"))?;
        }
        None => {
            client.profile().remove_profile_picture().await.map_err(|e| anyhow!("{e:?}"))?;
        }
    }
    if let Some(me) = client.pn() {
        let j = me.to_non_ad().to_string();
        let _ = db::expire_avatar(&ctx.db.lock(), &j);
        ctx.send(UiEvent::AvatarExpired(j));
    }
    ctx.send(UiEvent::Toast("Profile photo updated".into()));
    Ok(())
}

pub(super) async fn create_group(ctx: &Arc<Ctx>, client: &Arc<Client>, name: String, members: Vec<String>, photo: Option<PathBuf>) -> Result<()> {
    let mut opts = GroupCreateOptions::new(name.clone());
    opts.participants = members.iter().filter_map(|m| m.parse::<Jid>().ok()).map(GroupParticipantOptions::new).collect();
    let res = client.groups().create_group(opts).await.map_err(|e| anyhow!("{e:?}"))?;
    let jid = res.metadata.id.clone();
    let js = jid.to_string();
    {
        let conn = ctx.db.lock();
        db::ensure_chat(&conn, &js, &js, true)?;
        db::set_chat_name(&conn, &js, &name)?;
        db::touch_chat(&conn, &js, now(), "You created this group", 0)?;
    }
    if let Some(p) = photo {
        let jpg = tokio::task::spawn_blocking(move || profile_jpeg(&p)).await??;
        if let Err(e) = client.groups().set_profile_picture(jid.clone(), jpg).await {
            log::warn!("group photo: {e:?}");
        }
    }
    ctx.send(UiEvent::ChatsChanged);
    ctx.send(UiEvent::OpenChat(js));
    Ok(())
}

#[derive(Debug)]
pub enum GroupEdit {
    Subject(String),
    Description(String),
    Photo(PathBuf),
    Add(Vec<String>),
    Remove(Vec<String>),
    Promote(Vec<String>),
    Demote(Vec<String>),
    Announce(bool),
    Locked(bool),
    Leave,
    InviteLink(bool),
}

pub(super) async fn edit_group(ctx: &Arc<Ctx>, client: &Arc<Client>, jid_s: String, edit: GroupEdit) -> Result<()> {
    let jid: Jid = jid_s.parse().map_err(|e| anyhow!("{e:?}"))?;
    let g = client.groups();
    let jids = |v: &[String]| v.iter().filter_map(|s| s.parse::<Jid>().ok()).collect::<Vec<_>>();
    let e = |e: whatsapp_rust::features::GroupError| anyhow!("{e:?}");
    match edit {
        GroupEdit::Subject(s) => {
            g.set_subject(jid.clone(), GroupSubject::new(s.clone())?).await.map_err(e)?;
            db::set_chat_name(&ctx.db.lock(), &jid_s, &s)?;
            ctx.send(UiEvent::ChatsChanged);
        }
        GroupEdit::Description(d) => {
            let desc = if d.trim().is_empty() { None } else { Some(GroupDescription::new(d)?) };
            g.set_description(jid.clone(), desc, PreviousDescription::Resolve).await.map_err(e)?;
        }
        GroupEdit::Photo(p) => {
            let jpg = tokio::task::spawn_blocking(move || profile_jpeg(&p)).await??;
            g.set_profile_picture(jid.clone(), jpg).await.map_err(e)?;
            let _ = db::expire_avatar(&ctx.db.lock(), &jid_s);
            ctx.send(UiEvent::AvatarExpired(jid_s.clone()));
        }
        GroupEdit::Add(v) => {
            g.add_participants(jid.clone(), &jids(&v)).await.map_err(e)?;
        }
        GroupEdit::Remove(v) => {
            g.remove_participants(jid.clone(), &jids(&v)).await.map_err(e)?;
        }
        GroupEdit::Promote(v) => {
            g.promote_participants(jid.clone(), &jids(&v)).await.map_err(e)?;
        }
        GroupEdit::Demote(v) => {
            g.demote_participants(jid.clone(), &jids(&v)).await.map_err(e)?;
        }
        GroupEdit::Announce(on) => g.set_announce(jid.clone(), on).await.map_err(e)?,
        GroupEdit::Locked(on) => g.set_locked(jid.clone(), on).await.map_err(e)?,
        GroupEdit::Leave => {
            g.leave(jid.clone()).await.map_err(e)?;
            ctx.send(UiEvent::Toast("You left the group".into()));
            return Ok(());
        }
        GroupEdit::InviteLink(reset) => {
            let code = g.get_invite_link(jid.clone(), reset).await.map_err(e)?;
            let link = if code.starts_with("http") { code } else { format!("https://chat.whatsapp.com/{code}") };
            ctx.send(UiEvent::InviteLink(link));
            return Ok(());
        }
    }
    // refresh the info panel
    let _ = fetch_group(ctx, client, &jid).await;
    Ok(())
}

pub(super) async fn fetch_privacy(ctx: &Arc<Ctx>, client: &Arc<Client>) -> Result<()> {
    let r = client.fetch_privacy_settings().await.map_err(|e| anyhow!("{e:?}"))?;
    let list = r.settings.iter().map(|s| (format!("{:?}", s.category), format!("{:?}", s.value))).collect();
    ctx.send(UiEvent::Privacy(list));
    Ok(())
}

pub(super) async fn set_privacy(ctx: &Arc<Ctx>, client: &Arc<Client>, cat: String, val: String) -> Result<()> {
    use whatsapp_rust::wacore::iq::privacy::{PrivacyCategory as C, PrivacyValue as V};
    let c = match cat.as_str() {
        "Last" => C::Last,
        "Online" => C::Online,
        "Profile" => C::Profile,
        "Status" => C::Status,
        "GroupAdd" => C::GroupAdd,
        "ReadReceipts" => C::ReadReceipts,
        "CallAdd" => C::CallAdd,
        _ => return Err(anyhow!("unknown setting {cat}")),
    };
    let v = match val.as_str() {
        "All" => V::All,
        "Contacts" => V::Contacts,
        "None" => V::None,
        "MatchLastSeen" => V::MatchLastSeen,
        "Known" => V::Known,
        _ => return Err(anyhow!("unknown value {val}")),
    };
    client.set_privacy_setting(c, v).await.map_err(|e| anyhow!("{e:?}"))?;
    fetch_privacy(ctx, client).await
}

/// Import a sticker pack: a folder, or a .zip / .wastickers file of images. Each becomes a
/// 512×512 WebP under 100 KB (the size WhatsApp expects), stored under media/packs/<id>/.
pub(super) fn import_pack(ctx: &Arc<Ctx>, path: PathBuf) -> Result<usize> {
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Sticker pack".into());
    let mut images: Vec<Vec<u8>> = vec![];
    if path.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&path)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        files.sort();
        for f in files {
            let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if matches!(ext.as_str(), "webp" | "png" | "jpg" | "jpeg" | "gif") {
                images.push(std::fs::read(&f)?);
            }
        }
    } else {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&path)?)?;
        let mut names: Vec<String> = (0..zip.len()).filter_map(|i| zip.by_index(i).ok().map(|f| f.name().to_string())).collect();
        names.sort();
        for n in names {
            let l = n.to_lowercase();
            if (l.ends_with(".webp") || l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg")) && !l.contains("tray") {
                let mut f = zip.by_name(&n)?;
                let mut b = vec![];
                std::io::Read::read_to_end(&mut f, &mut b)?;
                images.push(b);
            }
        }
    }
    if images.is_empty() {
        return Err(anyhow!("no images found in that pack"));
    }
    let dir = ctx.media_dir.join("packs").join(format!("{}", now()));
    std::fs::create_dir_all(&dir)?;
    let mut paths = vec![];
    for (i, b) in images.iter().enumerate() {
        let Ok(img) = image::load_from_memory(b) else { continue };
        // fit into 512×512, transparent padding
        let img = img.resize(512, 512, image::imageops::FilterType::Lanczos3).to_rgba8();
        let mut canvas = image::RgbaImage::new(512, 512);
        image::imageops::overlay(&mut canvas, &img, ((512 - img.width()) / 2) as i64, ((512 - img.height()) / 2) as i64);
        let mut q = 90.0;
        let bytes = loop {
            let mem = webp::Encoder::from_rgba(canvas.as_raw(), 512, 512).encode(q);
            if mem.len() <= 100 * 1024 || q <= 20.0 {
                break mem.to_vec();
            }
            q -= 10.0;
        };
        let p = dir.join(format!("{i:03}.webp"));
        std::fs::write(&p, bytes)?;
        paths.push(p.to_string_lossy().to_string());
    }
    dx::add_pack(&ctx.db.lock(), &name, &paths, now())?;
    ctx.send(UiEvent::StickersChanged);
    Ok(paths.len())
}

/// Title / description / image of a web page (OpenGraph tags), for link previews.
pub(super) fn fetch_link_preview(url: &str) -> Result<dx::LinkPreview> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(6))).build().new_agent();
    let mut resp = agent.get(url).header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) LiteWA link preview").call().map_err(|e| anyhow!("{e}"))?;
    let html = resp.body_mut().with_config().limit(1_500_000).read_to_string().map_err(|e| anyhow!("{e}"))?;
    let head = &html[..html.len().min(300_000)];
    let meta = |prop: &str| -> Option<String> {
        // <meta property="og:title" content="...">, in either attribute order
        let lower = head.to_ascii_lowercase();
        let mut from = 0;
        while let Some(i) = lower[from..].find("<meta") {
            let start = from + i;
            let end = lower[start..].find('>').map(|e| start + e).unwrap_or(lower.len());
            let tag = &head[start..end];
            let tl = &lower[start..end];
            if (tl.contains(&format!("\"{prop}\"")) || tl.contains(&format!("'{prop}'")))
                && let Some(ci) = tl.find("content=") {
                    let rest = &tag[ci + 8..];
                    let q = rest.chars().next().unwrap_or('"');
                    if q == '"' || q == '\'' {
                        let v = &rest[1..];
                        if let Some(e) = v.find(q) {
                            return Some(html_unescape(&v[..e]));
                        }
                    }
                }
            from = end;
        }
        None
    };
    let title = meta("og:title")
        .or_else(|| meta("twitter:title"))
        .or_else(|| {
            let l = head.to_ascii_lowercase();
            let s = l.find("<title")?;
            let s2 = l[s..].find('>')? + s + 1;
            let e = l[s2..].find("</title")? + s2;
            Some(html_unescape(head[s2..e].trim()))
        })
        .unwrap_or_default();
    let descr = meta("og:description").or_else(|| meta("description")).or_else(|| meta("twitter:description")).unwrap_or_default();
    let thumb = meta("og:image").or_else(|| meta("twitter:image")).and_then(|img| {
        let img = if img.starts_with("//") { format!("https:{img}") } else if img.starts_with('/') { format!("{}{}", origin_of(url), img) } else { img };
        let mut r = agent.get(&img).call().ok()?;
        let b = r.body_mut().with_config().limit(4_000_000).read_to_vec().ok()?;
        let im = image::load_from_memory(&b).ok()?.thumbnail(320, 320);
        let mut out = std::io::Cursor::new(vec![]);
        im.to_rgb8().write_to(&mut out, image::ImageFormat::Jpeg).ok()?;
        Some(out.into_inner())
    });
    if title.is_empty() && descr.is_empty() {
        return Err(anyhow!("no preview"));
    }
    Ok(dx::LinkPreview { url: url.to_string(), title, descr, thumb })
}

fn origin_of(url: &str) -> String {
    let after = url.find("://").map(|i| i + 3).unwrap_or(0);
    let end = url[after..].find('/').map(|i| after + i).unwrap_or(url.len());
    url[..end].to_string()
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ")
}
