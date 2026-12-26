// The glass material of rust-glass (https://github.com/MasterKPG/rust-glass, MIT, (c) 2026
// Mohammad Amara), ported from WGSL to GLSL for LiteWA's OpenGL renderer.
//
// The surface is flat in the middle and curves down near its outline. A ray through the curved
// part is bent towards the middle, so the edge shows the backdrop from further inside, with a
// thin opposite ring at the very rim that pulls in light from outside. Coordinates are physical
// pixels, y down.
#ifdef GL_ES
precision highp float;
precision highp int;
#endif
out vec4 f_color;

uniform sampler2D u_tex;
uniform vec2 u_screen;    // framebuffer size
uniform vec2 u_tex_size;  // size of the backdrop texture
uniform vec4 u_region;    // copied region: left, bottom (from the bottom), width, height
uniform vec4 u_rect;      // centre, half size
uniform vec4 u_corner;    // corner curve extent (xy), exponent (z), pixels per point (w)
uniform vec4 u_share;     // how much of the radius each corner keeps: tl, tr, br, bl
uniform vec4 u_tint;
uniform vec4 u_m[9];
// a second piece that melts together with the first one like a drop
uniform vec4 u_rect2;
uniform vec4 u_corner2;
uniform vec4 u_share2;
uniform float u_fuse;     // how far apart they still pull at each other, in pixels; < 0: no second piece

#define REFRACTION u_m[0].x
#define DEPTH u_m[0].y
#define OUTER u_m[0].z
#define OUTER_DEPTH u_m[0].w
#define DISPERSION u_m[1].x
#define BLUR u_m[1].y
#define OPACITY u_m[1].z
#define SATURATION u_m[1].w
#define FACE_LO u_m[2].x
#define FACE_HI u_m[2].y
#define FACE_SLOPE u_m[2].z
#define DARKNESS u_m[2].w
#define RIM u_m[3].x
#define RIM_WIDTH u_m[3].y
#define DARK_EDGE u_m[3].z
#define INNER_GLOW u_m[3].w
#define SHADOW u_m[4].x
#define SHADOW_RADIUS u_m[4].y
#define SHADOW_Y u_m[4].z
#define SHADOW_HOLLOW u_m[4].w
#define GLOW_POS u_m[5].xy
#define GLOW u_m[5].z
#define GLOW_RADIUS u_m[5].w
#define POINTER u_m[6].xy
#define POINTER_ON u_m[6].z
#define INNER_SHADOW u_m[6].w
#define PINCH u_m[7].x
#define PINCH_WIDTH u_m[7].y
#define SIDEWAYS u_m[7].z
#define ACROSS u_m[7].w
#define SHADOW_TINT u_m[8].x
#define LIGHT_SPILL u_m[8].y
#define PPP u_corner.w

float luma(vec3 c) { return dot(c, vec3(0.299, 0.587, 0.114)); }
float gauss(float x) { return exp(-x * x); }

// Signed distance (x) and outward normal (yz) of a rectangle with continuous corners.
vec3 sd_one(vec2 p, vec2 half_size, vec4 corner, vec4 shares) {
    float share = p.y < 0.0 ? (p.x < 0.0 ? shares.x : shares.y) : (p.x < 0.0 ? shares.w : shares.z);
    vec2 r = max(min(corner.xy * share, half_size), vec2(0.001));
    float n = corner.z;
    vec2 s = vec2(p.x >= 0.0 ? 1.0 : -1.0, p.y >= 0.0 ? 1.0 : -1.0);
    vec2 q = abs(p) - (half_size - r);
    if (q.x > 0.0 && q.y > 0.0) {
        vec2 u = q / r;
        float l = pow(pow(u.x, n) + pow(u.y, n), 1.0 / n);
        float k = pow(l, 1.0 - n);
        vec2 g = vec2(pow(u.x, n - 1.0), pow(u.y, n - 1.0)) * k / r;
        float gl = max(length(g), 1e-5);
        return vec3((l - 1.0) / gl, s * g / gl);
    }
    vec2 e = q - r;
    if (e.x > e.y) return vec3(e.x, s.x, 0.0);
    return vec3(e.y, 0.0, s.y);
}

