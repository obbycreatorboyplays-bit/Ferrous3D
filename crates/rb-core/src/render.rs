//! CPU offscreen renderer: rasterizer with PBR shading (GGX + Lambert), lights and textures.
//! 0.3.0 adds ray-traced shadows, ambient occlusion, an HDRI / world-color environment and a
//! simple path tracer ("Cycles-lite": GGX + Lambert BSDF, next-event estimation for lights,
//! emissive surfaces, environment lighting, Russian roulette), all on a BVH.
use crate::eval::{evaluate, Evaluated};
use crate::nodes::resolved;
use crate::scene::{ImageTex, LightKind, Material, ObjectData, Scene};
use serde::{Deserialize, Serialize};
use glam::{Mat4, Vec2, Vec3, Vec4};
use std::f32::consts::PI;

/// World lighting (0.3.0). Without an HDRI the environment is `Scene::world_color * strength`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct World {
    /// Equirectangular HDRI / panorama image (index into Scene::images).
    #[serde(default)]
    pub hdri: Option<usize>,
    pub strength: f32,
    /// Rotation of the HDRI around Z (degrees).
    #[serde(default)]
    pub rotation_deg: f32,
    /// Show the HDRI behind the scene (otherwise only lights it).
    #[serde(default = "yes")]
    pub show_background: bool,
}
fn yes() -> bool {
    true
}
impl Default for World {
    fn default() -> Self {
        World { hdri: None, strength: 1.0, rotation_deg: 0.0, show_background: true }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Engine {
    /// Fast rasterizer (EEVEE-like): shadows + AO optional.
    #[default]
    Raster,
    /// Path tracer (Cycles-lite).
    PathTrace,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RenderConfig {
    pub engine: Engine,
    /// Path tracer samples per pixel.
    pub samples: u32,
    /// Path tracer max bounces.
    pub bounces: u32,
    /// Shadows (raster engine; the path tracer always has them).
    pub shadows: bool,
    /// Ambient occlusion (raster engine).
    pub ao: bool,
    pub ao_distance: f32,
    pub ao_samples: u32,
    /// Raster anti-aliasing (supersampling factor 1..3).
    #[serde(default = "one_u")]
    pub aa: u32,
    /// 0.5.0: denoise path-traced renders (edge-aware À-trous on albedo/normal/depth).
    #[serde(default)]
    pub denoise: bool,
}
fn one_u() -> u32 {
    1
}
impl Default for RenderConfig {
    fn default() -> Self {
        RenderConfig { engine: Engine::Raster, samples: 16, bounces: 4, shadows: true, ao: false, ao_distance: 1.0, ao_samples: 8, aa: 1, denoise: false }
    }
}

pub struct RenderSettings {
    /// Engine settings override (None = the scene's `render` settings).
    pub config: Option<RenderConfig>,
    pub width: u32,
    pub height: u32,
    /// View/projection override (else active camera, else default view).
    pub view: Option<Mat4>,
    pub fov_y_deg: f32,
    pub transparent: bool,
    pub frame: Option<f32>,
}

impl Default for RenderSettings {
    fn default() -> Self {
        RenderSettings { config: None, width: 640, height: 480, view: None, fov_y_deg: 40.0, transparent: false, frame: None }
    }
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn to_png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        use image::ImageEncoder;
        let _ = image::codecs::png::PngEncoder::new(&mut out).write_image(&self.rgba, self.width, self.height, image::ExtendedColorType::Rgba8);
        out
    }
}

#[derive(Clone, Copy)]
struct LightS {
    kind: LightKind,
    pos: Vec3,
    dir: Vec3,
    color: Vec3,
    cos_cut: f32,
    radius: f32,
}

pub(crate) fn srgb_to_lin(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
fn lin_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// Default 3/4 view looking at the scene bounds.
pub fn default_view(scene: &Scene) -> Mat4 {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for o in &scene.objects {
        if let Some(m) = o.mesh() {
            let w = scene.world_matrix(o.id);
            for v in &m.verts {
                let p = w.transform_point3(*v);
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
    }
    if lo.x > hi.x {
        lo = Vec3::splat(-1.0);
        hi = Vec3::splat(1.0);
    }
    let c = (lo + hi) * 0.5;
    let r = ((hi - lo).length() * 0.5).max(0.5);
    let eye = c + Vec3::new(1.0, -1.3, 0.8).normalize() * r * 3.0;
    Mat4::look_at_rh(eye, c, Vec3::Z)
}

pub fn render(scene: &Scene, s: &RenderSettings) -> Image {
    let ev = evaluate(scene, s.frame, true);
    if let Some(ct) = scene.compositor.as_ref().filter(|c| c.enabled) {
        if let Ok(img) = crate::v5::render5::render_composited(&ev, s, ct) {
            return img;
        }
    }
    render_evaluated(&ev, s)
}

pub fn render_evaluated(ev: &Evaluated, s: &RenderSettings) -> Image {
    let cfg = s.config.clone().unwrap_or_else(|| ev.scene.render.clone());
    let aa = if cfg.engine == Engine::Raster { cfg.aa.clamp(1, 3) } else { 1 };
    if aa > 1 {
        // supersample, then box-filter down
        let big = RenderSettings { config: Some(RenderConfig { aa: 1, ..cfg.clone() }), width: s.width.max(1) * aa, height: s.height.max(1) * aa, view: s.view, fov_y_deg: s.fov_y_deg, transparent: s.transparent, frame: s.frame };
        let im = render_evaluated(ev, &big);
        let (w, h) = (s.width.max(1), s.height.max(1));
        let mut out = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0u32; 4];
                for j in 0..aa {
                    for i in 0..aa {
                        let k = (((y * aa + j) * im.width + x * aa + i) * 4) as usize;
                        for c in 0..4 {
                            acc[c] += im.rgba[k + c] as u32;
                        }
                    }
                }
                let o = ((y * w + x) * 4) as usize;
                for c in 0..4 {
                    out[o + c] = (acc[c] / (aa * aa)) as u8;
                }
            }
        }
        return Image { width: w, height: h, rgba: out };
    }
    let scene = &ev.scene;
    let (w, h) = (s.width.max(1), s.height.max(1));
    let aspect = w as f32 / h as f32;
    let (view, fov) = match (s.view, scene.active_camera.and_then(|c| scene.object(c))) {
        (Some(v), _) => (v, s.fov_y_deg),
        (None, Some(cam)) => {
            let fov = if let ObjectData::Camera(c) = &cam.data { c.fov_deg } else { 40.0 };
            let cw = ev.world.get(&cam.id).copied().unwrap_or(Mat4::IDENTITY);
            // Blender fov is horizontal for landscape; convert to vertical
            let vfov = if aspect >= 1.0 { 2.0 * ((fov.to_radians() / 2.0).tan() / aspect).atan().to_degrees() } else { fov };
            (cw.inverse(), vfov)
        }
        (None, None) => (default_view(scene), s.fov_y_deg),
    };
    let proj = Mat4::perspective_rh(fov.to_radians(), aspect, 0.05, 1000.0);
    let eye = view.inverse().transform_point3(Vec3::ZERO);
    let lights = scene_lights(ev);
    let env = Env::new(scene);
    let need_tracer = cfg.engine == Engine::PathTrace || cfg.shadows || cfg.ao;
    let tracer = if need_tracer { Some(Tracer::build(ev)) } else { None };
    if cfg.engine == Engine::PathTrace && (cfg.denoise || crate::v5::render5::needs_v5(scene)) {
        let o = crate::v5::render5::PtOpts { samples: cfg.samples, bounces: cfg.bounces, denoise: cfg.denoise, ao_distance: cfg.ao_distance, transparent: s.transparent };
        let p = crate::v5::render5::render_passes(ev, s, &o);
        return crate::v5::render5::to_image(&p.combined, &p.alpha, p.width, p.height);
    }
    if cfg.engine == Engine::PathTrace {
        return path_trace(scene, tracer.as_ref().unwrap(), &env, &lights, view, proj, w, h, &cfg, s.transparent);
    }
    let inv_vp = (proj * view).inverse();
    let ray_dir = |x: u32, y: u32| -> Vec3 {
        let ndc = Vec2::new((x as f32 + 0.5) / w as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / h as f32 * 2.0);
        let a = inv_vp.project_point3(Vec3::new(ndc.x, ndc.y, 0.0));
        let b = inv_vp.project_point3(Vec3::new(ndc.x, ndc.y, 0.9));
        (b - a).normalize_or(Vec3::NEG_Z)
    };
    let bg_flat = if s.transparent { [0u8; 4] } else { env.background_rgba(Vec3::Z, false) };
    let mut color = vec![bg_flat; (w * h) as usize];
    if !s.transparent && env.has_hdri() && scene.world.show_background {
        for y in 0..h {
            for x in 0..w {
                color[(y * w + x) as usize] = env.background_rgba(ray_dir(x, y), true);
            }
        }
    }
    let mut depth = vec![f32::MAX; (w * h) as usize];
    let vp = proj * view;
    let shadow_cfg = (cfg.shadows, cfg.ao, cfg.ao_distance.max(0.01), cfg.ao_samples.clamp(1, 64));
    for eo in &ev.objects {
        let Some(o) = scene.object(eo.id) else { continue };
        if !o.visible || !scene.collections.get(o.collection).map(|c| c.visible).unwrap_or(true) {
            continue;
        }
        let Some(mesh) = &eo.mesh else { continue };
        let rm = mesh.to_render();
        let nm = eo.world.inverse().transpose();
        let wpos: Vec<Vec3> = rm.positions.iter().map(|p| eo.world.transform_point3(*p)).collect();
        let wn: Vec<Vec3> = rm.normals.iter().map(|n| nm.transform_vector3(*n).normalize_or(Vec3::Z)).collect();
        for (slot, idx) in &rm.groups {
            let mat = material_for(scene, o, *slot);
            let tex = mat.base_color_tex.and_then(|t| scene.images.get(t));
            let etex = mat.emission_tex.and_then(|t| scene.images.get(t));
            for t in idx.chunks(3) {
                let vs = [t[0] as usize, t[1] as usize, t[2] as usize];
                // clip-space vertices with attributes
                let mut poly: Vec<(Vec4, Vec3, Vec3, Vec2, Vec4)> = vs
                    .iter()
                    .map(|&i| (vp * wpos[i].extend(1.0), wpos[i], wn[i], rm.uvs[i], Vec4::from(rm.colors[i])))
                    .collect();
                // near clip
                poly = clip_near(poly);
                if poly.len() < 3 {
                    continue;
                }
                for k in 1..poly.len() - 1 {
                    raster_tri(&[poly[0], poly[k], poly[k + 1]], w, h, &mut color, &mut depth, &|p, n, uv, vc| {
                        let mut albedo = Vec4::from(mat.base_color) * vc;
                        if let Some(img) = tex {
                            let c = img.sample(uv.x, uv.y);
                            albedo *= Vec4::new(srgb_to_lin(c[0]), srgb_to_lin(c[1]), srgb_to_lin(c[2]), c[3]);
                        }
                        let mut emis = Vec3::from(mat.emission) * mat.emission_strength;
                        if let Some(img) = etex {
                            let c = img.sample(uv.x, uv.y);
                            emis *= Vec3::new(srgb_to_lin(c[0]), srgb_to_lin(c[1]), srgb_to_lin(c[2]));
                        }
                        let v = (eye - p).normalize_or(Vec3::Z);
                        let mut nn = n.normalize_or(Vec3::Z);
                        if nn.dot(v) < 0.0 {
                            nn = -nn;
                        }
                        let col = shade_ex(albedo.truncate(), mat.metallic, mat.roughness, nn, v, p, &lights, &env, tracer.as_ref(), shadow_cfg) + emis;
                        let mapped = tonemap(col);
                        [mapped.x, mapped.y, mapped.z, albedo.w]
                    });
                }
            }
        }
    }
    let rgba = color.into_iter().flatten().collect();
    Image { width: w, height: h, rgba }
}

pub(crate) fn material_for(scene: &Scene, o: &crate::scene::Object, slot: u16) -> Material {
    if let Some(m) = o.materials.get(slot as usize).and_then(|&mi| scene.materials.get(mi)) {
        return resolved(m);
    }
    let mut m = Material::default();
    if matches!(o.data, ObjectData::GreasePencil(_)) {
        // grease pencil strokes: vertex colors, matte
        m.base_color = [1.0; 4];
        m.roughness = 1.0;
    }
    m
}

/// Filmic-ish tone mapping to display sRGB (0..1).
pub(crate) fn tonemap(col: Vec3) -> Vec3 {
    let mapped = col / (col + Vec3::splat(1.0)) * 1.6;
    Vec3::new(lin_to_srgb(mapped.x), lin_to_srgb(mapped.y), lin_to_srgb(mapped.z))
}

fn scene_lights(ev: &Evaluated) -> Vec<LightS> {
    let scene = &ev.scene;
    let mut lights: Vec<LightS> = Vec::new();
    for o in &scene.objects {
        if !o.visible {
            continue;
        }
        if let ObjectData::Light(l) = &o.data {
            let wm = ev.world[&o.id];
            let col = Vec3::from(l.color);
            let pos = wm.transform_point3(Vec3::ZERO);
            let dir = wm.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z);
            let (color, cut) = match l.kind {
                LightKind::Sun => (col * l.energy, 0.0),
                LightKind::Point => (col * l.energy / (4.0 * PI), 0.0),
                LightKind::Spot => (col * l.energy / (4.0 * PI), (l.spot_angle / 2.0).cos()),
            };
            lights.push(LightS { kind: l.kind, pos, dir, color, cos_cut: cut, radius: l.radius.max(0.0) });
        }
    }
    if lights.is_empty() {
        lights.push(LightS { kind: LightKind::Sun, pos: Vec3::ZERO, dir: Vec3::new(-0.4, 0.5, -0.8).normalize(), color: Vec3::splat(3.0), cos_cut: 0.0, radius: 0.0 });
    }
    lights
}

// ---------------------------------------------------------------- environment (world color / HDRI)

pub struct Env<'a> {
    color: Vec3,
    strength: f32,
    img: Option<&'a ImageTex>,
    rot: f32,
    /// Diffuse irradiance map (equirect, IRR_W x IRR_H), linear.
    irr: Vec<Vec3>,
}
const IRR_W: usize = 32;
const IRR_H: usize = 16;

