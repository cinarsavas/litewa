//! UI styles. Each style changes the palette *and* the shapes: corner radii, outlines,
//! shadows, bubble tails and (for Glass) a colourful backdrop behind translucent panels.
//!
//! 0 Classic · 1 Liquid Glass · 2 Skeuo · 3 Material You · 4 Mocha · 5 Apple · 6 Luna · 7 Paper · 8 Terminal

use super::*;
use std::cell::Cell;
use std::sync::atomic::AtomicU8;

pub(crate) static STYLE: AtomicU8 = AtomicU8::new(0);

pub(crate) const STYLES: [(&str, &str); 9] = [
    ("Classic", "WhatsApp's own look"),
    ("Liquid Glass", "Clear glass panes whose edges bend what's behind them"),
    ("Skeuo", "iOS 6 era: linen, glossy bubbles, embossed bars"),
    ("Material You", "Big rounded shapes and tonal colours from your accent"),
    ("Mocha", "Soft pastels on deep plum, cosy and easy on the eyes"),
    ("Apple", "Airy and minimal, round bubbles with tails"),
    ("Luna", "Windows XP: blue title bar, beige panes, friendly gloss"),
    ("Paper", "Calm paper and ink, serif messages, no shadows"),
    ("Terminal", "Monospace on black, phosphor green (amber in light mode)"),
];

