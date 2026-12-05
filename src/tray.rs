//! System tray (Windows). Closing the window hides it here instead of quitting.

use eframe::egui;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub struct Tray {
    icon: TrayIcon,
    show: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    last_unread: AtomicUsize,
}

impl Tray {
    pub fn new(ctx: egui::Context) -> Option<Self> {
        let show = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));

        let open_item = MenuItem::new("Open LiteWA", true, None);
        let quit_item = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open_item, &PredefinedMenuItem::separator(), &quit_item]).ok()?;

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("LiteWA")
            .with_icon(make_icon(false))
            .build()
            .map_err(|e| log::warn!("tray unavailable: {e}"))
            .ok()?;

        // These handlers run even while the window is hidden; eframe then calls App::logic.
        {
            let (show, quit, ctx) = (show.clone(), quit.clone(), ctx.clone());
            let (open_id, quit_id) = (open_item.id().clone(), quit_item.id().clone());
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                if e.id == quit_id {
                    quit.store(true, Ordering::Relaxed);
                } else if e.id == open_id {
                    show.store(true, Ordering::Relaxed);
                }
                ctx.request_repaint();
            }));
        }
        {
            let (show, ctx) = (show.clone(), ctx.clone());
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                let left_up = matches!(
                    e,
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                ) || matches!(e, TrayIconEvent::DoubleClick { .. });
                if left_up {
                    show.store(true, Ordering::Relaxed);
                    ctx.request_repaint();
                }
            }));
        }
        Some(Self { icon, show, quit, last_unread: AtomicUsize::new(0) })
    }

    pub fn take_show(&self) -> bool {
        self.show.swap(false, Ordering::Relaxed)
    }

    pub fn take_quit(&self) -> bool {
        self.quit.swap(false, Ordering::Relaxed)
    }

    pub fn set_unread(&self, n: usize) {
        if self.last_unread.swap(n, Ordering::Relaxed) == n {
            return;
        }
        let _ = self.icon.set_icon(Some(make_icon(n > 0)));
        let tip = if n > 0 { format!("LiteWA — {n} unread chat{}", if n == 1 { "" } else { "s" }) } else { "LiteWA".into() };
        let _ = self.icon.set_tooltip(Some(tip));
    }
}

/// Green round icon with a white bubble; red dot when there are unread chats.
/// Tray icon (32 px logo), with a red dot when there are unread messages.
pub fn icon_rgba(badge: bool) -> (Vec<u8>, u32) {
    let img = image::load_from_memory(include_bytes!("../assets/logo-32.png")).expect("logo").to_rgba8();
    let s = img.width();
    let mut px = img.into_raw();
    if badge {
        for y in 0..s {
            for x in 0..s {
                let d = ((x as f32 + 0.5 - 25.0).powi(2) + (y as f32 + 0.5 - 7.0).powi(2)).sqrt();
                // white ring then red dot, softly edged
                let (col, a) = if d <= 6.0 { ([0xf1u8, 0x3c, 0x4b], (6.5 - d).clamp(0.0, 1.0)) } else { ([255, 255, 255], (8.0 - d).clamp(0.0, 1.0)) };
                if a > 0.0 {
                    let i = ((y * s + x) * 4) as usize;
                    for c in 0..3 {
                        px[i + c] = (px[i + c] as f32 * (1.0 - a) + col[c] as f32 * a) as u8;
                    }
                    px[i + 3] = px[i + 3].max((a * 255.0) as u8);
                }
            }
        }
    }
    (px, s)
}

/// Big logo for the window / taskbar.
pub fn window_icon() -> (Vec<u8>, u32) {
    let img = image::load_from_memory(include_bytes!("../assets/logo-256.png")).expect("logo").to_rgba8();
    let s = img.width();
    (img.into_raw(), s)
}

fn make_icon(badge: bool) -> Icon {
    let (px, s) = icon_rgba(badge);
    Icon::from_rgba(px, s, s).expect("icon")
}