fn dir_to_uv(d: Vec3, rot: f32) -> (f32, f32) {
    let phi = d.y.atan2(d.x) - rot;
    let theta = d.z.clamp(-1.0, 1.0).acos();
    // Blender's equirect: u = atan2(dir.y, -dir.x) / 2pi + 0.5
    let u = (-phi / (2.0 * PI) + 0.5).rem_euclid(1.0);
    let v = 1.0 - theta / PI;
    (u, v)
}

impl<'a> Env<'a> {
    pub fn new(scene: &'a Scene) -> Self {
        let img = scene.world.hdri.and_then(|i| scene.images.get(i));
        let mut e = Env { color: Vec3::from(scene.world_color), strength: scene.world.strength.max(0.0), img, rot: scene.world.rotation_deg.to_radians(), irr: vec![] };
        if e.img.is_some() {
            e.build_irradiance();
        }
        e
    }
    pub fn has_hdri(&self) -> bool {
        self.img.is_some()
    }
    /// Radiance from direction `d` (linear).
    pub fn sample(&self, d: Vec3) -> Vec3 {
        match self.img {
            Some(img) => {
                let (u, v) = dir_to_uv(d, self.rot);
                Vec3::from(img.sample_linear(u, v)) * self.strength
            }
            None => self.color * self.strength,
        }
    }
    fn build_irradiance(&mut self) {
        // downsample the panorama, then cosine-convolve
        let (sw, sh) = (48usize, 24usize);
        let mut small = vec![(Vec3::ZERO, Vec3::ZERO, 0.0f32); sw * sh];
        for j in 0..sh {
            let theta = (j as f32 + 0.5) / sh as f32 * PI;
            for i in 0..sw {
                let phi = (i as f32 + 0.5) / sw as f32 * 2.0 * PI;
                let d = Vec3::new(theta.sin() * phi.cos(), theta.sin() * phi.sin(), theta.cos());
                let solid = theta.sin() * (PI / sh as f32) * (2.0 * PI / sw as f32);
                small[j * sw + i] = (d, self.sample(d), solid);
            }
        }
        self.irr = vec![Vec3::ZERO; IRR_W * IRR_H];
        for j in 0..IRR_H {
            let theta = (j as f32 + 0.5) / IRR_H as f32 * PI;
            for i in 0..IRR_W {
                let phi = (i as f32 + 0.5) / IRR_W as f32 * 2.0 * PI;
                let n = Vec3::new(theta.sin() * phi.cos(), theta.sin() * phi.sin(), theta.cos());
                let mut acc = Vec3::ZERO;
                for (d, c, sa) in &small {
                    let cs = n.dot(*d);
                    if cs > 0.0 {
                        acc += *c * cs * *sa;
                    }
                }
                self.irr[j * IRR_W + i] = acc / PI; // radiance-equivalent: E/pi
            }
        }
    }
    /// Cosine-weighted average radiance around normal `n` (diffuse ambient).
    pub fn irradiance(&self, n: Vec3) -> Vec3 {
        if self.irr.is_empty() {
            return self.sample(n);
        }
        let theta = n.z.clamp(-1.0, 1.0).acos();
        let mut phi = n.y.atan2(n.x);
        if phi < 0.0 {
            phi += 2.0 * PI;
        }
        let fx = phi / (2.0 * PI) * IRR_W as f32 - 0.5;
        let fy = (theta / PI * IRR_H as f32 - 0.5).clamp(0.0, (IRR_H - 1) as f32);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let gx = |x: f32| (x as i32).rem_euclid(IRR_W as i32) as usize;
        let y0u = y0 as usize;
        let y1u = (y0u + 1).min(IRR_H - 1);
        let p = |x: usize, y: usize| self.irr[y * IRR_W + x];
        let a = p(gx(x0), y0u).lerp(p(gx(x0 + 1.0), y0u), tx);
        let b = p(gx(x0), y1u).lerp(p(gx(x0 + 1.0), y1u), tx);
        a.lerp(b, ty)
    }
    fn background_rgba(&self, d: Vec3, hdri: bool) -> [u8; 4] {
        if hdri && self.img.is_some() {
            let c = tonemap(self.sample(d));
            return [(c.x * 255.0) as u8, (c.y * 255.0) as u8, (c.z * 255.0) as u8, 255];
        }
        // flat world color shown as-is (like 0.2.0)
        let w = self.color;
        [(lin_to_srgb(w.x) * 255.0) as u8, (lin_to_srgb(w.y) * 255.0) as u8, (lin_to_srgb(w.z) * 255.0) as u8, 255]
    }
}

