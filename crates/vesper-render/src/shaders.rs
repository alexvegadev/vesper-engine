use bytemuck::{Pod, Zeroable};
use vesper_protocol::ShaderInfo;

/// Default shader applied on first startup.
pub const DEFAULT_SHADER_ID: &str = "vesper-aurora";

/// Uniform buffer passed to every built-in WGSL wallpaper shader.
///
/// Layout is 32 bytes (16-byte aligned) and pre-wired with cursor & audio fields
/// for Phase 4 reactivity.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ShaderUniforms {
    pub resolution: [f32; 2],
    pub time: f32,
    pub delta_time: f32,
    pub cursor: [f32; 2],
    pub audio_level: f32,
    pub monitor_index: f32,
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
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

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
fn hash21(p: vec2<f32>) -> f32 {
    let h = dot(p, vec2<f32>(127.1, 311.7));
    return fract(sin(h) * 43758.5453123);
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
    let uv = vec2<f32>((in.uv.x - 0.5) * aspect, in.uv.y);
    let t = u.time * 0.18 + u.monitor_index * 1.7;

    // Deep midnight sky gradient
    let sky_top = vec3<f32>(0.025, 0.035, 0.085);
    let sky_bottom = vec3<f32>(0.055, 0.095, 0.165);
    var col = mix(sky_top, sky_bottom, smoothstep(0.0, 1.0, in.uv.y));

    // Layered aurora ribbons
    let q = vec2<f32>(
        fbm(uv * 1.6 + vec2<f32>(t * 0.45, -t * 0.25)),
        fbm(uv * 1.8 + vec2<f32>(-t * 0.35, t * 0.20) + vec2<f32>(4.2, 1.9))
    );
    let ribbon_wave = sin(uv.x * 2.6 + q.x * 4.5 + t * 1.4) * 0.14;
    let band1 = exp(-abs((in.uv.y - 0.42) - ribbon_wave) * 7.5);
    let band2 = exp(-abs((in.uv.y - 0.56) + ribbon_wave * 0.8 + (q.y - 0.5) * 0.22) * 6.0);

    let emerald = vec3<f32>(0.10, 0.85, 0.68);
    let violet = vec3<f32>(0.42, 0.26, 0.92);
    let cyan = vec3<f32>(0.12, 0.62, 0.95);

    let shimmer = 0.65 + 0.35 * sin(uv.x * 7.0 + q.y * 6.0 - t * 2.2);
    col = col + emerald * band1 * shimmer * 0.62;
    col = col + mix(cyan, violet, smoothstep(-0.6, 0.6, uv.x)) * band2 * (0.55 + 0.45 * q.x) * 0.58;

    // Subtle filmic vignette
    let centered = in.uv - vec2<f32>(0.5, 0.5);
    let vig = 1.0 - dot(centered, centered) * 0.55;
    col = col * clamp(vig, 0.55, 1.0);

    return vec4<f32>(pow(max(col, vec3<f32>(0.0)), vec3<f32>(0.95)), 1.0);
}
"#;

const WAVES_FRAGMENT: &str = r#"
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let aspect = u.resolution.x / max(u.resolution.y, 1.0);
    let p = vec2<f32>((in.uv.x - 0.5) * aspect, in.uv.y - 0.5);
    let t = u.time * 0.55 + u.monitor_index * 2.1;

    var col = mix(
        vec3<f32>(0.03, 0.05, 0.11),
        vec3<f32>(0.07, 0.11, 0.22),
        in.uv.y
    );

    // 5 smooth glowing silk wave ribbons
    for (var i = 0; i < 5; i = i + 1) {
        let fi = f32(i);
        let freq = 2.2 + fi * 0.55;
        let speed = 0.7 + fi * 0.18;
        let amp = 0.075 + 0.025 * sin(t * 0.4 + fi);
        let y_offset = (fi - 2.0) * 0.085;
        let wave = sin(p.x * freq + t * speed + fi * 1.3) * amp
                 + cos(p.x * (freq * 0.5) - t * 0.5 + fi) * (amp * 0.45);
        let dist = abs(p.y - y_offset - wave);
        let glow = 0.008 / (dist + 0.012);

        let hue_shift = fi * 0.22;
        let ribbon_col = vec3<f32>(
            0.25 + 0.55 * sin(1.1 + hue_shift + t * 0.15) * 0.5 + 0.25,
            0.48 + 0.35 * cos(2.0 + hue_shift),
            0.95
        );
        col = col + ribbon_col * glow * 0.19;
    }

    // Soft tone compression
    col = col / (vec3<f32>(1.0) + col * 0.45);
    return vec4<f32>(col, 1.0);
}
"#;