thread_local! {
    /// Painting on a dark bar inside a light style (Luna's blue title bar): white text.
    static ON_DARK: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn set_on_dark(on: bool) {
    ON_DARK.with(|c| c.set(on));
}

pub(crate) fn on_dark() -> bool {
    ON_DARK.with(|c| c.get())
}

pub(crate) fn style() -> u8 {
    STYLE.load(Ordering::Relaxed)
}

thread_local! {
    /// True while painting the inside of one of our own bubbles (Apple: white on blue).
    static IN_OUT_BUBBLE: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn set_in_out_bubble(on: bool) {
    IN_OUT_BUBBLE.with(|c| c.set(on));
}

pub(crate) fn in_out_bubble() -> bool {
    IN_OUT_BUBBLE.with(|c| c.get())
}

/// Outgoing bubbles that are dark enough for white text (only Apple).
pub(crate) fn white_on_out() -> bool {
    style() == 5
}

#[derive(Clone, Copy)]
pub(crate) enum Slot {
    Bg,
    Sidebar,
    Header,
    Rail,
    Card,
    Line,
    BubbleIn,
    BubbleOut,
    Text,
    Muted,
    Selected,
}

fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}
fn mix(a: Color32, b: Color32, k: f32) -> Color32 {
    a.lerp_to_gamma(b, k)
}

/// The accent, except styles that have a signature colour while "Green" (the default) is picked.
/// Five accents that suit the current style (the swatches after "Style default").
pub(crate) fn accent_presets() -> [(&'static str, Color32); 5] {
    let l = light();
    match style() {
        // Apple system colours
        1 | 5 => [
            ("Indigo", rgb(0x5e, 0x5c, 0xe6)),
            ("Green", if l { rgb(0x28, 0xa7, 0x45) } else { rgb(0x30, 0xd1, 0x58) }),
            ("Orange", rgb(0xff, 0x95, 0x00)),
            ("Pink", rgb(0xff, 0x2d, 0x55)),
            ("Teal", if l { rgb(0x30, 0xb0, 0xc7) } else { rgb(0x40, 0xc8, 0xe0) }),
        ],
        // iOS 6 tints
        2 => [("Graphite", rgb(0x6b, 0x7b, 0x8c)), ("Green", rgb(0x4f, 0xa3, 0x2c)), ("Orange", rgb(0xe6, 0x7e, 0x22)), ("Red", rgb(0xcc, 0x33, 0x33)), ("Purple", rgb(0x8e, 0x44, 0xad))],
        // Material 3 baseline tones
        3 => [("Teal", rgb(0x00, 0x6a, 0x6a)), ("Green", rgb(0x38, 0x6a, 0x20)), ("Amber", rgb(0x8b, 0x50, 0x00)), ("Rose", rgb(0x98, 0x40, 0x61)), ("Blue", rgb(0x41, 0x5f, 0x91))],
        // Catppuccin (Latte in light, Mocha in dark)
        4 if l => [("Blue", rgb(0x1e, 0x66, 0xf5)), ("Green", rgb(0x40, 0xa0, 0x2b)), ("Peach", rgb(0xfe, 0x64, 0x0b)), ("Pink", rgb(0xea, 0x76, 0xcb)), ("Teal", rgb(0x17, 0x92, 0x99))],
        4 => [("Blue", rgb(0x89, 0xb4, 0xfa)), ("Green", rgb(0xa6, 0xe3, 0xa1)), ("Peach", rgb(0xfa, 0xb3, 0x87)), ("Pink", rgb(0xf5, 0xc2, 0xe7)), ("Teal", rgb(0x94, 0xe2, 0xd5))],
        // Windows XP: Olive Green, Silver, the Start button, Royale, warm orange
        6 => [("Olive", rgb(0x7a, 0x9a, 0x3a)), ("Silver", rgb(0x7f, 0x80, 0x9e)), ("Start green", rgb(0x3c, 0x9b, 0x35)), ("Royale", rgb(0x33, 0x55, 0x99)), ("Orange", rgb(0xe0, 0x7b, 0x1a))],
        // inks
        7 => [("Navy", rgb(0x2b, 0x4b, 0x7a)), ("Forest", rgb(0x3e, 0x6b, 0x48)), ("Ochre", rgb(0xa8, 0x73, 0x1c)), ("Plum", rgb(0x6b, 0x3e, 0x66)), ("Graphite", rgb(0x4a, 0x4a, 0x4a))],
        // phosphors
        8 => [
            if l { ("Green", rgb(0x39, 0xff, 0x6a)) } else { ("Amber", rgb(0xff, 0xb0, 0x3b)) },
            ("Cyan", rgb(0x39, 0xe6, 0xff)),
            ("White", rgb(0xe0, 0xe0, 0xe0)),
            ("Magenta", rgb(0xff, 0x4f, 0xd8)),
            ("Red", rgb(0xff, 0x55, 0x55)),
        ],
        // Classic WhatsApp
        _ => [("Blue", rgb(0x34, 0x8c, 0xe8)), ("Purple", rgb(0x8b, 0x5c, 0xf6)), ("Orange", rgb(0xf0, 0x8c, 0x22)), ("Pink", rgb(0xe8, 0x4f, 0x9a)), ("Red", rgb(0xe5, 0x48, 0x4d))],
    }
}

pub(crate) fn style_accent(user: Color32, default_picked: bool) -> Color32 {
    if !default_picked {
        return user;
    }
    match style() {
        3 => rgb(0x67, 0x50, 0xa4),  // Material baseline purple
        4 => if light() { rgb(0x88, 0x39, 0xef) } else { rgb(0xcb, 0xa6, 0xf7) }, // mauve
        5 => rgb(0x0a, 0x84, 0xff),  // Apple system blue
        2 => rgb(0x3b, 0x8e, 0xde),  // iOS 6 blue
        6 => rgb(0x24, 0x5e, 0xdb),  // XP blue
        7 => rgb(0x9a, 0x3b, 0x2a),  // ink red
        8 => if light() { rgb(0xff, 0xb0, 0x3b) } else { rgb(0x39, 0xff, 0x6a) }, // phosphor
        1 => rgb(0x2f, 0x8c, 0xff),  // glass blue
        _ => user,
    }
}

/// Palette for the current style, or None for Classic (the original palette).
pub(crate) fn pal(slot: Slot, light: bool, accent: Color32) -> Option<Color32> {
    use Slot::*;
    let s = style();
    Some(match (s, light) {
        // ── Liquid Glass ──
        (1, false) => match slot {
            Bg => rgba(4, 8, 20, 40),
            Sidebar => rgba(12, 16, 30, 110),
            Header => rgba(12, 16, 30, 95),
            Rail => rgba(12, 16, 30, 110),
            Card => rgba(255, 255, 255, 22),
            Line => rgba(255, 255, 255, 40),
            BubbleIn => rgba(26, 30, 44, 150),
            BubbleOut => rgba(22, 112, 190, 160),
            Text => rgb(0xf2, 0xf8, 0xff),
            Muted => rgb(0xa9, 0xc4, 0xdf),
            Selected => rgba(150, 210, 255, 50),
        },
        (1, true) => match slot {
            Bg => rgba(255, 255, 255, 20),
            Sidebar => rgba(255, 255, 255, 105),
            Header => rgba(255, 255, 255, 95),
            Rail => rgba(255, 255, 255, 105),
            Card => rgba(255, 255, 255, 120),
            Line => rgba(30, 60, 100, 40),
            BubbleIn => rgba(255, 255, 255, 160),
            BubbleOut => rgba(196, 228, 255, 175),
            Text => rgb(0x0c, 0x23, 0x3d),
            Muted => rgb(0x3c, 0x5f, 0x80),
            Selected => rgba(255, 255, 255, 150),
        },
        // ── Skeuomorphic (iOS 6) ──
        (2, true) => match slot {
            Bg => rgb(0xdb, 0xe2, 0xec),
            Sidebar => rgb(0xf4, 0xf5, 0xf7),
            Header => rgb(0xd0, 0xd8, 0xe3),
            Rail => rgb(0x3a, 0x40, 0x4a),
            Card => rgb(0xff, 0xff, 0xff),
            Line => rgb(0xb4, 0xbc, 0xc8),
            BubbleIn => rgb(0xf7, 0xf7, 0xf7),
            BubbleOut => rgb(0x9b, 0xdc, 0x6a),
            Text => rgb(0x1d, 0x22, 0x2a),
            Muted => rgb(0x6b, 0x75, 0x84),
            Selected => rgb(0xc9, 0xdb, 0xf2),
        },
        (2, false) => match slot {
            Bg => rgb(0x26, 0x29, 0x2e),
            Sidebar => rgb(0x2e, 0x31, 0x37),
            Header => rgb(0x3a, 0x3f, 0x47),
            Rail => rgb(0x1d, 0x1f, 0x23),
            Card => rgb(0x3a, 0x3e, 0x45),
            Line => rgb(0x15, 0x17, 0x1a),
            BubbleIn => rgb(0x4a, 0x4f, 0x57),
            BubbleOut => rgb(0x3f, 0x8a, 0x2c),
            Text => rgb(0xf0, 0xf2, 0xf5),
            Muted => rgb(0xa4, 0xab, 0xb6),
            Selected => rgb(0x45, 0x55, 0x6b),
        },
        // ── Luna (Windows XP) ──
        (6, true) => match slot {
            Bg => rgb(0xec, 0xe9, 0xd8),
            Sidebar => rgb(0xd6, 0xdf, 0xf7),
            Header => rgb(0x24, 0x5e, 0xdb),
            Rail => rgb(0x6b, 0x8f, 0xe0),
            Card => rgb(0xff, 0xff, 0xff),
            Line => rgb(0x7f, 0x9d, 0xb9),
            BubbleIn => rgb(0xff, 0xff, 0xff),
            BubbleOut => rgb(0xd7, 0xf3, 0xc4),
            Text => rgb(0x00, 0x00, 0x00),
            Muted => rgb(0x4d, 0x5a, 0x78),
            Selected => rgb(0x31, 0x6a, 0xc5).gamma_multiply(0.35),
        },
        (6, false) => match slot {
            Bg => rgb(0x1f, 0x24, 0x33),
            Sidebar => rgb(0x26, 0x2d, 0x42),
            Header => rgb(0x0b, 0x2a, 0x6b),
            Rail => rgb(0x14, 0x2a, 0x5c),
            Card => rgb(0x2e, 0x36, 0x4d),
            Line => rgb(0x3d, 0x4d, 0x73),
            BubbleIn => rgb(0x2e, 0x36, 0x4d),
            BubbleOut => rgb(0x2d, 0x5a, 0x2a),
            Text => rgb(0xf2, 0xf4, 0xfa),
            Muted => rgb(0xa8, 0xb4, 0xd4),
            Selected => rgb(0x2f, 0x4b, 0x8c),
        },
        // ── Paper ──
        (7, true) => match slot {
            Bg => rgb(0xf3, 0xed, 0xe0),
            Sidebar => rgb(0xf7, 0xf2, 0xe7),
            Header => rgb(0xf7, 0xf2, 0xe7),
            Rail => rgb(0xef, 0xe7, 0xd6),
            Card => rgb(0xfb, 0xf8, 0xf1),
            Line => rgb(0xd6, 0xcb, 0xb5),
            BubbleIn => rgb(0xfb, 0xf8, 0xf1),
            BubbleOut => rgb(0xea, 0xe2, 0xcd),
            Text => rgb(0x1f, 0x1b, 0x16),
            Muted => rgb(0x7a, 0x6f, 0x5e),
            Selected => rgb(0xe9, 0xdf, 0xc9),
        },
        (7, false) => match slot {
            Bg => rgb(0x1b, 0x19, 0x16),
            Sidebar => rgb(0x20, 0x1e, 0x1a),
            Header => rgb(0x20, 0x1e, 0x1a),
            Rail => rgb(0x17, 0x15, 0x13),
            Card => rgb(0x26, 0x23, 0x1e),
            Line => rgb(0x3d, 0x37, 0x2d),
            BubbleIn => rgb(0x24, 0x21, 0x1c),
            BubbleOut => rgb(0x33, 0x2d, 0x23),
            Text => rgb(0xe9, 0xe1, 0xd0),
            Muted => rgb(0x9c, 0x91, 0x7d),
            Selected => rgb(0x2e, 0x29, 0x22),
        },
        // ── Terminal: green phosphor (dark) / amber (light) ──
        (8, l) => {
            let ph = if l { rgb(0xff, 0xb0, 0x3b) } else { rgb(0x39, 0xff, 0x6a) };
            let bg = if l { rgb(0x0a, 0x07, 0x02) } else { rgb(0x03, 0x08, 0x04) };
            match slot {
                Bg => bg,
                Sidebar => mix(bg, ph, 0.02),
                Header => mix(bg, ph, 0.05),
                Rail => mix(bg, ph, 0.02),
                Card => mix(bg, ph, 0.06),
                Line => mix(bg, ph, 0.35),
                BubbleIn => mix(bg, ph, 0.04),
                BubbleOut => mix(bg, ph, 0.12),
                Text => ph,
                Muted => mix(bg, ph, 0.55),
                Selected => mix(bg, ph, 0.14),
            }
        }
        // ── Material You: tonal surfaces from the accent ──
        (3, false) => {
            let t = |k: f32| mix(rgb(0x14, 0x12, 0x18), accent, k);
            match slot {
                Bg => t(0.05),
                Sidebar => t(0.08),
                Header => t(0.11),
                Rail => t(0.08),
                Card => t(0.15),
                Line => t(0.2),
                BubbleIn => t(0.16),
                BubbleOut => mix(accent, rgb(0x14, 0x12, 0x18), 0.38),
                Text => rgb(0xe6, 0xe1, 0xe5),
                Muted => rgb(0xca, 0xc4, 0xd0),
                Selected => t(0.24),
            }
        }
        (3, true) => {
            let t = |k: f32| mix(rgb(0xff, 0xfb, 0xfe), accent, k);
            match slot {
                Bg => t(0.03),
                Sidebar => t(0.06),
                Header => t(0.09),
                Rail => t(0.06),
                Card => t(0.12),
                Line => t(0.16),
                BubbleIn => t(0.1),
                BubbleOut => mix(accent, Color32::WHITE, 0.6),
                Text => rgb(0x1c, 0x1b, 0x1f),
                Muted => rgb(0x49, 0x45, 0x4f),
                Selected => t(0.2),
            }
        }
        // ── Mocha (Catppuccin-like pastels) ──
        (4, false) => match slot {
            Bg => rgb(0x1e, 0x1e, 0x2e),
            Sidebar => rgb(0x18, 0x18, 0x25),
            Header => rgb(0x18, 0x18, 0x25),
            Rail => rgb(0x11, 0x11, 0x1b),
            Card => rgb(0x31, 0x32, 0x44),
            Line => rgb(0x45, 0x47, 0x5a),
            BubbleIn => rgb(0x31, 0x32, 0x44),
            BubbleOut => mix(accent, rgb(0x1e, 0x1e, 0x2e), 0.62),
            Text => rgb(0xcd, 0xd6, 0xf4),
            Muted => rgb(0xa6, 0xad, 0xc8),
            Selected => rgb(0x36, 0x37, 0x4d),
        },
        (4, true) => match slot {
            Bg => rgb(0xef, 0xf1, 0xf5),
            Sidebar => rgb(0xe6, 0xe9, 0xef),
            Header => rgb(0xe6, 0xe9, 0xef),
            Rail => rgb(0xdc, 0xe0, 0xe8),
            Card => rgb(0xf7, 0xf8, 0xfb),
            Line => rgb(0xcc, 0xd0, 0xda),
            BubbleIn => rgb(0xff, 0xff, 0xff),
            BubbleOut => mix(accent, Color32::WHITE, 0.80),
            Text => rgb(0x4c, 0x4f, 0x69),
            Muted => rgb(0x6c, 0x6f, 0x85),
            Selected => rgb(0xdc, 0xe0, 0xe8),
        },
        // ── Apple Messages ──
        (5, false) => match slot {
            Bg => rgb(0x00, 0x00, 0x00),
            Sidebar => rgb(0x1c, 0x1c, 0x1e),
            Header => rgb(0x16, 0x16, 0x18),
            Rail => rgb(0x1c, 0x1c, 0x1e),
            Card => rgb(0x2c, 0x2c, 0x2e),
            Line => rgb(0x38, 0x38, 0x3a),
            BubbleIn => rgb(0x26, 0x26, 0x29),
            BubbleOut => accent,
            Text => rgb(0xff, 0xff, 0xff),
            Muted => rgb(0x8e, 0x8e, 0x93),
            Selected => rgb(0x3a, 0x3a, 0x3c),
        },
        (5, true) => match slot {
            Bg => rgb(0xff, 0xff, 0xff),
            Sidebar => rgb(0xf5, 0xf5, 0xf7),
            Header => rgb(0xfb, 0xfb, 0xfd),
            Rail => rgb(0xf5, 0xf5, 0xf7),
            Card => rgb(0xf0, 0xf0, 0xf3),
            Line => rgb(0xe5, 0xe5, 0xea),
            BubbleIn => rgb(0xe9, 0xe9, 0xeb),
            BubbleOut => accent,
            Text => rgb(0x00, 0x00, 0x00),
            Muted => rgb(0x8a, 0x8a, 0x8e),
            Selected => rgb(0xe8, 0xe8, 0xed),
        },
        _ => return None,
    })
}

/// Shape knobs for the current style.
pub(crate) struct Look {
    /// main bubble radius / radius on the side touching the next bubble
    pub bubble: u8,
    pub bubble_join: u8,
    pub tails: bool,
    /// cards, menus, dialogs
    pub card: u8,
    /// buttons, chips, search, composer
    pub pill: u8,
    /// outline width (0 = none) drawn in LINE()
    pub outline: f32,
    /// hard offset shadow (neo-brutal)
    pub hard_shadow: f32,
    /// soft drop shadow strength (0..1)
    pub soft: f32,
}

pub(crate) fn look() -> Look {
    match style() {
        1 => Look { bubble: 12, bubble_join: 6, tails: false, card: 10, pill: 14, outline: 0.0, hard_shadow: 0.0, soft: 0.6 },
        2 => Look { bubble: 15, bubble_join: 6, tails: true, card: 10, pill: 15, outline: 0.0, hard_shadow: 0.0, soft: 1.0 },
        6 => Look { bubble: 4, bubble_join: 4, tails: false, card: 4, pill: 4, outline: 1.0, hard_shadow: 0.0, soft: 0.3 },
        7 => Look { bubble: 4, bubble_join: 4, tails: false, card: 4, pill: 4, outline: 1.0, hard_shadow: 0.0, soft: 0.0 },
        8 => Look { bubble: 2, bubble_join: 2, tails: false, card: 2, pill: 2, outline: 1.0, hard_shadow: 0.0, soft: 0.0 },
        3 => Look { bubble: 22, bubble_join: 8, tails: false, card: 24, pill: 20, outline: 0.0, hard_shadow: 0.0, soft: 0.0 },
        4 => Look { bubble: 14, bubble_join: 6, tails: false, card: 12, pill: 16, outline: 0.0, hard_shadow: 0.0, soft: 0.4 },
        5 => Look { bubble: 19, bubble_join: 19, tails: true, card: 12, pill: 18, outline: 0.0, hard_shadow: 0.0, soft: 0.0 },
        _ => Look { bubble: 16, bubble_join: 6, tails: true, card: 14, pill: 19, outline: 0.0, hard_shadow: 0.0, soft: 1.0 },
    }
}

/// Paint a surface the way the current style wants it: hard/soft shadow, fill, outline.
pub(crate) fn surface(p: &egui::Painter, r: egui::Rect, radius: f32, fill: Color32) {
    if style() == 1 {
        paint_glass(p, r, radius, fill);
        return;
    }
    let l = look();
    if l.hard_shadow > 0.0 {
        p.rect_filled(r.translate(Vec2::splat(l.hard_shadow)), radius, LINE());
    } else if l.soft > 0.0 && style() != 0 && shadows() {
        let sh = egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha((if light() { 22.0 } else { 60.0 } * l.soft) as u8) };
        p.add(sh.as_shape(r, CornerRadius::same(radius as u8)));
    }
    p.rect_filled(r, radius, fill);
    if l.outline > 0.0 {
        p.rect_stroke(r, radius, Stroke::new(l.outline, if style() == 4 { LINE() } else { LINE().gamma_multiply(0.9) }), egui::StrokeKind::Inside);
    }
}

/// Fill of everything that opens on top: menus, dialogs, toasts. In Liquid Glass this colour is
/// swapped for real glass at the end of the frame (`glass_popups`); without it, it's solid.
pub(crate) fn popup_fill() -> Color32 {
    match (style(), light()) {
        (1, true) => rgb(0xf6, 0xf4, 0xfe),
        (1, false) => rgb(0x1e, 0x1b, 0x36),
        _ => HEADER(),
    }
}

/// Liquid Glass: turns the background of every open menu, dialog and tooltip into thick glass,
/// egui's own ones included.
pub(crate) fn glass_popups(ctx: &egui::Context) {
    if !real_glass() {
        return;
    }
    let layers = ctx.memory(|m| m.areas().visible_layer_ids());
    ctx.graphics_mut(|g| {
        for l in layers {
            if matches!(l.order, egui::Order::Background) {
                continue;
            }
            let Some(list) = g.get_mut(l) else { continue };
            for i in 0..list.next_idx().0 {
                list.mutate_shape(egui::layers::ShapeIdx(i), |s| glass_swap(&mut s.shape));
            }
        }
    });
}

fn menu_tint() -> Color32 {
    if light() { rgba(0xff, 0xff, 0xff, 150) } else { rgba(0x14, 0x12, 0x26, 210) }
}

/// Rectangles in the popup colour become glass.
pub(crate) fn glass_swap(s: &mut egui::Shape) {
    if !real_glass() {
        return;
    }
    let want = popup_fill();
    match s {
        egui::Shape::Vec(v) => {
            let before = v.iter().filter(|s| matches!(s, egui::Shape::Callback(_))).count();
            v.iter_mut().for_each(glass_swap);
            if v.iter().filter(|s| matches!(s, egui::Shape::Callback(_))).count() > before {
                // the glass casts its own shadow; egui's would show through it as dirt
                v.retain(|s| !matches!(s, egui::Shape::Rect(r) if r.blur_width > 0.0));
            }
        }
        egui::Shape::Rect(r) if r.fill.a() > 0 && r.blur_width == 0.0 => {
            // fading popups: the same colour, only more transparent
            let [a, b, c, alpha] = r.fill.to_srgba_unmultiplied();
            let near = |x: u8, y: u8| x.abs_diff(y) <= if alpha > 60 { 5 } else { 24 };
            if near(a, want.r()) && near(b, want.g()) && near(c, want.b()) {
                *s = glass_shape_ex(r.rect, r.corner_radius.nw as f32, menu_tint(), Glass::Menu, alpha as f32 / 255.0);
            }
        }
        _ => {}
    }
}

/// Two menu panes melted into one piece of glass: (rect, corner, reach) of the second.
pub(crate) fn melted_menu(r: egui::Rect, radius: f32, mate: (egui::Rect, f32, f32), opacity: f32) -> egui::Shape {
    if !r.is_positive() || !mate.0.is_positive() {
        return egui::Shape::Noop;
    }
    let radius = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    super::liquid::shape(super::liquid::Pane { rect: r, radii: [radius; 4], material: material(Glass::Menu), tint: super::liquid::tint_of(menu_tint()), dark: !light(), opacity, mate: Some(mate) }, false)
}

/// A `Frame` matching the style (cards, dialogs).
pub(crate) fn card_frame(fill: Color32) -> egui::Frame {
    let l = look();
    if style() == 1 {
        return egui::Frame::new().corner_radius(l.card);
    }
    let mut f = egui::Frame::new().fill(fill).corner_radius(l.card);
    if l.outline > 0.0 {
        f = f.stroke(Stroke::new(l.outline, LINE()));
    } else {
        f = f.stroke(Stroke::new(1.0, LINE()));
    }
    if l.hard_shadow > 0.0 {
        f = f.shadow(egui::epaint::Shadow { offset: [l.hard_shadow as i8, l.hard_shadow as i8], blur: 0, spread: 0, color: LINE() });
    }
    f
}

// ───────────── Aero glass ─────────────

/// The built-in Aero backdrop: sky gradient, aurora ribbons and soft bubbles (made once).
/// Liquid Glass backdrop: a calm mesh gradient of a few big soft colour fields (no shapes),
/// so the glass has colour and light to bend without anything busy behind the text.
fn aero_image(light: bool) -> egui::ColorImage {
    let (w, h) = (640usize, 400usize);
    let mut px = vec![0u8; w * h * 4];
    let base: [f32; 3] = if light { [0.93, 0.94, 0.98] } else { [0.035, 0.04, 0.07] };
    // (x, y, radius, colour, strength)
    let blobs: [(f32, f32, f32, [f32; 3], f32); 5] = if light {
        [
            (0.12, 0.18, 0.55, [0.55, 0.70, 1.00], 0.85),
            (0.85, 0.12, 0.50, [1.00, 0.68, 0.80], 0.75),
            (0.55, 0.62, 0.45, [0.70, 0.62, 1.00], 0.70),
            (0.10, 0.95, 0.50, [0.55, 0.92, 0.85], 0.70),
            (0.92, 0.90, 0.50, [1.00, 0.85, 0.55], 0.65),
        ]
    } else {
        [
            (0.10, 0.15, 0.60, [0.10, 0.22, 0.62], 0.95),
            (0.88, 0.10, 0.50, [0.48, 0.12, 0.45], 0.80),
            (0.55, 0.60, 0.45, [0.20, 0.14, 0.55], 0.75),
            (0.08, 0.95, 0.50, [0.02, 0.35, 0.38], 0.80),
            (0.95, 0.92, 0.55, [0.55, 0.25, 0.12], 0.60),
        ]
    };
    let aspect = w as f32 / h as f32;
    for y in 0..h {
        let fy = y as f32 / h as f32;
        for x in 0..w {
            let fx = x as f32 / w as f32;
            let mut c = base;
            for (bx, by, br, col, st) in blobs {
                let dx = (fx - bx) * aspect;
                let d2 = (dx * dx + (fy - by).powi(2)) / (br * br);
                let k = (-d2 * 2.2).exp() * st;
                for i in 0..3 {
                    c[i] += (col[i] - c[i]) * k;
                }
            }
            // tiny dither so the gradient doesn't band
            let n = (((x * 7 + y * 13) % 5) as f32 - 2.0) / 255.0;
            let i = (y * w + x) * 4;
            px[i] = ((c[0] + n).clamp(0.0, 1.0) * 255.0) as u8;
            px[i + 1] = ((c[1] + n).clamp(0.0, 1.0) * 255.0) as u8;
            px[i + 2] = ((c[2] + n).clamp(0.0, 1.0) * 255.0) as u8;
            px[i + 3] = 255;
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([w, h], &px)
}

fn aero_tex(ctx: &egui::Context) -> egui::TextureHandle {
    static T: parking_lot::Mutex<[Option<egui::TextureHandle>; 2]> = parking_lot::Mutex::new([None, None]);
    let i = light() as usize;
    let mut t = T.lock();
    t[i].get_or_insert_with(|| ctx.load_texture(if i == 1 { "aero-light" } else { "aero-dark" }, aero_image(i == 1), egui::TextureOptions::LINEAR)).clone()
}

/// Aero: the sky backdrop behind the whole window.
pub(crate) fn paint_backdrop(ctx: &egui::Context) {
    if style() != 1 {
        return;
    }
    let screen = ctx.content_rect();
    let t = aero_tex(ctx);
    let uv = super::features::cover_uv(t.size_vec2(), screen.size());
    ctx.layer_painter(egui::LayerId::background()).image(t.id(), screen, uv, Color32::WHITE);
}

/// The Liquid Glass backdrop inside `r` (previews).
pub(crate) fn paint_backdrop_in(ctx: &egui::Context, p: &egui::Painter, r: egui::Rect) {
    let t = aero_tex(ctx);
    let uv = super::features::cover_uv(t.size_vec2(), r.size());
    p.image(t.id(), r, uv, Color32::WHITE);
}

/// What a piece of glass is used for (decides how thick and clear it is).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Glass {
    /// side panels, the picker: thick and frosted
    Panel,
    /// menus and dialogs: like a panel, but dense enough to read over any text
    Menu,
    /// floating bars: header, message box
    Bar,
    /// small things that sit on other glass: chips, cards, buttons
    Card,
    /// the selection gliding over a list: a clear lens
    Lens,
    /// that selection on its way: a drop
    Blob,
}

pub(crate) fn glass_shape(r: egui::Rect, radius: f32, tint: Color32) -> egui::Shape {
    glass_shape_ex(r, radius, tint, Glass::Panel, 1.0)
}

/// Settings → Performance → "Shadows": off = no soft shadows anywhere (less to draw).
pub(crate) static SHADOWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub(crate) fn shadows() -> bool {
    SHADOWS.load(Ordering::Relaxed)
}

/// Settings → Performance → "Real glass": off = cheap translucent panes, no screen copies.
pub(crate) static REAL_GLASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// A pane of liquid glass (GPU), or a plain glossy pane if the GPU path isn't available.
pub(crate) fn glass_shape_ex(r: egui::Rect, radius: f32, tint: Color32, kind: Glass, opacity: f32) -> egui::Shape {
    use super::liquid::Pane;
    if r.width() < 2.0 || r.height() < 2.0 {
        return egui::Shape::Noop;
    }
    let radius = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    if super::liquid::GL_BROKEN.load(Ordering::Relaxed) {
        return gloss_shape(r, radius, tint.to_opaque().gamma_multiply(0.85 * opacity));
    }
    if !REAL_GLASS.load(Ordering::Relaxed) {
        return gloss_shape(r, radius, tint.gamma_multiply(opacity));
    }
    let m = material(kind);
    super::liquid::shape(Pane { rect: r, radii: [radius; 4], material: m, tint: super::liquid::tint_of(tint), dark: !light(), opacity, mate: None }, false)
}

fn material(kind: Glass) -> super::liquid::Material {
    use super::liquid::Material;
    let mut m = match kind {
        Glass::Panel => Material::THICK,
        Glass::Menu => Material { blur: 16.0, dark_range: (0.09, 0.30, 0.6), light_range: (0.72, 0.995, 0.2), ..Material::THICK.scaled(0.7) },
        Glass::Bar => Material { blur: 7.0, shadow: 0.10, shadow_radius: 14.0, ..Material::REGULAR },
        Glass::Card => Material { blur: 1.5, shadow: 0.0, ..Material::REGULAR.scaled(0.55) },
        Glass::Lens => Material { shadow: if light() { 0.05 } else { 0.1 }, ..Material::LENS },
        Glass::Blob => Material::BLOB,
    };
    if !shadows() {
        m.shadow = 0.0;
    }
    m
}

/// The glass of a selection: a clear lens at rest that turns into a drop with coloured edges the
/// more it is `moving` (0..1).
pub(crate) fn selection_glass(r: egui::Rect, radius: f32, tint: Color32, moving: f32) -> egui::Shape {
    if !real_glass() || !r.is_positive() {
        return glass_shape_ex(r, radius, tint, Glass::Lens, 1.0);
    }
    let k = (r.height() / 44.0).clamp(0.5, 1.4);
    let m = material(Glass::Lens).lerp(&material(Glass::Blob).scaled(k), moving);
    let tint = tint.gamma_multiply(1.0 - 0.7 * moving);
    let most = r.width().min(r.height()) / 2.0;
    let radius = egui::lerp(radius..=most, 0.5 * moving).min(most);
    super::liquid::shape(super::liquid::Pane { rect: r, radii: [radius; 4], material: m, tint: super::liquid::tint_of(tint), dark: !light(), opacity: 1.0, mate: None }, false)
}

/// Is real (GPU) glass on right now?
pub(crate) fn real_glass() -> bool {
    style() == 1 && REAL_GLASS.load(Ordering::Relaxed) && !super::liquid::GL_BROKEN.load(Ordering::Relaxed)
}

/// A glass bubble: refracts the chat background copied once per frame (see `liquid::snapshot`).
pub(crate) fn glass_bubble(r: egui::Rect, cr: CornerRadius, tint: Color32) -> egui::Shape {
    if !real_glass() || r.width() < 2.0 || r.height() < 2.0 {
        return gloss_shape_cr(r, cr, tint);
    }
    use super::liquid::{Material, Pane};
    let most = r.height().min(r.width()) / 2.0;
    let m = Material { blur: 5.0, shadow: if shadows() { 0.05 } else { 0.0 }, ..Material::REGULAR.scaled(0.75) };
    let radii = [cr.nw, cr.ne, cr.se, cr.sw].map(|x| (x as f32).min(most));
    super::liquid::shape(Pane { rect: r, radii, material: m, tint: super::liquid::tint_of(tint), dark: !light(), opacity: 1.0, mate: None }, true)
}

/// Cheap glossy shape (no copy of the background): bubbles, chips, buttons.
pub(crate) fn gloss_shape(r: egui::Rect, radius: f32, base: Color32) -> egui::Shape {
    gloss_shape_cr(r, CornerRadius::same(radius.clamp(0.0, 255.0) as u8), base)
}

/// Glossy fill that follows the given corners (bubbles: the tail corner stays tight).
pub(crate) fn gloss_shape_cr(r: egui::Rect, cr: CornerRadius, base: Color32) -> egui::Shape {
    let mut v = Vec::with_capacity(4);
    v.push(egui::Shape::Rect(egui::epaint::RectShape::filled(r, cr, base)));
    if style() != 1 {
        // soft sheen over the upper half, fading out (no hard line in the middle)
        let a = if light() { 70.0 } else { 34.0 };
        let upper = egui::Rect::from_min_max(r.min + Vec2::splat(1.0), egui::pos2(r.max.x - 1.0, r.center().y + 2.0));
        if upper.height() > 2.0 {
            let mut mesh = egui::Mesh::default();
            let top = Color32::from_white_alpha(a as u8);
            let bot = Color32::from_white_alpha(0);
            // stay inside the rounded corners: inset the sheen by the corner radius at the top
            let inset = (cr.nw.max(cr.ne) as f32 * 0.3).min(upper.width() / 4.0);
            let i0 = mesh.vertices.len() as u32;
            mesh.colored_vertex(egui::pos2(upper.left() + inset, upper.top()), top);
            mesh.colored_vertex(egui::pos2(upper.right() - inset, upper.top()), top);
            mesh.colored_vertex(upper.right_bottom(), bot);
            mesh.colored_vertex(upper.left_bottom(), bot);
            mesh.add_triangle(i0, i0 + 1, i0 + 2);
            mesh.add_triangle(i0, i0 + 2, i0 + 3);
            v.push(egui::Shape::mesh(mesh));
        }
    }
    let inner = CornerRadius { nw: cr.nw.saturating_sub(1), ne: cr.ne.saturating_sub(1), sw: cr.sw.saturating_sub(1), se: cr.se.saturating_sub(1) };
    v.push(egui::Shape::Rect(egui::epaint::RectShape::stroke(r.shrink(1.0), inner, Stroke::new(1.0, Color32::from_white_alpha(if light() { 150 } else { 40 })), egui::StrokeKind::Inside)));
    v.push(egui::Shape::Rect(egui::epaint::RectShape::stroke(r, cr, Stroke::new(1.0, Color32::from_black_alpha(if light() { 50 } else { 110 })), egui::StrokeKind::Inside)));
    egui::Shape::Vec(v)
}

pub(crate) fn paint_glass(p: &egui::Painter, r: egui::Rect, radius: f32, tint: Color32) {
    p.add(if real_glass() { glass_shape_ex(r, radius, tint, Glass::Card, p.opacity()) } else { gloss_shape(r, radius, tint) });
}

/// Glass panels: frames get no fill; `glass_slot` before the content, `glass_fill` after.
pub(crate) fn panel_frame(fill: Color32, radius: u8) -> egui::Frame {
    if style() == 1 {
        egui::Frame::new().outer_margin(Margin::same(6)).corner_radius(radius)
    } else {
        egui::Frame::new().fill(fill)
    }
}

pub(crate) fn glass_slot(ui: &egui::Ui) -> Option<egui::layers::ShapeIdx> {
    (style() == 1).then(|| ui.painter().add(egui::Shape::Noop))
}

pub(crate) fn glass_fill(ui: &egui::Ui, slot: Option<egui::layers::ShapeIdx>, r: egui::Rect, radius: f32, tint: Color32) {
    if let Some(s) = slot {
        ui.painter().set(s, glass_shape(r, radius, tint));
    }
}

impl App {
    /// Grid of style cards, each with a tiny preview; returns the picked style.
    pub(super) fn style_picker(&mut self, ui: &mut egui::Ui) -> Option<u8> {
        let mut out = None;
        let cur = style();
        let w = ((ui.available_width() - 16.0) / 3.0).clamp(90.0, 170.0);
        for row in STYLES.chunks(3).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (j, (name, desc)) in row.1.iter().enumerate() {
                    let i = (row.0 * 3 + j) as u8;
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 92.0), Sense::click());
                    // preview in that style's own colours
                    let saved = style();
                    STYLE.store(i, Ordering::Relaxed);
                    let l = look();
                    let p = ui.painter().with_clip_rect(r);
                    let bg = if i == 1 { if light() { rgb(0xd9, 0xd0, 0xff) } else { rgb(0x2a, 0x22, 0x5a) } } else { BG().to_opaque() };
                    p.rect_filled(r, 10.0, bg);
                    if i == 1 {
                        // the real Liquid Glass backdrop
                        paint_backdrop_in(ui.ctx(), &p, r);
                    }
                    let b1 = egui::Rect::from_min_size(r.min + Vec2::new(10.0, 12.0), Vec2::new(w * 0.5, 18.0));
                    let b2 = egui::Rect::from_min_size(egui::pos2(r.right() - 10.0 - w * 0.45, r.top() + 36.0), Vec2::new(w * 0.45, 18.0));
                    let rad = (l.bubble as f32).min(9.0);
                    surface(&p, b1, rad, BUBBLE_IN());
                    surface(&p, b2, rad, BUBBLE_OUT());
                    STYLE.store(saved, Ordering::Relaxed);
                    let hov = resp.hovered();
                    ui.painter().rect_stroke(r, 10.0, Stroke::new(if i == cur { 2.5 } else if hov { 1.5 } else { 1.0 }, if i == cur { ACCENT() } else { LINE() }), egui::StrokeKind::Inside);
                    ui.painter().text(egui::pos2(r.left() + 10.0, r.bottom() - 10.0), Align2::LEFT_BOTTOM, *name, FontId::new(13.0, egui::FontFamily::Name("bold".into())), TEXT());
                    if resp.on_hover_text(*desc).clicked() && i != cur {
                        out = Some(i);
                    }
                }
            });
            ui.add_space(6.0);
        }
        out
    }
}