// ---------------------------------------------------------------- BVH ray tracing

#[derive(Clone, Copy)]
struct Tri {
    v0: Vec3,
    e1: Vec3,
    e2: Vec3,
}

#[derive(Clone, Copy)]
struct BvhNode {
    lo: Vec3,
    hi: Vec3,
    /// leaf: first tri index; inner: right child index
    start: u32,
    /// leaf: tri count; inner: 0
    count: u32,
}

pub struct Hit {
    pub t: f32,
    pub tri: usize,
    pub u: f32,
    pub v: f32,
}

/// Triangles of the evaluated scene with shading attributes, in a BVH.
pub struct Tracer {
    tris: Vec<Tri>,
    nodes: Vec<BvhNode>,
    /// per tri: corner normals, uvs, colors, material index
    norms: Vec<[Vec3; 3]>,
    uvs: Vec<[Vec2; 3]>,
    cols: Vec<[Vec4; 3]>,
    mat: Vec<u32>,
    pub materials: Vec<Material>,
    images: Vec<ImageTex>,
}

impl Tracer {
    pub fn build(ev: &Evaluated) -> Tracer {
        let scene = &ev.scene;
        let mut t = Tracer { tris: vec![], nodes: vec![], norms: vec![], uvs: vec![], cols: vec![], mat: vec![], materials: vec![], images: scene.images.clone() };
        for eo in &ev.objects {
            let Some(o) = scene.object(eo.id) else { continue };
            if !o.visible || !scene.collections.get(o.collection).map(|c| c.visible).unwrap_or(true) {
                continue;
            }
            let Some(mesh) = &eo.mesh else { continue };
            let rm = mesh.to_render();
            let nm = eo.world.inverse().transpose();
            let wpos: Vec<Vec3> = rm.positions.iter().map(|p| eo.world.transform_point3(*p)).collect();
            let wn: Vec<Vec3> = rm.normals.iter().map(|n| nm.transform_vector3(*n).normalize_or(Vec3::Z)).collect();
            for (slot, idx) in &rm.groups {
                let mi = t.materials.len() as u32;
                t.materials.push(material_for(scene, o, *slot));
                for c in idx.chunks(3) {
                    let (a, b, cc) = (c[0] as usize, c[1] as usize, c[2] as usize);
                    let e1 = wpos[b] - wpos[a];
                    let e2 = wpos[cc] - wpos[a];
                    if e1.cross(e2).length_squared() < 1e-20 {
                        continue;
                    }
                    t.tris.push(Tri { v0: wpos[a], e1, e2 });
                    t.norms.push([wn[a], wn[b], wn[cc]]);
                    t.uvs.push([rm.uvs[a], rm.uvs[b], rm.uvs[cc]]);
                    t.cols.push([Vec4::from(rm.colors[a]), Vec4::from(rm.colors[b]), Vec4::from(rm.colors[cc])]);
                    t.mat.push(mi);
                }
            }
        }
        t.build_bvh();
        t
    }

