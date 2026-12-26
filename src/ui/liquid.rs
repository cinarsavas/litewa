//! Liquid glass on the GPU. The optics, tone curve and material presets are those of
//! rust-glass (https://github.com/MasterKPG/rust-glass, MIT, (c) 2026 Mohammad Amara), ported
//! to OpenGL (see glass.frag) because LiteWA draws with egui + glow and rust-glass with wgpu.
//!
//! A pane copies what's already drawn behind it and redraws it through the glass. Bubbles share
//! one copy of the chat background per frame. If the GL path isn't available, `style.rs` falls
//! back to plain translucent panes.

use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use egui::{Color32, Rect, Vec2};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use super::motion::Moment;

pub(crate) static GL_BROKEN: AtomicBool = AtomicBool::new(false);

/// Deepest mip level used for blurring.
const MAX_LOD: i32 = 5;

/// The optical parameters of glass; lengths in points. Presets are rust-glass's.
#[derive(Clone, Copy)]
pub(crate) struct Material {
    /// how far the curved edge bends the backdrop towards the middle, and its width
    pub refraction: f32,
    pub depth: f32,
    /// opposite bend in a thin ring right at the outline
    pub outer: f32,
    pub outer_depth: f32,
    pub dispersion: f32,
    pub blur: f32,
    /// brightness that black / white behind the glass turn into, and the slope at the dark end
    pub light_range: (f32, f32, f32),
    pub dark_range: (f32, f32, f32),
    pub saturation: f32,
    pub rim: f32,
    pub rim_width: f32,
    pub dark_edge: f32,
    pub inner_glow: f32,
    pub inner_shadow: f32,
    pub shadow: f32,
    pub shadow_radius: f32,
    pub shadow_y: f32,
    pub shadow_hollow: f32,
    /// how much the shadow takes the colour of the light that crossed the glass
    pub shadow_tint: f32,
    /// light from the surroundings gathered at the edge
    pub light_spill: f32,
    /// a raised shoulder further in (its bend and width), bending only sideways, and colours
    /// that part along the outline: the drop that a held selection turns into
    pub pinch: f32,
    pub pinch_width: f32,
    pub sideways: f32,
    pub across: f32,
}

impl Material {
    /// Bars, the message box, buttons: readable over anything.
    pub const REGULAR: Material = Material {
        refraction: 17.0,
        depth: 13.0,
        outer: 3.0,
        outer_depth: 4.0,
        dispersion: 0.10,
        blur: 4.2,
        light_range: (0.49, 0.992, 0.34),
        dark_range: (0.114, 0.585, 0.92),
        saturation: 1.12,
        rim: 0.42,
        rim_width: 0.8,
        dark_edge: 0.74,
        inner_glow: 0.4,
        inner_shadow: 0.024,
        shadow: 0.05,
        shadow_radius: 9.0,
        shadow_y: 5.0,
        shadow_hollow: 0.0,
        shadow_tint: 0.0,
        light_spill: 0.10,
        pinch: 0.0,
        pinch_width: 20.0,
        sideways: 0.0,
        across: 0.0,
    };
    /// Side panels, menus, the picker: thicker glass that bends and blurs more.
    pub const THICK: Material = Material {
        refraction: 34.0,
        depth: 26.0,
        outer: 4.0,
        outer_depth: 5.0,
        blur: 11.0,
        saturation: 1.2,
        dark_range: (0.114, 0.44, 0.92),
        shadow: 0.126,
        shadow_radius: 24.0,
        shadow_y: 7.0,
        shadow_tint: 0.35,
        ..Material::REGULAR
    };
    /// The selection that glides over a list: a clear lens.
    pub const LENS: Material = Material {
        refraction: 17.4,
        depth: 7.4,
        outer: 6.0,
        outer_depth: 1.6,
        dispersion: 0.06,
        blur: 0.0,
        light_range: (0.09, 1.0, 0.0),
        dark_range: (0.083, 1.0, 0.0),
        saturation: 1.0,
        rim: 0.35,
        rim_width: 0.75,
        dark_edge: 0.8,
        inner_glow: 0.14,
        inner_shadow: 0.0,
        shadow: 0.1,
        shadow_radius: 8.3,
        shadow_y: 7.7,
        shadow_hollow: 1.0,
        light_spill: 0.0,
        ..Material::REGULAR
    };
    /// What a selection turns into while it travels or is held: a clear drop with coloured edges.
    pub const BLOB: Material = Material {
        refraction: 24.0,
        depth: 8.0,
        sideways: 1.0,
        outer: 0.0,
        outer_depth: 2.0,
        pinch: 3.4,
        pinch_width: 12.0,
        dispersion: 0.8,
        across: 1.0,
        light_range: (0.0, 1.0, 0.0),
        dark_range: (0.0, 1.0, 0.0),
        saturation: 1.05,
        rim: 0.55,
        rim_width: 0.6,
        dark_edge: 0.6,
        inner_glow: 0.05,
        inner_shadow: 0.067,
        shadow: 0.067,
        shadow_radius: 4.0,
        shadow_y: 4.3,
        shadow_hollow: 0.0,
        ..Material::LENS
    };

