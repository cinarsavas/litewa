#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// whatsapp-rust's instrumented async fns need a deeper recursion limit.
#![recursion_limit = "512"]

mod audio;
mod dsp;
#[cfg_attr(not(windows), path = "mf_none.rs")]
mod mf;
mod player;
mod sound;
mod backend;
mod claude;
mod db;
mod db_extra;
mod transcribe;
mod tray;
mod ui;
mod updater;
mod video;
mod voice;

use eframe::egui;
use std::sync::{Arc, mpsc};

/// This account's data folder (set once at startup).
pub static DATA_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--updated") {
        // the old version is still closing: let it let go of its files first
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }
    updater::cleanup();
    let account = args.iter().position(|a| a == "--account").and_then(|i| args.get(i + 1)).cloned().filter(|a| a != "Main");
    let mut data_dir = dirs::data_dir()
        .unwrap_or_else(|| std::env::current_dir().unwrap())
        .join("LiteWA");
    // extra accounts live in their own folder (own session, own cache)
    if let Some(a) = &account {
        data_dir = data_dir.join("accounts").join(a);
    }
    // LITEWA_SCREENSHOT=<folder>: work on a made-up copy that never connects to WhatsApp
    // (README screenshots, trying out changes to the UI)
    let demo = std::env::var_os("LITEWA_SCREENSHOT").map(std::path::PathBuf::from).filter(|p| p.is_absolute());
    if let Some(d) = &demo {
        data_dir = d.clone();
    }
    let title = match &account {
        Some(a) => format!("LiteWA · {a}"),
        None => "LiteWA".to_string(),
    };
    std::fs::create_dir_all(&data_dir)?;
    let _ = DATA_DIR.set(data_dir.clone());

    // Log to a file (no console in release builds on Windows).
    let log_file = std::fs::File::create(data_dir.join("litewa.log"))?;
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,whatsapp_rust=warn,wacore=warn"))
        .target(env_logger::Target::Pipe(Box::new(log_file)))
        .init();

    let shared = Arc::new(backend::Shared::default());
    voice::register_call_decoder();
    let (ui_tx, ui_rx) = mpsc::channel();
    let cmd_tx = if demo.is_some() {
        std::mem::forget(ui_tx);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || while rx.blocking_recv().is_some() {});
        tx
    } else {
        backend::start(data_dir.clone(), shared.clone(), ui_tx)
    };
    let ui_db = db::open(&data_dir.join("cache.db"))?;

    let (icon, s) = tray::window_icon();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_app_id("litewa")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([760.0, 440.0])
            .with_icon(egui::IconData { rgba: icon, width: s, height: s })
            .with_drag_and_drop(true)
            .with_visible(!(cfg!(windows) && std::env::args().any(|a| a == "--hidden"))),
        // LiteWA handles Ctrl+C/X/V itself so pasting images and files works too
        clipboard_shortcuts: false,
        ..Default::default()
    };

    eframe::run_native(
        "LiteWA",
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new(cc, ui_rx, cmd_tx, shared, ui_db)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}
