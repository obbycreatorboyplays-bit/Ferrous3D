//! wgpu (Metal on iOS) viewport renderer: offscreen color+depth pass, blitted into egui.
//! 0.4.0: shadow maps for up to 4 lights (a depth texture array), screen-space ambient occlusion
//! (SSAO from the depth buffer, blurred and applied in a composite pass) and sRGB output in Material
//! mode (the 0.3.0 viewport wrote linear values straight to the screen, which made lit-from-behind
//! sides look almost black).
use eframe::egui_wgpu::{self, wgpu, CallbackResources, CallbackTrait};
use glam::{Mat4, Vec2, Vec3, Vec4};
use rb_core::scene::{LightKind, ObjectData, Scene};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug)]
pub struct OrbitCam {
    pub target: Vec3,
    pub dist: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub ortho: bool,
    pub fov_deg: f32,
}

impl Default for OrbitCam {
    fn default() -> Self {
        OrbitCam { target: Vec3::ZERO, dist: 14.0, yaw: 0.85, pitch: 0.45, ortho: false, fov_deg: 50.0 }
    }
}

impl OrbitCam {
    pub fn eye(&self) -> Vec3 {
        let d = Vec3::new(self.pitch.cos() * self.yaw.sin(), -self.pitch.cos() * self.yaw.cos(), self.pitch.sin());
        self.target + d * self.dist
    }
    pub fn view(&self) -> Mat4 {
        let up = if self.pitch.abs() > 1.55 { Vec3::Y } else { Vec3::Z };
        Mat4::look_at_rh(self.eye(), self.target, up)
    }
    pub fn proj(&self, aspect: f32) -> Mat4 {
        if self.ortho {
            let h = self.dist * 0.5;
            Mat4::orthographic_rh(-h * aspect, h * aspect, -h, h, -1000.0, 1000.0)
        } else {
            Mat4::perspective_rh(self.fov_deg.to_radians(), aspect.max(0.01), 0.05, 2000.0)
        }
    }
    pub fn orbit(&mut self, d: Vec2) {
        self.yaw += d.x * 0.008;
        self.pitch = (self.pitch + d.y * 0.008).clamp(-1.569, 1.569);
    }
    pub fn pan(&mut self, d: Vec2, viewport_h: f32) {
        let v = self.view().inverse();
        let right = v.transform_vector3(Vec3::X);
        let up = v.transform_vector3(Vec3::Y);
        let scale = if self.ortho { self.dist / viewport_h.max(1.0) } else { 2.0 * self.dist * (self.fov_deg.to_radians() / 2.0).tan() / viewport_h.max(1.0) };
        self.target += (-right * d.x + up * d.y) * scale;
    }
    pub fn zoom(&mut self, factor: f32) {
        self.dist = (self.dist / factor.max(0.01)).clamp(0.05, 5000.0);
    }
    /// World-space ray through a point in the viewport (0..w, 0..h).
    pub fn ray(&self, p: Vec2, size: Vec2) -> (Vec3, Vec3) {
        let ndc = Vec2::new(p.x / size.x * 2.0 - 1.0, 1.0 - p.y / size.y * 2.0);
        let inv = (self.proj(size.x / size.y) * self.view()).inverse();
        let a = inv.project_point3(Vec3::new(ndc.x, ndc.y, 0.0));
        let b = inv.project_point3(Vec3::new(ndc.x, ndc.y, 0.99));
        (a, (b - a).normalize_or(Vec3::NEG_Z))
    }
    pub fn project(&self, p: Vec3, size: Vec2) -> Option<Vec2> {
        let c = self.proj(size.x / size.y) * self.view() * p.extend(1.0);
        if c.w <= 1e-5 {
            return None;
        }
        let n = c.truncate() / c.w;
        Some(Vec2::new((n.x * 0.5 + 0.5) * size.x, (1.0 - (n.y * 0.5 + 0.5)) * size.y))
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub nrm: [f32; 3],
    pub uv: [f32; 2],
    pub col: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LineVertex {
    pub pos: [f32; 3],
    pub col: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    world: [f32; 4],
    mode: [f32; 4], // x: 0 solid, 1 material, 2 flat-color; y: light count
    light_pos: [[f32; 4]; 4],
    light_col: [[f32; 4]; 4],
    /// 0.4.0: one shadow map per light (up to 4), layers of a depth texture array
    light_vp: [[[f32; 4]; 4]; MAX_SHADOWS],
    shadow: [f32; 4],    // x: any shadows, y: normal offset, z: texel size
    shadow_on: [f32; 4], // per light: 1 = has a shadow map
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ShadowU {
    vp: [[f32; 4]; 4],
    _pad: [f32; 48],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct AoU {
    proj: [[f32; 4]; 4],
    inv_proj: [[f32; 4]; 4],
    params: [f32; 4], // radius (view units), intensity, enabled, bias
    size: [f32; 4],   // w, h, 1/w, 1/h
}

pub const MAX_SHADOWS: usize = 4;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DrawU {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    pbr: [f32; 4],      // metallic, roughness, has_tex, use_vcol
    emission: [f32; 4], // rgb*strength, selected outline flag
    _pad: [f32; 12],
}

/// One draw item prepared on the CPU each time geometry changes.
pub struct DrawItem {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub model: Mat4,
    pub color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emission: [f32; 3],
    pub texture: Option<usize>,
    pub use_vcol: bool,
}

#[derive(Default)]
pub struct FrameData {
    pub items: Vec<DrawItem>,
    pub lines: Vec<LineVertex>,
    pub overlay_lines: Vec<LineVertex>,
    pub images: Vec<(u64, u32, u32, Arc<Vec<u8>>)>, // (key, w, h, rgba)
    pub generation: u64,
}

#[derive(Clone)]
pub struct ViewParams {
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub world: [f32; 3],
    pub mode: u32,
    pub lights: Vec<(Vec3, [f32; 3], bool)>,
    /// Light view-projections for the shadow maps, one per light in `lights` order (None = that
    /// light casts no shadow); empty = shadows off.
    pub shadow_vps: Vec<Option<Mat4>>,
    /// Camera projection (for SSAO) and SSAO radius in world units / strength; None = AO off.
    pub proj: Mat4,
    pub ao: Option<(f32, f32)>,
}

pub struct ViewportCallback {
    pub frame: Arc<Mutex<FrameData>>,
    pub params: ViewParams,
    pub size_px: [u32; 2],
}

struct GpuItem {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    count: u32,
    texture: Option<usize>,
}

struct Target {
    w: u32,
    h: u32,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    ao_view: wgpu::TextureView,
    final_tex: wgpu::Texture,
    final_view: wgpu::TextureView,
    ssao_bg: wgpu::BindGroup,
    comp_bg: wgpu::BindGroup,
    blit_bg: wgpu::BindGroup,
}

pub struct ViewportGpu {
    mesh_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_layers: Vec<wgpu::TextureView>,
    shadow_u: wgpu::Buffer,
    shadow_u_bg: wgpu::BindGroup,
    ssao_pipeline: wgpu::RenderPipeline,
    comp_pipeline: wgpu::RenderPipeline,
    ao_u: wgpu::Buffer,
    ssao_bgl: wgpu::BindGroupLayout,
    comp_bgl: wgpu::BindGroupLayout,
    line_pipeline: wgpu::RenderPipeline,
    overlay_pipeline: wgpu::RenderPipeline,
    blit_pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    draws: wgpu::Buffer,
    draws_cap: usize,
    globals_bg: wgpu::BindGroup,
    draw_bgl: wgpu::BindGroupLayout,
    draw_bg: wgpu::BindGroup,
    tex_bgl: wgpu::BindGroupLayout,
    blit_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::BindGroup,
    textures: HashMap<usize, (u64, wgpu::BindGroup)>,
    items: Vec<GpuItem>,
    lines: Option<(wgpu::Buffer, u32)>,
    overlay: Option<(wgpu::Buffer, u32)>,
    generation: u64,
    target: Option<Target>,
    format: wgpu::TextureFormat,
    white_init: Option<wgpu::Texture>,
}

const SHADER: &str = r#"
struct Globals {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    world: vec4<f32>,
    mode: vec4<f32>,
    light_pos: array<vec4<f32>, 4>,
    light_col: array<vec4<f32>, 4>,
    light_vp: array<mat4x4<f32>, 4>,
    shadow: vec4<f32>,
    shadow_on: vec4<f32>,
};
struct Draw {
    model: mat4x4<f32>,
    color: vec4<f32>,
    pbr: vec4<f32>,
    emission: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var shadow_map: texture_depth_2d_array;
@group(0) @binding(2) var shadow_samp: sampler_comparison;
@group(1) @binding(0) var<uniform> d: Draw;
@group(2) @binding(0) var tex: texture_2d<f32>;
@group(2) @binding(1) var samp: sampler;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) wpos: vec3<f32>,
    @location(1) nrm: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) col: vec4<f32>,
};

@vertex
fn vs_mesh(@location(0) p: vec3<f32>, @location(1) n: vec3<f32>, @location(2) uv: vec2<f32>, @location(3) c: vec4<f32>) -> VOut {
    var o: VOut;
    let w = d.model * vec4<f32>(p, 1.0);
    o.pos = g.view_proj * w;
    o.wpos = w.xyz;
    o.nrm = normalize((d.model * vec4<f32>(n, 0.0)).xyz);
    o.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    o.col = c;
    return o;
}

// 3x3 PCF lookup into light k's shadow map (1 = lit, 0 = shadowed)
fn shadow_factor(k: i32, wpos: vec3<f32>, n: vec3<f32>) -> f32 {
    if (g.shadow.x < 0.5 || g.shadow_on[k] < 0.5) { return 1.0; }
    let lp = g.light_vp[k] * vec4<f32>(wpos + n * g.shadow.y, 1.0);
    let ndc = lp.xyz / lp.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 || ndc.z < 0.0) { return 1.0; }
    var s = 0.0;
    for (var i = -1; i <= 1; i = i + 1) {
        for (var j = -1; j <= 1; j = j + 1) {
            s = s + textureSampleCompareLevel(shadow_map, shadow_samp, uv + vec2<f32>(f32(i), f32(j)) * g.shadow.z, k, ndc.z - 0.001);
        }
    }
    return s / 9.0;
}

fn ggx(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, rough: f32) -> f32 {
    let h = normalize(l + v);
    let a = max(rough * rough, 0.03);
    let a2 = a * a;
    let ndh = max(dot(n, h), 0.0);
    let dd = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / (3.14159 * dd * dd);
}

@fragment
fn fs_mesh(i: VOut, @builtin(front_facing) ff: bool) -> @location(0) vec4<f32> {
    var albedo = d.color;
    if (d.pbr.z > 0.5) {
        albedo = albedo * textureSample(tex, samp, i.uv);
    }
    if (d.pbr.w > 0.5) {
        albedo = albedo * i.col;
    }
    var n = normalize(i.nrm);
    if (!ff) { n = -n; }
    let v = normalize(g.eye.xyz - i.wpos);
    var col = vec3<f32>(0.0);
    let metal = d.pbr.x;
    let rough = d.pbr.y;
    let f0 = mix(vec3<f32>(0.04), albedo.rgb, metal);
    if (g.mode.x < 0.5) {
        // Solid: studio lighting (key + fill + rim), like Blender's workbench
        let l1 = normalize(vec3<f32>(0.4, -0.6, 0.8));
        let l2 = normalize(vec3<f32>(-0.7, 0.3, 0.2));
        let ndl = max(dot(n, l1), 0.0) * 0.8 + max(dot(n, l2), 0.0) * 0.3 + 0.25;
        let spec = pow(max(dot(n, normalize(l1 + v)), 0.0), 32.0) * 0.25 * (1.0 - rough);
        col = albedo.rgb * ndl + vec3<f32>(spec);
        col = col * mix(0.55, 1.0, shadow_factor(0, i.wpos, n));
    } else if (g.mode.x < 1.5) {
        let cnt = i32(g.mode.y);
        for (var k = 0; k < 4; k = k + 1) {
            if (k >= cnt) { break; }
            let lp = g.light_pos[k];
            var l: vec3<f32>;
            var rad: vec3<f32>;
            if (lp.w > 0.5) {
                l = normalize(-lp.xyz);
                rad = g.light_col[k].rgb;
            } else {
                let dv = lp.xyz - i.wpos;
                let d2 = max(dot(dv, dv), 0.01);
                l = dv / sqrt(d2);
                rad = g.light_col[k].rgb / d2;
            }
            let ndl = max(dot(n, l), 0.0) * shadow_factor(k, i.wpos, n);
            let hv = normalize(l + v);
            let f = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - max(dot(hv, v), 0.0), 5.0);
            let spec = ggx(n, v, l, rough) * f * 0.25;
            let kd = (vec3<f32>(1.0) - f) * (1.0 - metal);
            col = col + (kd * albedo.rgb / 3.14159 + spec) * rad * ndl;
        }
        col = col + g.world.rgb * albedo.rgb * (1.0 - metal * 0.5) + g.world.rgb * f0 * 0.5;
        col = col + d.emission.rgb;
        // same tone map + sRGB encoding as the CPU renderer (the target stores display values)
        col = min(col / (col + vec3<f32>(1.0)) * 1.6, vec3<f32>(1.0));
        col = select(1.055 * pow(col, vec3<f32>(1.0 / 2.4)) - 0.055, col * 12.92, col <= vec3<f32>(0.0031308));
        return vec4<f32>(col, 1.0);
    } else {
        col = albedo.rgb;
    }
    col = col + d.emission.rgb;
    return vec4<f32>(col, 1.0);
}

