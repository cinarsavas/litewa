//! Liquid glass on the GPU: a pane copies what's already drawn behind it and redraws it
//! through a slab of glass with a rounded edge: the middle shows what's behind true (lightly
//! frosted), the edge refracts what's just outside inwards with a little dispersion, the rim
//! reflects the light around it, and the mouse pointer acts as a light that glints on it.
//! Big panes copy the screen behind them; bubbles share one copy of the chat area per frame.
//! If the GL path isn't available it falls back to the CPU approximation in `style.rs`.

use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use egui::{Color32, Rect};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) static GL_BROKEN: AtomicBool = AtomicBool::new(false);

struct Gl {
    program: glow::Program,
    vao: glow::VertexArray,
    tex: glow::Texture,
    u: [Option<glow::UniformLocation>; 12],
    /// the whole window, copied just before a style/theme change (cross-fade)
    fade_tex: glow::Texture,
    /// shared copy of the chat area, taken once per frame (bubbles sample it)
    snap_tex: glow::Texture,
}

// The GL objects live on the render thread only.
struct GlCell(parking_lot::Mutex<Option<Gl>>);
unsafe impl Sync for GlCell {}
unsafe impl Send for GlCell {}
static GL: GlCell = GlCell(parking_lot::Mutex::new(None));

#[derive(Clone, Copy)]
pub(crate) struct Params {
    pub radius: f32,
    /// rgb + strength of the tint (unmultiplied)
    pub tint: [f32; 4],
    /// frost (blur) radius in points
    pub blur: f32,
    /// how far the rim bends the picture behind, in points
    pub bend: f32,
    /// where the light comes from (screen points); usually the mouse pointer
    pub light: Option<egui::Pos2>,
}

/// The mouse pointer, as the light source for all glass this frame.
pub(crate) static LIGHT: parking_lot::Mutex<Option<egui::Pos2>> = parking_lot::Mutex::new(None);

pub(crate) fn light() -> Option<egui::Pos2> {
    *LIGHT.lock()
}

/// Last click on glass: (screen point, when) — panes containing it ripple.
pub(crate) static RIPPLE: parking_lot::Mutex<Option<(egui::Pos2, std::time::Instant)>> = parking_lot::Mutex::new(None);

pub(crate) fn ripple_active() -> bool {
    RIPPLE.lock().is_some_and(|(_, t)| t.elapsed().as_secs_f32() < 1.2)
}

/// Region of the last snapshot, in framebuffer px: (x0, y0, w, h).
static SNAP: parking_lot::Mutex<Option<(i32, i32, i32, i32)>> = parking_lot::Mutex::new(None);