// Both pieces joined with a smooth minimum. The blend is widest where the outlines face each
// other, so two drops bridge the gap between them with a narrow neck and keep the rest of their
// shape. w: how fast the distance changes (it falls to 0 half way through a neck).
vec4 field(vec2 p) {
    vec3 a = sd_one(p, u_rect.zw, u_corner, u_share);
    if (u_fuse < 0.0) return vec4(a, 1.0);
    vec3 b = sd_one(p + u_rect.xy - u_rect2.xy, u_rect2.zw, u_corner2, u_share2);
    float k = max(u_fuse * clamp(0.5 - 0.5 * dot(a.yz, b.yz), 0.0, 1.0), 0.001);
    float t = clamp(0.5 + 0.5 * (b.x - a.x) / k, 0.0, 1.0);
    vec2 n = mix(b.yz, a.yz, t);
    float slope = length(n);
    return vec4(mix(b.x, a.x, t) - k * t * (1.0 - t), n / max(slope, 1e-4), min(slope, 1.0));
}
vec3 sd_squircle(vec2 p) { return field(p).xyz; }

// Profile of a quarter circle bevel: 1 at the rim, falling steeply to 0.
float bevel(float t) {
    float u = 1.0 - clamp(t, 0.0, 1.0);
    return 1.0 - sqrt(max(1.0 - u * u, 0.0));
}

float lens(float depth, float side) {
    float d = OUTER * bevel(depth / max(OUTER_DEPTH, 0.5)) - REFRACTION * mix(1.0, side, SIDEWAYS) * bevel(depth / max(DEPTH, 0.5));
    if (PINCH > 0.0) {
        // a raised shoulder: sets in right at the outline and runs out smoothly inside
        float t = clamp(depth / max(PINCH_WIDTH, 1.0), 0.0, 1.0);
        d += PINCH * mix(1.0, 1.0 - side, SIDEWAYS) * (t < 0.5 ? 1.0 : sin(3.14159265 * t)) * sin(3.14159265 * t);
    }
    return d;
}

vec2 to_uv(vec2 p, float lod) {
    // stay inside what was copied, by as much as the filter reaches
    vec2 q = vec2(p.x - u_region.x, u_screen.y - p.y - u_region.y);
    vec2 m = min(vec2(exp2(lod) * 1.5), u_region.zw * 0.5);
    return clamp(q, m, u_region.zw - m) / u_tex_size;
}

// Bicubic lookup in one mip level: smooth where plain bilinear would look blocky.
vec3 bicubic(vec2 uv, float lod) {
    vec2 dim = vec2(textureSize(u_tex, int(lod)));
    vec2 x = uv * dim - 0.5;
    vec2 f = fract(x);
    vec2 i = floor(x);
    vec2 w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    vec2 w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    vec2 w3 = f * f * f / 6.0;
    vec2 w2 = 1.0 - w0 - w1 - w3;
    vec2 g0 = w0 + w1;
    vec2 g1 = w2 + w3;
    vec2 h0 = (i - 0.5 + w1 / g0) / dim;
    vec2 h1 = (i + 1.5 + w3 / g1) / dim;
    vec3 a = textureLod(u_tex, vec2(h0.x, h0.y), lod).rgb;
    vec3 b = textureLod(u_tex, vec2(h1.x, h0.y), lod).rgb;
    vec3 c = textureLod(u_tex, vec2(h0.x, h1.y), lod).rgb;
    vec3 d = textureLod(u_tex, vec2(h1.x, h1.y), lod).rgb;
    return mix(mix(d, c, g0.x), mix(b, a, g0.x), g0.y);
}

// Backdrop at pixel `p`, blurred with a radius of about `r` pixels.
vec3 sample_bg(vec2 p, float r) {
    if (r < 0.35) return textureLod(u_tex, to_uv(p, 0.0), 0.0).rgb;
    float lod = clamp(log2(1.0 + r * 0.75), 0.0, 5.0);
    float l0 = floor(lod);
    float l1 = min(l0 + 1.0, 5.0);
    vec2 uv = to_uv(p, l1);
    vec3 a = l0 < 0.5 ? textureLod(u_tex, uv, 0.0).rgb : bicubic(uv, l0);
    if (lod - l0 < 0.02) return a;
    return mix(a, bicubic(uv, l1), lod - l0);
}