struct LOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) col: vec4<f32>,
};
@vertex
fn vs_line(@location(0) p: vec3<f32>, @location(1) c: vec4<f32>) -> LOut {
    var o: LOut;
    o.pos = g.view_proj * vec4<f32>(p, 1.0);
    o.pos.z = o.pos.z - 0.0005 * o.pos.w;
    o.col = c;
    return o;
}
@fragment
fn fs_line(i: LOut) -> @location(0) vec4<f32> {
    return i.col;
}
"#;

const BLIT: &str = r#"
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
struct O { @builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> O {
    var o: O;
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    o.p = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    o.uv = vec2<f32>(x, y);
    return o;
}
@fragment fn fs(i: O) -> @location(0) vec4<f32> { return textureSample(t, s, i.uv); }
"#;

const SHADOW_SHADER: &str = r#"
struct ShadowU { vp: mat4x4<f32> };
struct Draw {
    model: mat4x4<f32>,
    color: vec4<f32>,
    pbr: vec4<f32>,
    emission: vec4<f32>,
};
@group(0) @binding(0) var<uniform> su: ShadowU;
@group(1) @binding(0) var<uniform> d: Draw;
@vertex
fn vs_shadow(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {
    return su.vp * (d.model * vec4<f32>(p, 1.0));
}
"#;

/// SSAO from the depth buffer: view-space position and normal are rebuilt from depth, then 16
/// hemisphere samples (rotated per pixel) test whether nearby geometry covers them.
const SSAO_SHADER: &str = r#"
struct AoU { proj: mat4x4<f32>, inv_proj: mat4x4<f32>, params: vec4<f32>, size: vec4<f32> };
@group(0) @binding(0) var<uniform> u: AoU;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
struct O { @builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> O {
    var o: O;
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    o.p = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    o.uv = vec2<f32>(x, y);
    return o;
}
fn depth_at(px: vec2<i32>) -> f32 {
    let c = clamp(px, vec2<i32>(0), vec2<i32>(i32(u.size.x) - 1, i32(u.size.y) - 1));
    return textureLoad(depth_tex, c, 0);
}
fn view_pos(px: vec2<i32>) -> vec3<f32> {
    let uv = (vec2<f32>(px) + 0.5) * u.size.zw;
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth_at(px), 1.0);
    let v = u.inv_proj * ndc;
    return v.xyz / v.w;
}
fn hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}
@fragment fn fs(i: O) -> @location(0) vec4<f32> {
    if (u.params.z < 0.5) { return vec4<f32>(1.0); }
    let px = vec2<i32>(i.p.xy);
    let d0 = depth_at(px);
    if (d0 >= 1.0) { return vec4<f32>(1.0); }
    let p = view_pos(px);
    // normal from the neighbour on each axis whose depth is closer (keeps silhouettes clean)
    let pl = view_pos(px - vec2<i32>(1, 0));
    let pr = view_pos(px + vec2<i32>(1, 0));
    let pd = view_pos(px - vec2<i32>(0, 1));
    let pu = view_pos(px + vec2<i32>(0, 1));
    var dx = pr - p;
    if (abs(pl.z - p.z) < abs(pr.z - p.z)) { dx = p - pl; }
    var dy = pu - p;
    if (abs(pd.z - p.z) < abs(pu.z - p.z)) { dy = p - pd; }
    var n = normalize(cross(dy, dx));
    if (dot(n, p) > 0.0) { n = -n; }
    let a = hash(i.p.xy) * 6.2831853;
    var t = normalize(cross(n, vec3<f32>(cos(a), sin(a), 0.37)));
    let b = cross(n, t);
    let radius = u.params.x;
    var occ = 0.0;
    for (var k = 0; k < 16; k = k + 1) {
        let fk = f32(k);
        // points on a cosine-ish hemisphere, growing outward
        let r = (fk + 0.5) / 16.0;
        let phi = fk * 2.39996323;
        let h = sqrt(1.0 - r);
        let dir = t * (cos(phi) * sqrt(r)) + b * (sin(phi) * sqrt(r)) + n * h;
        let s = p + dir * radius * mix(0.15, 1.0, r * r);
        let c = u.proj * vec4<f32>(s, 1.0);
        let sn = c.xyz / c.w;
        let suv = vec2<f32>(sn.x * 0.5 + 0.5, 0.5 - sn.y * 0.5);
        if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0) { continue; }
        let scene = view_pos(vec2<i32>(suv * u.size.xy));
        let range = smoothstep(0.0, 1.0, radius / max(abs(p.z - scene.z), 1e-4));
        if (scene.z >= s.z + u.params.w) { occ = occ + range; }
    }
    let ao = pow(clamp(1.0 - occ / 16.0, 0.0, 1.0), u.params.y);
    return vec4<f32>(ao, ao, ao, 1.0);
}
"#;

