//! 0.5.0 fluids, grid based and parallel (rayon over z slices / particles):
//! * Smoke & fire: stable fluids (Stam) — semi-Lagrangian advection, buoyancy from heat and
//!   density, vorticity confinement, red-black Gauss–Seidel pressure projection, fuel burning into
//!   flame/heat/smoke, dissolve. Baked frames are quantized volumes the path tracer renders.
//! * Liquid: FLIP/PIC on a staggered (MAC) grid with gravity, force fields, solid walls and
//!   obstacles; surfaced per frame (particles -> distance volume -> Surface Nets) and baked to a
//!   mesh sequence that replaces the domain's geometry.
use super::forces::{field_accel, PlacedField};
use super::geom::{grid_for_bounds, Grid, TriBvh};
use crate::mesh::Mesh;
use crate::scene::Scene;
use glam::{Mat4, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum DomainKind {
    Smoke,
    Liquid,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum FlowKind {
    Smoke,
    Fire,
    Both,
    Liquid,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum FlowMode {
    /// Emits every frame (smoke) / adds liquid every frame.
    Inflow,
    /// Liquid: fill the flow object's volume once at the start.
    Geometry,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum FluidSettings {
    Domain {
        kind: DomainKind,
        /// Cells along the domain's longest side.
        resolution: usize,
        #[serde(default = "d_dissolve")]
        dissolve: f32,
        #[serde(default = "d_buoy")]
        buoyancy_heat: f32,
        #[serde(default)]
        buoyancy_density: f32,
        #[serde(default = "d_vort")]
        vorticity: f32,
        /// FLIP vs PIC (0..1, 0.95 typical).
        #[serde(default = "d_flip")]
        flip_ratio: f32,
        #[serde(default = "d_iters")]
        pressure_iterations: usize,
    },
    Flow {
        kind: FlowKind,
        mode: FlowMode,
        #[serde(default = "d_one")]
        density: f32,
        #[serde(default = "d_one")]
        temperature: f32,
        #[serde(default = "d_one")]
        fuel: f32,
        #[serde(default)]
        velocity: Vec3,
    },
    /// Obstacle for smoke and liquid.
    Effector,
}
fn d_dissolve() -> f32 {
    0.0
}
fn d_buoy() -> f32 {
    1.0
}
fn d_vort() -> f32 {
    0.3
}
fn d_flip() -> f32 {
    0.95
}
fn d_iters() -> usize {
    60
}
fn d_one() -> f32 {
    1.0
}

impl FluidSettings {
    pub fn domain(kind: DomainKind, resolution: usize) -> Self {
        FluidSettings::Domain { kind, resolution: resolution.clamp(8, 256), dissolve: 0.0, buoyancy_heat: 1.0, buoyancy_density: 0.0, vorticity: 0.3, flip_ratio: 0.95, pressure_iterations: 60 }
    }
}

/// One baked smoke frame, quantized to bytes.
#[derive(Clone, Debug)]
pub struct VolFrame {
    pub density: Vec<u8>,
    pub flame: Vec<u8>,
    pub dmax: f32,
}

#[derive(Clone, Debug)]
pub struct SmokeCache {
    pub n: [usize; 3],
    pub origin: Vec3,
    pub h: f32,
    pub frames: BTreeMap<i32, VolFrame>,
}

impl SmokeCache {
    pub fn frame(&self, f: f32) -> Option<&VolFrame> {
        let k = f.round() as i32;
        self.frames.range(..=k).next_back().map(|x| x.1)
    }
    fn sample(&self, data: &[u8], p: Vec3) -> f32 {
        let g = (p - self.origin) / self.h;
        let [nx, ny, nz] = self.n;
        if g.x < 0.0 || g.y < 0.0 || g.z < 0.0 || g.x > (nx - 1) as f32 || g.y > (ny - 1) as f32 || g.z > (nz - 1) as f32 {
            return 0.0;
        }
        let (i, j, k) = ((g.x as usize).min(nx - 2), (g.y as usize).min(ny - 2), (g.z as usize).min(nz - 2));
        let f = g - Vec3::new(i as f32, j as f32, k as f32);
        let at = |a: usize, b: usize, c: usize| data[(c * ny + b) * nx + a] as f32 / 255.0;
        let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
        l(
            l(l(at(i, j, k), at(i + 1, j, k), f.x), l(at(i, j + 1, k), at(i + 1, j + 1, k), f.x), f.y),
            l(l(at(i, j, k + 1), at(i + 1, j, k + 1), f.x), l(at(i, j + 1, k + 1), at(i + 1, j + 1, k + 1), f.x), f.y),
            f.z,
        )
    }
    /// (density, flame) at a world point for a frame.
    pub fn sample_frame(&self, fr: &VolFrame, p: Vec3) -> (f32, f32) {
        (self.sample(&fr.density, p) * fr.dmax, if fr.flame.is_empty() { 0.0 } else { self.sample(&fr.flame, p) })
    }
    pub fn bounds(&self) -> (Vec3, Vec3) {
        (self.origin, self.origin + Vec3::new((self.n[0] - 1) as f32, (self.n[1] - 1) as f32, (self.n[2] - 1) as f32) * self.h)
    }
    /// Iso-surface preview of the density (for the viewport / export).
    pub fn preview_mesh(&self, f: f32, iso: f32) -> Mesh {
        let Some(fr) = self.frame(f) else { return Mesh::new() };
        let mut g = Grid::new(self.n, self.origin, self.h, 0.0);
        for (i, d) in fr.density.iter().enumerate() {
            g.data[i] = iso - *d as f32 / 255.0 * fr.dmax;
        }
        super::geom::surface_nets(&g, 0.0)
    }
}

struct Flow {
    kind: FlowKind,
    mode: FlowMode,
    bvh: TriBvh,
    lo: Vec3,
    hi: Vec3,
    density: f32,
    temperature: f32,
    fuel: f32,
    velocity: Vec3,
}

struct Scenario {
    domain_world: Mat4,
    lo: Vec3,
    hi: Vec3,
    flows: Vec<Flow>,
    obstacles: Vec<TriBvh>,
    fields: Vec<PlacedField>,
}

fn world_mesh(scene: &Scene, ev: &crate::eval::Evaluated, id: u64) -> Option<Mesh> {
    let e = ev.get(id)?;
    let mut m = e.mesh.clone()?;
    m.transform(e.world);
    let _ = scene;
    Some(m)
}

fn scenario(scene: &Scene, domain: u64, frame: f32) -> Result<Scenario, String> {
    let ev = crate::eval::evaluate(scene, Some(frame), true);
    let dm = world_mesh(scene, &ev, domain).ok_or("the domain must be a mesh object")?;
    let (lo, hi) = dm.bounds();
    let mut flows = vec![];
    let mut obstacles = vec![];
    for o in &scene.objects {
        if o.id == domain {
            continue;
        }
        let Some(fs) = o.ext5.as_ref().and_then(|e| e.fluid.clone()) else { continue };
        let Some(m) = world_mesh(scene, &ev, o.id) else { continue };
        let (flo, fhi) = m.bounds();
        match fs {
            FluidSettings::Flow { kind, mode, density, temperature, fuel, velocity } => flows.push(Flow { kind, mode, bvh: TriBvh::from_mesh(&m), lo: flo, hi: fhi, density, temperature, fuel, velocity }),
            FluidSettings::Effector => obstacles.push(TriBvh::from_mesh(&m)),
            _ => {}
        }
    }
    let fields = super::forces::scene_fields(&ev.scene, &ev.world);
    Ok(Scenario { domain_world: ev.get(domain).map(|e| e.world).unwrap_or(Mat4::IDENTITY), lo, hi, flows, obstacles, fields })
}

/// Cells (indices) whose centres are inside a flow / obstacle mesh.
fn inside_cells(g: &Grid, bvh: &TriBvh, lo: Vec3, hi: Vec3) -> Vec<usize> {
    let [nx, ny, nz] = g.n;
    let a = ((lo - g.origin) / g.h).floor().max(Vec3::ZERO);
    let b = ((hi - g.origin) / g.h).ceil();
    let (i0, j0, k0) = (a.x as usize, a.y as usize, a.z as usize);
    let (i1, j1, k1) = ((b.x as usize).min(nx - 1), (b.y as usize).min(ny - 1), (b.z as usize).min(nz - 1));
    if i0 > i1 || j0 > j1 || k0 > k1 {
        return vec![];
    }
    (k0..=k1)
        .into_par_iter()
        .flat_map_iter(|k| {
            let mut out = vec![];
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let p = g.pos(i, j, k);
                    if bvh.inside(p) {
                        out.push(g.idx(i, j, k));
                    }
                }
            }
            out
        })
        .collect()
}

// ================================================================ smoke

struct Smoke {
    n: [usize; 3],
    h: f32,
    origin: Vec3,
    d: Vec<f32>,
    t: Vec<f32>,
    fuel: Vec<f32>,
    flame: Vec<f32>,
    u: Vec<Vec3>,
    solid: Vec<bool>,
}

impl Smoke {
    #[inline]
    fn idx(&self, i: usize, j: usize, k: usize) -> usize {
        (k * self.n[1] + j) * self.n[0] + i
    }
    fn sample_s(&self, f: &[f32], p: Vec3) -> f32 {
        let g = ((p - self.origin) / self.h).clamp(Vec3::ZERO, Vec3::new((self.n[0] - 1) as f32, (self.n[1] - 1) as f32, (self.n[2] - 1) as f32) - Vec3::splat(1e-3));
        let (i, j, k) = (g.x as usize, g.y as usize, g.z as usize);
        let fr = g - Vec3::new(i as f32, j as f32, k as f32);
        let (i1, j1, k1) = ((i + 1).min(self.n[0] - 1), (j + 1).min(self.n[1] - 1), (k + 1).min(self.n[2] - 1));
        let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let at = |a, b, c| f[self.idx(a, b, c)];
        l(
            l(l(at(i, j, k), at(i1, j, k), fr.x), l(at(i, j1, k), at(i1, j1, k), fr.x), fr.y),
            l(l(at(i, j, k1), at(i1, j, k1), fr.x), l(at(i, j1, k1), at(i1, j1, k1), fr.x), fr.y),
            fr.z,
        )
    }
    fn sample_v(&self, p: Vec3) -> Vec3 {
        let g = ((p - self.origin) / self.h).clamp(Vec3::ZERO, Vec3::new((self.n[0] - 1) as f32, (self.n[1] - 1) as f32, (self.n[2] - 1) as f32) - Vec3::splat(1e-3));
        let (i, j, k) = (g.x as usize, g.y as usize, g.z as usize);
        let fr = g - Vec3::new(i as f32, j as f32, k as f32);
        let (i1, j1, k1) = ((i + 1).min(self.n[0] - 1), (j + 1).min(self.n[1] - 1), (k + 1).min(self.n[2] - 1));
        let at = |a, b, c| self.u[self.idx(a, b, c)];
        let l = |a: Vec3, b: Vec3, t: f32| a.lerp(b, t);
        l(l(l(at(i, j, k), at(i1, j, k), fr.x), l(at(i, j1, k), at(i1, j1, k), fr.x), fr.y), l(l(at(i, j, k1), at(i1, j, k1), fr.x), l(at(i, j1, k1), at(i1, j1, k1), fr.x), fr.y), fr.z)
    }

    fn step(&mut self, dt: f32, p: &SmokeParams, fields: &[PlacedField], time: f32) {
        let [nx, ny, nz] = self.n;
        let h = self.h;
        // forces: buoyancy, fields
        let (d, t) = (&self.d, &self.t);
        let origin = self.origin;
        self.u.par_chunks_mut(nx * ny).enumerate().for_each(|(k, sl)| {
            for j in 0..ny {
                for i in 0..nx {
                    let id = j * nx + i;
                    let gi = (k * ny + j) * nx + i;
                    let mut a = Vec3::Z * (p.buoyancy_heat * t[gi] - p.buoyancy_density * d[gi]) * 2.0;
                    if !fields.is_empty() {
                        let pos = origin + Vec3::new(i as f32, j as f32, k as f32) * h;
                        a += field_accel(fields, pos, sl[id], time);
                    }
                    sl[id] += a * dt;
                }
            }
        });
        // vorticity confinement
        if p.vorticity > 0.0 {
            let u = self.u.clone();
            let idx = |i: usize, j: usize, k: usize| (k * ny + j) * nx + i;
            let curl: Vec<Vec3> = (0..nx * ny * nz)
                .into_par_iter()
                .map(|gi| {
                    let (i, j, k) = (gi % nx, (gi / nx) % ny, gi / (nx * ny));
                    if i == 0 || j == 0 || k == 0 || i == nx - 1 || j == ny - 1 || k == nz - 1 {
                        return Vec3::ZERO;
                    }
                    let dx = |a: usize, b: usize| (u[a] - u[b]) / (2.0 * h);
                    let du_dy = dx(idx(i, j + 1, k), idx(i, j - 1, k));
                    let du_dz = dx(idx(i, j, k + 1), idx(i, j, k - 1));
                    let du_dx = dx(idx(i + 1, j, k), idx(i - 1, j, k));
                    Vec3::new(du_dy.z - du_dz.y, du_dz.x - du_dx.z, du_dx.y - du_dy.x)
                })
                .collect();
            let mag: Vec<f32> = curl.iter().map(|c| c.length()).collect();
            self.u.par_iter_mut().enumerate().for_each(|(gi, v)| {
                let (i, j, k) = (gi % nx, (gi / nx) % ny, gi / (nx * ny));
                if i == 0 || j == 0 || k == 0 || i == nx - 1 || j == ny - 1 || k == nz - 1 {
                    return;
                }
                let gr = Vec3::new(mag[idx(i + 1, j, k)] - mag[idx(i - 1, j, k)], mag[idx(i, j + 1, k)] - mag[idx(i, j - 1, k)], mag[idx(i, j, k + 1)] - mag[idx(i, j, k - 1)]);
                let nrm = gr.normalize_or_zero();
                *v += nrm.cross(curl[gi]) * p.vorticity * h * dt * 4.0;
            });
        }
        self.project(p.iterations);
        // advect velocity and scalars
        let old = Smoke { n: self.n, h, origin, d: std::mem::take(&mut self.d), t: std::mem::take(&mut self.t), fuel: std::mem::take(&mut self.fuel), flame: std::mem::take(&mut self.flame), u: std::mem::take(&mut self.u), solid: self.solid.clone() };
        let total = nx * ny * nz;
        let res: Vec<(f32, f32, f32, f32, Vec3)> = (0..total)
            .into_par_iter()
            .map(|gi| {
                if old.solid[gi] {
                    return (0.0, 0.0, 0.0, 0.0, Vec3::ZERO);
                }
                let (i, j, k) = (gi % nx, (gi / nx) % ny, gi / (nx * ny));
                let pos = origin + Vec3::new(i as f32, j as f32, k as f32) * h;
                // RK2 backtrace
                let v1 = old.u[gi];
                let mid = pos - v1 * dt * 0.5;
                let back = pos - old.sample_v(mid) * dt;
                (old.sample_s(&old.d, back), old.sample_s(&old.t, back), old.sample_s(&old.fuel, back), old.sample_s(&old.flame, back), old.sample_v(back))
            })
            .collect();
        self.d = res.iter().map(|r| r.0).collect();
        self.t = res.iter().map(|r| r.1).collect();
        self.fuel = res.iter().map(|r| r.2).collect();
        self.flame = res.iter().map(|r| r.3).collect();
        self.u = res.iter().map(|r| r.4).collect();
        // combustion + dissipation + cooling
        let keep = (1.0 - p.dissolve * dt).clamp(0.0, 1.0);
        let cool = (1.0 - 0.6 * dt).clamp(0.0, 1.0);
        for gi in 0..total {
            let burn = (self.fuel[gi] * 2.0 * dt).min(self.fuel[gi]);
            self.fuel[gi] -= burn;
            self.flame[gi] = (self.flame[gi] * (1.0 - 3.0 * dt).max(0.0) + burn * 8.0).min(1.0);
            self.t[gi] = (self.t[gi] + burn * 4.0) * cool;
            self.d[gi] = (self.d[gi] + burn * 0.5) * keep;
        }
    }

    fn project(&mut self, iterations: usize) {
        let [nx, ny, nz] = self.n;
        let h = self.h;
        let idx = |i: usize, j: usize, k: usize| (k * ny + j) * nx + i;
        let total = nx * ny * nz;
        let solid = &self.solid;
        // walls: zero normal velocity on the border, everything zero in solids
        for gi in 0..total {
            let (i, j, k) = (gi % nx, (gi / nx) % ny, gi / (nx * ny));
            if solid[gi] {
                self.u[gi] = Vec3::ZERO;
            }
            if i == 0 || i == nx - 1 {
                self.u[gi].x = 0.0;
            }
            if j == 0 || j == ny - 1 {
                self.u[gi].y = 0.0;
            }
            if k == 0 {
                self.u[gi].z = 0.0;
            }
        }
        let u = &self.u;
        let div: Vec<f32> = (0..total)
            .into_par_iter()
            .map(|gi| {
                let (i, j, k) = (gi % nx, (gi / nx) % ny, gi / (nx * ny));
                if i == 0 || j == 0 || k == 0 || i == nx - 1 || j == ny - 1 || k == nz - 1 || solid[gi] {
                    return 0.0;
                }
                -0.5 * h * (u[idx(i + 1, j, k)].x - u[idx(i - 1, j, k)].x + u[idx(i, j + 1, k)].y - u[idx(i, j - 1, k)].y + u[idx(i, j, k + 1)].z - u[idx(i, j, k - 1)].z)
            })
            .collect();
        let mut pr = vec![0.0f32; total];
        for _ in 0..iterations {
            for color in 0..2 {
                let prev = pr.clone();
                pr.par_chunks_mut(nx * ny).enumerate().for_each(|(k, sl)| {
                    if k == 0 || k == nz - 1 {
                        return;
                    }
                    for j in 1..ny - 1 {
                        for i in 1..nx - 1 {
                            if (i + j + k) % 2 != color {
                                continue;
                            }
                            let gi = idx(i, j, k);
                            if solid[gi] {
                                continue;
                            }
                            let mut s = 0.0;
                            let mut c = 0.0;
                            for nb in [idx(i + 1, j, k), idx(i - 1, j, k), idx(i, j + 1, k), idx(i, j - 1, k), idx(i, j, k + 1), idx(i, j, k - 1)] {
                                if !solid[nb] {
                                    s += prev[nb];
                                    c += 1.0;
                                }
                            }
                            if c > 0.0 {
                                sl[j * nx + i] = (div[gi] + s) / c;
                            }
                        }
                    }
                });
            }
        }
        let pr = &pr;
        self.u.par_iter_mut().enumerate().for_each(|(gi, v)| {
            let (i, j, k) = (gi % nx, (gi / nx) % ny, gi / (nx * ny));
            if i == 0 || j == 0 || k == 0 || i == nx - 1 || j == ny - 1 || k == nz - 1 || solid[gi] {
                return;
            }
            let p = |a: usize| if solid[a] { pr[gi] } else { pr[a] };
            *v -= Vec3::new(p(idx(i + 1, j, k)) - p(idx(i - 1, j, k)), p(idx(i, j + 1, k)) - p(idx(i, j - 1, k)), p(idx(i, j, k + 1)) - p(idx(i, j, k - 1))) * (0.5 / h);
        });
    }
}

struct SmokeParams {
    buoyancy_heat: f32,
    buoyancy_density: f32,
    vorticity: f32,
    dissolve: f32,
    iterations: usize,
}

pub fn bake_smoke(scene: &Scene, domain: u64, start: i32, end: i32) -> Result<SmokeCache, String> {
    let dom = scene.object(domain).ok_or("no domain")?;
    let Some(FluidSettings::Domain { kind: DomainKind::Smoke, resolution, dissolve, buoyancy_heat, buoyancy_density, vorticity, pressure_iterations, .. }) = dom.ext5.as_ref().and_then(|e| e.fluid.clone()) else {
        return Err("the object is not a smoke domain".into());
    };
    let sc = scenario(scene, domain, start as f32)?;
    let ext = sc.hi - sc.lo;
    let h = ext.max_element() / resolution.clamp(8, 256) as f32;
    let g = grid_for_bounds(sc.lo + Vec3::splat(h * 0.5), sc.hi - Vec3::splat(h * 0.5), h, 0, 260, 0.0);
    let n = g.n;
    let total = n[0] * n[1] * n[2];
    let mut solid = vec![false; total];
    for ob in &sc.obstacles {
        let (lo, hi) = ob.bounds();
        for i in inside_cells(&g, ob, lo, hi) {
            solid[i] = true;
        }
    }
    let flows: Vec<(Vec<usize>, &Flow)> = sc.flows.iter().filter(|f| f.kind != FlowKind::Liquid).map(|f| (inside_cells(&g, &f.bvh, f.lo, f.hi), f)).collect();
    let mut s = Smoke { n, h: g.h, origin: g.origin, d: vec![0.0; total], t: vec![0.0; total], fuel: vec![0.0; total], flame: vec![0.0; total], u: vec![Vec3::ZERO; total], solid };
    let p = SmokeParams { buoyancy_heat, buoyancy_density, vorticity, dissolve, iterations: pressure_iterations.clamp(10, 400) };
    let fps = scene.fps.max(1.0);
    let sub = 2;
    let dt = 1.0 / fps / sub as f32;
    let mut cache = SmokeCache { n, origin: g.origin, h: g.h, frames: BTreeMap::new() };
    for f in start..=end {
        for st in 0..sub {
            for (cells, fl) in &flows {
                for &c in cells {
                    if matches!(fl.kind, FlowKind::Smoke | FlowKind::Both) {
                        s.d[c] = s.d[c].max(fl.density);
                        s.t[c] = s.t[c].max(fl.temperature);
                    }
                    if matches!(fl.kind, FlowKind::Fire | FlowKind::Both) {
                        s.fuel[c] = s.fuel[c].max(fl.fuel);
                        s.t[c] = s.t[c].max(fl.temperature);
                    }
                    if fl.velocity != Vec3::ZERO {
                        s.u[c] = fl.velocity;
                    }
                }
            }
            if f > start {
                s.step(dt, &p, &sc.fields, (f - start) as f32 / fps + st as f32 * dt);
            }
        }
        let dmax = s.d.iter().copied().fold(0.0f32, f32::max).max(1e-6);
        let q = |x: f32, m: f32| ((x / m).clamp(0.0, 1.0) * 255.0).round() as u8;
        let has_fire = s.flame.iter().any(|&x| x > 1e-3);
        cache.frames.insert(f, VolFrame { density: s.d.iter().map(|&x| q(x, dmax)).collect(), flame: if has_fire { s.flame.iter().map(|&x| q(x, 1.0)).collect() } else { vec![] }, dmax });
    }
    let _ = sc.domain_world;
    Ok(cache)
}

// ================================================================ liquid (FLIP)

struct Mac {
    n: [usize; 3],
    h: f32,
    o: Vec3,
    /// face velocities: u (nx+1)*ny*nz, v nx*(ny+1)*nz, w nx*ny*(nz+1)
    f: [Vec<f32>; 3],
    solid: Vec<bool>,
}

impl Mac {
    fn fdims(&self, a: usize) -> [usize; 3] {
        let mut d = self.n;
        d[a] += 1;
        d
    }
    #[inline]
    fn fidx(&self, a: usize, i: usize, j: usize, k: usize) -> usize {
        let d = self.fdims(a);
        (k * d[1] + j) * d[0] + i
    }
    #[inline]
    fn cidx(&self, i: usize, j: usize, k: usize) -> usize {
        (k * self.n[1] + j) * self.n[0] + i
    }
    /// Trilinear weights of a world point on face grid `a`: (index, weight) x 8.
    fn weights(&self, a: usize, p: Vec3) -> [(usize, f32); 8] {
        let mut off = Vec3::splat(0.5);
        off[a] = 0.0;
        let d = self.fdims(a);
        let g = ((p - self.o) / self.h - off).clamp(Vec3::ZERO, Vec3::new((d[0] - 1) as f32, (d[1] - 1) as f32, (d[2] - 1) as f32) - Vec3::splat(1e-4));
        let (i, j, k) = (g.x as usize, g.y as usize, g.z as usize);
        let fr = g - Vec3::new(i as f32, j as f32, k as f32);
        let mut out = [(0usize, 0.0f32); 8];
        for c in 0..8 {
            let (di, dj, dk) = (c & 1, (c >> 1) & 1, (c >> 2) & 1);
            let (ii, jj, kk) = ((i + di).min(d[0] - 1), (j + dj).min(d[1] - 1), (k + dk).min(d[2] - 1));
            let w = (if di == 1 { fr.x } else { 1.0 - fr.x }) * (if dj == 1 { fr.y } else { 1.0 - fr.y }) * (if dk == 1 { fr.z } else { 1.0 - fr.z });
            out[c] = ((kk * d[1] + jj) * d[0] + ii, w);
        }
        out
    }
    fn vel(&self, p: Vec3) -> Vec3 {
        let mut v = Vec3::ZERO;
        for a in 0..3 {
            v[a] = self.weights(a, p).iter().map(|(i, w)| self.f[a][*i] * w).sum();
        }
        v
    }
    fn cell_of(&self, p: Vec3) -> Option<(usize, usize, usize)> {
        let g = (p - self.o) / self.h;
        if g.min_element() < 0.0 || g.x >= self.n[0] as f32 || g.y >= self.n[1] as f32 || g.z >= self.n[2] as f32 {
            return None;
        }
        Some((g.x as usize, g.y as usize, g.z as usize))
    }
}

pub struct LiquidResult {
    pub meshes: BTreeMap<i32, Mesh>,
    pub particles: usize,
}

/// Bake a FLIP liquid in the domain from `start` to `end`; meshes are in the domain's local space.
pub fn bake_liquid(scene: &Scene, domain: u64, start: i32, end: i32) -> Result<LiquidResult, String> {
    let dom = scene.object(domain).ok_or("no domain")?;
    let Some(FluidSettings::Domain { kind: DomainKind::Liquid, resolution, flip_ratio, pressure_iterations, .. }) = dom.ext5.as_ref().and_then(|e| e.fluid.clone()) else {
        return Err("the object is not a liquid domain".into());
    };
    let sc = scenario(scene, domain, start as f32)?;
    let ext = sc.hi - sc.lo;
    let h = ext.max_element() / resolution.clamp(8, 160) as f32;
    let n = [((ext.x / h).round() as usize).max(4), ((ext.y / h).round() as usize).max(4), ((ext.z / h).round() as usize).max(4)];
    let total = n[0] * n[1] * n[2];
    let mut mac = Mac { n, h, o: sc.lo, f: [vec![0.0; (n[0] + 1) * n[1] * n[2]], vec![0.0; n[0] * (n[1] + 1) * n[2]], vec![0.0; n[0] * n[1] * (n[2] + 1)]], solid: vec![false; total] };
    // obstacles
    let cgrid = Grid::new(n, sc.lo + Vec3::splat(h * 0.5), h, 0.0);
    for ob in &sc.obstacles {
        let (lo, hi) = ob.bounds();
        for i in inside_cells(&cgrid, ob, lo, hi) {
            mac.solid[i] = true;
        }
    }
    let liquid_flows: Vec<(&Flow, Vec<usize>)> = sc.flows.iter().filter(|f| f.kind == FlowKind::Liquid).map(|f| (f, inside_cells(&cgrid, &f.bvh, f.lo, f.hi))).collect();
    if liquid_flows.is_empty() {
        return Err("no liquid flow object (fluid{role:flow, flow_type:liquid})".into());
    }
    let mut pos: Vec<Vec3> = vec![];
    let mut vel: Vec<Vec3> = vec![];
    let seed_cells = |cells: &[usize], v: Vec3, salt: u32, pos: &mut Vec<Vec3>, vel: &mut Vec<Vec3>| {
        for &c in cells {
            let (i, j, k) = (c % n[0], (c / n[0]) % n[1], c / (n[0] * n[1]));
            for q in 0..8u32 {
                let (a, b, cc) = (q & 1, (q >> 1) & 1, (q >> 2) & 1);
                let jit = Vec3::new(super::geom::hash01(c as u32, q, salt), super::geom::hash01(c as u32, q, salt + 1), super::geom::hash01(c as u32, q, salt + 2)) * 0.4 + Vec3::splat(0.05);
                let p = sc.lo + (Vec3::new(i as f32, j as f32, k as f32) + Vec3::new(a as f32, b as f32, cc as f32) * 0.5 + jit * 0.5) * h;
                pos.push(p);
                vel.push(v);
            }
        }
    };
    for (f, cells) in &liquid_flows {
        seed_cells(cells, f.velocity, 1, &mut pos, &mut vel);
    }
    let fps = scene.fps.max(1.0);
    let frame_dt = 1.0 / fps;
    let mut meshes = BTreeMap::new();
    let to_local = sc.domain_world.inverse();
    let surface = |pos: &[Vec3]| -> Mesh {
        if pos.is_empty() {
            return Mesh::new();
        }
        let vol = super::remesh::points_to_volume(pos, h * 0.85, h * 0.5);
        let mut m = super::geom::surface_nets(&vol, 0.0);
        super::geom::relax(&mut m, 2, 0.5);
        m.transform(to_local);
        for f in m.faces.iter_mut() {
            f.smooth = true;
        }
        m.auto_smooth = 180.0;
        super::geom::box_uvs(&mut m);
        m
    };
    meshes.insert(start, surface(&pos));
    let iters = pressure_iterations.clamp(20, 400);
    let flip = flip_ratio.clamp(0.0, 1.0);
    for fr in (start + 1)..=end {
        // inflow
        for (f, cells) in &liquid_flows {
            if f.mode == FlowMode::Inflow {
                seed_cells(cells, f.velocity, fr as u32 * 7, &mut pos, &mut vel);
            }
        }
        if pos.len() > 3_000_000 {
            return Err("too many liquid particles (lower the resolution or the inflow)".into());
        }
        let mut t = 0.0;
        while t < frame_dt - 1e-6 {
            let vmax = vel.par_iter().map(|v| v.length()).reduce(|| 0.0f32, f32::max).max(1e-3);
            let dt = (h * 1.5 / vmax).min(frame_dt - t).max(frame_dt / 20.0);
            flip_step(&mut mac, &mut pos, &mut vel, dt, flip, iters, &sc.fields, (fr - start) as f32 * frame_dt + t);
            t += dt;
        }
        meshes.insert(fr, surface(&pos));
    }
    Ok(LiquidResult { meshes, particles: pos.len() })
}

#[allow(clippy::too_many_arguments)]
fn flip_step(mac: &mut Mac, pos: &mut [Vec3], vel: &mut [Vec3], dt: f32, flip: f32, iters: usize, fields: &[PlacedField], time: f32) {
    let n = mac.n;
    let total = n[0] * n[1] * n[2];
    // P2G
    let mut sums: [Vec<f32>; 3] = [vec![0.0; mac.f[0].len()], vec![0.0; mac.f[1].len()], vec![0.0; mac.f[2].len()]];
    let mut wts: [Vec<f32>; 3] = [vec![0.0; mac.f[0].len()], vec![0.0; mac.f[1].len()], vec![0.0; mac.f[2].len()]];
    for (p, v) in pos.iter().zip(vel.iter()) {
        for a in 0..3 {
            for (i, w) in mac.weights(a, *p) {
                sums[a][i] += v[a] * w;
                wts[a][i] += w;
            }
        }
    }
    for a in 0..3 {
        for i in 0..mac.f[a].len() {
            mac.f[a][i] = if wts[a][i] > 1e-6 { sums[a][i] / wts[a][i] } else { 0.0 };
        }
    }
    // cell types
    let mut fluid = vec![false; total];
    for p in pos.iter() {
        if let Some((i, j, k)) = mac.cell_of(*p) {
            let c = mac.cidx(i, j, k);
            if !mac.solid[c] {
                fluid[c] = true;
            }
        }
    }
    let old = mac.f.clone();
    // body forces (gravity + fields) on faces touching fluid
    let g = Vec3::new(0.0, 0.0, -9.81);
    for a in 0..3 {
        let d = mac.fdims(a);
        for k in 0..d[2] {
            for j in 0..d[1] {
                for i in 0..d[0] {
                    let mut acc = g[a];
                    if !fields.is_empty() {
                        let mut off = Vec3::splat(0.5);
                        off[a] = 0.0;
                        let p = mac.o + (Vec3::new(i as f32, j as f32, k as f32) + off) * mac.h;
                        acc += field_accel(fields, p, Vec3::ZERO, time)[a];
                    }
                    let id = (k * d[1] + j) * d[0] + i;
                    mac.f[a][id] += acc * dt;
                }
            }
        }
    }
    // solid boundaries: faces on the domain border or next to solid cells
    let is_solid = |mac: &Mac, i: i64, j: i64, k: i64| -> bool { i < 0 || j < 0 || k < 0 || i >= n[0] as i64 || j >= n[1] as i64 || k >= n[2] as i64 || mac.solid[mac.cidx(i as usize, j as usize, k as usize)] };
    for a in 0..3 {
        let d = mac.fdims(a);
        for k in 0..d[2] {
            for j in 0..d[1] {
                for i in 0..d[0] {
                    let mut lo = [i as i64, j as i64, k as i64];
                    lo[a] -= 1;
                    let hi = [i as i64, j as i64, k as i64];
                    if is_solid(mac, lo[0], lo[1], lo[2]) || is_solid(mac, hi[0], hi[1], hi[2]) {
                        let id = (k * d[1] + j) * d[0] + i;
                        mac.f[a][id] = 0.0;
                    }
                }
            }
        }
    }
    // pressure (air = 0, solid = Neumann), red-black Gauss-Seidel
    let div: Vec<f32> = (0..total)
        .into_par_iter()
        .map(|c| {
            if !fluid[c] {
                return 0.0;
            }
            let (i, j, k) = (c % n[0], (c / n[0]) % n[1], c / (n[0] * n[1]));
            (mac.f[0][mac.fidx(0, i + 1, j, k)] - mac.f[0][mac.fidx(0, i, j, k)] + mac.f[1][mac.fidx(1, i, j + 1, k)] - mac.f[1][mac.fidx(1, i, j, k)] + mac.f[2][mac.fidx(2, i, j, k + 1)] - mac.f[2][mac.fidx(2, i, j, k)]) / mac.h
        })
        .collect();
    let mut pr = vec![0.0f32; total];
    let scale = dt / (mac.h * mac.h);
    let nbrs = |c: usize| -> [(i64, i64, i64); 6] {
        let (i, j, k) = ((c % n[0]) as i64, ((c / n[0]) % n[1]) as i64, (c / (n[0] * n[1])) as i64);
        [(i + 1, j, k), (i - 1, j, k), (i, j + 1, k), (i, j - 1, k), (i, j, k + 1), (i, j, k - 1)]
    };
    for _ in 0..iters {
        for color in 0..2 {
            let prev = pr.clone();
            pr.par_iter_mut().enumerate().for_each(|(c, out)| {
                if !fluid[c] {
                    return;
                }
                let (i, j, k) = (c % n[0], (c / n[0]) % n[1], c / (n[0] * n[1]));
                if (i + j + k) % 2 != color {
                    return;
                }
                let mut s = 0.0;
                let mut cnt = 0.0;
                for (a, b, cc) in nbrs(c) {
                    if is_solid(mac, a, b, cc) {
                        continue;
                    }
                    cnt += 1.0;
                    let nc = mac.cidx(a as usize, b as usize, cc as usize);
                    if fluid[nc] {
                        s += prev[nc];
                    }
                }
                if cnt > 0.0 {
                    *out = (s - div[c] / scale) / cnt;
                }
            });
        }
    }
    // subtract gradient
    for a in 0..3 {
        let d = mac.fdims(a);
        for k in 0..d[2] {
            for j in 0..d[1] {
                for i in 0..d[0] {
                    let mut lo = [i as i64, j as i64, k as i64];
                    lo[a] -= 1;
                    let hi = [i as i64, j as i64, k as i64];
                    if is_solid(mac, lo[0], lo[1], lo[2]) || is_solid(mac, hi[0], hi[1], hi[2]) {
                        continue;
                    }
                    let cl = mac.cidx(lo[0] as usize, lo[1] as usize, lo[2] as usize);
                    let ch = mac.cidx(hi[0] as usize, hi[1] as usize, hi[2] as usize);
                    if !fluid[cl] && !fluid[ch] {
                        continue;
                    }
                    let id = (k * d[1] + j) * d[0] + i;
                    mac.f[a][id] -= scale * mac.h * (pr[ch] - pr[cl]);
                }
            }
        }
    }
    // G2P (FLIP/PIC blend) and advection (RK2)
    let macr = &*mac;
    let olds = &old;
    pos.par_iter_mut().zip(vel.par_iter_mut()).for_each(|(p, v)| {
        let vnew = macr.vel(*p);
        let mut vold = Vec3::ZERO;
        for a in 0..3 {
            vold[a] = macr.weights(a, *p).iter().map(|(i, w)| olds[a][*i] * w).sum();
        }
        *v = vnew * (1.0 - flip) + (*v + vnew - vold) * flip;
        let mid = *p + macr.vel(*p) * dt * 0.5;
        let np = *p + macr.vel(mid) * dt;
        let lo = macr.o + Vec3::splat(macr.h * 0.51);
        let hi = macr.o + Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32) * macr.h - Vec3::splat(macr.h * 0.51);
        let mut q = np.clamp(lo, hi);
        if let Some((i, j, k)) = macr.cell_of(q) {
            if macr.solid[macr.cidx(i, j, k)] {
                q = *p;
                *v = Vec3::ZERO;
            }
        }
        for a in 0..3 {
            if q[a] != np[a] {
                v[a] = 0.0;
            }
        }
        *p = q;
    });
}

/// Bake whatever fluid domain `domain` is, storing the result on it. Returns a summary.
pub fn bake_domain(scene: &mut Scene, domain: u64, start: i32, end: i32) -> Result<serde_json::Value, String> {
    let kind = match scene.object(domain).and_then(|o| o.ext5.as_ref()).and_then(|e| e.fluid.clone()) {
        Some(FluidSettings::Domain { kind, .. }) => kind,
        _ => return Err("the object is not a fluid domain".into()),
    };
    let t = std::time::Instant::now();
    match kind {
        DomainKind::Smoke => {
            let c = bake_smoke(scene, domain, start, end)?;
            let info = serde_json::json!({"kind": "smoke", "grid": c.n, "frames": c.frames.len(), "max_density": c.frames.values().map(|f| f.dmax).fold(0.0f32, f32::max), "fire": c.frames.values().any(|f| !f.flame.is_empty()), "ms": t.elapsed().as_millis() as u64});
            super::forces::ext_mut(scene.object_mut(domain).unwrap()).caches.smoke = Some(Arc::new(c));
            Ok(info)
        }
        DomainKind::Liquid => {
            let r = bake_liquid(scene, domain, start, end)?;
            let info = serde_json::json!({"kind": "liquid", "frames": r.meshes.len(), "particles": r.particles, "last_faces": r.meshes.values().last().map(|m| m.faces.len()), "ms": t.elapsed().as_millis() as u64});
            super::forces::ext_mut(scene.object_mut(domain).unwrap()).caches.liquid = Some(Arc::new(r.meshes));
            Ok(info)
        }
    }
}