    pub fn tri_count(&self) -> usize {
        self.tris.len()
    }

    fn build_bvh(&mut self) {
        let n = self.tris.len();
        if n == 0 {
            return;
        }
        let bb: Vec<(Vec3, Vec3, Vec3)> = self
            .tris
            .iter()
            .map(|t| {
                let (a, b, c) = (t.v0, t.v0 + t.e1, t.v0 + t.e2);
                let lo = a.min(b).min(c);
                let hi = a.max(b).max(c);
                (lo, hi, (lo + hi) * 0.5)
            })
            .collect();
        let mut order: Vec<usize> = (0..n).collect();
        let mut nodes: Vec<BvhNode> = Vec::with_capacity(2 * n);
        fn rec(order: &mut [usize], off: usize, bb: &[(Vec3, Vec3, Vec3)], nodes: &mut Vec<BvhNode>) -> usize {
            let mut lo = Vec3::splat(f32::MAX);
            let mut hi = Vec3::splat(f32::MIN);
            let mut clo = Vec3::splat(f32::MAX);
            let mut chi = Vec3::splat(f32::MIN);
            for &i in order.iter() {
                lo = lo.min(bb[i].0);
                hi = hi.max(bb[i].1);
                clo = clo.min(bb[i].2);
                chi = chi.max(bb[i].2);
            }
            let me = nodes.len();
            nodes.push(BvhNode { lo, hi, start: off as u32, count: order.len() as u32 });
            if order.len() <= 4 {
                return me;
            }
            let ext = chi - clo;
            let axis = if ext.x >= ext.y && ext.x >= ext.z { 0 } else if ext.y >= ext.z { 1 } else { 2 };
            if ext[axis] < 1e-9 {
                return me;
            }
            // binned SAH (12 bins)
            const B: usize = 12;
            let mut bins = [(Vec3::splat(f32::MAX), Vec3::splat(f32::MIN), 0usize); B];
            let bin_of = |c: Vec3| (((c[axis] - clo[axis]) / ext[axis] * B as f32) as usize).min(B - 1);
            for &i in order.iter() {
                let k = bin_of(bb[i].2);
                bins[k].0 = bins[k].0.min(bb[i].0);
                bins[k].1 = bins[k].1.max(bb[i].1);
                bins[k].2 += 1;
            }
            let area = |lo: Vec3, hi: Vec3| {
                let d = (hi - lo).max(Vec3::ZERO);
                d.x * d.y + d.y * d.z + d.z * d.x
            };
            let mut best = (f32::MAX, B / 2);
            for split in 1..B {
                let (mut l0, mut l1, mut ln) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN), 0);
                let (mut r0, mut r1, mut rn) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN), 0);
                for (k, b) in bins.iter().enumerate() {
                    if b.2 == 0 {
                        continue;
                    }
                    if k < split {
                        l0 = l0.min(b.0);
                        l1 = l1.max(b.1);
                        ln += b.2;
                    } else {
                        r0 = r0.min(b.0);
                        r1 = r1.max(b.1);
                        rn += b.2;
                    }
                }
                if ln == 0 || rn == 0 {
                    continue;
                }
                let cost = area(l0, l1) * ln as f32 + area(r0, r1) * rn as f32;
                if cost < best.0 {
                    best = (cost, split);
                }
            }
            let mut mid = 0;
            for k in 0..order.len() {
                if bin_of(bb[order[k]].2) < best.1 {
                    order.swap(k, mid);
                    mid += 1;
                }
            }
            if mid == 0 || mid == order.len() {
                mid = order.len() / 2;
                order.sort_by(|&a, &b| bb[a].2[axis].partial_cmp(&bb[b].2[axis]).unwrap_or(std::cmp::Ordering::Equal));
            }
            let (l, r) = order.split_at_mut(mid);
            rec(l, off, bb, nodes);
            let right = rec(r, off + mid, bb, nodes);
            nodes[me].count = 0;
            nodes[me].start = right as u32;
            me
        }
        rec(&mut order, 0, &bb, &mut nodes);
        let tris = order.iter().map(|&i| self.tris[i]).collect();
        self.norms = order.iter().map(|&i| self.norms[i]).collect();
        self.uvs = order.iter().map(|&i| self.uvs[i]).collect();
        self.cols = order.iter().map(|&i| self.cols[i]).collect();
        self.mat = order.iter().map(|&i| self.mat[i]).collect();
        self.tris = tris;
        self.nodes = nodes;
    }

    fn slab(lo: Vec3, hi: Vec3, o: Vec3, inv: Vec3, tmax: f32) -> Option<f32> {
        let t0 = (lo - o) * inv;
        let t1 = (hi - o) * inv;
        let tn = t0.min(t1).max_element();
        let tf = t0.max(t1).min_element();
        if tf >= tn.max(0.0) && tn < tmax { Some(tn.max(0.0)) } else { None }
    }

    /// Closest hit along the ray (t in (eps, tmax)). `any` returns the first hit found (shadows).
    pub fn intersect(&self, o: Vec3, d: Vec3, tmax: f32, any: bool) -> Option<Hit> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = Vec3::new(1.0 / d.x, 1.0 / d.y, 1.0 / d.z);
        let mut best: Option<Hit> = None;
        let mut tbest = tmax;
        let mut stack = [0u32; 64];
        let mut sp = 1;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let ni = stack[sp] as usize;
            let n = self.nodes[ni];
            if Self::slab(n.lo, n.hi, o, inv, tbest).is_none() {
                continue;
            }
            if n.count > 0 {
                for ti in n.start as usize..(n.start + n.count) as usize {
                    let t = &self.tris[ti];
                    let p = d.cross(t.e2);
                    let det = t.e1.dot(p);
                    if det.abs() < 1e-12 {
                        continue;
                    }
                    let id = 1.0 / det;
                    let s = o - t.v0;
                    let u = s.dot(p) * id;
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let q = s.cross(t.e1);
                    let v = d.dot(q) * id;
                    if v < 0.0 || u + v > 1.0 {
                        continue;
                    }
                    let tt = t.e2.dot(q) * id;
                    if tt > 1e-4 && tt < tbest {
                        // alpha-cut materials let rays through
                        if self.materials[self.mat[ti] as usize].base_color[3] < 0.5 {
                            continue;
                        }
                        tbest = tt;
                        best = Some(Hit { t: tt, tri: ti, u, v });
                        if any {
                            return best;
                        }
                    }
                }
            } else if sp + 2 <= stack.len() {
                // visit the nearer child first
                let (l, r) = (ni + 1, n.start as usize);
                let dl = Self::slab(self.nodes[l].lo, self.nodes[l].hi, o, inv, tbest);
                let dr = Self::slab(self.nodes[r].lo, self.nodes[r].hi, o, inv, tbest);
                match (dl, dr) {
                    (Some(a), Some(b)) => {
                        if a < b {
                            stack[sp] = r as u32;
                            stack[sp + 1] = l as u32;
                        } else {
                            stack[sp] = l as u32;
                            stack[sp + 1] = r as u32;
                        }
                        sp += 2;
                    }
                    (Some(_), None) => {
                        stack[sp] = l as u32;
                        sp += 1;
                    }
                    (None, Some(_)) => {
                        stack[sp] = r as u32;
                        sp += 1;
                    }
                    _ => {}
                }
            }
        }
        best
    }

    pub fn occluded(&self, o: Vec3, d: Vec3, dist: f32) -> bool {
        self.intersect(o, d, dist, true).is_some()
    }

    /// Shading info at a hit: (position, geometric normal, shading normal, uv, vertex color, material).
    fn surface(&self, o: Vec3, d: Vec3, h: &Hit) -> (Vec3, Vec3, Vec3, Vec2, Vec4, &Material) {
        let t = &self.tris[h.tri];
        let w = 1.0 - h.u - h.v;
        let p = o + d * h.t;
        let ng = t.e1.cross(t.e2).normalize_or(Vec3::Z);
        let n = self.norms[h.tri];
        let ns = (n[0] * w + n[1] * h.u + n[2] * h.v).normalize_or(ng);
        let uv = self.uvs[h.tri][0] * w + self.uvs[h.tri][1] * h.u + self.uvs[h.tri][2] * h.v;
        let c = self.cols[h.tri][0] * w + self.cols[h.tri][1] * h.u + self.cols[h.tri][2] * h.v;
        (p, ng, ns, uv, c, &self.materials[self.mat[h.tri] as usize])
    }
}

