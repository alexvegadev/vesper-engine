use bytemuck::{Pod, Zeroable};
use vesper_protocol::ShaderInfo;

/// Default shader applied on first startup.
pub const DEFAULT_SHADER_ID: &str = "vesper-aurora";

/// Uniform buffer passed to every built-in WGSL wallpaper shader.
///
/// Layout is 112 bytes (16-byte aligned), carrying screen dimensions, time,
/// desktop cursor parallax coordinates, and real-time WASAPI + `rustfft` spectrum bands.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ShaderUniforms {
    pub resolution: [f32; 2],
    pub time: f32,
    pub delta_time: f32,
    pub cursor: [f32; 2],
    pub audio_level: f32,
    pub monitor_index: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub _pad: f32,
    /// 16 logarithmic frequency bands packed as 4×vec4<f32> for std140/WGSL uniform alignment.
    pub bands: [[f32; 4]; 4],
}

/// Real-time audio & cursor inputs supplied each frame by `vesper-daemon`.
#[derive(Debug, Clone, Copy)]
pub struct ReactiveFrameInput {
    pub cursor_norm: [f32; 2],
    pub audio_level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub bands: [f32; 16],
}

impl Default for ReactiveFrameInput {
    fn default() -> Self {
        Self {
            cursor_norm: [0.5, 0.5],
            audio_level: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            bands: [0.0; 16],
        }
    }
}

impl ReactiveFrameInput {
    pub fn pack_bands(&self) -> [[f32; 4]; 4] {
        [
            [self.bands[0], self.bands[1], self.bands[2], self.bands[3]],
            [self.bands[4], self.bands[5], self.bands[6], self.bands[7]],
            [self.bands[8], self.bands[9], self.bands[10], self.bands[11]],
            [self.bands[12], self.bands[13], self.bands[14], self.bands[15]],
        ]
    }
}

/// A built-in full-screen WGSL shader preset.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinShader {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub wgsl: &'static str,
}

impl BuiltinShader {
    pub fn to_info(&self) -> ShaderInfo {
        ShaderInfo {
            id: self.id.to_string(),
            name: self.name.to_string(),
            description: self.description.to_string(),
        }
    }
}

const SHARED_VERTEX_AND_UNIFORMS: &str = r#"
struct Uniforms {
    resolution: vec2<f32>,
    time: f32,
    delta_time: f32,
    cursor: vec2<f32>,
    audio_level: f32,
    monitor_index: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    _pad: f32,
    bands: array<vec4<f32>, 4>,
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

fn sample_band(idx: u32) -> f32 {
    let clamped = min(idx, 15u);
    return u.bands[clamped >> 2u][clamped & 3u];
}

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    // Full-screen triangle covering clip space [-1, 1] without vertex buffers.
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>( 3.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let p = pos[idx];
    var out: VertexOut;
    out.clip_position = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}
"#;

const AURORA_FRAGMENT: &str = r#"
// Fast transcendental-free ALU hash (eliminates 32 sin() calls per pixel across 2x4-octave fbm).
fn hash21(p_in: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p_in.x, p_in.y, p_in.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((p3.x + p3.y) * p3.z);
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u2 = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u2.x), mix(c, d, u2.x), u2.y);
}