const VS: &str = r#"
#if NEW_SHADER_INTERFACE
#define I in
#define O out
#else
#define I attribute
#define O varying
#endif
I vec2 a_pos;
O vec2 v_uv;
void main() {
    v_uv = a_pos * 0.5 + 0.5;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FS: &str = r#"
#ifdef GL_ES
precision highp float;
#endif
#if NEW_SHADER_INTERFACE
#define I in
#define T texture
out vec4 f_color;
#else
#define I varying
#define T texture2D
#define f_color gl_FragColor
#endif
I vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_size;      // pane size, px
uniform vec2 u_off;       // pane origin inside the copied region, px (from bottom-left)
uniform vec2 u_region;    // copied region size, px
uniform float u_radius;
uniform vec4 u_tint;
uniform float u_blur;
uniform float u_bend;
uniform float u_lod;
uniform vec2 u_light;     // light (the mouse) in pane px; far away = soft top-left light
uniform float u_plain;    // > 0: just draw the copied picture with this opacity (cross-fades)
uniform vec3 u_ripple;    // click ripple: centre in pane px (xy) and its age in seconds (z)

float sdf(vec2 p, vec2 half_, float r) {
    vec2 d = abs(p) - half_ + vec2(r);
    return length(max(d, 0.0)) + min(max(d.x, d.y), 0.0) - r;
}

vec3 tap(vec2 px, float lod) {
    vec2 uv = clamp(px / u_region, vec2(0.001), vec2(0.999));
    return T(u_tex, uv, lod).rgb;
}

void main() {
    vec2 p = v_uv * u_size;                  // px, origin bottom-left
    if (u_plain > 0.0) {
        f_color = vec4(tap(u_off + p, 0.0) * u_plain, u_plain);
        return;
    }
    vec2 half_ = u_size * 0.5;
    vec2 c = p - half_;
    float r = min(u_radius, min(half_.x, half_.y));
    float d = sdf(c, half_, r);
    float alpha = clamp(0.5 - d, 0.0, 1.0);
    if (alpha <= 0.0) discard;
    vec2 n = normalize(vec2(sdf(c + vec2(1.0, 0.0), half_, r) - sdf(c - vec2(1.0, 0.0), half_, r),
                            sdf(c + vec2(0.0, 1.0), half_, r) - sdf(c - vec2(0.0, 1.0), half_, r)) + 1e-5);
    // A slab of glass with a rounded (convex) edge. Flat in the middle, so what's behind is
    // seen true there; along the edge the surface curves away and refracts light from just
    // outside the pane inwards: things approaching the edge bend into it before they reach it.
    float band = clamp(min(half_.x, half_.y) * 0.55, 4.0, 30.0);
    float k = clamp(1.0 + d / band, 0.0, 1.0);          // 0 inside .. 1 at the rim
    float sag = 1.0 - sqrt(max(1.0 - k * k, 0.0));      // circular bevel profile
    float disp = sag * u_bend;
    float lod = u_lod + sag * 1.8;
    vec2 base = u_off + p + n * disp;
    // a click sends a ripple through the glass (it wobbles, then settles)
    if (u_ripple.z < 1.2) {
        vec2 rd = p - u_ripple.xy;
        float dist = length(rd);
        float front = u_ripple.z * 520.0;
        float w = exp(-pow((dist - front) / 46.0, 2.0)) * exp(-u_ripple.z * 3.2);
        base += normalize(rd + 1e-4) * sin((dist - front) * 0.11) * 7.0 * w;
    }
    // dispersion: red and blue separate a little where the bend is strongest
    vec2 ca = n * sag * min(u_bend * 0.12, 2.5);
    vec3 col = vec3(tap(base + ca, lod).r, tap(base, lod).g, tap(base - ca, lod).b);
    // vibrancy: glass keeps (and slightly lifts) the colour of what's behind
    float l = dot(col, vec3(0.299, 0.587, 0.114));
    col = clamp(mix(vec3(l), col, 1.22), 0.0, 1.0);
    col = mix(col, u_tint.rgb, u_tint.a);
    // reflections: the rim picks up the light around the pane (a bright thing near the
    // edge lights the edge up, in its own colour)
    vec3 env = tap(u_off + p + n * (band * 1.2 + 6.0), u_lod + 3.5);
    float envl = dot(env, vec3(0.299, 0.587, 0.114));
    float fres = pow(k, 4.0);
    float own = dot(col, vec3(0.299, 0.587, 0.114));
    col += env * fres * (0.12 + envl * 0.35) * (1.0 - own * 0.7);
    // specular: a light source (the mouse pointer, otherwise top-left) glints on the bevel
    vec2 tl = u_light - p;
    float near = 1.0 / (1.0 + dot(tl, tl) / (240.0 * 240.0));
    vec2 ld = mix(normalize(vec2(-0.55, 0.85)), normalize(tl + 1e-4), near);
    float facing = max(dot(n, ld), 0.0);
    float spec = pow(facing, 3.0) * smoothstep(0.55, 1.0, k);
    col += vec3(1.0) * spec * (0.20 + 0.30 * near) * (1.0 - own * 0.5);
    // a faint glint on the opposite side (light leaving the glass)
    col += vec3(1.0) * pow(max(dot(n, -ld), 0.0), 3.0) * smoothstep(0.75, 1.0, k) * 0.07;
    // hairline at the very edge
    col += vec3(1.0) * smoothstep(1.6, 0.0, abs(d + 1.0)) * 0.10 * (1.0 - own * 0.6);
    f_color = vec4(clamp(col, 0.0, 1.0) * alpha, alpha);
}
"#;

unsafe fn build(gl: &glow::Context) -> Result<Gl, String> {
    unsafe {
        let sv = egui_glow::ShaderVersion::get(gl);
        let header = format!("{}#define NEW_SHADER_INTERFACE {}\n", sv.version_declaration(), sv.is_new_shader_interface() as i32);
        let program = gl.create_program()?;
        let mut shaders = vec![];
        for (kind, src) in [(glow::VERTEX_SHADER, VS), (glow::FRAGMENT_SHADER, FS)] {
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
        let tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        let names = ["u_tex", "u_size", "u_off", "u_region", "u_radius", "u_tint", "u_blur", "u_bend", "u_lod", "u_light", "u_plain", "u_ripple"];
        let mut u: [Option<glow::UniformLocation>; 12] = Default::default();
        for (i, n) in names.iter().enumerate() {
            u[i] = gl.get_uniform_location(program, n);
        }
        let snap_tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(snap_tex));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        let fade_tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(fade_tex));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        Ok(Gl { program, vao, tex, u, snap_tex, fade_tex })
    }
}

