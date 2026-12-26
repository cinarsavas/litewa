//! Voice notes to text, entirely on this PC: OpenAI's Whisper model run by whisper.cpp. Both are
//! downloaded once, when you ask for it, and checked against known checksums before use.

use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use sha2::Digest;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const PROGRAM_URL: &str = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip";
const PROGRAM_SHA: &str = "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b";
const PROGRAM_SIZE: u64 = 9_168_428;
/// "small": the smallest one that is good at Turkish
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin";
const MODEL_SHA: &str = "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb";
const MODEL_SIZE: u64 = 190_085_487;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Missing,
    /// 0..1
    Downloading(f32),
    Ready,
    Failed(String),
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);

fn dir() -> PathBuf {
    #[cfg(feature = "demo")]
    if let Some(d) = crate::DATA_DIR.get() {
        return d.join("whisper");
    }
    dirs::data_dir().unwrap_or_default().join("LiteWA").join("whisper")
}
fn model() -> PathBuf {
    dir().join("ggml-small-q5_1.bin")
}
fn program() -> PathBuf {
    dir().join("whisper-cli.exe")
}

pub fn status() -> Status {
    STATUS.lock().get_or_insert_with(|| if program().is_file() && model().is_file() { Status::Ready } else { Status::Missing }).clone()
}

/// Is this file of the zip needed? (it also holds demos, tests and other programs)
fn wanted(name: &str) -> bool {
    name == "whisper-cli.exe" || name == "whisper.dll" || (name.starts_with("ggml") && name.ends_with(".dll"))
}

/// Downloads to `to`, but only puts the file there when its checksum is right.
fn fetch(url: &str, sha: &str, to: &Path, mut progress: impl FnMut(u64)) -> Result<()> {
    let part = to.with_extension("part");
    let res = (|| {
        // Windows' own list of trusted certificates: the built-in one doesn't know every issuer
        let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().tls_config(tls).build());
        let mut r = agent.get(url).call().map_err(|e| anyhow!("download: {e}"))?.into_body().into_reader();
        let mut f = std::fs::File::create(&part)?;
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; 128 * 1024];
        let mut done = 0u64;
        loop {
            let n = r.read(&mut buf).context("the download was interrupted")?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            f.write_all(&buf[..n])?;
            done += n as u64;
            progress(done);
        }
        f.flush()?;
        drop(f);
        let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != sha {
            bail!("the downloaded file isn't the expected one, so it wasn't used");
        }
        std::fs::rename(&part, to)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    res
}

fn install_now(tick: &dyn Fn(f32)) -> Result<()> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        bail!("only available on 64-bit Windows");
    }
    std::fs::create_dir_all(dir())?;
    let total = (PROGRAM_SIZE + MODEL_SIZE) as f32;
    if !program().is_file() {
        let zip = dir().join("whisper.zip");
        fetch(PROGRAM_URL, PROGRAM_SHA, &zip, |n| tick(n as f32 / total))?;
        let mut z = zip::ZipArchive::new(std::fs::File::open(&zip)?)?;
        // the program itself goes last: if it's there, everything it needs is too
        let mut exe = None;
        for i in 0..z.len() {
            let mut f = z.by_index(i)?;
            // only the bare file name, so nothing can land outside our folder
            let Some(name) = Path::new(f.name()).file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
            if f.is_file() && wanted(&name) {
                let mut b = vec![];
                f.read_to_end(&mut b)?;
                if name == "whisper-cli.exe" { exe = Some(b) } else { std::fs::write(dir().join(&name), b)? }
            }
        }
        std::fs::write(program(), exe.ok_or_else(|| anyhow!("whisper-cli.exe is missing from the download"))?)?;
        let _ = std::fs::remove_file(&zip);
    }
    if !model().is_file() {
        fetch(MODEL_URL, MODEL_SHA, &model(), |n| tick((PROGRAM_SIZE + n) as f32 / total))?;
    }
    Ok(())
}

/// Starts the download in the background; follow it with `status`.
pub fn install(repaint: Arc<dyn Fn() + Send + Sync>) {
    {
        let mut s = STATUS.lock();
        if matches!(*s, Some(Status::Downloading(_))) {
            return;
        }
        *s = Some(Status::Downloading(0.0));
    }
    std::thread::spawn(move || {
        let last = Mutex::new(-1.0f32);
        let res = install_now(&|k| {
            let mut l = last.lock();
            if k - *l > 0.005 {
                *l = k;
                *STATUS.lock() = Some(Status::Downloading(k.min(1.0)));
                repaint();
            }
        });
        *STATUS.lock() = Some(match res {
            Ok(()) => Status::Ready,
            Err(e) => {
                log::warn!("transcription setup: {e:#}");
                Status::Failed(format!("{e:#}"))
            }
        });
        repaint();
    });
}

/// Deletes the program and the model.
pub fn remove() {
    let _ = std::fs::remove_dir_all(dir());
    *STATUS.lock() = None;
}

fn wav(pcm: &[i16]) -> Vec<u8> {
    let n = pcm.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + n as usize);
    b.extend(b"RIFF");
    b.extend((36 + n).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes()); // PCM
    b.extend(1u16.to_le_bytes()); // mono
    b.extend(16_000u32.to_le_bytes());
    b.extend(32_000u32.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend(n.to_le_bytes());
    b.extend(pcm.iter().flat_map(|s| s.to_le_bytes()));
    b
}

/// Whisper's marks for sounds without words, and stray line breaks.
fn tidy(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !(l.starts_with('[') && l.ends_with(']')) && !(l.starts_with('(') && l.ends_with(')')))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 16 kHz mono → text. `lang`: "auto", "tr", "en", …
pub fn run(pcm: &[i16], lang: &str) -> Result<String> {
    // one at a time: each run uses most of the processor
    static BUSY: Mutex<()> = Mutex::new(());
    let _one = BUSY.lock();
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let file = std::env::temp_dir().join(format!("litewa-voice-{}-{}.wav", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::write(&file, wav(pcm))?;
    let threads = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(4).clamp(2, 8);
    let mut c = std::process::Command::new(program());
    c.current_dir(dir()).arg("-m").arg(model()).arg("-f").arg(&file).args(["-l", lang, "-nt", "-np", "-t", &threads.to_string()]);
    c.stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // no console window
    }
    let out = c.output();
    let _ = std::fs::remove_file(&file);
    let out = out.context("couldn't start the transcriber")?;
    if !out.status.success() {
        log::warn!("whisper: {} {}", out.status, String::from_utf8_lossy(&out.stderr));
        bail!("the transcriber stopped with an error");
    }
    Ok(tidy(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_words_are_kept() {
        assert_eq!(tidy("\n Merhaba, nasılsın?\n [BLANK_AUDIO]\n (müzik)\n İyi misin?\n"), "Merhaba, nasılsın? İyi misin?");
        assert_eq!(tidy(" [BLANK_AUDIO] "), "");
    }

    #[test]
    fn takes_only_what_it_needs_from_the_zip() {
        assert!(wanted("whisper-cli.exe") && wanted("whisper.dll") && wanted("ggml-cpu-haswell.dll"));
        assert!(!wanted("main.exe") && !wanted("SDL2.dll") && !wanted("whisper-server.exe"));
    }

    #[test]
    fn wav_header() {
        let w = wav(&[1, -1]);
        assert_eq!(w.len(), 48);
        assert_eq!(&w[40..44], &4u32.to_le_bytes());
    }
}