    /// Part of the way from one kind of glass to another.
    pub fn lerp(&self, o: &Material, t: f32) -> Material {
        let l = |a: f32, b: f32| a + (b - a) * t;
        let l3 = |a: (f32, f32, f32), b: (f32, f32, f32)| (l(a.0, b.0), l(a.1, b.1), l(a.2, b.2));
        Material {
            refraction: l(self.refraction, o.refraction),
            depth: l(self.depth, o.depth),
            outer: l(self.outer, o.outer),
            outer_depth: l(self.outer_depth, o.outer_depth),
            dispersion: l(self.dispersion, o.dispersion),
            blur: l(self.blur, o.blur),
            light_range: l3(self.light_range, o.light_range),
            dark_range: l3(self.dark_range, o.dark_range),
            saturation: l(self.saturation, o.saturation),
            rim: l(self.rim, o.rim),
            rim_width: l(self.rim_width, o.rim_width),
            dark_edge: l(self.dark_edge, o.dark_edge),
            inner_glow: l(self.inner_glow, o.inner_glow),
            inner_shadow: l(self.inner_shadow, o.inner_shadow),
            shadow: l(self.shadow, o.shadow),
            shadow_radius: l(self.shadow_radius, o.shadow_radius),
            shadow_y: l(self.shadow_y, o.shadow_y),
            shadow_hollow: l(self.shadow_hollow, o.shadow_hollow),
            shadow_tint: l(self.shadow_tint, o.shadow_tint),
            light_spill: l(self.light_spill, o.light_spill),
            pinch: l(self.pinch, o.pinch),
            pinch_width: l(self.pinch_width, o.pinch_width),
            sideways: l(self.sideways, o.sideways),
            across: l(self.across, o.across),
        }
    }

    /// The same look on an element `k` times as large.
    pub fn scaled(mut self, k: f32) -> Material {
        self.refraction *= k;
        self.depth *= k;
        self.outer *= k;
        self.outer_depth *= k;
        self.shadow_radius *= k;
        self.shadow_y *= k;
        self.pinch *= k;
        self.pinch_width *= k;
        self
    }
}

/// One piece of glass.
#[derive(Clone, Copy)]
pub(crate) struct Pane {
    pub rect: Rect,
    /// tl, tr, br, bl
    pub radii: [f32; 4],
    pub material: Material,
    /// unmultiplied rgb + strength
    pub tint: [f32; 4],
    pub dark: bool,
    pub opacity: f32,
    /// a second piece melted together with this one (its rect, its corners), and how far apart
    /// they still pull at each other
    pub mate: Option<(Rect, f32, f32)>,
}

