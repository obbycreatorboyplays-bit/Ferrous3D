//! 0.5.0 path tracer with render passes ("Cycles-lite 2"): Principled extras (coat, sheen,
//! subsurface approximation, anisotropic highlights for direct light, transmission with IOR,
//! rough glass), procedural textures, normal maps, homogeneous volumes inside meshes and baked
//! smoke/fire volumes (delta tracking, ratio-tracked shadows, flame emission), AOVs (combined,
//! albedo, normal, depth, AO, emission, object index / cryptomatte-lite mattes), an edge-aware
//! À-trous denoiser guided by albedo/normal/depth, and texture baking (AO, tangent-space normals
//! high→low, curvature, combined lighting, diffuse color). Rows run in parallel with rayon.
use super::geom::TriBvh;
use crate::eval::Evaluated;
use crate::render::{default_view, material_for, srgb_to_lin, tonemap, Env, Image, RenderSettings};
use crate::scene::{ImageTex, LightKind, Material, ObjectData, Scene};
use glam::{Mat4, Vec2, Vec3, Vec4};
use rayon::prelude::*;
use std::f32::consts::PI;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct L {
    kind: LightKind,
    pos: Vec3,
    dir: Vec3,
    color: Vec3,
    cos_cut: f32,
    radius: f32,
}

struct Vol {
    cache: Arc<super::fluid::SmokeCache>,
    frame: f32,
    lo: Vec3,
    hi: Vec3,
    sigma_max: f32,
}

pub struct World5 {
    bvh: TriBvh,
    norms: Vec<[Vec3; 3]>,
    uvs: Vec<[Vec2; 3]>,
    cols: Vec<[Vec4; 3]>,
    opos: Vec<[Vec3; 3]>,
    tang: Vec<Vec3>,
    mat: Vec<u32>,
    obj: Vec<u32>,
    pub materials: Vec<Material>,
    images: Vec<ImageTex>,
    lights: Vec<L>,
    vols: Vec<Vol>,
    /// object index -> name (for cryptomatte-lite)
    pub object_names: Vec<String>,
}

const SMOKE_SIGMA: f32 = 12.0;

impl World5 {
    pub fn build(ev: &Evaluated, frame: f32) -> World5 {
        let scene = &ev.scene;
        let mut tris = vec![];
        let mut w = World5 { bvh: TriBvh::default(), norms: vec![], uvs: vec![], cols: vec![], opos: vec![], tang: vec![], mat: vec![], obj: vec![], materials: vec![], images: scene.images.clone(), lights: vec![], vols: vec![], object_names: vec![] };
        for eo in &ev.objects {
            let Some(o) = scene.object(eo.id) else { continue };
            if !o.visible || !scene.collections.get(o.collection).map(|c| c.visible).unwrap_or(true) {
                continue;
            }
            // smoke domains render as volumes
            if super::forces::is_smoke_domain(o) {
                if let Some(c) = o.ext5.as_ref().and_then(|e| e.caches.smoke.clone()) {
                    if let Some(fr) = c.frame(frame) {
                        let (lo, hi) = c.bounds();
                        let sm = fr.dmax * SMOKE_SIGMA;
                        w.vols.push(Vol { cache: c.clone(), frame, lo, hi, sigma_max: sm.max(1e-3) });
                    }
                }
                continue;
            }
            let Some(mesh) = &eo.mesh else { continue };
            let oi = w.object_names.len() as u32;
            w.object_names.push(o.name.clone());
            let rm = mesh.to_render();
            let nm = eo.world.inverse().transpose();
            let wpos: Vec<Vec3> = rm.positions.iter().map(|p| eo.world.transform_point3(*p)).collect();
            let wn: Vec<Vec3> = rm.normals.iter().map(|n| nm.transform_vector3(*n).normalize_or(Vec3::Z)).collect();
            for (slot, idx) in &rm.groups {
                let mi = w.materials.len() as u32;
                w.materials.push(material_for(scene, o, *slot));
                for c in idx.chunks(3) {
                    let (a, b, cc) = (c[0] as usize, c[1] as usize, c[2] as usize);
                    let e1 = wpos[b] - wpos[a];
                    let e2 = wpos[cc] - wpos[a];
                    if e1.cross(e2).length_squared() < 1e-20 {
                        continue;
                    }
                    tris.push([wpos[a], wpos[b], wpos[cc]]);
                    w.norms.push([wn[a], wn[b], wn[cc]]);
                    let (ua, ub, uc) = (rm.uvs[a], rm.uvs[b], rm.uvs[cc]);
                    w.uvs.push([ua, ub, uc]);
                    // tangent from uv derivatives
                    let (du1, du2) = (ub - ua, uc - ua);
                    let det = du1.x * du2.y - du2.x * du1.y;
                    let t = if det.abs() > 1e-12 { (e1 * du2.y - e2 * du1.y) / det } else { e1 };
                    w.tang.push(t.normalize_or(e1.normalize_or(Vec3::X)));
                    w.cols.push([Vec4::from(rm.colors[a]), Vec4::from(rm.colors[b]), Vec4::from(rm.colors[cc])]);
                    w.opos.push([rm.positions[a], rm.positions[b], rm.positions[cc]]);
                    w.mat.push(mi);
                    w.obj.push(oi);
                }
            }
        }
        w.bvh = TriBvh::from_tris(tris);
        for o in &scene.objects {
            if !o.visible {
                continue;
            }
            if let ObjectData::Light(l) = &o.data {
                let wm = ev.world[&o.id];
                let col = Vec3::from(l.color);
                let (color, cut) = match l.kind {
                    LightKind::Sun => (col * l.energy, 0.0),
                    LightKind::Point => (col * l.energy / (4.0 * PI), 0.0),
                    LightKind::Spot => (col * l.energy / (4.0 * PI), (l.spot_angle / 2.0).cos()),
                };
                w.lights.push(L { kind: l.kind, pos: wm.transform_point3(Vec3::ZERO), dir: wm.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z), color, cos_cut: cut, radius: l.radius.max(0.0) });
            }
        }
        if w.lights.is_empty() {
            w.lights.push(L { kind: LightKind::Sun, pos: Vec3::ZERO, dir: Vec3::new(-0.4, 0.5, -0.8).normalize(), color: Vec3::splat(3.0), cos_cut: 0.0, radius: 0.0 });
        }
        w
    }

    pub fn tri_count(&self) -> usize {
        self.bvh.tris.len()
    }
}