// ---------------------------------------------------------------- sampling helpers

#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
    fn f(&mut self) -> f32 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / (1u64 << 24) as f32
    }
}

fn onb(n: Vec3) -> (Vec3, Vec3) {
    let s = if n.z >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    (Vec3::new(1.0 + s * n.x * n.x * a, s * b, -s * n.x), Vec3::new(b, s + n.y * n.y * a, -n.y))
}

fn cosine_dir(n: Vec3, r: &mut Rng) -> Vec3 {
    let (u1, u2) = (r.f(), r.f());
    let rr = u1.sqrt();
    let phi = 2.0 * PI * u2;
    let (t, b) = onb(n);
    (t * (rr * phi.cos()) + b * (rr * phi.sin()) + n * (1.0 - u1).max(0.0).sqrt()).normalize_or(n)
}

fn ao_factor(tr: &Tracer, p: Vec3, n: Vec3, dist: f32, samples: u32, seed: u64) -> f32 {
    let mut r = Rng::new(seed);
    let mut open = 0;
    for _ in 0..samples {
        let d = cosine_dir(n, &mut r);
        if !tr.occluded(p + n * 1e-3, d, dist) {
            open += 1;
        }
    }
    open as f32 / samples as f32
}

fn hash_v(p: Vec3) -> u64 {
    let a = p.x.to_bits() as u64;
    let b = p.y.to_bits() as u64;
    let c = p.z.to_bits() as u64;
    (a.wrapping_mul(0x9E3779B97F4A7C15) ^ b.wrapping_mul(0xC2B2AE3D27D4EB4F) ^ c.wrapping_mul(0x165667B19E3779F9)).rotate_left(17)
}

