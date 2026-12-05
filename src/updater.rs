//! Updates from GitHub releases (github.com/cinarsavas/litewa): check the latest release, download
//! its LiteWA.exe next to the running one, swap them (Windows lets a running .exe be renamed),
//! and start the new version.

use parking_lot::Mutex;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

const REPO: &str = "cinarsavas/litewa";
const ASSET: &str = "LiteWA.exe";

#[derive(Clone, Debug, Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available { version: String, url: String, notes: String, size: u64 },
    Downloading { version: String, done: u64, total: u64 },
    /// downloaded and swapped in: restart to use it
    Ready { version: String },
    Error(String),
}

pub type Shared = Arc<Mutex<State>>;

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// "v0.7.10" → (0, 7, 10)
fn parse(v: &str) -> (u32, u32, u32) {
    let mut it = v.trim().trim_start_matches(['v', 'V']).split(['.', '-']).map(|x| x.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn newer(remote: &str, local: &str) -> bool {
    parse(remote) > parse(local)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(600))).build().into()
}

/// Ask GitHub for the latest release (background thread).
pub fn check(st: Shared, repaint: impl Fn() + Send + 'static) {
    {
        let mut s = st.lock();
        if matches!(*s, State::Checking | State::Downloading { .. } | State::Ready { .. }) {
            return;
        }
        *s = State::Checking;
    }
    std::thread::spawn(move || {
        let r = (|| -> anyhow::Result<State> {
            let mut resp = agent()
                .get(&format!("https://api.github.com/repos/{REPO}/releases/latest"))
                .header("User-Agent", "LiteWA-updater")
                .header("Accept", "application/vnd.github+json")
                .call()?;
            let body = resp.body_mut().read_to_string()?;
            let v: serde_json::Value = serde_json::from_str(&body)?;
            let tag = v["tag_name"].as_str().unwrap_or("").to_string();
            if !newer(&tag, current()) {
                return Ok(State::UpToDate);
            }
            let asset = v["assets"].as_array().and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(ASSET))).ok_or_else(|| anyhow::anyhow!("the new release has no {ASSET}"))?;
            Ok(State::Available {
                version: tag.trim_start_matches('v').to_string(),
                url: asset["browser_download_url"].as_str().unwrap_or("").to_string(),
                notes: v["body"].as_str().unwrap_or("").to_string(),
                size: asset["size"].as_u64().unwrap_or(0),
            })
        })();
        *st.lock() = match r {
            Ok(s) => s,
            Err(e) => {
                log::warn!("update check: {e:#}");
                State::Error(format!("Couldn't check for updates: {e}"))
            }
        };
        repaint();
    });
}

fn exe() -> anyhow::Result<PathBuf> {
    Ok(std::env::current_exe()?.canonicalize().unwrap_or(std::env::current_exe()?))
}

/// Download the new LiteWA.exe and put it in place of this one.
pub fn install(st: Shared, repaint: impl Fn() + Send + 'static) {
    let State::Available { version, url, size, .. } = st.lock().clone() else { return };
    *st.lock() = State::Downloading { version: version.clone(), done: 0, total: size };
    std::thread::spawn(move || {
        let r = (|| -> anyhow::Result<()> {
            let me = exe()?;
            let dir = me.parent().ok_or_else(|| anyhow::anyhow!("no folder"))?.to_path_buf();
            let new = dir.join("LiteWA.exe.new");
            let mut resp = agent().get(&url).header("User-Agent", "LiteWA-updater").call()?;
            let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(size);
            let mut rd = resp.body_mut().with_config().limit(1 << 30).reader();
            let mut f = std::fs::File::create(&new)?;
            let mut buf = vec![0u8; 256 * 1024];
            let mut done = 0u64;
            let mut last = std::time::Instant::now();
            loop {
                let n = rd.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                f.write_all(&buf[..n])?;
                done += n as u64;
                if last.elapsed().as_millis() > 100 {
                    *st.lock() = State::Downloading { version: version.clone(), done, total };
                    repaint();
                    last = std::time::Instant::now();
                }
            }
            f.flush()?;
            drop(f);
            if total > 0 && done < total {
                anyhow::bail!("download cut short ({done} of {total} bytes)");
            }
            // sanity: a Windows program
            let mut head = [0u8; 2];
            std::fs::File::open(&new)?.read_exact(&mut head)?;
            if &head != b"MZ" {
                anyhow::bail!("the download isn't a Windows program");
            }
            let old = dir.join("LiteWA.exe.old");
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&me, &old)?;
            if let Err(e) = std::fs::rename(&new, &me) {
                let _ = std::fs::rename(&old, &me);
                return Err(e.into());
            }
            Ok(())
        })();
        *st.lock() = match r {
            Ok(()) => State::Ready { version },
            Err(e) => {
                log::warn!("update: {e:#}");
                State::Error(format!("Update failed: {e}"))
            }
        };
        repaint();
    });
}

/// Start the (new) exe and quit this one (same account; hidden in the tray if we were).
pub fn restart(hidden: bool) {
    if let Ok(me) = exe() {
        let mut args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--updated" && a != "--hidden").collect();
        args.push("--updated".into());
        if hidden {
            args.push("--hidden".into());
        }
        let _ = std::process::Command::new(me).args(args).spawn();
    }
    std::process::exit(0);
}

/// Leftovers of the last update.
pub fn cleanup() {
    if let Ok(me) = exe()
        && let Some(dir) = me.parent()
    {
        let _ = std::fs::remove_file(dir.join("LiteWA.exe.old"));
        let _ = std::fs::remove_file(dir.join("LiteWA.exe.new"));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        assert!(super::newer("v0.7.3", "0.7.2"));
        assert!(super::newer("v0.10.0", "0.9.9"));
        assert!(!super::newer("v0.7.2", "0.7.2"));
        assert!(!super::newer("v0.7.1", "0.7.2"));
    }
}