fn ensure(gl: &glow::Context, guard: &mut Option<Gl>) -> bool {
    if guard.is_none() {
        match unsafe { build(gl) } {
            Ok(g) => *guard = Some(g),
            Err(e) => {
                log::warn!("liquid glass disabled: {e}");
                GL_BROKEN.store(true, Ordering::Relaxed);
                return false;
            }
        }
    }
    true
}

/// A paint callback that draws liquid glass into `rect` (points), refracting a fresh copy of
/// whatever is already drawn behind it. For a few big panes.
pub(crate) fn shape(rect: Rect, p: Params) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        unsafe { draw(gl, &info, p, false) };
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(cb) })
}

/// Copies `rect` (what's drawn so far: the chat background) once; `shape_snap` panes on top
/// of it then refract that copy, so many small glass shapes (bubbles) cost one copy in total.
pub(crate) fn snapshot(rect: Rect) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let mut guard = GL.0.lock();
        if !ensure(gl, &mut guard) {
            return;
        }
        let g = guard.as_ref().unwrap();
        let vp = info.viewport_in_pixels();
        let [sw, sh] = info.screen_size_px;
        let x0 = vp.left_px.max(0);
        let y0 = vp.from_bottom_px.max(0);
        let x1 = (vp.left_px + vp.width_px).min(sw as i32);
        let y1 = (vp.from_bottom_px + vp.height_px).min(sh as i32);
        if x1 - x0 < 2 || y1 - y0 < 2 {
            *SNAP.lock() = None;
            return;
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(g.snap_tex));
            gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA, x0, y0, x1 - x0, y1 - y0, 0);
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
        }
        *SNAP.lock() = Some((x0, y0, x1 - x0, y1 - y0));
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(cb) })
}

/// Forget last frame's snapshot (call at the start of each frame): glass bubbles drawn where
/// no snapshot was taken (starred messages, …) then copy what's behind them themselves.
pub(crate) fn reset_snapshot() {
    *SNAP.lock() = None;
}

/// Glass that refracts this frame's `snapshot` (no copy of its own, if there is one).
pub(crate) fn shape_snap(rect: Rect, p: Params) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        unsafe { draw(gl, &info, p, true) };
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(cb) })
}