const DUSK_FRAGMENT: &str = r#"
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let aspect = u.resolution.x / max(u.resolution.y, 1.0);
    let uv = in.uv;
    let p = vec2<f32>((uv.x - 0.5) * aspect, 0.5 - uv.y);
    let t = u.time * 0.22 + u.monitor_index * 1.1;

    // Warm sunset-to-twilight horizon gradient
    let zenith = vec3<f32>(0.07, 0.05, 0.18);
    let mid = vec3<f32>(0.34, 0.14, 0.36);
    let horizon = vec3<f32>(0.94, 0.44, 0.28);

    let h_grad = clamp(uv.y, 0.0, 1.0);
    var col = mix(zenith, mid, smoothstep(0.0, 0.58, h_grad));
    col = mix(col, horizon, smoothstep(0.45, 0.96, h_grad));

    // Gently drifting solar orb glow
    let sun_center = vec2<f32>(sin(t * 0.3) * 0.12, -0.06 + cos(t * 0.25) * 0.03);
    let d_sun = length(p - sun_center);
    let sun_glow = exp(-d_sun * 3.8) * 0.55 + smoothstep(0.19, 0.175, d_sun) * 0.65;
    col = col + vec3<f32>(1.0, 0.72, 0.42) * sun_glow;

    // Layered atmospheric hills silhouette near bottom
    let hill1 = 0.74 + 0.045 * sin(uv.x * 5.2 + t * 0.35) + 0.02 * cos(uv.x * 11.0 - t * 0.2);
    let hill2 = 0.82 + 0.035 * sin(uv.x * 7.8 - t * 0.45 + 1.4);

    if (uv.y > hill1) {
        col = mix(col, vec3<f32>(0.11, 0.06, 0.16), 0.78);
    }
    if (uv.y > hill2) {
        col = vec3<f32>(0.05, 0.03, 0.09);
    }

    return vec4<f32>(col, 1.0);
}
"#;

/// Return all built-in Phase 1 WGSL shader presets.
pub fn builtin_shaders() -> Vec<BuiltinShader> {
    // Combine shared vertex shader + fragment body using static leaks avoided via lazy const strings:
    // we expose compiled WGSL source via `shader_source`.
    vec![
        BuiltinShader {
            id: "vesper-aurora",
            name: "Vesper Aurora",
            description: "Slowly flowing emerald and violet northern lights over a twilight sky.",
            wgsl: AURORA_FRAGMENT,
        },
        BuiltinShader {
            id: "vesper-waves",
            name: "Silk Waves",
            description: "Harmonic glowing ribbons undulating smoothly across the desktop.",
            wgsl: WAVES_FRAGMENT,
        },
        BuiltinShader {
            id: "vesper-dusk",
            name: "Vesper Dusk",
            description: "Warm sunset gradient with drifting horizon glow and layered hills.",
            wgsl: DUSK_FRAGMENT,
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
    fn default_shader_exists() {
        assert!(find_builtin_shader(DEFAULT_SHADER_ID).is_some());
        assert_eq!(builtin_shaders().len(), 3);
    }

    #[test]
    fn uniform_buffer_is_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<ShaderUniforms>() % 16, 0);
        assert_eq!(std::mem::size_of::<ShaderUniforms>(), 32);
    }
}
