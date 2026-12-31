//! 0.5.0 hair / fur: guide strands grown from a mesh surface (area-weighted, deterministic),
//! interpolated children with clumping and roughness, comb-lite (bend guides toward a direction
//! inside a brush), strand dynamics (position-based: gravity, force fields, stiffness toward
//! the groomed shape, length constraints, collision with the emitter) baked per frame, and
//! conversion to render/export geometry (3-sided tubes) appended to the emitter's mesh.
use crate::mesh::{Face, Mesh};
use glam::{Mat4, Vec2, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Guide {
    pub face: u32,
    /// barycentric on the face's first triangle fan (b1, b2), see `root_on`.
    pub bary: Vec2,
    /// Points relative to the root, in object space (first = 0).
    pub points: Vec<Vec3>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct HairSystem {
    pub count: usize,
    pub length: f32,
    pub segments: usize,
    /// Children per guide (rendered).
    pub children: usize,
    pub child_radius: f32,
    /// 0..1 how much children pull to their guide's tip.
    pub clump: f32,
    pub roughness: f32,
    pub thickness_root: f32,
    pub thickness_tip: f32,
    pub seed: u32,
    /// Material slot used for the strands.
    pub material_slot: u16,
    /// Simulate strand dynamics on bake.
    pub dynamics: bool,
    pub stiffness: f32,
    pub damping: f32,
    pub gravity: f32,
    #[serde(default)]
    pub guides: Vec<Guide>,
}

impl Default for HairSystem {
    fn default() -> Self {
        HairSystem { count: 200, length: 0.3, segments: 6, children: 4, child_radius: 0.04, clump: 0.5, roughness: 0.01, thickness_root: 0.006, thickness_tip: 0.001, seed: 1, material_slot: 0, dynamics: true, stiffness: 0.3, damping: 0.05, gravity: 9.81, guides: vec![] }
    }
}

fn h01(a: u32, b: u32, c: u32) -> f32 {
    super::geom::hash01(a, b, c)
}

/// Root position and normal of a guide on the mesh.
pub fn root_on(m: &Mesh, face: u32, bary: Vec2) -> Option<(Vec3, Vec3)> {
    let f = m.faces.get(face as usize)?;
    if f.v.len() < 3 {
        return None;
    }
    let p = |k: usize| m.verts[f.v[k] as usize];
    let (a, b, c) = (p(0), p(1), p(2));
    let pos = a + (b - a) * bary.x + (c - a) * bary.y;
    Some((pos, m.face_normal(f)))
}

impl HairSystem {
    /// (Re)grow straight guides along the normals.
    pub fn generate(&mut self, m: &Mesh) -> usize {
        // area-weighted face picking over the first triangle of each face (quads use the fan)
        let mut tris: Vec<(u32, f32)> = vec![];
        let mut total = 0.0;
        for (fi, f) in m.faces.iter().enumerate() {
            if f.v.len() < 3 {
                continue;
            }
            let p = |k: usize| m.verts[f.v[k] as usize];
            let area = (p(1) - p(0)).cross(p(2) - p(0)).length() * 0.5;
            total += area;
            tris.push((fi as u32, total));
        }
        self.guides.clear();
        if tris.is_empty() || total <= 0.0 {
            return 0;
        }
        let segs = self.segments.clamp(1, 64);
        for i in 0..self.count.min(200_000) {
            let r = h01(self.seed, i as u32, 1) * total;
            let k = tris.partition_point(|t| t.1 < r).min(tris.len() - 1);
            let (mut u, mut v) = (h01(self.seed, i as u32, 2), h01(self.seed, i as u32, 3));
            if u + v > 1.0 {
                u = 1.0 - u;
                v = 1.0 - v;
            }
            let face = tris[k].0;
            let Some((_, n)) = root_on(m, face, Vec2::new(u, v)) else { continue };
            let points = (0..=segs).map(|s| n * self.length * s as f32 / segs as f32).collect();
            self.guides.push(Guide { face, bary: Vec2::new(u, v), points });
        }
        self.guides.len()
    }

    /// Comb-lite: bend the guides whose roots lie within `radius` of `center` toward `dir`.
    pub fn comb(&mut self, m: &Mesh, center: Vec3, radius: f32, dir: Vec3, strength: f32) -> usize {
        let mut n = 0;
        let d = dir.normalize_or_zero();
        for g in self.guides.iter_mut() {
            let Some((root, nrm)) = root_on(m, g.face, g.bary) else { continue };
            let dist = root.distance(center);
            if dist > radius {
                continue;
            }
            let w = (1.0 - dist / radius.max(1e-6)) * strength.clamp(0.0, 1.0);
            let len: f32 = g.points.windows(2).map(|s| s[0].distance(s[1])).sum();
            let segs = g.points.len() - 1;
            // new shape: start along the normal, curve toward the comb direction
            let mut p = Vec3::ZERO;
            let mut out = vec![Vec3::ZERO];
            for s in 1..=segs {
                let t = s as f32 / segs as f32;
                let old_dir = (g.points[s] - g.points[s - 1]).normalize_or(nrm);
                let want = (nrm * (1.0 - t) + d * (t + 0.3)).normalize_or(nrm);
                let dd = old_dir.lerp(want, w).normalize_or(nrm);
                p += dd * len / segs as f32;
                out.push(p);
            }
            g.points = out;
            n += 1;
        }
        n
    }

    /// Guide strands (object space) for a mesh shape.
    pub fn guide_strands(&self, m: &Mesh) -> Vec<Vec<Vec3>> {
        self.guides.iter().filter_map(|g| root_on(m, g.face, g.bary).map(|(r, _)| g.points.iter().map(|p| r + *p).collect())).collect()
    }

    /// Children around every guide (plus the guide itself).
    pub fn with_children(&self, guides: &[Vec<Vec3>]) -> Vec<Vec<Vec3>> {
        let mut out = Vec::with_capacity(guides.len() * (self.children + 1));
        for (gi, g) in guides.iter().enumerate() {
            out.push(g.clone());
            if g.len() < 2 {
                continue;
            }
            let dir = (g[1] - g[0]).normalize_or(Vec3::Z);
            let (t, b) = (dir.any_orthonormal_vector(), dir.cross(dir.any_orthonormal_vector()));
            for c in 0..self.children {
                let a = h01(self.seed ^ 0xABCD, gi as u32, c as u32 * 3) * std::f32::consts::TAU;
                let r = h01(self.seed ^ 0xABCD, gi as u32, c as u32 * 3 + 1).sqrt() * self.child_radius;
                let off = (t * a.cos() + b * a.sin()) * r;
                let n = g.len();
                let child: Vec<Vec3> = g
                    .iter()
                    .enumerate()
                    .map(|(k, p)| {
                        let s = k as f32 / (n - 1) as f32;
                        let rough = Vec3::new(h01(gi as u32, c as u32, k as u32 * 3), h01(gi as u32, c as u32, k as u32 * 3 + 1), h01(gi as u32, c as u32, k as u32 * 3 + 2)) - Vec3::splat(0.5);
                        *p + off * (1.0 - self.clump * s) + rough * self.roughness * s * 2.0
                    })
                    .collect();
                out.push(child);
            }
        }
        out
    }

    /// Strands as 3-sided tubes (render / export geometry).
    pub fn strands_mesh(&self, strands: &[Vec<Vec3>]) -> Mesh {
        let mut m = Mesh::new();
        for s in strands {
            let n = s.len();
            if n < 2 {
                continue;
            }
            let base = m.verts.len() as u32;
            for k in 0..n {
                let d = if k + 1 < n { s[k + 1] - s[k] } else { s[k] - s[k - 1] }.normalize_or(Vec3::Z);
                let u = d.any_orthonormal_vector();
                let v = d.cross(u);
                let t = k as f32 / (n - 1) as f32;
                let r = self.thickness_root + (self.thickness_tip - self.thickness_root) * t;
                for j in 0..3 {
                    let a = j as f32 / 3.0 * std::f32::consts::TAU;
                    m.verts.push(s[k] + (u * a.cos() + v * a.sin()) * r);
                }
            }
            for k in 0..(n - 1) as u32 {
                for j in 0..3u32 {
                    let j2 = (j + 1) % 3;
                    let (a, b, c, d) = (base + k * 3 + j, base + k * 3 + j2, base + (k + 1) * 3 + j2, base + (k + 1) * 3 + j);
                    let uv = |x: f32, y: f32| Vec2::new(x, y);
                    let mut f = Face::with_uv(vec![a, b, c, d], vec![uv(j as f32 / 3.0, k as f32 / (n - 1) as f32), uv((j + 1) as f32 / 3.0, k as f32 / (n - 1) as f32), uv((j + 1) as f32 / 3.0, (k + 1) as f32 / (n - 1) as f32), uv(j as f32 / 3.0, (k + 1) as f32 / (n - 1) as f32)]);
                    f.mat = self.material_slot;
                    f.smooth = true;
                    m.faces.push(f);
                }
            }
        }
        m.fix_arrays();
        m
    }
}

/// Simulate guide dynamics for an object over a frame range (object space, the emitter may move:
/// its world motion is fed in as inertia). Returns guide strands per frame.
pub fn bake_hair(scene: &crate::scene::Scene, id: u64, start: i32, end: i32) -> Result<std::collections::BTreeMap<i32, Vec<Vec<Vec3>>>, String> {
    let o = scene.object(id).ok_or("no object")?;
    let hs = o.ext5.as_ref().and_then(|e| e.hair.clone()).ok_or("the object has no hair system")?;
    if hs.guides.is_empty() {
        return Err("no guides: run hair{action:generate} first".into());
    }
    let fps = scene.fps.max(1.0);
    let sub = 4;
    let dt = 1.0 / fps / sub as f32;
    let mut out = std::collections::BTreeMap::new();
    let mut prev_world: Option<Mat4> = None;
    let mut cur: Vec<Vec<Vec3>> = vec![];
    let mut vel: Vec<Vec<Vec3>> = vec![];
    for f in start..=end {
        let ev = crate::eval::evaluate(scene, Some(f as f32), true);
        let e = ev.get(id).ok_or("object missing")?;
        let base = crate::eval::base_mesh_at(&o.data, f as f32).unwrap_or_default();
        let m = e.mesh.as_ref().filter(|m| m.faces.len() == base.faces.len()).cloned().unwrap_or(base);
        let rest = hs.guide_strands(&m);
        let w = e.world;
        let fields = super::forces::scene_fields(&ev.scene, &ev.world);
        if cur.is_empty() {
            cur = rest.clone();
            vel = rest.iter().map(|s| vec![Vec3::ZERO; s.len()]).collect();
        } else if hs.dynamics {
            // emitter motion in object space as an inertial push
            let inv = w.inverse();
            let pw = prev_world.unwrap_or(w);
            let bvh = super::geom::TriBvh::from_mesh(&m);
            let grav = inv.transform_vector3(Vec3::new(0.0, 0.0, -hs.gravity));
            for _ in 0..sub {
                cur.par_iter_mut().zip(vel.par_iter_mut()).zip(rest.par_iter()).for_each(|((s, v), r)| {
                    let n = s.len();
                    if n < 2 {
                        return;
                    }
                    let seg = r[0].distance(r[1]).max(1e-6);
                    let old = s.clone();
                    s[0] = r[0];
                    for k in 1..n {
                        // previous-frame world position expressed in the new object space (inertia)
                        let carried = inv.transform_point3(pw.transform_point3(s[k]));
                        let wp = w.transform_point3(carried);
                        let mut a = grav;
                        if !fields.is_empty() {
                            a += inv.transform_vector3(super::forces::field_accel(&fields, wp, w.transform_vector3(v[k]), f as f32 / fps));
                        }
                        v[k] = (v[k] + a * dt) * (1.0 - hs.damping.clamp(0.0, 1.0));
                        s[k] = carried + v[k] * dt;
                        // stiffness toward the groomed shape: strongest at the root, free at the tip
                        // (a goal-lite bending stiffness), so long strands sag under gravity
                        let t = k as f32 / (n - 1) as f32;
                        s[k] = s[k].lerp(r[k], hs.stiffness.clamp(0.0, 1.0) * 0.2 * (1.0 - t) * (1.0 - t));
                    }
                    for _ in 0..4 {
                        for k in 1..n {
                            let d = s[k] - s[k - 1];
                            let l = d.length().max(1e-9);
                            s[k] = s[k - 1] + d * (seg / l);
                        }
                    }
                    // collisions with the emitter: keep points outside
                    for k in 2..n {
                        if let Some(nn) = bvh.nearest(s[k], seg) {
                            if (s[k] - nn.point).dot(nn.normal) < 0.002 {
                                s[k] = nn.point + nn.normal * 0.002;
                            }
                        }
                    }
                    for k in 1..n {
                        v[k] = (s[k] - old[k]) / dt;
                    }
                });
            }
        } else {
            cur = rest.clone();
        }
        prev_world = Some(w);
        out.insert(f, cur.clone());
    }
    Ok(out)
}

/// Hair geometry to append to an emitter's evaluated mesh at a frame (baked or groomed).
pub fn hair_mesh_for(o: &crate::scene::Object, m: &Mesh, frame: f32) -> Option<Mesh> {
    let e = o.ext5.as_ref()?;
    let hs = e.hair.as_ref()?;
    if hs.guides.is_empty() {
        return None;
    }
    let guides = match &e.caches.hair {
        Some(c) => c.range(..=frame.round() as i32).next_back().map(|x| x.1.clone()).unwrap_or_else(|| hs.guide_strands(m)),
        None => hs.guide_strands(m),
    };
    Some(hs.strands_mesh(&hs.with_children(&guides)))
}
