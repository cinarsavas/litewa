//! Searching runs on its own thread with its own database connection, so typing in a
//! search box never blocks the window (big histories made the whole app freeze).

use super::*;
use parking_lot::Mutex;
use std::sync::mpsc;

pub(super) enum Found {
    All(String, Vec<db::SearchHit>),
    InChat(String, String, Vec<(String, i64)>),
}

pub(super) struct Searcher {
    tx: mpsc::Sender<(String, Option<String>)>,
    pub out: Arc<Mutex<Option<Found>>>,
}

impl Searcher {
    pub fn new(path: Option<PathBuf>, ctx: egui::Context) -> Searcher {
        let (tx, rx) = mpsc::channel::<(String, Option<String>)>();
        let out: Arc<Mutex<Option<Found>>> = Default::default();
        let o2 = out.clone();
        std::thread::Builder::new()
            .name("search".into())
            .spawn(move || {
                let Some(conn) = path.and_then(|p| db::open(&p).ok()) else { return };
                while let Ok(mut job) = rx.recv() {
                    // debounce: wait for typing to settle, keep only the newest query
                    std::thread::sleep(Duration::from_millis(140));
                    while let Ok(j) = rx.try_recv() {
                        job = j;
                    }
                    let (q, chat) = job;
                    let found = match chat {
                        None => Found::All(q.clone(), if q.chars().count() >= 2 { db::search(&conn, &q, 60).unwrap_or_default() } else { vec![] }),
                        Some(c) => {
                            let hits = if q.chars().count() >= 2 { db::search_in_chat(&conn, &c, &q).unwrap_or_default() } else { vec![] };
                            Found::InChat(q.clone(), c, hits)
                        }
                    };
                    *o2.lock() = Some(found);
                    ctx.request_repaint();
                }
            })
            .ok();
        Searcher { tx, out }
    }

    pub fn ask(&self, query: &str, chat: Option<&str>) {
        let _ = self.tx.send((query.to_string(), chat.map(str::to_string)));
    }
}

impl App {
    /// Pick up results of the chat-list search.
    pub(super) fn take_search_results(&mut self) {
        let mut out = self.searcher.out.lock();
        if let Some(Found::All(q, _)) = &*out
            && *q == self.search_ran
            && let Some(Found::All(_, hits)) = out.take()
        {
            self.hits = hits;
            // locked chats' messages only turn up inside Locked chats
            let (locked, inside) = (self.locked_chats.clone(), self.show_locked);
            drop(out);
            self.hits.retain(|h| locked.contains(&h.chat) == inside);
        }
    }
}