/// Highlight of the open chat in the list, per style.
pub(crate) fn selected_row(p: &egui::Painter, r: egui::Rect, k: f32) {
    let mut v = vec![];
    selected_row_shapes(p, r, k, 0.0, &mut v);
    p.extend(v);
}

/// The selected chat's highlight, as shapes (the chat list glides it from row to row).
pub(crate) fn selected_row_shapes(_p: &egui::Painter, r: egui::Rect, k: f32, moving: f32, v: &mut Vec<egui::Shape>) {
    let fill = |r: egui::Rect, rad: f32, c: Color32| egui::Shape::Rect(egui::epaint::RectShape::filled(r, CornerRadius::same(rad as u8), c));
    match style() {
        1 => {
            // a lens of liquid glass sliding over the list
            v.push(selection_glass(r, 16.0, Color32::from_white_alpha(if light() { 110 } else { 30 }), moving * 0.6));
        }
        2 | 6 => {
            v.push(gloss_shape(r, if style() == 6 { 3.0 } else { 8.0 }, SELECTED()));
        }
        7 => {
            v.push(fill(r, 2.0, SELECTED().gamma_multiply(k)));
            let bar = egui::Rect::from_min_max(r.left_top(), egui::pos2(r.left() + 3.0, r.bottom()));
            v.push(fill(bar, 0.0, ACCENT().gamma_multiply(k)));
        }
        8 => {
            v.push(egui::Shape::Rect(egui::epaint::RectShape::stroke(r, 0.0, Stroke::new(1.0, TEXT().gamma_multiply(k)), egui::StrokeKind::Inside)));
        }
        3 => {
            v.push(fill(r, 28.0, mix(SIDEBAR(), ACCENT(), if light() { 0.2 } else { 0.28 }).gamma_multiply(k)));
        }
        4 => {
            // Mocha: soft pastel pill with a thin accent edge
            v.push(fill(r, 14.0, mix(SIDEBAR(), ACCENT(), if light() { 0.16 } else { 0.18 }).gamma_multiply(k)));
            v.push(egui::Shape::Rect(egui::epaint::RectShape::stroke(r, 14.0, Stroke::new(1.0, ACCENT().gamma_multiply(0.45 * k)), egui::StrokeKind::Inside)));
        }
        5 => {
            v.push(fill(r, 10.0, SELECTED().gamma_multiply(k)));
        }
        _ => {
            v.push(fill(r, 12.0, SELECTED().gamma_multiply(k)));
        }
    }
}