struct Gl {
    glass: glow::Program,
    plain: glow::Program,
    vao: glow::VertexArray,
    u: HashMap<&'static str, glow::UniformLocation>,
    u_plain: HashMap<&'static str, glow::UniformLocation>,
    /// backdrop copies by (power of two) size, reused every frame
    pool: HashMap<(i32, i32), glow::Texture>,
    /// the whole window, copied just before a style/theme change (cross-fade)
    fade: glow::Texture,
    /// shared copy of the chat area, taken once per frame (bubbles sample it)
    snap: Copied,
}

/// A copy of part of the framebuffer.
#[derive(Clone, Copy)]
struct Copied {
    tex: glow::Texture,
    size: (i32, i32),
    /// left, bottom, width, height in framebuffer pixels
    region: (i32, i32, i32, i32),
}

// The GL objects live on the render thread only.
struct GlCell(parking_lot::Mutex<Option<Gl>>);
unsafe impl Sync for GlCell {}
unsafe impl Send for GlCell {}
static GL: GlCell = GlCell(parking_lot::Mutex::new(None));

/// The mouse pointer: it glints on the rim of nearby glass.
pub(crate) static LIGHT: parking_lot::Mutex<Option<egui::Pos2>> = parking_lot::Mutex::new(None);

/// Last press on glass: (screen point, when). The glass lights up there.
pub(crate) static PRESS: parking_lot::Mutex<Option<(egui::Pos2, Moment)>> = parking_lot::Mutex::new(None);

const PRESS_SECS: f32 = 0.6;

pub(crate) fn press_active() -> bool {
    PRESS.lock().is_some_and(|(_, t)| t.elapsed().as_secs_f32() < PRESS_SECS)
}

/// Is there a chat snapshot this frame?
static SNAP: AtomicBool = AtomicBool::new(false);

const VS: &str = r#"
in vec2 a_pos;
uniform vec2 u_screen;
uniform vec4 u_quad;      // left, top, right, bottom in pixels, y down
out vec2 v_px;
void main() {
    v_px = mix(u_quad.xy, u_quad.zw, a_pos * 0.5 + 0.5);
    vec2 q = v_px / u_screen * 2.0 - 1.0;
    gl_Position = vec4(q.x, -q.y, 0.0, 1.0);
}
"#;

const PLAIN_FS: &str = r#"
#ifdef GL_ES
precision highp float;
#endif
out vec4 f_color;
uniform sampler2D u_tex;
uniform vec2 u_screen;
uniform float u_alpha;
void main() {
    f_color = vec4(texture(u_tex, gl_FragCoord.xy / u_screen).rgb * u_alpha, u_alpha);
}
"#;

unsafe fn program(gl: &glow::Context, header: &str, fs: &str) -> Result<glow::Program, String> {
    unsafe {
        let program = gl.create_program()?;
        let mut shaders = vec![];
        for (kind, src) in [(glow::VERTEX_SHADER, VS), (glow::FRAGMENT_SHADER, fs)] {
            let s = gl.create_shader(kind)?;
            gl.shader_source(s, &format!("{header}{src}"));
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                return Err(gl.get_shader_info_log(s));
            }
            gl.attach_shader(program, s);
            shaders.push(s);
        }
        gl.bind_attrib_location(program, 0, "a_pos");
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(gl.get_program_info_log(program));
        }
        for s in shaders {
            gl.detach_shader(program, s);
            gl.delete_shader(s);
        }
        Ok(program)
    }
}

unsafe fn texture(gl: &glow::Context, mips: bool) -> Result<glow::Texture, String> {
    unsafe {
        let t = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        let min = if mips { glow::LINEAR_MIPMAP_NEAREST } else { glow::LINEAR };
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, min as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, if mips { MAX_LOD } else { 0 });
        Ok(t)
    }
}