/// Composite: 4x4 blur of the AO texture, multiplied into the color.
const COMPOSITE_SHADER: &str = r#"
struct AoU { proj: mat4x4<f32>, inv_proj: mat4x4<f32>, params: vec4<f32>, size: vec4<f32> };
@group(0) @binding(0) var<uniform> u: AoU;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var ao_tex: texture_2d<f32>;
struct O { @builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> O {
    var o: O;
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    o.p = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    o.uv = vec2<f32>(x, y);
    return o;
}
@fragment fn fs(i: O) -> @location(0) vec4<f32> {
    let px = vec2<i32>(i.p.xy);
    let c = textureLoad(color_tex, px, 0);
    if (u.params.z < 0.5) { return c; }
    let mx = vec2<i32>(i32(u.size.x) - 1, i32(u.size.y) - 1);
    var s = 0.0;
    for (var y = -2; y < 2; y = y + 1) {
        for (var x = -2; x < 2; x = x + 1) {
            s = s + textureLoad(ao_tex, clamp(px + vec2<i32>(x, y), vec2<i32>(0), mx), 0).r;
        }
    }
    let ao = s / 16.0;
    return vec4<f32>(c.rgb * ao, c.a);
}
"#;

const OFF_FMT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FMT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const AO_FMT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const SHADOW_SIZE: u32 = 2048;
const DRAW_STRIDE: u64 = 256;

impl ViewportGpu {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("rb-mesh"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let blit = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("rb-blit"), source: wgpu::ShaderSource::Wgsl(BLIT.into()) });
        let uni = |binding: u32, dynamic: bool, vis: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: vis,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: None },
            count: None,
        };
        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let globals_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                uni(0, false, vf),
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison), count: None },
            ],
        });
        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("rb-shadow"), size: wgpu::Extent3d { width: SHADOW_SIZE, height: SHADOW_SIZE, depth_or_array_layers: MAX_SHADOWS as u32 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: DEPTH_FMT, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] });
        let shadow_view = shadow_tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let shadow_layers: Vec<wgpu::TextureView> = (0..MAX_SHADOWS as u32).map(|l| shadow_tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2), base_array_layer: l, array_layer_count: Some(1), ..Default::default() })).collect();
        let shadow_samp = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, compare: Some(wgpu::CompareFunction::LessEqual), ..Default::default() });
        let draw_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[uni(0, true, vf)] });
        let tex_entries = [
            wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
        ];
        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &tex_entries });
        let blit_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &tex_entries });
        let globals = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: std::mem::size_of::<Globals>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let draws_cap = 64;
        let draws = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: DRAW_STRIDE * draws_cap as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &globals_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&shadow_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&shadow_samp) },
            ],
        });
        let draw_bg = Self::make_draw_bg(device, &draw_bgl, &draws);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&globals_bgl, &draw_bgl, &tex_bgl], push_constant_ranges: &[] });
        let line_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&globals_bgl], push_constant_ranges: &[] });
        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&blit_bgl], push_constant_ranges: &[] });
        let depth = |write: bool, cmp: wgpu::CompareFunction| Some(wgpu::DepthStencilState { format: DEPTH_FMT, depth_write_enabled: write, depth_compare: cmp, stencil: Default::default(), bias: Default::default() });
        let vattrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32x4];
        let lattrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let color_target = [Some(wgpu::ColorTargetState { format: OFF_FMT, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })];
        let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rb-mesh"),
            layout: Some(&mesh_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_mesh"), buffers: &[wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &vattrs }], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs_mesh"), targets: &color_target, compilation_options: Default::default() }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: depth(true, wgpu::CompareFunction::Less),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        // Shadow passes (one per light, into one layer of the array) use their own shader module and
        // a dynamic-offset uniform holding that light's view-projection; the array itself is only
        // bound as a texture in the main pass.
        let shadow_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("rb-shadow"), source: wgpu::ShaderSource::Wgsl(SHADOW_SHADER.into()) });
        let shadow_u_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[uni(0, true, wgpu::ShaderStages::VERTEX)] });
        let shadow_u = device.create_buffer(&wgpu::BufferDescriptor { label: Some("rb-shadow-u"), size: DRAW_STRIDE * MAX_SHADOWS as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let shadow_u_bg = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &shadow_u_bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &shadow_u, offset: 0, size: wgpu::BufferSize::new(std::mem::size_of::<ShadowU>() as u64) }) }] });
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&shadow_u_bgl, &draw_bgl], push_constant_ranges: &[] });
        let pos_attr = wgpu::vertex_attr_array![0 => Float32x3];
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rb-shadow"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState { module: &shadow_mod, entry_point: Some("vs_shadow"), buffers: &[wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &pos_attr }], compilation_options: Default::default() },
            fragment: None,
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH_FMT, depth_write_enabled: true, depth_compare: wgpu::CompareFunction::Less, stencil: Default::default(), bias: wgpu::DepthBiasState { constant: 2, slope_scale: 2.0, clamp: 0.0 } }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        // SSAO + composite
        let ssao_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("rb-ssao"), source: wgpu::ShaderSource::Wgsl(SSAO_SHADER.into()) });
        let comp_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("rb-composite"), source: wgpu::ShaderSource::Wgsl(COMPOSITE_SHADER.into()) });
        let ao_u = device.create_buffer(&wgpu::BufferDescriptor { label: Some("rb-ao-u"), size: std::mem::size_of::<AoU>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let fl = wgpu::ShaderStages::FRAGMENT;
        let ssao_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[uni(0, false, fl), wgpu::BindGroupLayoutEntry { binding: 1, visibility: fl, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None }],
        });
        let ftex = |binding: u32| wgpu::BindGroupLayoutEntry { binding, visibility: fl, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None };
        let comp_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[uni(0, false, fl), ftex(1), ftex(2)] });
        let fullscreen = |label: &str, module: &wgpu::ShaderModule, bgl: &wgpu::BindGroupLayout, fmt: wgpu::TextureFormat| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[bgl], push_constant_ranges: &[] });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module, entry_point: Some("fs"), targets: &[Some(fmt.into())], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let ssao_pipeline = fullscreen("rb-ssao", &ssao_mod, &ssao_bgl, AO_FMT);
        let comp_pipeline = fullscreen("rb-composite", &comp_mod, &comp_bgl, OFF_FMT);
        let make_line = |label: &str, d: Option<wgpu::DepthStencilState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&line_layout),
                vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_line"), buffers: &[wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<LineVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &lattrs }], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs_line"), targets: &color_target, compilation_options: Default::default() }),
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::LineList, ..Default::default() },
                depth_stencil: d,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let line_pipeline = make_line("rb-lines", depth(false, wgpu::CompareFunction::LessEqual));
        let overlay_pipeline = make_line("rb-overlay", depth(false, wgpu::CompareFunction::Always));
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rb-blit"),
            layout: Some(&blit_layout),
            vertex: wgpu::VertexState { module: &blit, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &blit, entry_point: Some("fs"), targets: &[Some(format.into())], compilation_options: Default::default() }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let white_tex = device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8UnormSrgb, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
        let white = Self::tex_bg(device, &tex_bgl, &white_tex, &sampler);
        let _ = &shadow_view;
        let mut s = ViewportGpu {
            mesh_pipeline,
            shadow_pipeline,
            shadow_layers,
            shadow_u,
            shadow_u_bg,
            ssao_pipeline,
            comp_pipeline,
            ao_u,
            ssao_bgl,
            comp_bgl,
            line_pipeline,
            overlay_pipeline,
            blit_pipeline,
            globals,
            draws,
            draws_cap,
            globals_bg,
            draw_bgl,
            draw_bg,
            tex_bgl,
            blit_bgl,
            sampler,
            white,
            textures: HashMap::new(),
            items: vec![],
            lines: None,
            overlay: None,
            generation: u64::MAX,
            target: None,
            format,
            white_init: None,
        };
        s.white_init = Some(white_tex);
        s
    }

    fn make_draw_bg(device: &wgpu::Device, bgl: &wgpu::BindGroupLayout, buf: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: buf, offset: 0, size: wgpu::BufferSize::new(std::mem::size_of::<DrawU>() as u64) }) }],
        })
    }

    fn tex_bg(device: &wgpu::Device, bgl: &wgpu::BindGroupLayout, t: &wgpu::Texture, s: &wgpu::Sampler) -> wgpu::BindGroup {
        let view = t.create_view(&Default::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(s) }] })
    }

    fn ensure_target(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        if let Some(t) = &self.target {
            if t.w == w && t.h == h {
                return;
            }
        }
        let mk = |fmt, usage| device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: fmt, usage, view_formats: &[] });
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let color = mk(OFF_FMT, rt);
        let depth = mk(DEPTH_FMT, rt);
        let ao = mk(AO_FMT, rt);
        let final_tex = mk(OFF_FMT, rt | wgpu::TextureUsages::COPY_SRC);
        let color_view = color.create_view(&Default::default());
        let depth_view = depth.create_view(&Default::default());
        let ao_view = ao.create_view(&Default::default());
        let final_view = final_tex.create_view(&Default::default());
        let ssao_bg = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.ssao_bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: self.ao_u.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&depth_view) }] });
        let comp_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.comp_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.ao_u.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&color_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&ao_view) },
            ],
        });
        let blit_bg = Self::tex_bg(device, &self.blit_bgl, &final_tex, &self.sampler);
        self.target = Some(Target { w, h, color_view, depth_view, ao_view, final_tex, final_view, ssao_bg, comp_bg, blit_bg });
    }
}