/// Corner radius of chat-list rows (hover = same shape as the selection).
pub(crate) fn row_radius() -> f32 {
    match style() {
        1 => 16.0,
        2 => 8.0,
        6 => 3.0,
        7 => 2.0,
        8 => 0.0,
        3 => 28.0,
        4 => 14.0,
        5 => 10.0,
        _ => 12.0,
    }
}

/// Corner radius of the left rail's tab pills.
pub(crate) fn rail_radius() -> f32 {
    match style() {
        1 => 13.0,
        2 => 9.0,
        6 => 3.0,
        7 => 2.0,
        8 => 0.0,
        3 => 16.0,
        4 => 12.0,
        _ => 13.0,
    }
}

/// Selected tab in the left rail, per style.
pub(crate) fn selected_rail(p: &egui::Painter, r: egui::Rect, k: f32, moving: f32) {
    match style() {
        1 => {
            // a small liquid-glass lens over the icon (it bends the rail as it glides)
            p.add(selection_glass(r, 13.0, Color32::from_white_alpha(if light() { 120 } else { 36 }), moving));
        }
        2 | 6 => {
            p.add(gloss_shape(r, if style() == 6 { 3.0 } else { 9.0 }, if style() == 6 { Color32::from_white_alpha(70) } else { rgb(0x56, 0x5e, 0x6b) }));
        }
        8 => {
            p.rect_stroke(r, 0.0, Stroke::new(1.0, TEXT().gamma_multiply(k)), egui::StrokeKind::Inside);
        }
        3 => {
            p.rect_filled(r.shrink2(Vec2::new(-4.0, 6.0)), 16.0, mix(RAIL(), ACCENT(), if light() { 0.25 } else { 0.35 }).gamma_multiply(k));
        }
        4 => {
            p.rect_filled(r, 12.0, mix(RAIL(), ACCENT(), if light() { 0.2 } else { 0.22 }).gamma_multiply(k));
        }
        _ => {
            p.rect_filled(r, 13.0, SELECTED().gamma_multiply(k));
        }
    }
}