unsafe fn build(gl: &glow::Context) -> Result<Gl, String> {
    unsafe {
        let sv = egui_glow::ShaderVersion::get(gl);
        if !sv.is_new_shader_interface() {
            return Err("the graphics driver only offers an old OpenGL".into());
        }
        let header = sv.version_declaration();
        let glass = program(gl, header, include_str!("glass.frag"))?;
        let plain = program(gl, header, PLAIN_FS)?;
        let find = |p, names: &[&'static str]| names.iter().filter_map(|n| gl.get_uniform_location(p, n).map(|l| (*n, l))).collect::<HashMap<_, _>>();
        let u = find(glass, &["u_tex", "u_screen", "u_quad", "u_tex_size", "u_region", "u_rect", "u_corner", "u_share", "u_tint", "u_m", "u_rect2", "u_corner2", "u_share2", "u_fuse"]);
        let u_plain = find(plain, &["u_tex", "u_screen", "u_quad", "u_alpha"]);
        let vao = gl.create_vertex_array()?;
        gl.bind_vertex_array(Some(vao));
        let vbo = gl.create_buffer()?;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let quad: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        let bytes: Vec<u8> = quad.iter().flat_map(|f| f.to_ne_bytes()).collect();
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
        gl.bind_vertex_array(None);
        let snap = Copied { tex: texture(gl, true)?, size: (0, 0), region: (0, 0, 0, 0) };
        let fade = texture(gl, false)?;
        // The usual sizes right away (40 MB): making one takes longer than a frame, and the panes
        // that scroll by need all of them sooner or later.
        let mut pool = HashMap::new();
        for w in [256, 512, 1024, 2048] {
            for h in [64, 128, 256, 512, 1024] {
                let t = texture(gl, true)?;
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                gl.generate_mipmap(glow::TEXTURE_2D);
                pool.insert((w, h), t);
            }
        }
        Ok(Gl { glass, plain, vao, u, u_plain, pool, fade, snap })
    }
}

fn ensure<'a>(gl: &glow::Context, guard: &'a mut Option<Gl>) -> Option<&'a mut Gl> {
    if guard.is_none() {
        if GL_BROKEN.load(Ordering::Relaxed) {
            return None;
        }
        match unsafe { build(gl) } {
            Ok(g) => *guard = Some(g),
            Err(e) => {
                log::warn!("liquid glass disabled: {e}");
                GL_BROKEN.store(true, Ordering::Relaxed);
                return None;
            }
        }
    }
    guard.as_mut()
}

/// Region (left, bottom, w, h) in framebuffer pixels of `r` (points), cut to the window.
fn region_px(r: Rect, ppp: f32, screen: [u32; 2]) -> Option<(i32, i32, i32, i32)> {
    let (sw, sh) = (screen[0] as i32, screen[1] as i32);
    let x0 = ((r.left() * ppp).floor() as i32).clamp(0, sw);
    let x1 = ((r.right() * ppp).ceil() as i32).clamp(0, sw);
    let y0 = (sh - (r.bottom() * ppp).ceil() as i32).clamp(0, sh);
    let y1 = (sh - (r.top() * ppp).floor() as i32).clamp(0, sh);
    (x1 - x0 >= 2 && y1 - y0 >= 2).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// Copies `region` into `tex` (allocated `size`, grown if `fresh`) and builds its blur levels.
unsafe fn copy(gl: &glow::Context, tex: glow::Texture, size: (i32, i32), fresh: bool, region: (i32, i32, i32, i32)) {
    unsafe {
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        if fresh {
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size.0, size.1, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        }
        let (x, y, w, h) = region;
        gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, x, y, w, h);
        gl.generate_mipmap(glow::TEXTURE_2D);
    }
}

fn bucket(n: i32) -> i32 {
    (n.max(32) as u32).next_power_of_two() as i32
}