fn fbm(p_in: vec2<f32>) -> f32 {
    var p = p_in;
    var v = 0.0;
    var amp = 0.5;
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    for (var i = 0; i < 4; i = i + 1) {
        v = v + amp * noise(p);
        p = rot * p * 2.02;
        amp = amp * 0.5;
    }
    return v;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let aspect = u.resolution.x / max(u.resolution.y, 1.0);
    let parallax = (u.cursor - vec2<f32>(0.5, 0.5)) * vec2<f32>(0.10, 0.06);
    let uv = vec2<f32>((in.uv.x - 0.5) * aspect, in.uv.y) + parallax;
    let t = u.time * 0.18 + u.monitor_index * 1.7;

    // Deep midnight sky gradient
    let sky_top = vec3<f32>(0.025, 0.035, 0.085);
    let sky_bottom = vec3<f32>(0.055, 0.095, 0.165);
    var col = mix(sky_top, sky_bottom, smoothstep(0.0, 1.0, in.uv.y));

    // Layered aurora ribbons boosted subtly by live WASAPI bass/mid energy
    let audio_boost = 1.0 + u.bass * 0.55 + u.audio_level * 0.35;
    let q = vec2<f32>(
        fbm(uv * 1.6 + vec2<f32>(t * 0.45, -t * 0.25)),
        fbm(uv * 1.8 + vec2<f32>(-t * 0.35, t * 0.20) + vec2<f32>(4.2, 1.9))
    );
    let ribbon_wave = sin(uv.x * 2.6 + q.x * 4.5 + t * 1.4) * (0.14 + u.bass * 0.04);
    let band1 = exp(-abs((in.uv.y - 0.42 + parallax.y * 0.5) - ribbon_wave) * 7.5);
    let band2 = exp(-abs((in.uv.y - 0.56 - parallax.y * 0.4) + ribbon_wave * 0.8 + (q.y - 0.5) * 0.22) * 6.0);

    let emerald = vec3<f32>(0.10, 0.85, 0.68);
    let violet = vec3<f32>(0.42, 0.26, 0.92);
    let cyan = vec3<f32>(0.12, 0.62, 0.95);

    let shimmer = 0.65 + 0.35 * sin(uv.x * 7.0 + q.y * 6.0 - t * 2.2);
    col = col + emerald * band1 * shimmer * 0.62 * audio_boost;
    col = col + mix(cyan, violet, smoothstep(-0.6, 0.6, uv.x)) * band2 * (0.55 + 0.45 * q.x) * 0.58 * (1.0 + u.mid * 0.45);

    // Subtle filmic vignette
    let centered = in.uv - vec2<f32>(0.5, 0.5);
    let vig = 1.0 - dot(centered, centered) * 0.55;
    col = col * clamp(vig, 0.55, 1.0);

    return vec4<f32>(max(col, vec3<f32>(0.0)), 1.0);
}
"#;

const WAVES_FRAGMENT: &str = r#"
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let aspect = u.resolution.x / max(u.resolution.y, 1.0);
    let parallax = (u.cursor - vec2<f32>(0.5, 0.5)) * vec2<f32>(0.14, 0.08);
    let p = vec2<f32>((in.uv.x - 0.5) * aspect, in.uv.y - 0.5) + parallax * 0.5;
    let t = u.time * 0.55 + u.monitor_index * 2.1;

    var col = mix(
        vec3<f32>(0.03, 0.05, 0.11),
        vec3<f32>(0.07, 0.11, 0.22),
        in.uv.y
    );

    let sin_hue_t = sin(t * 0.15);
    let cos_hue_t = cos(t * 0.15);

    // 5 smooth glowing silk wave ribbons responding to FFT bands + cursor parallax
    for (var i = 0; i < 5; i = i + 1) {
        let fi = f32(i);
        let band_energy = sample_band(u32(i * 3 + 1));
        let freq = 2.2 + fi * 0.55;
        let speed = 0.7 + fi * 0.18;
        let amp = 0.075 + 0.025 * sin(t * 0.4 + fi) + band_energy * 0.065;
        let y_offset = (fi - 2.0) * 0.085;
        let wave = sin(p.x * freq + t * speed + fi * 1.3) * amp
                 + cos(p.x * (freq * 0.5) - t * 0.5 + fi) * (amp * 0.45);
        let dist = abs(p.y - y_offset - wave);
        let glow = (0.008 + band_energy * 0.007) / (dist + 0.012);

        let hue_phase = 1.1 + fi * 0.22;
        let red_wave = sin(hue_phase) * cos_hue_t + cos(hue_phase) * sin_hue_t;
        let ribbon_col = vec3<f32>(
            0.50 + 0.275 * red_wave,
            0.48 + 0.35 * cos(2.0 + fi * 0.22),
            0.95
        );
        col = col + ribbon_col * glow * 0.19;
    }

    col = col / (vec3<f32>(1.0) + col * 0.45);
    return vec4<f32>(col, 1.0);
}
"#;