/// Light contribution direction + radiance at `p` (None if facing away / outside the cone).
fn light_sample(l: &LightS, p: Vec3, r: Option<&mut Rng>) -> Option<(Vec3, Vec3, f32)> {
    match l.kind {
        LightKind::Sun => Some((-l.dir, l.color, f32::MAX)),
        _ => {
            let mut lp = l.pos;
            if let (Some(r), true) = (r, l.radius > 0.0) {
                // soft shadows: random point on the light sphere
                let z = 1.0 - 2.0 * r.f();
                let rr = (1.0 - z * z).max(0.0).sqrt();
                let ph = 2.0 * PI * r.f();
                lp += Vec3::new(rr * ph.cos(), rr * ph.sin(), z) * l.radius;
            }
            let d = lp - p;
            let dist2 = d.length_squared().max(1e-4);
            let dist = dist2.sqrt();
            let ld = d / dist;
            let mut rad = l.color / dist2;
            if l.kind == LightKind::Spot {
                let c = (-ld).dot(l.dir);
                let edge = ((c - l.cos_cut) / 0.05).clamp(0.0, 1.0);
                if edge <= 0.0 {
                    return None;
                }
                rad *= edge;
            }
            Some((ld, rad, dist))
        }
    }
}

/// GGX + Lambert BSDF value times cos (for direct light).
fn bsdf_cos(albedo: Vec3, metal: f32, rough: f32, n: Vec3, v: Vec3, l: Vec3) -> Vec3 {
    let ndl = n.dot(l);
    if ndl <= 0.0 {
        return Vec3::ZERO;
    }
    let f0 = Vec3::splat(0.04).lerp(albedo, metal);
    let a = (rough * rough).max(0.02);
    let hv = (l + v).normalize_or(n);
    let ndh = n.dot(hv).max(0.0);
    let ndv = n.dot(v).max(1e-3);
    let a2 = a * a;
    let dd = ndh * ndh * (a2 - 1.0) + 1.0;
    let d = a2 / (PI * dd * dd);
    let k = (rough + 1.0).powi(2) / 8.0;
    let g = (ndv / (ndv * (1.0 - k) + k)) * (ndl / (ndl * (1.0 - k) + k));
    let f = f0 + (Vec3::ONE - f0) * (1.0 - hv.dot(v).max(0.0)).powi(5);
    let spec = d * g * f / (4.0 * ndv * ndl).max(1e-4);
    let kd = (Vec3::ONE - f) * (1.0 - metal);
    (kd * albedo / PI + spec) * ndl
}