unsafe fn draw(gl: &glow::Context, info: &egui::PaintCallbackInfo, p: Params, snap: bool) {
    unsafe {
        let mut guard = GL.0.lock();
        if !ensure(gl, &mut guard) {
            return;
        }
        let g = guard.as_ref().unwrap();
        let ppp = info.pixels_per_point;
        let vp = info.viewport_in_pixels();
        let [sw, sh] = info.screen_size_px;
        gl.active_texture(glow::TEXTURE0);
        let shared = if snap { *SNAP.lock() } else { None };
        let (x0, y0, rw, rh) = if let Some(r) = shared {
            gl.bind_texture(glow::TEXTURE_2D, Some(g.snap_tex));
            r
        } else {
            // copy what's behind, plus a margin the lens and the reflections reach into
            let margin = ((p.blur + p.bend + 36.0) * ppp + 4.0).ceil() as i32;
            let x0 = (vp.left_px - margin).max(0);
            let y0 = (vp.from_bottom_px - margin).max(0);
            let x1 = (vp.left_px + vp.width_px + margin).min(sw as i32);
            let y1 = (vp.from_bottom_px + vp.height_px + margin).min(sh as i32);
            let (rw, rh) = (x1 - x0, y1 - y0);
            if rw <= 0 || rh <= 0 {
                return;
            }
            gl.bind_texture(glow::TEXTURE_2D, Some(g.tex));
            gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA, x0, y0, rw, rh, 0);
            // mipmaps = a cheap, smooth blur (sampled with a LOD bias)
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
            (x0, y0, rw, rh)
        };
        gl.use_program(Some(g.program));
        gl.bind_vertex_array(Some(g.vao));
        gl.disable(glow::CULL_FACE);
        gl.enable(glow::BLEND);
        gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE_MINUS_DST_ALPHA, glow::ONE);
        let u = &g.u;
        gl.uniform_1_i32(u[0].as_ref(), 0);
        gl.uniform_2_f32(u[1].as_ref(), vp.width_px as f32, vp.height_px as f32);
        gl.uniform_2_f32(u[2].as_ref(), (vp.left_px - x0) as f32, (vp.from_bottom_px - y0) as f32);
        gl.uniform_2_f32(u[3].as_ref(), rw as f32, rh as f32);
        gl.uniform_1_f32(u[4].as_ref(), p.radius * ppp);
        gl.uniform_4_f32(u[5].as_ref(), p.tint[0], p.tint[1], p.tint[2], p.tint[3]);
        gl.uniform_1_f32(u[6].as_ref(), p.blur * ppp);
        gl.uniform_1_f32(u[7].as_ref(), p.bend * ppp);
        gl.uniform_1_f32(u[8].as_ref(), if p.blur > 0.5 { (p.blur * ppp / 2.0).max(1.0).log2() } else { 0.0 });
        let r = info.viewport;
        let (lx, ly) = match p.light {
            Some(l) => ((l.x - r.left()) * ppp, (r.bottom() - l.y) * ppp),
            None => (-1.0e5, 1.0e5),
        };
        gl.uniform_2_f32(u[9].as_ref(), lx, ly);
        gl.uniform_1_f32(u[10].as_ref(), 0.0);
        let rip = *RIPPLE.lock();
        match rip {
            Some((at, t)) if r.expand(4.0).contains(at) && !snap => {
                gl.uniform_3_f32(u[11].as_ref(), (at.x - r.left()) * ppp, (r.bottom() - at.y) * ppp, t.elapsed().as_secs_f32());
            }
            _ => gl.uniform_3_f32(u[11].as_ref(), 0.0, 0.0, 99.0),
        }
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.bind_vertex_array(None);
    }
}

/// Copies the whole window (call as the last shape of a frame): the picture to cross-fade from.
pub(crate) fn capture(rect: Rect) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let mut guard = GL.0.lock();
        if !ensure(gl, &mut guard) {
            return;
        }
        let g = guard.as_ref().unwrap();
        let [sw, sh] = info.screen_size_px;
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(g.fade_tex));
            gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA, 0, 0, sw as i32, sh as i32, 0);
        }
        *FADE_SIZE.lock() = Some((sw as i32, sh as i32));
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(cb) })
}

static FADE_SIZE: parking_lot::Mutex<Option<(i32, i32)>> = parking_lot::Mutex::new(None);

/// Draws the captured window over everything with `alpha` (fading out = cross-fade).
pub(crate) fn fade_overlay(rect: Rect, alpha: f32) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let guard = GL.0.lock();
        let Some(g) = guard.as_ref() else { return };
        let Some((fw, fh)) = *FADE_SIZE.lock() else { return };
        let vp = info.viewport_in_pixels();
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(g.fade_tex));
            gl.use_program(Some(g.program));
            gl.bind_vertex_array(Some(g.vao));
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE_MINUS_DST_ALPHA, glow::ONE);
            let u = &g.u;
            gl.uniform_1_i32(u[0].as_ref(), 0);
            gl.uniform_2_f32(u[1].as_ref(), vp.width_px as f32, vp.height_px as f32);
            gl.uniform_2_f32(u[2].as_ref(), vp.left_px as f32, vp.from_bottom_px as f32);
            gl.uniform_2_f32(u[3].as_ref(), fw as f32, fh as f32);
            gl.uniform_1_f32(u[10].as_ref(), alpha.clamp(0.0, 1.0));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.uniform_1_f32(u[10].as_ref(), 0.0);
            gl.bind_vertex_array(None);
        }
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(cb) })
}

pub(crate) fn tint_of(c: Color32) -> [f32; 4] {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0]
}