const DUSK_FRAGMENT: &str = r#"
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let aspect = u.resolution.x / max(u.resolution.y, 1.0);
    let uv = in.uv;
    let parallax = (u.cursor - vec2<f32>(0.5, 0.5)) * vec2<f32>(0.08, 0.04);
    let p = vec2<f32>((uv.x - 0.5) * aspect, 0.5 - uv.y);
    let t = u.time * 0.22 + u.monitor_index * 1.1;

    // Warm sunset-to-twilight horizon gradient
    let zenith = vec3<f32>(0.07, 0.05, 0.18);
    let mid = vec3<f32>(0.34, 0.14, 0.36);
    let horizon = vec3<f32>(0.94, 0.44, 0.28);

    let h_grad = clamp(uv.y, 0.0, 1.0);
    var col = mix(zenith, mid, smoothstep(0.0, 0.58, h_grad));
    col = mix(col, horizon, smoothstep(0.45, 0.96, h_grad));

    // Gently drifting solar orb pulsing with bass + reacting to cursor parallax
    let sun_center = vec2<f32>(sin(t * 0.3) * 0.12, -0.06 + cos(t * 0.25) * 0.03) - parallax * 0.5;
    let d_sun = length(p - sun_center);
    let sun_radius = 0.175 + u.bass * 0.028;
    let sun_glow = exp(-d_sun * (3.8 - u.bass * 0.9)) * (0.55 + u.audio_level * 0.35)
                 + smoothstep(sun_radius + 0.015, sun_radius, d_sun) * 0.65;
    col = col + vec3<f32>(1.0, 0.72, 0.42) * sun_glow;

    // Layered atmospheric hills silhouette near bottom with depth parallax
    let hx1 = uv.x + parallax.x * 0.35;
    let hx2 = uv.x + parallax.x * 0.75;
    let hill1 = 0.74 + 0.045 * sin(hx1 * 5.2 + t * 0.35) + 0.02 * cos(hx1 * 11.0 - t * 0.2);
    let hill2 = 0.82 + 0.035 * sin(hx2 * 7.8 - t * 0.45 + 1.4);

    if (uv.y > hill1) {
        col = mix(col, vec3<f32>(0.11, 0.06, 0.16), 0.78);
    }
    if (uv.y > hill2) {
        col = vec3<f32>(0.05, 0.03, 0.09);
    }

    return vec4<f32>(col, 1.0);
}
"#;