/// A shape that draws `pane`. `snap`: refract this frame's `snapshot` if there is one, instead
/// of a copy of its own.
pub(crate) fn shape(pane: Pane, snap: bool) -> egui::Shape {
    let m = &pane.material;
    let grow = if m.shadow > 0.0 { m.shadow_radius * 1.4 + m.shadow_y } else { 0.0 } + 2.0;
    let outer = pane.mate.map_or(pane.rect, |m| pane.rect.union(m.0)).expand(grow);
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        // the layer may be scaled or moved (popups unfolding): follow it
        let k = info.viewport.width() / outer.width().max(0.001);
        let to = |p: egui::Pos2| info.viewport.min + (p - outer.min) * k;
        let mut pane = pane;
        pane.rect = Rect::from_min_max(to(pane.rect.min), to(pane.rect.max));
        pane.radii = pane.radii.map(|r| r * k);
        pane.mate = pane.mate.map(|(r, c, f)| (Rect::from_min_max(to(r.min), to(r.max)), c * k, f * k));
        unsafe { draw(painter.gl(), &info, &pane, grow * k, snap) };
    });
    let callback: Arc<dyn std::any::Any + Send + Sync> = Arc::new(cb);
    let mut made = MADE.lock();
    if made.len() > 1500 {
        made.retain(|_, (w, ..)| w.strong_count() > 0);
    }
    made.insert(Arc::as_ptr(&callback) as *const () as usize, (Arc::downgrade(&callback), pane, snap));
    drop(made);
    egui::Shape::Callback(egui::PaintCallback { rect: outer, callback })
}

type Made = HashMap<usize, (std::sync::Weak<dyn std::any::Any + Send + Sync>, Pane, bool)>;
/// The glass behind each paint callback, so finished shapes can still be faded.
static MADE: std::sync::LazyLock<parking_lot::Mutex<Made>> = std::sync::LazyLock::new(Default::default);

/// The glass of `cb` with its opacity times `k`, wherever the callback has been moved to.
pub(crate) fn faded(cb: &egui::PaintCallback, k: f32) -> Option<egui::Shape> {
    let (mut pane, snap) = {
        let made = MADE.lock();
        let (_, pane, snap) = made.get(&(Arc::as_ptr(&cb.callback) as *const () as usize))?;
        (*pane, *snap)
    };
    pane.opacity *= k;
    let egui::Shape::Callback(mut new) = shape(pane, snap) else { return None };
    new.rect = cb.rect;
    Some(egui::Shape::Callback(new))
}

/// Copies `rect` (what's drawn so far: the chat background) once, for all bubbles on top of it.
pub(crate) fn snapshot(rect: Rect) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let mut guard = GL.0.lock();
        let Some(g) = ensure(gl, &mut guard) else { return };
        let Some(region) = region_px(rect, info.pixels_per_point, info.screen_size_px) else { return };
        let size = (bucket(region.2), bucket(region.3));
        unsafe { copy(gl, g.snap.tex, size, size != g.snap.size, region) };
        g.snap.size = size;
        g.snap.region = region;
        SNAP.store(true, Ordering::Relaxed);
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(cb) })
}

/// Forget last frame's snapshot (call at the start of each frame): glass bubbles drawn where
/// no snapshot was taken (starred messages, …) then copy what's behind them themselves.
pub(crate) fn reset_snapshot() {
    SNAP.store(false, Ordering::Relaxed);
}

/// rust-glass's continuous corners: (extent of the curve, exponent) for a corner `r` on `size`.
fn corner(r: f32, size: Vec2) -> (Vec2, f32) {
    let half = size.min_elem() * 0.5;
    if r >= half - 0.5 {
        // capsule: the curve reaches a little along the long side, near-squares stay circles
        let k = ((size.max_elem() / size.min_elem().max(0.1)) - 1.0).clamp(0.0, 0.3) / 0.3;
        let long = Vec2::splat(half * 1.16).min(size * 0.5);
        return (Vec2::splat(half) * (1.0 - k) + long * k, egui::lerp(2.0..=2.18, k));
    }
    let want = r * 1.35;
    let k = ((half - r).max(0.0) / (want - r).max(0.01)).clamp(0.0, 1.0);
    (Vec2::splat(egui::lerp(r..=want, k).max(0.01)), egui::lerp(2.0..=2.83, k))
}