// The white texture must be uploaded once; stored here to init in prepare.
impl ViewportGpu {
    /// The finished image (after AO), what the screen shows.
    pub fn color_texture(&self) -> Option<&wgpu::Texture> {
        self.target.as_ref().map(|t| &t.final_tex)
    }

    fn upload_white(&mut self, queue: &wgpu::Queue) {
        if let Some(t) = self.white_init.take() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &[255, 255, 255, 255],
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
                wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
        }
    }
}

impl CallbackTrait for ViewportCallback {
    fn prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, _sd: &egui_wgpu::ScreenDescriptor, encoder: &mut wgpu::CommandEncoder, res: &mut CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(gpu) = res.get_mut::<ViewportGpu>() else { return vec![] };
        gpu.upload_white(queue);
        let [w, h] = [self.size_px[0].max(1), self.size_px[1].max(1)];
        gpu.ensure_target(device, w, h);
        let fd = self.frame.lock().unwrap();
        // textures
        for (key, iw, ih, px) in &fd.images {
            let idx = *key as usize >> 32;
            let ver = *key & 0xffff_ffff;
            let stale = gpu.textures.get(&idx).map(|t| t.0 != ver).unwrap_or(true);
            if stale && *iw > 0 && *ih > 0 {
                let t = device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: *iw, height: *ih, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8UnormSrgb, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                    px,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(iw * 4), rows_per_image: Some(*ih) },
                    wgpu::Extent3d { width: *iw, height: *ih, depth_or_array_layers: 1 },
                );
                let bg = ViewportGpu::tex_bg(device, &gpu.tex_bgl, &t, &gpu.sampler);
                gpu.textures.insert(idx, (ver, bg));
            }
        }
        use wgpu::util::DeviceExt;
        if gpu.generation != fd.generation {
            gpu.generation = fd.generation;
            gpu.items.clear();
            for it in &fd.items {
                if it.indices.is_empty() {
                    continue;
                }
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&it.vertices), usage: wgpu::BufferUsages::VERTEX });
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&it.indices), usage: wgpu::BufferUsages::INDEX });
                gpu.items.push(GpuItem { vb, ib, count: it.indices.len() as u32, texture: it.texture });
            }
            if fd.items.len() > gpu.draws_cap {
                gpu.draws_cap = fd.items.len().next_power_of_two();
                gpu.draws = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: DRAW_STRIDE * gpu.draws_cap as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
                gpu.draw_bg = ViewportGpu::make_draw_bg(device, &gpu.draw_bgl, &gpu.draws);
            }
        }
        // per-draw uniforms (cheap; rewritten each frame so material edits show instantly)
        let mut bytes = vec![0u8; DRAW_STRIDE as usize * fd.items.len().max(1)];
        let mut k = 0;
        for it in fd.items.iter().filter(|i| !i.indices.is_empty()) {
            let u = DrawU {
                model: it.model.to_cols_array_2d(),
                color: it.color,
                pbr: [it.metallic, it.roughness, if it.texture.is_some() { 1.0 } else { 0.0 }, if it.use_vcol { 1.0 } else { 0.0 }],
                emission: [it.emission[0], it.emission[1], it.emission[2], 0.0],
                _pad: [0.0; 12],
            };
            let off = k * DRAW_STRIDE as usize;
            bytes[off..off + std::mem::size_of::<DrawU>()].copy_from_slice(bytemuck::bytes_of(&u));
            k += 1;
        }
        queue.write_buffer(&gpu.draws, 0, &bytes);
        let mk_lines = |v: &Vec<LineVertex>| -> Option<(wgpu::Buffer, u32)> {
            (!v.is_empty()).then(|| (device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(v), usage: wgpu::BufferUsages::VERTEX }), v.len() as u32))
        };
        gpu.lines = mk_lines(&fd.lines);
        gpu.overlay = mk_lines(&fd.overlay_lines);
        let p = &self.params;
        let mut g = Globals {
            view_proj: p.view_proj.to_cols_array_2d(),
            eye: p.eye.extend(1.0).to_array(),
            world: [p.world[0], p.world[1], p.world[2], 1.0],
            mode: [p.mode as f32, p.lights.len().min(4) as f32, 0.0, 0.0],
            light_pos: [[0.0; 4]; 4],
            light_col: [[0.0; 4]; 4],
            light_vp: [Mat4::IDENTITY.to_cols_array_2d(); MAX_SHADOWS],
            shadow: [if p.shadow_vps.iter().any(|x| x.is_some()) && p.mode < 2 { 1.0 } else { 0.0 }, 0.02, 1.0 / SHADOW_SIZE as f32, 0.0],
            shadow_on: [0.0; 4],
        };
        for (k, vp) in p.shadow_vps.iter().take(MAX_SHADOWS).enumerate() {
            if let Some(m) = vp {
                g.light_vp[k] = m.to_cols_array_2d();
                g.shadow_on[k] = 1.0;
            }
        }
        for (i, (lp, lc, sun)) in p.lights.iter().take(4).enumerate() {
            g.light_pos[i] = [lp.x, lp.y, lp.z, if *sun { 1.0 } else { 0.0 }];
            g.light_col[i] = [lc[0], lc[1], lc[2], 1.0];
        }
        queue.write_buffer(&gpu.globals, 0, bytemuck::bytes_of(&g));
        drop(fd);
        if p.mode < 2 && !gpu.items.is_empty() {
            let mut su = vec![0u8; DRAW_STRIDE as usize * MAX_SHADOWS];
            for (k, vp) in p.shadow_vps.iter().take(MAX_SHADOWS).enumerate() {
                if let Some(m) = vp {
                    let u = ShadowU { vp: m.to_cols_array_2d(), _pad: [0.0; 48] };
                    let off = k * DRAW_STRIDE as usize;
                    su[off..off + std::mem::size_of::<ShadowU>()].copy_from_slice(bytemuck::bytes_of(&u));
                }
            }
            queue.write_buffer(&gpu.shadow_u, 0, &su);
            for (k, vp) in p.shadow_vps.iter().take(MAX_SHADOWS).enumerate() {
                if vp.is_none() {
                    continue;
                }
                let mut sp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rb-shadow"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &gpu.shadow_layers[k], depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                sp.set_pipeline(&gpu.shadow_pipeline);
                sp.set_bind_group(0, &gpu.shadow_u_bg, &[(k as u64 * DRAW_STRIDE) as u32]);
                for (j, it) in gpu.items.iter().enumerate() {
                    sp.set_bind_group(1, &gpu.draw_bg, &[(j as u64 * DRAW_STRIDE) as u32]);
                    sp.set_vertex_buffer(0, it.vb.slice(..));
                    sp.set_index_buffer(it.ib.slice(..), wgpu::IndexFormat::Uint32);
                    sp.draw_indexed(0..it.count, 0, 0..1);
                }
            }
        }
        // AO uniforms
        let ao_on = p.ao.is_some() && p.mode < 2;
        let (ao_r, ao_k) = p.ao.unwrap_or((0.5, 1.0));
        let aou = AoU { proj: p.proj.to_cols_array_2d(), inv_proj: p.proj.inverse().to_cols_array_2d(), params: [ao_r, ao_k, if ao_on { 1.0 } else { 0.0 }, ao_r * 0.02], size: [w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32] };
        queue.write_buffer(&gpu.ao_u, 0, bytemuck::bytes_of(&aou));
        let tg = gpu.target.as_ref().unwrap();
        let (cv, dv) = (&tg.color_view, &tg.depth_view);
        {
            let bgc = wgpu::Color { r: p.world[0] as f64 * 0.6 + 0.12, g: p.world[1] as f64 * 0.6 + 0.12, b: p.world[2] as f64 * 0.6 + 0.13, a: 1.0 };
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rb-viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: cv, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(bgc), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: dv, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rp.set_pipeline(&gpu.mesh_pipeline);
            rp.set_bind_group(0, &gpu.globals_bg, &[]);
            for (k, it) in gpu.items.iter().enumerate() {
                rp.set_bind_group(1, &gpu.draw_bg, &[(k as u64 * DRAW_STRIDE) as u32]);
                let tb = it.texture.and_then(|t| gpu.textures.get(&t)).map(|t| &t.1).unwrap_or(&gpu.white);
                rp.set_bind_group(2, tb, &[]);
                rp.set_vertex_buffer(0, it.vb.slice(..));
                rp.set_index_buffer(it.ib.slice(..), wgpu::IndexFormat::Uint32);
                rp.draw_indexed(0..it.count, 0, 0..1);
            }
            if let Some((b, n)) = &gpu.lines {
                rp.set_pipeline(&gpu.line_pipeline);
                rp.set_bind_group(0, &gpu.globals_bg, &[]);
                rp.set_vertex_buffer(0, b.slice(..));
                rp.draw(0..*n, 0..1);
            }
            if let Some((b, n)) = &gpu.overlay {
                rp.set_pipeline(&gpu.overlay_pipeline);
                rp.set_bind_group(0, &gpu.globals_bg, &[]);
                rp.set_vertex_buffer(0, b.slice(..));
                rp.draw(0..*n, 0..1);
            }
        }
        if ao_on {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rb-ssao"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &tg.ao_view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rp.set_pipeline(&gpu.ssao_pipeline);
            rp.set_bind_group(0, &tg.ssao_bg, &[]);
            rp.draw(0..3, 0..1);
        }
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rb-composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &tg.final_view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rp.set_pipeline(&gpu.comp_pipeline);
            rp.set_bind_group(0, &tg.comp_bg, &[]);
            rp.draw(0..3, 0..1);
        }
        let _ = gpu.format;
        vec![]
    }

    fn paint(&self, _info: eframe::egui::PaintCallbackInfo, rp: &mut wgpu::RenderPass<'static>, res: &CallbackResources) {
        let Some(gpu) = res.get::<ViewportGpu>() else { return };
        let Some(t) = &gpu.target else { return };
        rp.set_pipeline(&gpu.blit_pipeline);
        rp.set_bind_group(0, &t.blit_bg, &[]);
        rp.draw(0..3, 0..1);
    }
}