/// Tint of the floating glass bars (header, composer): dense enough to read text on.
pub(crate) fn bar_tint() -> Color32 {
    if light() { rgba(255, 255, 255, 110) } else { rgba(14, 18, 32, 110) }
}


/// Styles that draw their own bar backgrounds (gradients): header / rail shapes.
pub(crate) fn bar_shape(ctx: &egui::Context, r: egui::Rect, rail: bool) -> Option<egui::Shape> {
    let (top, bottom) = match (style(), light(), rail) {
        // iOS 6 navigation bar / dark sidebar
        (2, true, false) => (rgb(0xee, 0xf1, 0xf5), rgb(0xb9, 0xc4, 0xd2)),
        (2, false, false) => (rgb(0x54, 0x5a, 0x63), rgb(0x2d, 0x31, 0x37)),
        (2, _, true) => (rgb(0x4a, 0x50, 0x5a), rgb(0x24, 0x27, 0x2c)),
        // XP title bar / task pane
        (6, true, false) => (rgb(0x3a, 0x93, 0xff), rgb(0x00, 0x48, 0xc8)),
        (6, false, false) => (rgb(0x1d, 0x4c, 0xb0), rgb(0x06, 0x1d, 0x52)),
        (6, true, true) => (rgb(0x7b, 0xa2, 0xe7), rgb(0x63, 0x75, 0xd6)),
        (6, false, true) => (rgb(0x23, 0x3d, 0x7a), rgb(0x12, 0x20, 0x45)),
        _ => return None,
    };
    let mut v = vec![super::widgets::gradient_shape(ctx, r, CornerRadius::ZERO, top, bottom)];
    // a light line along the top edge, a dark one along the bottom (raised bar)
    v.push(egui::Shape::line_segment([r.left_top() + Vec2::new(0.0, 0.5), r.right_top() + Vec2::new(0.0, 0.5)], Stroke::new(1.0, Color32::from_white_alpha(90))));
    v.push(egui::Shape::line_segment([r.left_bottom() - Vec2::new(0.0, 0.5), r.right_bottom() - Vec2::new(0.0, 0.5)], Stroke::new(1.0, Color32::from_black_alpha(90))));
    Some(egui::Shape::Vec(v))
}