unsafe fn draw(gl: &glow::Context, info: &egui::PaintCallbackInfo, pane: &Pane, grow: f32, snap: bool) {
    let ppp = info.pixels_per_point;
    let r = pane.rect;
    let all = pane.mate.map_or(r, |x| r.union(x.0));
    if !info.clip_rect.intersects(all.expand(grow)) || pane.opacity <= 0.003 || r.width() < 1.0 || r.height() < 1.0 {
        return;
    }
    let mut guard = GL.0.lock();
    let Some(g) = ensure(gl, &mut guard) else { return };
    let m = &pane.material;
    let back = if snap && SNAP.load(Ordering::Relaxed) {
        g.snap
    } else {
        // what's behind, plus what the lens and the blur reach
        let reach = m.outer + m.blur * 3.0 + 6.0;
        let seen = all.intersect(info.clip_rect.expand(m.refraction + 2.0)).expand(reach);
        let Some(region) = region_px(seen, ppp, info.screen_size_px) else { return };
        let mut size = (bucket(region.2), bucket(region.3));
        if !g.pool.contains_key(&size) && size.0 <= 2048 && size.1 <= 1024 {
            // small ones share: one more texture costs more than a few unused pixels
            size = (size.0.max(256), size.1.max(64));
        }
        let (tex, fresh) = match g.pool.get(&size) {
            Some(t) => (*t, false),
            None => {
                let Ok(t) = (unsafe { texture(gl, true) }) else { return };
                g.pool.insert(size, t);
                (t, true)
            }
        };
        unsafe { copy(gl, tex, size, fresh, region) };
        Copied { tex, size, region }
    };
    let [sw, sh] = info.screen_size_px.map(|v| v as f32);
    let size = r.size() * ppp;
    let biggest = pane.radii.iter().fold(0.0f32, |a, b| a.max(*b)) * ppp;
    let (curve, power) = corner(biggest, size);
    let share = pane.radii.map(|x| if biggest > 0.0 { (x * ppp / biggest).clamp(0.0, 1.0) } else { 0.0 });
    // small glass: the curved edge must not reach past the middle
    let fit = (r.width().min(r.height()) * 0.5 / m.depth.max(0.1)).min(1.0);
    let (lo, hi, slope) = if pane.dark { m.dark_range } else { m.light_range };
    let (press, glow) = match *PRESS.lock() {
        Some((at, t)) if r.expand(4.0).contains(at) => {
            let t = t.elapsed().as_secs_f32() / PRESS_SECS;
            (at, if t < 1.0 { (t / 0.12).min(1.0) * (1.0 - t).powi(2) * 0.55 } else { 0.0 })
        }
        _ => (egui::Pos2::ZERO, 0.0),
    };
    let light = *LIGHT.lock();
    let at = light.unwrap_or_default();
    #[rustfmt::skip]
    let mat: [f32; 36] = [
        m.refraction * fit * ppp, m.depth * fit * ppp, m.outer * fit * ppp, m.outer_depth * fit * ppp,
        m.dispersion, m.blur * ppp, pane.opacity, m.saturation,
        lo, hi, slope, pane.dark as i32 as f32,
        m.rim, m.rim_width * ppp, m.dark_edge, m.inner_glow,
        m.shadow, (m.shadow_radius * ppp).max(0.1), m.shadow_y * ppp, m.shadow_hollow,
        press.x * ppp, press.y * ppp, glow, 90.0 * ppp,
        at.x * ppp, at.y * ppp, light.is_some() as i32 as f32, m.inner_shadow,
        m.pinch * fit * ppp, m.pinch_width * fit * ppp, m.sideways, m.across,
        m.shadow_tint, m.light_spill, 0.0, 0.0,
    ];
    let q = all.expand(grow);
    let c = r.center();
    unsafe {
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(back.tex));
        gl.viewport(0, 0, sw as i32, sh as i32);
        gl.use_program(Some(g.glass));
        gl.bind_vertex_array(Some(g.vao));
        gl.disable(glow::CULL_FACE);
        gl.enable(glow::BLEND);
        gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE_MINUS_DST_ALPHA, glow::ONE);
        let u = &g.u;
        let v4 = |n: &str, v: [f32; 4]| gl.uniform_4_f32(u.get(n), v[0], v[1], v[2], v[3]);
        gl.uniform_1_i32(u.get("u_tex"), 0);
        gl.uniform_2_f32(u.get("u_screen"), sw, sh);
        gl.uniform_2_f32(u.get("u_tex_size"), back.size.0 as f32, back.size.1 as f32);
        v4("u_quad", [q.left() * ppp, q.top() * ppp, q.right() * ppp, q.bottom() * ppp]);
        let b = back.region;
        v4("u_region", [b.0 as f32, b.1 as f32, b.2 as f32, b.3 as f32]);
        v4("u_rect", [c.x * ppp, c.y * ppp, size.x * 0.5, size.y * 0.5]);
        v4("u_corner", [curve.x, curve.y, power, ppp]);
        v4("u_share", share);
        v4("u_tint", pane.tint);
        let mut fuse = -1.0;
        if let Some((r2, c2, f)) = pane.mate {
            let (c, size) = (r2.center(), r2.size() * ppp);
            let (curve, power) = corner(c2.min(r2.width().min(r2.height()) / 2.0) * ppp, size);
            v4("u_rect2", [c.x * ppp, c.y * ppp, size.x * 0.5, size.y * 0.5]);
            v4("u_corner2", [curve.x, curve.y, power, ppp]);
            v4("u_share2", [1.0; 4]);
            fuse = (f * ppp).max(0.0);
        }
        gl.uniform_1_f32(u.get("u_fuse"), fuse);
        gl.uniform_4_f32_slice(u.get("u_m"), &mat);
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.bind_vertex_array(None);
    }
}