// ---------- CPU-side frame building ----------

pub fn line(v: &mut Vec<LineVertex>, a: Vec3, b: Vec3, c: [f32; 4]) {
    v.push(LineVertex { pos: a.to_array(), col: c });
    v.push(LineVertex { pos: b.to_array(), col: c });
}

pub fn grid_lines(v: &mut Vec<LineVertex>, size: i32, step: f32) {
    for i in -size..=size {
        let t = i as f32 * step;
        let e = size as f32 * step;
        let c = if i == 0 { [0.0; 4] } else { [0.35, 0.35, 0.35, 0.5] };
        if i != 0 {
            line(v, Vec3::new(t, -e, 0.0), Vec3::new(t, e, 0.0), c);
            line(v, Vec3::new(-e, t, 0.0), Vec3::new(e, t, 0.0), c);
        }
    }
    let e = size as f32 * step;
    line(v, Vec3::new(-e, 0.0, 0.0), Vec3::new(e, 0.0, 0.0), [0.85, 0.25, 0.3, 0.9]);
    line(v, Vec3::new(0.0, -e, 0.0), Vec3::new(0.0, e, 0.0), [0.45, 0.75, 0.2, 0.9]);
}

pub fn lights_for(scene: &Scene, world: &HashMap<u64, Mat4>) -> Vec<(Vec3, [f32; 3], bool)> {
    let mut out = vec![];
    for o in scene.objects.iter().filter(|o| o.visible) {
        if let ObjectData::Light(l) = &o.data {
            let w = world.get(&o.id).copied().unwrap_or(Mat4::IDENTITY);
            let c = Vec3::from(l.color);
            match l.kind {
                LightKind::Sun => out.push((w.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z), (c * l.energy).to_array(), true)),
                _ => out.push((w.transform_point3(Vec3::ZERO), (c * l.energy / (4.0 * std::f32::consts::PI)).to_array(), false)),
            }
        }
    }
    if out.is_empty() {
        out.push((Vec3::new(-0.4, 0.5, -0.8).normalize(), [3.0, 3.0, 3.0], true));
    }
    out
}