#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
    fn f(&mut self) -> f32 {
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

fn sphere_dir(r: &mut Rng) -> Vec3 {
    let z = 1.0 - 2.0 * r.f();
    let rr = (1.0 - z * z).max(0.0).sqrt();
    let ph = 2.0 * PI * r.f();
    Vec3::new(rr * ph.cos(), rr * ph.sin(), z)
}

fn ggx_half(n: Vec3, rough: f32, r: &mut Rng) -> Vec3 {
    let a = (rough * rough).max(1e-4);
    let (u1, u2) = (r.f(), r.f());
    let cos_t = ((1.0 - u1) / (1.0 + (a * a - 1.0) * u1)).max(0.0).sqrt();
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    let phi = 2.0 * PI * u2;
    let (t, b) = onb(n);
    (t * (sin_t * phi.cos()) + b * (sin_t * phi.sin()) + n * cos_t).normalize_or(n)
}

/// Shading inputs at a hit after textures.
struct Surf {
    p: Vec3,
    ng: Vec3,
    n: Vec3,
    t: Vec3,
    base: Vec3,
    alpha: f32,
    metal: f32,
    rough: f32,
    emis: Vec3,
    obj: u32,
    mi: usize,
}

impl World5 {
    fn surface(&self, o: Vec3, d: Vec3, tri: usize, bary: Vec3, t: f32) -> Surf {
        let p = o + d * t;
        let tr = &self.bvh.tris[tri];
        let ng = (tr[1] - tr[0]).cross(tr[2] - tr[0]).normalize_or(Vec3::Z);
        let nn = self.norms[tri];
        let mut n = (nn[0] * bary.x + nn[1] * bary.y + nn[2] * bary.z).normalize_or(ng);
        let uv = self.uvs[tri][0] * bary.x + self.uvs[tri][1] * bary.y + self.uvs[tri][2] * bary.z;
        let vc = self.cols[tri][0] * bary.x + self.cols[tri][1] * bary.y + self.cols[tri][2] * bary.z;
        let op = self.opos[tri][0] * bary.x + self.opos[tri][1] * bary.y + self.opos[tri][2] * bary.z;
        let mi = self.mat[tri] as usize;
        let m = &self.materials[mi];
        let mut albedo = Vec4::from(m.base_color) * vc;
        if let Some(pt) = &m.ext.proc_base {
            let c = pt.eval(op, uv);
            albedo = Vec4::new(c[0], c[1], c[2], albedo.w) * vc;
        } else if let Some(tx) = m.base_color_tex.and_then(|i| self.images.get(i)) {
            let c = tx.sample(uv.x, uv.y);
            albedo *= Vec4::new(srgb_to_lin(c[0]), srgb_to_lin(c[1]), srgb_to_lin(c[2]), c[3]);
        }
        let mut rough = m.roughness;
        if let Some(pr) = &m.ext.proc_roughness {
            rough = pr.value(op, uv);
        }
        let mut emis = Vec3::from(m.emission) * m.emission_strength;
        if let Some(tx) = m.emission_tex.and_then(|i| self.images.get(i)) {
            let c = tx.sample(uv.x, uv.y);
            emis *= Vec3::new(srgb_to_lin(c[0]), srgb_to_lin(c[1]), srgb_to_lin(c[2]));
        }
        let tg0 = self.tang[tri];
        let tg = (tg0 - n * tg0.dot(n)).normalize_or(n.any_orthonormal_vector());
        if let Some(tx) = m.normal_tex.and_then(|i| self.images.get(i)) {
            let c = tx.sample(uv.x, uv.y);
            let tn = Vec3::new(c[0] * 2.0 - 1.0, c[1] * 2.0 - 1.0, c[2] * 2.0 - 1.0);
            let tn = Vec3::new(tn.x * m.normal_strength, tn.y * m.normal_strength, tn.z).normalize_or(Vec3::Z);
            let b = n.cross(tg);
            n = (tg * tn.x + b * tn.y + n * tn.z).normalize_or(n);
        }
        Surf { p, ng, n, t: tg, base: albedo.truncate(), alpha: albedo.w, metal: m.metallic.clamp(0.0, 1.0), rough: rough.clamp(0.02, 1.0), emis, obj: self.obj[tri], mi }
    }

    fn light_sample(&self, l: &L, p: Vec3, r: &mut Rng) -> Option<(Vec3, Vec3, f32)> {
        match l.kind {
            LightKind::Sun => Some((-l.dir, l.color, f32::MAX)),
            _ => {
                let mut lp = l.pos;
                if l.radius > 0.0 {
                    lp += sphere_dir(r) * l.radius;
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

    /// Transmittance along a segment through smoke volumes (ratio tracking) and transmissive
    /// surfaces (treated as tinted by their transmission), 0 when blocked by an opaque surface.
    fn transmittance(&self, o: Vec3, d: Vec3, dist: f32, r: &mut Rng) -> Vec3 {
        let mut tr = Vec3::ONE;
        let mut start = o;
        let mut remaining = dist;
        for _ in 0..8 {
            match self.bvh.raycast(start, d, remaining) {
                Some(h) => {
                    let m = &self.materials[self.mat[h.tri] as usize];
                    let tw = m.ext.transmission.clamp(0.0, 1.0);
                    if tw < 0.01 {
                        return Vec3::ZERO;
                    }
                    tr *= Vec3::from_slice(&m.base_color[..3]).lerp(Vec3::ONE, 0.3) * tw;
                    if m.ext.volume_density > 0.0 {
                        // homogeneous medium: approximate the path inside with the hit distance
                        let inside = self.bvh.raycast(start + d * (h.t + 1e-3), d, remaining - h.t).map(|x| x.t).unwrap_or(0.0);
                        tr *= (-Vec3::splat(m.ext.volume_density * inside)).exp();
                    }
                    start += d * (h.t + 1e-3);
                    remaining -= h.t + 1e-3;
                }
                None => break,
            }
        }
        for v in &self.vols {
            let Some((t0, t1)) = ray_box(o, d, v.lo, v.hi, dist) else { continue };
            let Some(fr) = v.cache.frame(v.frame) else { continue };
            let mut t = t0;
            let mut tt = 1.0;
            loop {
                t -= (1.0 - r.f()).ln() / v.sigma_max;
                if t >= t1 {
                    break;
                }
                let (den, _) = v.cache.sample_frame(fr, o + d * t);
                tt *= 1.0 - (den * SMOKE_SIGMA / v.sigma_max).min(1.0);
                if tt < 1e-3 {
                    tt = 0.0;
                    break;
                }
            }
            tr *= tt;
        }
        tr
    }

    fn direct(&self, p: Vec3, n: Vec3, r: &mut Rng, eval: &dyn Fn(Vec3) -> Vec3) -> Vec3 {
        let mut acc = Vec3::ZERO;
        for l in &self.lights {
            let Some((ld, rad, dist)) = self.light_sample(l, p, r) else { continue };
            let f = eval(ld);
            if f.max_element() <= 0.0 {
                continue;
            }
            let tr = self.transmittance(p + n * 1e-3 * n.dot(ld).signum(), ld, (dist - 2e-3).max(0.0), r);
            acc += f * rad * tr;
        }
        acc
    }
}

fn ray_box(o: Vec3, d: Vec3, lo: Vec3, hi: Vec3, tmax: f32) -> Option<(f32, f32)> {
    let inv = Vec3::ONE / d;
    let t0 = (lo - o) * inv;
    let t1 = (hi - o) * inv;
    let tn = t0.min(t1).max_element().max(0.0);
    let tf = t0.max(t1).min_element().min(tmax);
    (tn < tf).then_some((tn, tf))
}

fn schlick(f0: Vec3, c: f32) -> Vec3 {
    f0 + (Vec3::ONE - f0) * (1.0 - c.clamp(0.0, 1.0)).powi(5)
}

fn fresnel_dielectric(cos_i: f32, eta: f32) -> f32 {
    let c = cos_i.abs().clamp(0.0, 1.0);
    let s2 = (1.0 - c * c).max(0.0) / (eta * eta);
    if s2 >= 1.0 {
        return 1.0;
    }
    let ct = (1.0 - s2).sqrt();
    let rs = (c - eta * ct) / (c + eta * ct);
    let rp = (eta * c - ct) / (eta * c + ct);
    0.5 * (rs * rs + rp * rp)
}

/// GGX specular (optionally anisotropic) times cos, for direct light.
fn spec_cos(f0: Vec3, rough: f32, aniso: f32, n: Vec3, t: Vec3, v: Vec3, l: Vec3) -> Vec3 {
    let ndl = n.dot(l);
    let ndv = n.dot(v).max(1e-3);
    if ndl <= 0.0 {
        return Vec3::ZERO;
    }
    let h = (l + v).normalize_or(n);
    let ndh = n.dot(h).max(0.0);
    let a = (rough * rough).max(0.002);
    let d = if aniso.abs() > 1e-3 {
        let asp = (1.0 - 0.9 * aniso.abs()).sqrt();
        let (ax, ay) = if aniso > 0.0 { (a / asp, a * asp) } else { (a * asp, a / asp) };
        let b = n.cross(t);
        let (hx, hy) = (h.dot(t) / ax, h.dot(b) / ay);
        let k = hx * hx + hy * hy + ndh * ndh;
        1.0 / (PI * ax * ay * k * k)
    } else {
        let a2 = a * a;
        let dd = ndh * ndh * (a2 - 1.0) + 1.0;
        a2 / (PI * dd * dd)
    };
    let k = (rough + 1.0).powi(2) / 8.0;
    let g = (ndv / (ndv * (1.0 - k) + k)) * (ndl / (ndl * (1.0 - k) + k));
    let f = schlick(f0, h.dot(v));
    d * g * f / (4.0 * ndv * ndl).max(1e-4) * ndl
}

/// Full Principled-lite BSDF times cos for a light direction.
fn bsdf_cos(m: &Material, s: &Surf, v: Vec3, l: Vec3) -> Vec3 {
    let e = &m.ext;
    let ndl_raw = s.n.dot(l);
    let f0 = Vec3::splat(((e.ior - 1.0) / (e.ior + 1.0)).powi(2).max(0.0)).lerp(s.base, s.metal);
    let mut out = Vec3::ZERO;
    // diffuse with subsurface wrap and sheen
    let wrap = e.subsurface.clamp(0.0, 1.0) * 0.5;
    let ndl_w = ((ndl_raw + wrap) / (1.0 + wrap)).max(0.0);
    if ndl_w > 0.0 {
        let sss_tint = Vec3::ONE.lerp(Vec3::from(e.subsurface_color) * 1.5, e.subsurface.clamp(0.0, 1.0) * 0.5);
        let f = schlick(f0, s.n.dot(v).max(0.0));
        let kd = (Vec3::ONE - f) * (1.0 - s.metal) * (1.0 - e.transmission.clamp(0.0, 1.0));
        out += kd * s.base * sss_tint / PI * ndl_w;
        if e.sheen > 0.0 {
            let h = (l + v).normalize_or(s.n);
            out += Vec3::from(e.sheen_tint) * e.sheen * (1.0 - l.dot(h).max(0.0)).powi(5) * ndl_w * 0.5;
        }
    }
    out += spec_cos(f0, s.rough, e.anisotropy, s.n, s.t, v, l);
    if e.coat > 0.0 {
        let c = spec_cos(Vec3::splat(0.04), e.coat_roughness.max(0.02), 0.0, s.n, s.t, v, l) * e.coat;
        let att = 1.0 - e.coat * schlick(Vec3::splat(0.04), s.n.dot(v).max(0.0)).x;
        out = out * att + c;
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct Passes {
    pub width: u32,
    pub height: u32,
    pub combined: Vec<Vec3>,
    pub alpha: Vec<f32>,
    pub albedo: Vec<Vec3>,
    pub normal: Vec<Vec3>,
    pub depth: Vec<f32>,
    pub ao: Vec<f32>,
    pub emission: Vec<Vec3>,
    /// object index + 1 (0 = background); names in `object_names`
    pub object: Vec<u32>,
    pub object_names: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct PtOpts {
    pub samples: u32,
    pub bounces: u32,
    pub denoise: bool,
    pub ao_distance: f32,
    pub transparent: bool,
}

impl Default for PtOpts {
    fn default() -> Self {
        PtOpts { samples: 16, bounces: 4, denoise: false, ao_distance: 1.0, transparent: false }
    }
}

struct PixelOut {
    c: Vec3,
    a: f32,
    alb: Vec3,
    nrm: Vec3,
    dep: f32,
    ao: f32,
    em: Vec3,
    obj: u32,
}

/// Camera view and vertical fov (degrees) as the renderer uses them.
pub fn camera_for(ev: &Evaluated, s: &RenderSettings, w: u32, h: u32) -> (Mat4, f32) {
    let scene = &ev.scene;
    let aspect = w as f32 / h as f32;
    match (s.view, scene.active_camera.and_then(|c| scene.object(c))) {
        (Some(v), _) => (v, s.fov_y_deg),
        (None, Some(cam)) => {
            let fov = if let ObjectData::Camera(c) = &cam.data { c.fov_deg } else { 40.0 };
            let cw = ev.world.get(&cam.id).copied().unwrap_or(Mat4::IDENTITY);
            let vfov = if aspect >= 1.0 { 2.0 * ((fov.to_radians() / 2.0).tan() / aspect).atan().to_degrees() } else { fov };
            (cw.inverse(), vfov)
        }
        (None, None) => (default_view(scene), s.fov_y_deg),
    }
}

/// Path-trace the scene into float passes.
pub fn render_passes(ev: &Evaluated, s: &RenderSettings, o: &PtOpts) -> Passes {
    let scene = &ev.scene;
    let (w, h) = (s.width.max(1), s.height.max(1));
    let frame = s.frame.unwrap_or(scene.frame);
    let wd = World5::build(ev, frame);
    let env = Env::new(scene);
    let (view, fov) = camera_for(ev, s, w, h);
    let proj = Mat4::perspective_rh(fov.to_radians(), w as f32 / h as f32, 0.05, 1000.0);
    let inv_vp = (proj * view).inverse();
    let eye = view.inverse().transform_point3(Vec3::ZERO);
    let fwd = view.inverse().transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z);
    let spp = o.samples.clamp(1, 4096);
    let maxb = o.bounces.clamp(0, 32);
    let show_bg = scene.world.show_background || !env.has_hdri();
    let flat_bg = Vec3::from(scene.world_color) * scene.world.strength.max(0.0);
    let rows: Vec<Vec<PixelOut>> = (0..h)
        .into_par_iter()
        .map(|y| {
            (0..w)
                .map(|x| {
                    let mut rng = Rng::new(((y as u64) << 32 | x as u64) ^ 0x5bd1_e995);
                    let mut acc = Vec3::ZERO;
                    let mut alpha = 0.0;
                    let mut first: Option<(Vec3, Vec3, f32, Vec3, u32, Vec3, Vec3)> = None; // albedo, normal, depth, emission, obj, p, n
                    for sidx in 0..spp {
                        let jit = if sidx == 0 { Vec2::splat(0.5) } else { Vec2::new(rng.f(), rng.f()) };
                        let ndc = Vec2::new((x as f32 + jit.x) / w as f32 * 2.0 - 1.0, 1.0 - (y as f32 + jit.y) / h as f32 * 2.0);
                        let a = inv_vp.project_point3(Vec3::new(ndc.x, ndc.y, 0.0));
                        let b = inv_vp.project_point3(Vec3::new(ndc.x, ndc.y, 0.9));
                        let d = (b - a).normalize_or(Vec3::NEG_Z);
                        let (c, hit, info) = trace(&wd, &env, eye, d, maxb, &mut rng, show_bg, flat_bg, sidx == 0);
                        acc += c;
                        if hit {
                            alpha += 1.0;
                        }
                        if let Some(i) = info {
                            first = Some(i);
                        }
                    }
                    let col = acc / spp as f32;
                    let (alb, nrm, dep, em, obj, ao) = match first {
                        Some((alb, nrm, t, em, obj, p, n)) => {
                            // ambient occlusion pass
                            let mut open = 0;
                            let k = 8;
                            for _ in 0..k {
                                let dd = cosine_dir(n, &mut rng);
                                if wd.bvh.raycast(p + n * 1e-3, dd, o.ao_distance.max(0.01)).is_none() {
                                    open += 1;
                                }
                            }
                            (alb, nrm, (p - eye).dot(fwd).max(0.0).min(t.max(0.0) + 1e9), em, obj + 1, open as f32 / k as f32)
                        }
                        None => (Vec3::ZERO, Vec3::ZERO, f32::INFINITY, Vec3::ZERO, 0, 1.0),
                    };
                    PixelOut { c: col, a: alpha / spp as f32, alb, nrm, dep, ao, em, obj }
                })
                .collect()
        })
        .collect();
    let n = (w * h) as usize;
    let mut p = Passes { width: w, height: h, combined: Vec::with_capacity(n), alpha: Vec::with_capacity(n), albedo: Vec::with_capacity(n), normal: Vec::with_capacity(n), depth: Vec::with_capacity(n), ao: Vec::with_capacity(n), emission: Vec::with_capacity(n), object: Vec::with_capacity(n), object_names: wd.object_names.clone() };
    for row in rows {
        for px in row {
            p.combined.push(px.c);
            p.alpha.push(if o.transparent { px.a } else { 1.0 });
            p.albedo.push(px.alb);
            p.normal.push(px.nrm);
            p.depth.push(px.dep);
            p.ao.push(px.ao);
            p.emission.push(px.em);
            p.object.push(px.obj);
        }
    }
    if o.denoise {
        p.combined = denoise(&p, 5);
    }
    p
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn trace(wd: &World5, env: &Env, o: Vec3, d: Vec3, maxb: u32, rng: &mut Rng, show_bg: bool, flat_bg: Vec3, want_info: bool) -> (Vec3, bool, Option<(Vec3, Vec3, f32, Vec3, u32, Vec3, Vec3)>) {
    let mut ro = o;
    let mut rd = d;
    let mut thr = Vec3::ONE;
    let mut col = Vec3::ZERO;
    let mut hit_any = false;
    let mut info = None;
    // homogeneous medium we are inside (material index) if any
    let mut medium: Option<usize> = None;
    let mut bounce = 0u32;
    let mut guard = 0;
    while guard < 256 {
        guard += 1;
        let hit = wd.bvh.raycast(ro, rd, f32::MAX);
        let tmax = hit.map(|h| h.t).unwrap_or(f32::MAX);
        // smoke volumes (delta tracking)
        let mut scattered = false;
        for v in &wd.vols {
            let Some((t0, t1)) = ray_box(ro, rd, v.lo, v.hi, tmax) else { continue };
            let Some(fr) = v.cache.frame(v.frame) else { continue };
            let mut t = t0;
            loop {
                t -= (1.0 - rng.f()).ln() / v.sigma_max;
                if t >= t1 {
                    break;
                }
                let p = ro + rd * t;
                let (den, flame) = v.cache.sample_frame(fr, p);
                let sig = den * SMOKE_SIGMA;
                if flame > 0.0 {
                    // flame emission (blackbody-ish ramp)
                    let fc = Vec3::new(1.0, 0.45 * flame + 0.1, 0.08 * flame * flame) * flame * 6.0;
                    col += thr * fc * (1.0 / v.sigma_max).min(1.0) * v.sigma_max.min(8.0) * 0.1;
                }
                if rng.f() < sig / v.sigma_max {
                    // real collision: scatter (albedo 0.85) or absorb
                    if rng.f() > 0.85 || bounce >= maxb {
                        return (col, true, info);
                    }
                    hit_any = true;
                    // next-event estimation with isotropic phase
                    let mut r2 = rng.clone();
                    col += thr * wd.direct(p, Vec3::ZERO, &mut r2, &|_| Vec3::splat(1.0 / (4.0 * PI))) * 4.0 * PI * 0.25;
                    *rng = r2;
                    ro = p;
                    rd = sphere_dir(rng);
                    bounce += 1;
                    scattered = true;
                    break;
                }
            }
            if scattered {
                break;
            }
        }
        if scattered {
            continue;
        }
        // homogeneous medium inside a mesh
        if let Some(mi) = medium {
            let m = &wd.materials[mi];
            let sig = m.ext.volume_density.max(1e-6);
            let ts = -(1.0 - rng.f()).ln() / sig;
            if ts < tmax {
                let p = ro + rd * ts;
                let absorb = m.ext.volume_absorption.clamp(0.0, 1.0);
                if rng.f() < absorb || bounce >= maxb {
                    return (col, true, info);
                }
                thr *= Vec3::from(m.ext.volume_color);
                let mut r2 = rng.clone();
                col += thr * wd.direct(p, Vec3::ZERO, &mut r2, &|_| Vec3::splat(1.0 / (4.0 * PI))) * 4.0 * PI * 0.25;
                *rng = r2;
                ro = p;
                rd = sphere_dir(rng);
                bounce += 1;
                continue;
            }
        }
        let Some(h) = hit else {
            let bg = if bounce > 0 || show_bg { env.sample(rd) } else { flat_bg };
            col += thr * bg;
            break;
        };
        hit_any = true;
        let s = wd.surface(ro, rd, h.tri, h.bary, h.t);
        let m = &wd.materials[s.mi];
        let front = s.ng.dot(rd) < 0.0;
        let ng = if front { s.ng } else { -s.ng };
        let mut n = s.n;
        if n.dot(ng) < 0.0 {
            n = -n;
        }
        if want_info && info.is_none() {
            info = Some((s.base, n, h.t, s.emis, s.obj, s.p, n));
        }
        col += thr * s.emis;
        let v = -rd;
        // alpha cut-through
        if s.alpha < 1.0 && rng.f() > s.alpha {
            ro = s.p + rd * 1e-3;
            continue;
        }
        let e = &m.ext;
        // null interface around a participating medium
        if e.volume_density > 0.0 && e.transmission >= 0.99 && (e.ior - 1.0).abs() < 1e-3 {
            medium = if front { Some(s.mi) } else { None };
            ro = s.p + rd * 1e-3;
            continue;
        }
        if bounce >= maxb && e.transmission < 0.5 {
            // last bounce: direct light only
            let sc = Surf { n, ..s };
            let mut r2 = rng.clone();
            col += thr * wd.direct(sc.p + ng * 1e-3, ng, &mut r2, &|l| if ng.dot(l) > 0.0 { bsdf_cos(m, &sc, v, l) } else { Vec3::ZERO });
            break;
        }
        // transmission (glass)
        if e.transmission > 0.0 && rng.f() < e.transmission.clamp(0.0, 1.0) && s.metal < 0.99 {
            let hn = if s.rough > 0.03 { ggx_half(n, s.rough, rng) } else { n };
            let eta = if front { 1.0 / e.ior.max(1.0001) } else { e.ior.max(1.0001) };
            let cos_i = v.dot(hn).max(1e-4);
            let fr = fresnel_dielectric(cos_i, 1.0 / eta);
            if rng.f() < fr {
                rd = (2.0 * v.dot(hn) * hn - v).normalize_or(n);
                ro = s.p + ng * 1e-3;
            } else {
                let k = 1.0 - eta * eta * (1.0 - cos_i * cos_i);
                if k < 0.0 {
                    rd = (2.0 * v.dot(hn) * hn - v).normalize_or(n);
                    ro = s.p + ng * 1e-3;
                } else {
                    rd = (-v * eta + hn * (eta * cos_i - k.sqrt())).normalize_or(-ng);
                    ro = s.p - ng * 1e-3;
                    thr *= s.base;
                    if e.volume_density > 0.0 {
                        medium = if front { Some(s.mi) } else { None };
                    }
                }
            }
            bounce += 1;
            continue;
        }
        let sc = Surf { n, ..s };
        let po = sc.p + ng * 1e-3;
        let mut r2 = rng.clone();
        col += thr * wd.direct(po, ng, &mut r2, &|l| if ng.dot(l) > 0.0 { bsdf_cos(m, &sc, v, l) } else { Vec3::ZERO });
        *rng = r2;
        // subsurface-ish translucency: a little light from behind
        if e.subsurface > 0.0 {
            let mut r3 = rng.clone();
            let back = wd.direct(sc.p - ng * 2e-3, -ng, &mut r3, &|l| if (-ng).dot(l) > 0.0 { Vec3::from(e.subsurface_color) * sc.base * e.subsurface * 0.15 / PI * (-ng).dot(l) } else { Vec3::ZERO });
            col += thr * back;
            *rng = r3;
        }
        // indirect: coat, specular, or diffuse
        let f0 = Vec3::splat(((e.ior - 1.0) / (e.ior + 1.0)).powi(2).max(0.0)).lerp(sc.base, sc.metal);
        let fv = schlick(f0, n.dot(v).max(0.0));
        let pc = (e.coat * 0.25).clamp(0.0, 0.5);
        let ps = ((fv.max_element() * (1.0 - sc.metal) + sc.metal) * (1.0 - pc)).clamp(0.05, 0.92);
        let u = rng.f();
        let new_d;
        if u < pc {
            let hv = ggx_half(n, e.coat_roughness.max(0.02), rng);
            let l = (2.0 * v.dot(hv) * hv - v).normalize_or(n);
            if ng.dot(l) <= 0.0 {
                break;
            }
            thr *= schlick(Vec3::splat(0.04), v.dot(hv)) * e.coat / pc;
            new_d = l;
        } else if u < pc + ps {
            let hv = ggx_half(n, sc.rough, rng);
            let l = (2.0 * v.dot(hv) * hv - v).normalize_or(n);
            let ndl = n.dot(l);
            let ndv = n.dot(v).max(1e-3);
            if ndl <= 0.0 || ng.dot(l) <= 0.0 {
                break;
            }
            let vdh = v.dot(hv).max(1e-4);
            let ndh = n.dot(hv).max(1e-4);
            let k = (sc.rough + 1.0).powi(2) / 8.0;
            let g = (ndv / (ndv * (1.0 - k) + k)) * (ndl / (ndl * (1.0 - k) + k));
            thr *= schlick(f0, vdh) * g * vdh / (ndv * ndh) / ps;
            new_d = l;
        } else {
            let l = cosine_dir(n, rng);
            if ng.dot(l) <= 0.0 {
                break;
            }
            let sheen = if e.sheen > 0.0 { Vec3::from(e.sheen_tint) * e.sheen * 0.2 } else { Vec3::ZERO };
            thr *= (sc.base * (1.0 - sc.metal) * (Vec3::ONE - fv) * (1.0 - e.transmission.clamp(0.0, 1.0)) + sheen) / (1.0 - pc - ps).max(0.05);
            new_d = l;
        }
        bounce += 1;
        if bounce >= 3 {
            let pc2 = thr.max_element().clamp(0.05, 0.95);
            if rng.f() > pc2 {
                break;
            }
            thr /= pc2;
        }
        if !thr.is_finite() {
            break;
        }
        ro = po;
        rd = new_d;
    }
    (col, hit_any, info)
}

// ---------------------------------------------------------------- denoiser

/// Edge-avoiding À-trous wavelet filter on the illumination (combined / albedo), guided by
/// albedo, normal and depth; `levels` passes with growing step (1, 2, 4, ...).
pub fn denoise(p: &Passes, levels: usize) -> Vec<Vec3> {
    let (w, h) = (p.width as usize, p.height as usize);
    let eps = Vec3::splat(0.02);
    let mut illum: Vec<Vec3> = p.combined.iter().zip(&p.albedo).map(|(c, a)| *c / (*a + eps)).collect();
    let kern = [1.0 / 16.0, 1.0 / 4.0, 3.0 / 8.0, 1.0 / 4.0, 1.0 / 16.0];
    // luminance variance estimate for the color stop
    let lum = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    for lvl in 0..levels {
        let step = 1usize << lvl;
        let mean_l = illum.iter().map(|c| lum(*c)).sum::<f32>() / illum.len().max(1) as f32;
        let sigma_c = (mean_l.abs() * 0.6 + 0.05) / (1.0 + lvl as f32 * 0.5);
        let src = illum.clone();
        illum = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = ((i % w) as i64, (i / w) as i64);
                let (c0, n0, d0) = (src[i], p.normal[i], p.depth[i]);
                if !d0.is_finite() {
                    return c0;
                }
                let mut acc = Vec3::ZERO;
                let mut ws = 0.0;
                for (j, kj) in kern.iter().enumerate() {
                    for (k, kk) in kern.iter().enumerate() {
                        let xx = x + (k as i64 - 2) * step as i64;
                        let yy = y + (j as i64 - 2) * step as i64;
                        if xx < 0 || yy < 0 || xx >= w as i64 || yy >= h as i64 {
                            continue;
                        }
                        let q = yy as usize * w + xx as usize;
                        let dq = p.depth[q];
                        if !dq.is_finite() {
                            continue;
                        }
                        let wc = (-(lum(src[q]) - lum(c0)).abs() / sigma_c).exp();
                        let wn = n0.dot(p.normal[q]).max(0.0).powi(32);
                        let wd = (-(dq - d0).abs() / (0.02 * d0.max(0.1) * step as f32)).exp();
                        let wa = (-(p.albedo[q] - p.albedo[i]).length() * 8.0).exp();
                        let wt = kj * kk * wc * wn * wd * wa;
                        acc += src[q] * wt;
                        ws += wt;
                    }
                }
                if ws > 0.0 { acc / ws } else { c0 }
            })
            .collect();
    }
    illum.iter().zip(&p.albedo).zip(&p.combined).zip(&p.depth).map(|(((il, a), c), d)| if d.is_finite() { *il * (*a + eps) } else { *c }).collect()
}

// ---------------------------------------------------------------- outputs

pub fn to_image(px: &[Vec3], alpha: &[f32], w: u32, h: u32) -> Image {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for (i, c) in px.iter().enumerate() {
        let m = tonemap(*c);
        rgba.extend([(m.x * 255.0) as u8, (m.y * 255.0) as u8, (m.z * 255.0) as u8, (alpha.get(i).copied().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0) as u8]);
    }
    Image { width: w, height: h, rgba }
}

/// A pass as an 8-bit image for viewing / saving.
pub fn pass_image(p: &Passes, name: &str, matte_objects: &[String]) -> Result<Image, String> {
    let (w, h) = (p.width, p.height);
    let n = (w * h) as usize;
    let gray = |v: &dyn Fn(usize) -> f32| -> Vec<u8> { (0..n).flat_map(|i| { let g = (v(i).clamp(0.0, 1.0) * 255.0) as u8; [g, g, g, 255] }).collect() };
    let rgba: Vec<u8> = match name {
        "combined" => return Ok(to_image(&p.combined, &p.alpha, w, h)),
        "denoised" => return Ok(to_image(&denoise(p, 5), &p.alpha, w, h)),
        "albedo" | "diffuse_color" => (0..n).flat_map(|i| { let c = p.albedo[i]; [(super::shade::lin_to_srgb(c.x) * 255.0) as u8, (super::shade::lin_to_srgb(c.y) * 255.0) as u8, (super::shade::lin_to_srgb(c.z) * 255.0) as u8, 255] }).collect(),
        "normal" => (0..n).flat_map(|i| { let c = p.normal[i] * 0.5 + Vec3::splat(0.5); [(c.x * 255.0) as u8, (c.y * 255.0) as u8, (c.z * 255.0) as u8, 255] }).collect(),
        "depth" | "z" => {
            let fin: Vec<f32> = p.depth.iter().copied().filter(|d| d.is_finite()).collect();
            let (lo, hi) = (fin.iter().copied().fold(f32::MAX, f32::min), fin.iter().copied().fold(0.0f32, f32::max));
            gray(&|i| if p.depth[i].is_finite() { 1.0 - (p.depth[i] - lo) / (hi - lo).max(1e-6) } else { 0.0 })
        }
        "ao" => gray(&|i| p.ao[i]),
        "emission" => return Ok(to_image(&p.emission, &vec![1.0; n], w, h)),
        "alpha" => gray(&|i| p.alpha[i]),
        "object" | "object_index" | "cryptomatte" => (0..n).flat_map(|i| { let id = p.object[i]; if id == 0 { [0, 0, 0, 255] } else { let c = [super::geom::hash01(id, 1, 7), super::geom::hash01(id, 2, 7), super::geom::hash01(id, 3, 7)]; [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, 255] } }).collect(),
        "matte" => {
            let ids: Vec<u32> = p.object_names.iter().enumerate().filter(|(_, n)| matte_objects.contains(n)).map(|(i, _)| i as u32 + 1).collect();
            gray(&|i| if ids.contains(&p.object[i]) { 1.0 } else { 0.0 })
        }
        _ => return Err(format!("unknown pass '{name}' (combined, denoised, albedo, normal, depth, ao, emission, alpha, object, matte)")),
    };
    Ok(Image { width: w, height: h, rgba })
}

/// Linear HDR combined pass as OpenEXR (RGBA float).
pub fn combined_exr(p: &Passes) -> Result<Vec<u8>, String> {
    let mut buf = image::Rgba32FImage::new(p.width, p.height);
    for (i, px) in buf.pixels_mut().enumerate() {
        let c = p.combined[i];
        *px = image::Rgba([c.x, c.y, c.z, p.alpha[i]]);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba32F(buf).write_to(&mut out, image::ImageFormat::OpenExr).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// Whether the 0.5.0 tracer is needed for this scene (else the 0.3.0 path tracer is used).
pub fn needs_v5(scene: &Scene) -> bool {
    scene.materials.iter().any(|m| !m.ext.is_default() || m.normal_tex.is_some()) || scene.objects.iter().any(|o| o.ext5.as_ref().map(|e| e.caches.smoke.is_some()).unwrap_or(false))
}

// ---------------------------------------------------------------- baking

#[derive(Clone, Debug, PartialEq)]
pub enum BakeKind {
    Ao,
    /// tangent-space normal; from a high-poly object if given
    Normal { high: Option<u64>, max_distance: f32 },
    Curvature,
    Combined,
    DiffuseColor,
}

impl BakeKind {
    pub fn parse(s: &str, high: Option<u64>) -> Option<BakeKind> {
        Some(match s.to_ascii_lowercase().as_str() {
            "ao" => BakeKind::Ao,
            "normal" | "normals" => BakeKind::Normal { high, max_distance: 0.0 },
            "curvature" => BakeKind::Curvature,
            "combined" | "light" | "lighting" => BakeKind::Combined,
            "diffuse" | "color" | "diffuse_color" | "albedo" => BakeKind::DiffuseColor,
            _ => return None,
        })
    }
}

/// Bake into a new image over the object's UVs (evaluated mesh, world space).
pub fn bake(scene: &Scene, id: u64, kind: &BakeKind, size: u32, samples: u32) -> Result<ImageTex, String> {
    let ev = crate::eval::evaluate(scene, None, true);
    let eo = ev.get(id).ok_or("no object")?;
    let mesh = eo.mesh.clone().ok_or("the object has no geometry")?;
    if mesh.faces.iter().all(|f| f.uv.iter().all(|u| *u == Vec2::ZERO)) {
        return Err("the object has no UVs: unwrap it first".into());
    }
    let size = size.clamp(16, 4096);
    let world = eo.world;
    let nm = world.inverse().transpose();
    let wd = World5::build(&ev, scene.frame);
    let env = Env::new(&ev.scene);
    let high = match kind {
        BakeKind::Normal { high: Some(hid), .. } => {
            let he = ev.get(*hid).ok_or("high-poly object missing")?;
            let mut hm = he.mesh.clone().ok_or("high-poly object has no geometry")?;
            hm.transform(he.world);
            let rm = hm.to_render();
            // BVH over render triangles so shading normals interpolate
            let tris: Vec<[Vec3; 3]> = rm.all_indices().chunks(3).map(|c| [rm.positions[c[0] as usize], rm.positions[c[1] as usize], rm.positions[c[2] as usize]]).collect();
            let norms: Vec<[Vec3; 3]> = rm.all_indices().chunks(3).map(|c| [rm.normals[c[0] as usize], rm.normals[c[1] as usize], rm.normals[c[2] as usize]]).collect();
            Some((TriBvh::from_tris(tris), norms))
        }
        _ => None,
    };
    // per-vertex curvature (convexity) for the curvature bake
    let curv: Vec<f32> = if *kind == BakeKind::Curvature {
        let vn = crate::modifiers::vertex_normals(&mesh);
        let mut acc = vec![(0.0f32, 0.0f32); mesh.verts.len()];
        for (a, b) in mesh.edges() {
            let (a, b) = (a as usize, b as usize);
            let d = mesh.verts[b] - mesh.verts[a];
            let l2 = d.length_squared().max(1e-12);
            let k = (vn[b] - vn[a]).dot(d) / l2;
            acc[a].0 += k;
            acc[a].1 += 1.0;
            acc[b].0 += k;
            acc[b].1 += 1.0;
        }
        let raw: Vec<f32> = acc.iter().map(|(s, c)| if *c > 0.0 { s / c } else { 0.0 }).collect();
        let scale = raw.iter().map(|x| x.abs()).fold(0.0f32, f32::max).max(1e-6);
        raw.iter().map(|x| 0.5 + 0.5 * x / scale).collect()
    } else {
        vec![]
    };
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let mut filled = vec![false; (size * size) as usize];
    let vnorm = crate::modifiers::vertex_normals(&mesh);
    let mats: Vec<Material> = (0..16u16).map(|s| scene.object(id).map(|o| material_for(scene, o, s)).unwrap_or_default()).collect();
    // gather texel jobs first, then shade in parallel
    struct Job {
        x: u32,
        y: u32,
        p: Vec3,
        n: Vec3,
        t: Vec3,
        op: Vec3,
        uv: Vec2,
        c: f32,
        mat: u16,
    }
    let mut jobs: Vec<Job> = vec![];
    for f in &mesh.faces {
        let pts: Vec<Vec3> = f.v.iter().map(|&i| mesh.verts[i as usize]).collect();
        let fnrm = mesh.face_normal(f);
        for t in crate::mesh::triangulate(&pts) {
            let uv = [f.uv[t[0]], f.uv[t[1]], f.uv[t[2]]];
            let p3 = [pts[t[0]], pts[t[1]], pts[t[2]]];
            let n3: [Vec3; 3] = std::array::from_fn(|k| if f.smooth { vnorm[f.v[t[k]] as usize] } else { fnrm });
            let c3: [f32; 3] = std::array::from_fn(|k| curv.get(f.v[t[k]] as usize).copied().unwrap_or(0.5));
            let (e1, e2) = (p3[1] - p3[0], p3[2] - p3[0]);
            let (du1, du2) = (uv[1] - uv[0], uv[2] - uv[0]);
            let det = du1.x * du2.y - du2.x * du1.y;
            let tan = if det.abs() > 1e-12 { (e1 * du2.y - e2 * du1.y) / det } else { e1 };
            super::shade::raster_uv_tri(uv, size, |x, y, b| {
                let op = p3[0] * b.x + p3[1] * b.y + p3[2] * b.z;
                let n = (n3[0] * b.x + n3[1] * b.y + n3[2] * b.z).normalize_or(fnrm);
                jobs.push(Job { x, y, p: world.transform_point3(op), n: nm.transform_vector3(n).normalize_or(Vec3::Z), t: world.transform_vector3(tan).normalize_or(Vec3::X), op, uv: uv[0] * b.x + uv[1] * b.y + uv[2] * b.z, c: c3[0] * b.x + c3[1] * b.y + c3[2] * b.z, mat: f.mat });
            });
        }
    }
    let (lo, hi) = mesh.bounds();
    let diag = (hi - lo).length().max(1e-3);
    let spp = samples.clamp(1, 1024);
    let results: Vec<(u32, u32, [f32; 3], bool)> = jobs
        .par_iter()
        .map(|j| {
            let mut rng = Rng::new(((j.y as u64) << 32) ^ j.x as u64 ^ 0xBA4E);
            let lin = match kind {
                BakeKind::Ao => {
                    let mut open = 0;
                    for _ in 0..spp {
                        let d = cosine_dir(j.n, &mut rng);
                        if wd.bvh.raycast(j.p + j.n * 1e-3, d, diag * 0.5).is_none() {
                            open += 1;
                        }
                    }
                    let a = open as f32 / spp as f32;
                    return (j.x, j.y, [a, a, a], false);
                }
                BakeKind::Curvature => return (j.x, j.y, [j.c, j.c, j.c], false),
                BakeKind::Normal { max_distance, .. } => {
                    let tn = match &high {
                        Some((hb, hn)) => {
                            let md = if *max_distance > 0.0 { *max_distance } else { diag * 0.05 };
                            let start = j.p + j.n * md;
                            let hit = hb.raycast(start, -j.n, md * 2.0).or_else(|| hb.raycast(j.p - j.n * md, j.n, md * 2.0));
                            match hit {
                                Some(hh) => {
                                    let nn = hn[hh.tri];
                                    (nn[0] * hh.bary.x + nn[1] * hh.bary.y + nn[2] * hh.bary.z).normalize_or(j.n)
                                }
                                None => j.n,
                            }
                        }
                        None => j.n,
                    };
                    let t = (j.t - j.n * j.t.dot(j.n)).normalize_or(j.n.any_orthonormal_vector());
                    let b = j.n.cross(t);
                    let v = Vec3::new(tn.dot(t), tn.dot(b), tn.dot(j.n)) * 0.5 + Vec3::splat(0.5);
                    return (j.x, j.y, [v.x, v.y, v.z], false);
                }
                BakeKind::DiffuseColor => {
                    let m = &mats[(j.mat as usize).min(15)];
                    let c = match &m.ext.proc_base {
                        Some(pt) => {
                            let c = pt.eval(j.op, j.uv);
                            Vec3::new(c[0], c[1], c[2])
                        }
                        None => {
                            let mut c = Vec3::from_slice(&m.base_color[..3]);
                            if let Some(tx) = m.base_color_tex.and_then(|i| scene.images.get(i)) {
                                let s = tx.sample(j.uv.x, j.uv.y);
                                c *= Vec3::new(srgb_to_lin(s[0]), srgb_to_lin(s[1]), srgb_to_lin(s[2]));
                            }
                            c
                        }
                    };
                    return (j.x, j.y, [super::shade::lin_to_srgb(c.x), super::shade::lin_to_srgb(c.y), super::shade::lin_to_srgb(c.z)], true);
                }
                BakeKind::Combined => {
                    // irradiance (direct + one bounce of environment) times albedo, plus emission
                    let m = &mats[(j.mat as usize).min(15)];
                    let base = Vec3::from_slice(&m.base_color[..3]);
                    let mut acc = Vec3::ZERO;
                    for _ in 0..spp {
                        acc += wd.direct(j.p + j.n * 1e-3, j.n, &mut rng, &|l| Vec3::splat(j.n.dot(l).max(0.0) / PI));
                        let d = cosine_dir(j.n, &mut rng);
                        if wd.bvh.raycast(j.p + j.n * 1e-3, d, f32::MAX).is_none() {
                            acc += env.sample(d) * 1.0;
                        }
                    }
                    base * acc / spp as f32 + Vec3::from(m.emission) * m.emission_strength
                }
            };
            let tm = tonemap(lin);
            // tonemap already sRGB-encodes; mark it to skip a second encode
            (j.x, j.y, [tm.x, tm.y, tm.z], true)
        })
        .collect();
    for (x, y, c, srgb_done) in results {
        let k = ((y * size + x) * 4) as usize;
        for i in 0..3 {
            let v = if srgb_done || matches!(kind, BakeKind::Normal { .. } | BakeKind::Ao | BakeKind::Curvature) { c[i] } else { super::shade::lin_to_srgb(c[i]) };
            buf[k + i] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        buf[k + 3] = 255;
        filled[(y * size + x) as usize] = true;
    }
    super::shade::dilate(&mut buf, &mut filled, size, 8);
    let name = format!(
        "{}_{}",
        scene.object(id).map(|o| o.name.clone()).unwrap_or_default(),
        match kind {
            BakeKind::Ao => "ao",
            BakeKind::Normal { .. } => "normal",
            BakeKind::Curvature => "curvature",
            BakeKind::Combined => "combined",
            BakeKind::DiffuseColor => "diffuse",
        }
    );
    Ok(ImageTex::from_rgba(&name, size, size, buf))
}

/// Render (path tracer or rasterizer) and run the compositor on the result.
pub fn render_composited(ev: &Evaluated, s: &RenderSettings, tree: &super::compositor::CompTree) -> Result<Image, String> {
    let p = passes_for(ev, s)?;
    let (out, _) = super::compositor::run(tree, &p, &ev.scene.images)?;
    Ok(super::compositor::to_image(&out))
}

/// Float passes for the scene's engine: full AOVs from the path tracer; the rasterizer's image
/// (un-tonemapped back to linear) with only combined/alpha otherwise.
pub fn passes_for(ev: &Evaluated, s: &RenderSettings) -> Result<Passes, String> {
    let cfg = s.config.clone().unwrap_or_else(|| ev.scene.render.clone());
    if cfg.engine == crate::render::Engine::PathTrace {
        let o = PtOpts { samples: cfg.samples, bounces: cfg.bounces, denoise: cfg.denoise, ao_distance: cfg.ao_distance, transparent: s.transparent };
        return Ok(render_passes(ev, s, &o));
    }
    let img = crate::render::render_evaluated(ev, s);
    let n = (img.width * img.height) as usize;
    let un = |c: u8| {
        let y = (srgb_to_lin(c as f32 / 255.0) / 1.6).min(0.999);
        y / (1.0 - y)
    };
    let combined: Vec<Vec3> = (0..n).map(|i| Vec3::new(un(img.rgba[i * 4]), un(img.rgba[i * 4 + 1]), un(img.rgba[i * 4 + 2]))).collect();
    let alpha: Vec<f32> = (0..n).map(|i| img.rgba[i * 4 + 3] as f32 / 255.0).collect();
    Ok(Passes { width: img.width, height: img.height, combined, alpha, albedo: vec![Vec3::ONE; n], normal: vec![Vec3::Z; n], depth: vec![1.0; n], ao: vec![1.0; n], emission: vec![Vec3::ZERO; n], object: vec![0; n], object_names: vec![] })
}