const SPECTRUM_FRAGMENT: &str = r#"
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let aspect = u.resolution.x / max(u.resolution.y, 1.0);
    let t = u.time;

    // Deep obsidian studio backdrop with subtle cursor spotlight + bass pulse
    let cursor_dist = length(vec2<f32>((uv.x - u.cursor.x) * aspect, uv.y - u.cursor.y));
    let spotlight = exp(-cursor_dist * 3.2) * (0.14 + u.audio_level * 0.16);
    var col = mix(vec3<f32>(0.028, 0.032, 0.068), vec3<f32>(0.065, 0.045, 0.130), uv.y);
    col = col + vec3<f32>(0.42, 0.28, 0.92) * spotlight;

    // Ambient bass horizon ring behind the visualizer bars
    let p_center = vec2<f32>((uv.x - 0.5) * aspect, uv.y - 0.52);
    let ring_r = 0.26 + u.bass * 0.11;
    let ring = exp(-abs(length(p_center) - ring_r) * 28.0) * (0.28 + u.bass * 0.65);
    col = col + vec3<f32>(0.16, 0.86, 0.72) * ring;

    // 16-band real-time WASAPI FFT visualizer centered horizontally (with subtle idle wave)
    let margin = 0.14;
    let span = 1.0 - margin * 2.0;
    if (uv.x >= margin && uv.x <= 1.0 - margin) {
        let local_x = (uv.x - margin) / span;
        let f_idx = local_x * 16.0;
        let bar_idx = u32(clamp(floor(f_idx), 0.0, 15.0));
        let cell_x = fract(f_idx);

        let idle_wave = 0.045 + 0.025 * sin(t * 2.2 + f32(bar_idx) * 0.55);
        let energy = max(sample_band(bar_idx), idle_wave);
        let bar_height = clamp(energy * 0.52, 0.02, 0.56);

        let baseline = 0.78;
        let bar_top = baseline - bar_height;
        let in_bar_x = smoothstep(0.14, 0.22, cell_x) * (1.0 - smoothstep(0.78, 0.86, cell_x));

        // Emerald -> Cyan -> Violet gradient across the 16 bands
        let frac = f32(bar_idx) / 15.0;
        let bar_col = mix(vec3<f32>(0.12, 0.90, 0.72), vec3<f32>(0.68, 0.34, 0.98), frac);

        if (uv.y <= baseline && uv.y >= bar_top) {
            let v_grad = smoothstep(baseline, bar_top, uv.y);
            // Segmented LED look
            let seg = 0.80 + 0.20 * sin(uv.y * 190.0);
            col = col + bar_col * in_bar_x * (0.55 + 0.55 * v_grad) * seg;
        } else if (uv.y > baseline) {
            // Soft mirrored floor reflection
            let refl_y = baseline - (uv.y - baseline) * 2.2;
            if (refl_y >= bar_top) {
                let fade = exp(-(uv.y - baseline) * 14.0) * 0.34;
                col = col + bar_col * in_bar_x * fade;
            }
        }

        // Floating peak cap glow
        let cap_dist = abs(uv.y - (bar_top - 0.012));
        let cap_glow = exp(-cap_dist * 120.0) * in_bar_x * (0.55 + energy * 0.65);
        col = col + mix(bar_col, vec3<f32>(1.0), 0.45) * cap_glow;
    }

    // Subtle baseline laser
    let line_glow = exp(-abs(uv.y - 0.78) * 160.0) * (0.35 + u.mid * 0.45);
    col = col + vec3<f32>(0.25, 0.75, 0.95) * line_glow;

    return vec4<f32>(col / (vec3<f32>(1.0) + col * 0.32), 1.0);
}
"#;

/// Return all built-in WGSL shader presets (Phase 1 + Phase 4 audio-reactive spectrum).
pub fn builtin_shaders() -> Vec<BuiltinShader> {
    vec![
        BuiltinShader {
            id: "vesper-aurora",
            name: "Vesper Aurora",
            description: "Audio-reactive emerald & violet northern lights with cursor parallax.",
            wgsl: AURORA_FRAGMENT,
        },
        BuiltinShader {
            id: "vesper-waves",
            name: "Silk Waves",
            description: "Harmonic glowing ribbons undulating smoothly to live desktop audio.",
            wgsl: WAVES_FRAGMENT,
        },
        BuiltinShader {
            id: "vesper-dusk",
            name: "Vesper Dusk",
            description: "Warm twilight gradient with bass-pulsing horizon sun and parallax hills.",
            wgsl: DUSK_FRAGMENT,
        },
        BuiltinShader {
            id: "vesper-spectrum",
            name: "Audio Spectrum",
            description: "Real-time 16-band WASAPI FFT neon visualizer with mirrored floor glow.",
            wgsl: SPECTRUM_FRAGMENT,
        },
    ]
}

/// Look up a built-in shader by ID.
pub fn find_builtin_shader(id: &str) -> Option<BuiltinShader> {
    builtin_shaders().into_iter().find(|s| s.id == id)
}

/// Build the full combined vertex + fragment WGSL source for a built-in shader.
pub fn full_wgsl_source(shader: &BuiltinShader) -> String {
    format!("{SHARED_VERTEX_AND_UNIFORMS}\n{}", shader.wgsl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shader_and_spectrum_exist() {
        assert!(find_builtin_shader(DEFAULT_SHADER_ID).is_some());
        assert!(find_builtin_shader("vesper-spectrum").is_some());
        assert_eq!(builtin_shaders().len(), 4);
    }

    #[test]
    fn uniform_buffer_is_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<ShaderUniforms>() % 16, 0);
        assert_eq!(std::mem::size_of::<ShaderUniforms>(), 112);
    }
}