pub fn vertices_from(rm: &rb_core::mesh::RenderMesh, colors: Option<&[[f32; 4]]>) -> Vec<Vertex> {
    (0..rm.positions.len())
        .map(|i| Vertex {
            pos: rm.positions[i].to_array(),
            nrm: rm.normals[i].to_array(),
            uv: rm.uvs[i].to_array(),
            col: colors.map(|c| c[rm.src_vert[i] as usize]).unwrap_or(rm.colors[i]),
        })
        .collect()
}

pub fn to_vec4(c: [f32; 4]) -> Vec4 {
    Vec4::from(c)
}

/// Light view-projections for viewport shadows, one per light in `lights_for` order (up to 4):
/// suns get an orthographic map, point/spot lights a perspective one toward the scene. Covers the
/// bounds of all meshes. Empty when there are no meshes.
pub fn shadow_matrices_for(sc: &Scene) -> Vec<Option<Mat4>> {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for o in &sc.objects {
        if let Some(m) = o.mesh() {
            let (a, b) = m.bounds();
            let w = sc.world_matrix(o.id);
            for c in 0..8 {
                let p = Vec3::new(if c & 1 == 0 { a.x } else { b.x }, if c & 2 == 0 { a.y } else { b.y }, if c & 4 == 0 { a.z } else { b.z });
                let q = w.transform_point3(p);
                lo = lo.min(q);
                hi = hi.max(q);
            }
        }
    }
    if lo.x > hi.x {
        return vec![];
    }
    let center = (lo + hi) * 0.5;
    let radius = ((hi - lo).length() * 0.5).max(0.5);
    let lights: Vec<(u64, LightKind)> = sc.objects.iter().filter(|o| o.visible).filter_map(|o| if let ObjectData::Light(l) = &o.data { Some((o.id, l.kind)) } else { None }).collect();
    let sun = |dir: Vec3| {
        let eye = center - dir * radius * 2.0;
        let up = if dir.z.abs() > 0.95 { Vec3::Y } else { Vec3::Z };
        Mat4::orthographic_rh(-radius, radius, -radius, radius, 0.01, radius * 4.0) * Mat4::look_at_rh(eye, center, up)
    };
    if lights.is_empty() {
        return vec![Some(sun(Vec3::new(-0.4, 0.5, -0.8).normalize()))];
    }
    lights
        .iter()
        .take(MAX_SHADOWS)
        .map(|&(lid, kind)| match kind {
            LightKind::Point | LightKind::Spot => {
                let lp = sc.world_matrix(lid).transform_point3(Vec3::ZERO);
                let d = (center - lp).length().max(0.1);
                if d <= radius * 1.05 {
                    return None; // light inside the scene: one map can't cover it
                }
                let fov = (2.0 * (radius / d).atan()).clamp(0.2, 2.6);
                let up = if (center - lp).normalize_or(Vec3::Z).z.abs() > 0.95 { Vec3::Y } else { Vec3::Z };
                Some(Mat4::perspective_rh(fov, 1.0, (d - radius).max(0.05), d + radius) * Mat4::look_at_rh(lp, center, up))
            }
            _ => Some(sun(sc.world_matrix(lid).transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z))),
        })
        .collect()
}

/// The first light's shadow matrix (0.3.0 API).
pub fn shadow_matrix_for(sc: &Scene) -> Option<Mat4> {
    shadow_matrices_for(sc).into_iter().next().flatten()
}