#[allow(clippy::too_many_arguments)]
fn shade_ex(albedo: Vec3, metal: f32, rough: f32, n: Vec3, v: Vec3, p: Vec3, lights: &[LightS], env: &Env, tr: Option<&Tracer>, (shadows, ao, ao_dist, ao_samples): (bool, bool, f32, u32)) -> Vec3 {
    let mut lo = Vec3::ZERO;
    for l in lights {
        let Some((ldir, rad, dist)) = light_sample(l, p, None) else { continue };
        if n.dot(ldir) <= 0.0 {
            continue;
        }
        if shadows {
            if let Some(t) = tr {
                if t.occluded(p + n * 2e-3, ldir, dist - 2e-3) {
                    continue;
                }
            }
        }
        lo += bsdf_cos(albedo, metal, rough, n, v, ldir) * rad;
    }
    let f0 = Vec3::splat(0.04).lerp(albedo, metal);
    let occl = match (ao, tr) {
        (true, Some(t)) => ao_factor(t, p, n, ao_dist, ao_samples, hash_v(p)),
        _ => 1.0,
    };
    let (amb_d, amb_s) = if env.has_hdri() {
        let r = (2.0 * n.dot(v) * n - v).normalize_or(n);
        let sharp = env.sample(r);
        (env.irradiance(n), sharp.lerp(env.irradiance(r), rough.clamp(0.0, 1.0)))
    } else {
        let w = env.sample(n);
        (w, w)
    };
    lo + (amb_d * albedo * (1.0 - metal * 0.5) + amb_s * f0 * 0.5) * occl
}

// ---------------------------------------------------------------- path tracer