// Cheap version for very soft lookups.
vec3 sample_wide(vec2 p, float r) {
    float lod = clamp(floor(log2(1.0 + r * 0.75) + 0.5), 0.0, 5.0);
    return bicubic(to_uv(p, lod), lod);
}
vec3 vibrance(vec3 c, float s) { return max(mix(vec3(luma(c)), c, s), vec3(0.0)); }

// Brightness of the glass over a backdrop of brightness `l`.
float tone(float l) {
    float range = max(FACE_HI - FACE_LO, 0.001);
    float s = FACE_SLOPE;
    if (s < range) return FACE_LO + s * l + (range - s) * l * l;
    float r = s / range;
    return FACE_LO + s * l / pow(1.0 + (r * r * r - 1.0) * l * l * l, 1.0 / 3.0);
}

void main() {
    vec2 px = vec2(gl_FragCoord.x, u_screen.y - gl_FragCoord.y);
    vec2 p = px - u_rect.xy;
    vec4 f = field(p);
    float d = f.x;
    vec2 n = f.yz;
    float cov = smoothstep(0.72, -0.72, d);
    float op = OPACITY;

    // shadow under the glass; hollow = only the edge casts it, as with a clear lens
    vec4 under = vec4(0.0);
    float ring = 0.0;
    if (SHADOW > 0.001 && (cov < 1.0 || SHADOW_HOLLOW > 0.0)) {
        float ds = sd_squircle(p - vec2(0.0, SHADOW_Y)).x;
        float x = (ds + 0.2 * SHADOW_RADIUS) / max(0.44 * SHADOW_RADIUS, 1.0);
        ring = exp(-0.5 * x * x) * (1.0 + 0.6 * DARKNESS) * SHADOW_HOLLOW;
        float full = 1.0 / (1.0 + exp(ds / (SHADOW_RADIUS * 0.38)));
        under.a = clamp(SHADOW * (full * (1.0 - SHADOW_HOLLOW) + ring) * op, 0.0, 1.0);
        if (SHADOW_TINT > 0.0 && under.a > 0.004) {
            // light that crossed the body colours its shadow
            float body = min(u_rect.z, u_rect.w);
            vec3 bg = vibrance(sample_wide(mix(px - n * (max(d, 0.0) + body * 0.95), u_rect.xy, 0.55), max(body * 1.6, 10.0 * PPP)), 2.4);
            under.rgb = min(bg * bg * 1.05, vec3(1.0)) * SHADOW_TINT * under.a;
        }
    }
    // the fine dark line just outside the outline, strongest left and right
    if (cov < 1.0 && DARK_EDGE > 0.0) {
        float line = exp(-pow(max(d, 0.0) / max(0.55 * PPP, 1.0), 2.6));
        float sides = mix(0.35 * (1.0 - DARKNESS), 1.0, n.x * n.x);
        float amount = DARK_EDGE * mix(0.50, 0.19, DARKNESS) * sides * line * op;
        if (amount > 0.002) {
            vec3 behind = sample_bg(px - n * (max(d, 0.0) + 2.0 * PPP), 2.0);
            float k = min(amount / max(luma(behind), 0.02), 0.95);
            under = vec4(under.rgb * (1.0 - k), 1.0 - (1.0 - under.a) * (1.0 - k));
        }
    }

    vec4 res = under;
    if (cov > 0.0) {
        float depth = max(-d / max(f.w, 0.02), 0.0);
        float side = n.x * n.x * n.x * n.x;
        float shift = lens(depth, side);
        // colours that part along the outline instead of along the bend
        vec2 across = vec2(-n.y, n.x) * DISPERSION * ACROSS * abs(shift);
        float spill = LIGHT_SPILL * (1.0 - 0.5 * DARKNESS) * exp(-depth / max(DEPTH * 0.8, 1.0));
        float bend = DISPERSION * (1.0 - ACROSS);
        // how many backdrop pixels one screen pixel covers: the rim is supersampled
        float foot = abs(1.0 - lens(depth + 0.5, side) + lens(max(depth - 0.5, 0.0), side));
        // the rim of real glass stays clearer than its body
        float blur = BLUR * mix(0.45, 1.0, smoothstep(0.0, max(DEPTH, 1.0), depth));
        float spread = abs(shift * bend) + abs(across.x) + abs(across.y);
        vec3 c;
        if (blur < 3.0 && (spread > 0.35 || foot > 1.3)) {
            vec3 sum = vec3(0.0);
            vec3 wsum = vec3(0.0);
            float rr = max(blur < 1.2 ? 0.0 : blur, min(foot * 0.09, 2.0));
            const int STEPS = 16;
            for (int i = 0; i < STEPS; i++) {
                float t = (float(i) + 0.5) / float(STEPS);
                float sub = (float((i * 5 + 2) % STEPS) + 0.5) / float(STEPS) - 0.5;
                vec3 w = max(vec3(1.0) - abs(vec3(t) - vec3(0.0, 0.5, 1.0)) * 1.9, vec3(0.0));
                float hue = 1.0 - 2.0 * t;
                float k = lens(max(depth + sub, 0.0), side) * (1.0 + bend * hue) - sub;
                sum += sample_bg(px + n * k + across * hue, rr) * w;
                wsum += w;
            }
            c = sum / wsum;
        } else {
            blur = max(blur, min((foot - 1.0) * 0.4, 6.0));
            if (spread > 0.35) {
                c.r = sample_bg(px + n * shift * (1.0 + bend) + across, blur).r;
                c.g = sample_bg(px + n * shift, blur).g;
                c.b = sample_bg(px + n * shift * (1.0 - bend) - across, blur).b;
            } else {
                c = sample_bg(px + n * shift, blur);
            }
        }

        // light from the wider surroundings spills onto the edge
        if (spill > 0.008) {
            c = mix(c, vibrance(sample_wide(px + n * (DEPTH * 0.8 + 6.0 * PPP), 14.0 * PPP), 1.5), spill);
        }

        // face: only the brightness is remapped, colour passes through at full strength
        float lum = luma(c);
        c = clamp(vec3(tone(lum)) + (c - vec3(lum)) * SATURATION, 0.0, 1.0);
        // coloured glass keeps its hue but follows the brightness behind it
        vec3 toned = u_tint.rgb * (0.86 + 0.26 * lum) + vec3(0.05 * lum);
        c = mix(c, toned, u_tint.a);

        // a soft ring of shade inside, a little lower than the glass
        if (INNER_SHADOW > 0.001) {
            float ds = sd_squircle(p - vec2(0.0, 7.2 * PPP)).x;
            float x = (ds / PPP + 3.0) / 5.2;
            c *= 1.0 - INNER_SHADOW * exp(-0.5 * x * x);
        }
        c *= 1.0 - SHADOW * ring;

        // light along the top and bottom edges; the mouse pointer adds a glint of its own
        float line = gauss(depth / max(RIM_WIDTH, 0.9));
        float level = n.y * n.y * (line + INNER_GLOW * exp(-depth / max(2.7 * PPP, 1.0)));
        float added = RIM * level * mix(0.33, 0.72, DARKNESS);
        vec2 tl = POINTER - px;
        float near = POINTER_ON / (1.0 + dot(tl, tl) / pow(130.0 * PPP, 2.0));
        added += RIM * near * line * pow(max(dot(n, normalize(tl + 1e-4)), 0.0), 2.0) * 0.8;
        c = min(c + vec3(added), vec3(1.0));

        // press light: an exposure, strongest at the touch
        if (GLOW > 0.001) {
            vec2 q = (px - GLOW_POS) / max(GLOW_RADIUS, 1.0);
            float w = GLOW * (0.27 + 0.73 * exp(-dot(q, q) * 1.6));
            vec3 lit = (1.0 + w) * (c + 0.42 * w * (c - vec3(luma(c))));
            // glass with a colour of its own keeps it
            c = clamp(mix(lit, mix(c, vec3(1.0), 0.25 * w), u_tint.a), 0.0, 1.0);
        }
        float a = cov * op;
        res = vec4(c * a, a) + under * (1.0 - a);
    }
    // half a step of noise, so soft blurs don't band
    float noise = fract(52.9829189 * fract(dot(px, vec2(0.06711056, 0.00583715)))) - 0.5;
    f_color = vec4(clamp(res.rgb + noise / 255.0 * res.a, 0.0, res.a), res.a);
}