/// White text on a styled bar (XP blue title bar, dark iOS bars).
pub(crate) fn bar_is_dark() -> bool {
    matches!((style(), light()), (6, _) | (2, false))
}

/// Styles with a glossy (raised) bubble / button finish.
pub(crate) fn glossy() -> bool {
    matches!(style(), 1 | 2 | 6)
}

/// Terminal: faint scanlines over the whole window.
pub(crate) fn paint_scanlines(ctx: &egui::Context) {
    if style() != 8 {
        return;
    }
    let r = ctx.content_rect();
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("scanlines")));
    let c = Color32::from_black_alpha(46);
    let mut y = r.top();
    while y < r.bottom() {
        p.line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], Stroke::new(1.0, c));
        y += 3.0;
    }
}

/// Default fonts that belong to a style: (app text, messages, names). Used unless you picked your own.
pub(crate) fn style_fonts() -> (&'static [&'static str], &'static [&'static str], &'static [&'static str]) {
    match style() {
        8 => (
            &["C:\\Windows\\Fonts\\consola.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", "/usr/share/fonts/TTF/DejaVuSansMono.ttf"],
            &["C:\\Windows\\Fonts\\consola.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", "/usr/share/fonts/TTF/DejaVuSansMono.ttf"],
            &["C:\\Windows\\Fonts\\consolab.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf"],
        ),
        7 => (&[], &["C:\\Windows\\Fonts\\georgia.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf", "/usr/share/fonts/TTF/DejaVuSerif.ttf"], &["C:\\Windows\\Fonts\\georgiab.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf"]),
        6 => (&["C:\\Windows\\Fonts\\tahoma.ttf"], &["C:\\Windows\\Fonts\\tahoma.ttf"], &["C:\\Windows\\Fonts\\tahomabd.ttf"]),
        2 => (&["C:\\Windows\\Fonts\\arial.ttf"], &["C:\\Windows\\Fonts\\arial.ttf"], &["C:\\Windows\\Fonts\\arialbd.ttf"]),
        _ => (&[], &[], &[]),
    }
}