/// Copies the whole window (call as the last shape of a frame): the picture to cross-fade from.
pub(crate) fn capture(rect: Rect) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let mut guard = GL.0.lock();
        let Some(g) = ensure(gl, &mut guard) else { return };
        let [sw, sh] = info.screen_size_px;
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(g.fade));
            gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8, 0, 0, sw as i32, sh as i32, 0);
        }
        CAPTURED.store(true, Ordering::Relaxed);
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(cb) })
}

static CAPTURED: AtomicBool = AtomicBool::new(false);

/// Draws the captured window over everything with `alpha` (fading out = cross-fade).
pub(crate) fn fade_overlay(rect: Rect, alpha: f32) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let guard = GL.0.lock();
        let Some(g) = guard.as_ref() else { return };
        if !CAPTURED.load(Ordering::Relaxed) {
            return;
        }
        let [sw, sh] = info.screen_size_px.map(|v| v as f32);
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(g.fade));
            gl.viewport(0, 0, sw as i32, sh as i32);
            gl.use_program(Some(g.plain));
            gl.bind_vertex_array(Some(g.vao));
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE_MINUS_DST_ALPHA, glow::ONE);
            let u = &g.u_plain;
            gl.uniform_1_i32(u.get("u_tex"), 0);
            gl.uniform_2_f32(u.get("u_screen"), sw, sh);
            gl.uniform_4_f32(u.get("u_quad"), 0.0, 0.0, sw, sh);
            gl.uniform_1_f32(u.get("u_alpha"), alpha.clamp(0.0, 1.0));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.bind_vertex_array(None);
        }
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(cb) })
}

/// Tint for a palette colour. The glass already makes text readable by itself, so near-gray
/// palette colours only tint lightly; real colours (your own bubbles) stay strong.
pub(crate) fn tint_of(c: Color32) -> [f32; 4] {
    let [r, g, b, a] = c.to_srgba_unmultiplied().map(|v| v as f32 / 255.0);
    let chroma = r.max(g).max(b) - r.min(g).min(b);
    let k = 0.4 + 0.6 * (chroma / 0.35).clamp(0.0, 1.0);
    [r, g, b, a * k]
}