#[allow(clippy::too_many_arguments)]
fn path_trace(scene: &Scene, tr: &Tracer, env: &Env, lights: &[LightS], view: Mat4, proj: Mat4, w: u32, h: u32, cfg: &RenderConfig, transparent: bool) -> Image {
    let inv_vp = (proj * view).inverse();
    let eye = view.inverse().transform_point3(Vec3::ZERO);
    let spp = cfg.samples.clamp(1, 4096);
    let max_b = cfg.bounces.clamp(0, 32);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 16);
    let rows: Vec<u32> = (0..h).collect();
    let chunks: Vec<Vec<u32>> = (0..threads).map(|t| rows.iter().copied().filter(|r| (*r as usize) % threads == t).collect()).collect();
    let show_bg = scene.world.show_background || !env.has_hdri();
    let results: Vec<Vec<(u32, Vec<[u8; 4]>)>> = std::thread::scope(|sc| {
        let hs: Vec<_> = chunks
            .iter()
            .map(|rows| {
                sc.spawn(move || {
                    let mut out = vec![];
                    for &y in rows {
                        let mut line = vec![[0u8; 4]; w as usize];
                        for x in 0..w {
                            let mut rng = Rng::new(((y as u64) << 32 | x as u64) ^ 0x5bd1e995);
                            let mut acc = Vec3::ZERO;
                            let mut alpha = 0.0;
                            for _ in 0..spp {
                                let ndc = Vec2::new((x as f32 + rng.f()) / w as f32 * 2.0 - 1.0, 1.0 - (y as f32 + rng.f()) / h as f32 * 2.0);
                                let a = inv_vp.project_point3(Vec3::new(ndc.x, ndc.y, 0.0));
                                let b = inv_vp.project_point3(Vec3::new(ndc.x, ndc.y, 0.9));
                                let d = (b - a).normalize_or(Vec3::NEG_Z);
                                let (c, hit) = trace_path(tr, env, lights, eye, d, max_b, &mut rng, show_bg);
                                acc += c;
                                if hit {
                                    alpha += 1.0;
                                }
                            }
                            let col = acc / spp as f32;
                            let m = tonemap(col);
                            let a = if transparent { alpha / spp as f32 } else { 1.0 };
                            line[x as usize] = [(m.x * 255.0) as u8, (m.y * 255.0) as u8, (m.z * 255.0) as u8, (a * 255.0) as u8];
                        }
                        out.push((y, line));
                    }
                    out
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for part in results {
        for (y, line) in part {
            for (x, px) in line.into_iter().enumerate() {
                let k = ((y * w + x as u32) * 4) as usize;
                rgba[k..k + 4].copy_from_slice(&px);
            }
        }
    }
    Image { width: w, height: h, rgba }
}

#[allow(clippy::too_many_arguments)]
fn trace_path(tr: &Tracer, env: &Env, lights: &[LightS], o: Vec3, d: Vec3, max_b: u32, rng: &mut Rng, show_bg: bool) -> (Vec3, bool) {
    let mut ro = o;
    let mut rd = d;
    let mut thr = Vec3::ONE;
    let mut col = Vec3::ZERO;
    let mut first_hit = false;
    for bounce in 0..=max_b {
        let Some(hit) = tr.intersect(ro, rd, f32::MAX, false) else {
            if bounce > 0 || show_bg {
                col += thr * env.sample(rd);
            } else {
                // flat world color background when the HDRI background is hidden
                col += thr * env.color;
            }
            break;
        };
        if bounce == 0 {
            first_hit = true;
        }
        let (p, ng, mut n, uv, vc, mat) = tr.surface(ro, rd, &hit);
        let mut albedo = Vec4::from(mat.base_color) * vc;
        let ng = if ng.dot(rd) > 0.0 { -ng } else { ng };
        if n.dot(ng) < 0.0 {
            n = -n;
        }
        let v = -rd;
        let mut emis = Vec3::from(mat.emission) * mat.emission_strength;
        if let Some(t) = mat.emission_tex.and_then(|i| tr.images.get(i)) {
            let c = t.sample(uv.x, uv.y);
            emis *= Vec3::new(srgb_to_lin(c[0]), srgb_to_lin(c[1]), srgb_to_lin(c[2]));
        }
        if let Some(t) = mat.base_color_tex.and_then(|i| tr.images.get(i)) {
            let c = t.sample(uv.x, uv.y);
            albedo *= Vec4::new(srgb_to_lin(c[0]), srgb_to_lin(c[1]), srgb_to_lin(c[2]), c[3]);
        }
        col += thr * emis;
        let base = albedo.truncate();
        let (metal, rough) = (mat.metallic.clamp(0.0, 1.0), mat.roughness.clamp(0.02, 1.0));
        let po = p + ng * 1e-3;
        // direct light (next event estimation)
        for l in lights {
            if let Some((ld, rad, dist)) = light_sample(l, p, Some(rng)) {
                if n.dot(ld) <= 0.0 || ng.dot(ld) <= 0.0 {
                    continue;
                }
                if tr.occluded(po, ld, dist - 2e-3) {
                    continue;
                }
                col += thr * bsdf_cos(base, metal, rough, n, v, ld) * rad;
            }
        }
        if bounce == max_b {
            break;
        }
        // sample next direction: specular (GGX) or diffuse
        let f0 = Vec3::splat(0.04).lerp(base, metal);
        let fv = f0 + (Vec3::ONE - f0) * (1.0 - n.dot(v).max(0.0)).powi(5);
        let ps = (fv.max_element() * (1.0 - metal) + metal).clamp(0.08, 0.92);
        let new_d;
        if rng.f() < ps {
            // GGX half-vector sampling
            let a = rough * rough;
            let (u1, u2) = (rng.f(), rng.f());
            let cos_t = ((1.0 - u1) / (1.0 + (a * a - 1.0) * u1)).max(0.0).sqrt();
            let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
            let phi = 2.0 * PI * u2;
            let (t, b) = onb(n);
            let hv = (t * (sin_t * phi.cos()) + b * (sin_t * phi.sin()) + n * cos_t).normalize_or(n);
            let l = (2.0 * v.dot(hv) * hv - v).normalize_or(n);
            let ndl = n.dot(l);
            let ndv = n.dot(v).max(1e-3);
            if ndl <= 0.0 || ng.dot(l) <= 0.0 {
                break;
            }
            let vdh = v.dot(hv).max(1e-4);
            let ndh = n.dot(hv).max(1e-4);
            let k = (rough + 1.0).powi(2) / 8.0;
            let g = (ndv / (ndv * (1.0 - k) + k)) * (ndl / (ndl * (1.0 - k) + k));
            let f = f0 + (Vec3::ONE - f0) * (1.0 - vdh).powi(5);
            thr *= f * g * vdh / (ndv * ndh) / ps;
            new_d = l;
        } else {
            let l = cosine_dir(n, rng);
            if ng.dot(l) <= 0.0 {
                break;
            }
            thr *= base * (1.0 - metal) * (Vec3::ONE - fv) / (1.0 - ps);
            new_d = l;
        }
        if bounce >= 3 {
            let pc = thr.max_element().clamp(0.05, 0.95);
            if rng.f() > pc {
                break;
            }
            thr /= pc;
        }
        if !thr.is_finite() {
            break;
        }
        ro = po;
        rd = new_d;
    }
    (col, first_hit)
}

type V = (Vec4, Vec3, Vec3, Vec2, Vec4);

fn clip_near(poly: Vec<V>) -> Vec<V> {
    let inside = |v: &V| v.0.w > 1e-4 && v.0.z >= 0.0;
    if poly.iter().all(inside) {
        return poly;
    }
    let mut out = Vec::new();
    let n = poly.len();
    let dist = |v: &V| v.0.z; // glam RH perspective: z in [0, w]
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let (da, db) = (dist(&a), dist(&b));
        if da >= 0.0 {
            out.push(a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            let t = da / (da - db);
            out.push((a.0.lerp(b.0, t), a.1.lerp(b.1, t), a.2.lerp(b.2, t), a.3.lerp(b.3, t), a.4.lerp(b.4, t)));
        }
    }
    out.retain(|v| v.0.w > 1e-5);
    out
}

fn raster_tri(t: &[V; 3], w: u32, h: u32, color: &mut [[u8; 4]], depth: &mut [f32], shader: &dyn Fn(Vec3, Vec3, Vec2, Vec4) -> [f32; 4]) {
    let sc: Vec<(Vec3, f32)> = t
        .iter()
        .map(|v| {
            let ndc = v.0.truncate() / v.0.w;
            (Vec3::new((ndc.x * 0.5 + 0.5) * w as f32, (1.0 - (ndc.y * 0.5 + 0.5)) * h as f32, ndc.z), 1.0 / v.0.w)
        })
        .collect();
    let (p0, p1, p2) = (sc[0].0, sc[1].0, sc[2].0);
    let area = (p1.x - p0.x) * (p2.y - p0.y) - (p2.x - p0.x) * (p1.y - p0.y);
    if area.abs() < 1e-9 {
        return;
    }
    let minx = p0.x.min(p1.x).min(p2.x).floor().max(0.0) as i32;
    let maxx = p0.x.max(p1.x).max(p2.x).ceil().min(w as f32 - 1.0) as i32;
    let miny = p0.y.min(p1.y).min(p2.y).floor().max(0.0) as i32;
    let maxy = p0.y.max(p1.y).max(p2.y).ceil().min(h as f32 - 1.0) as i32;
    for y in miny..=maxy {
        for x in minx..=maxx {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = ((p1.x - px) * (p2.y - py) - (p2.x - px) * (p1.y - py)) / area;
            let w1 = ((p2.x - px) * (p0.y - py) - (p0.x - px) * (p2.y - py)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let z = w0 * p0.z + w1 * p1.z + w2 * p2.z;
            let i = (y as u32 * w + x as u32) as usize;
            if z >= depth[i] {
                continue;
            }
            // perspective-correct weights
            let (q0, q1, q2) = (w0 * sc[0].1, w1 * sc[1].1, w2 * sc[2].1);
            let qs = q0 + q1 + q2;
            let (b0, b1, b2) = (q0 / qs, q1 / qs, q2 / qs);
            let p = t[0].1 * b0 + t[1].1 * b1 + t[2].1 * b2;
            let n = t[0].2 * b0 + t[1].2 * b1 + t[2].2 * b2;
            let uv = t[0].3 * b0 + t[1].3 * b1 + t[2].3 * b2;
            let vc = t[0].4 * b0 + t[1].4 * b1 + t[2].4 * b2;
            let c = shader(p, n, uv, vc);
            if c[3] < 0.5 {
                continue;
            }
            depth[i] = z;
            color[i] = [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, 255];
        }
    }
}
