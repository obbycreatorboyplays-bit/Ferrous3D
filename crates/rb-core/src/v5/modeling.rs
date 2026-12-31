//! 0.5.0 modeling: Remesh / Shrinkwrap / Displace / Lattice / Screw / Wireframe / Data Transfer /
//! Ocean modifiers, lattice, NURBS and point-cloud object data, edit ops (edge & vertex slide,
//! grid fill, dissolve, rip, separate), UDIM tiles and rotation-aware UV island packing.
use crate::mesh::{ek, Face, Mesh};
use crate::modifiers::{vertex_normals, ModContext, Modifier};
use crate::scene::{Object, ObjectData, Scene};
use glam::{Mat4, Quat, Vec2, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------- object data

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Lattice {
    /// Points per axis (u, v, w).
    pub res: [usize; 3],
    /// Point positions in lattice space; rest positions span -0.5..0.5 per axis.
    pub points: Vec<Vec3>,
}

impl Lattice {
    pub fn new(res: [usize; 3]) -> Lattice {
        let res = [res[0].clamp(2, 64), res[1].clamp(2, 64), res[2].clamp(2, 64)];
        let mut points = Vec::with_capacity(res[0] * res[1] * res[2]);
        for k in 0..res[2] {
            for j in 0..res[1] {
                for i in 0..res[0] {
                    points.push(Lattice::rest(res, i, j, k));
                }
            }
        }
        Lattice { res, points }
    }
    fn rest(res: [usize; 3], i: usize, j: usize, k: usize) -> Vec3 {
        Vec3::new(i as f32 / (res[0] - 1) as f32 - 0.5, j as f32 / (res[1] - 1) as f32 - 0.5, k as f32 / (res[2] - 1) as f32 - 0.5)
    }
    pub fn idx(&self, i: usize, j: usize, k: usize) -> usize {
        (k * self.res[1] + j) * self.res[0] + i
    }
    /// Deform a point given in lattice space (trilinear over the cell's displacement).
    pub fn deform(&self, p: Vec3) -> Vec3 {
        let r = self.res;
        let g = (p + Vec3::splat(0.5)) * Vec3::new((r[0] - 1) as f32, (r[1] - 1) as f32, (r[2] - 1) as f32);
        if g.min_element() < -1e-4 || g.x > (r[0] - 1) as f32 + 1e-4 || g.y > (r[1] - 1) as f32 + 1e-4 || g.z > (r[2] - 1) as f32 + 1e-4 {
            return p; // outside the lattice: unchanged
        }
        let i = (g.x.floor() as usize).min(r[0] - 2);
        let j = (g.y.floor() as usize).min(r[1] - 2);
        let k = (g.z.floor() as usize).min(r[2] - 2);
        let f = g - Vec3::new(i as f32, j as f32, k as f32);
        let mut d = Vec3::ZERO;
        for c in 0..8 {
            let (di, dj, dk) = (c & 1, (c >> 1) & 1, (c >> 2) & 1);
            let w = (if di == 1 { f.x } else { 1.0 - f.x }) * (if dj == 1 { f.y } else { 1.0 - f.y }) * (if dk == 1 { f.z } else { 1.0 - f.z });
            let id = self.idx(i + di, j + dj, k + dk);
            d += (self.points[id] - Lattice::rest(r, i + di, j + dj, k + dk)) * w;
        }
        p + d
    }
    pub fn wire_mesh(&self) -> Mesh {
        // the lattice cage as thin faces for display (quads on the outer shell)
        let mut m = Mesh::new();
        m.verts = self.points.clone();
        m.fix_arrays();
        m
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PointCloud {
    pub points: Vec<Vec3>,
    #[serde(default)]
    pub radius: Vec<f32>,
    #[serde(default)]
    pub colors: Vec<[f32; 4]>,
}

impl PointCloud {
    /// Each point as a small ico sphere (up to 50,000 points) so it renders and exports.
    pub fn to_mesh(&self) -> Mesh {
        let mut out = Mesh::new();
        if self.points.len() > 50_000 {
            out.verts = self.points.clone();
            out.fix_arrays();
            return out;
        }
        let unit = crate::primitives::ico_sphere(1.0, 0);
        for (i, p) in self.points.iter().enumerate() {
            let r = self.radius.get(i).copied().unwrap_or(0.05);
            let mut s = unit.clone();
            s.transform(Mat4::from_scale_rotation_translation(Vec3::splat(r), Quat::IDENTITY, *p));
            if let Some(c) = self.colors.get(i) {
                s.colors = vec![*c; s.verts.len()];
            }
            out.append(&s);
        }
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Nurbs {
    /// Control points (xyz) with weights.
    pub points: Vec<Vec3>,
    #[serde(default)]
    pub weights: Vec<f32>,
    /// Points along U (and V for surfaces; v_count 1 = curve).
    pub u_count: usize,
    pub v_count: usize,
    pub order_u: usize,
    pub order_v: usize,
    /// Endpoint (clamped) knots.
    #[serde(default = "yes")]
    pub endpoint: bool,
    #[serde(default)]
    pub cyclic_u: bool,
    pub resolution: usize,
    /// Curve tube radius (curves only).
    #[serde(default)]
    pub bevel: f32,
}
fn yes() -> bool {
    true
}

fn knots(n: usize, order: usize, endpoint: bool) -> Vec<f32> {
    let m = n + order;
    (0..m)
        .map(|i| {
            if endpoint {
                if i < order { 0.0 } else if i >= n { (n - order + 1) as f32 } else { (i - order + 1) as f32 }
            } else {
                i as f32
            }
        })
        .collect()
}

/// Cox–de Boor basis N_{i,k}(t).
fn basis(i: usize, k: usize, t: f32, kn: &[f32]) -> f32 {
    if k == 1 {
        let last = kn[kn.len() - 1];
        return if (kn[i] <= t && t < kn[i + 1]) || (t >= last && kn[i + 1] == last && kn[i] < kn[i + 1]) { 1.0 } else { 0.0 };
    }
    let mut v = 0.0;
    let d1 = kn[i + k - 1] - kn[i];
    if d1 > 0.0 {
        v += (t - kn[i]) / d1 * basis(i, k - 1, t, kn);
    }
    let d2 = kn[i + k] - kn[i + 1];
    if d2 > 0.0 {
        v += (kn[i + k] - t) / d2 * basis(i + 1, k - 1, t, kn);
    }
    v
}

impl Nurbs {
    pub fn curve(points: Vec<Vec3>, order: usize, resolution: usize) -> Nurbs {
        let n = points.len();
        Nurbs { weights: vec![1.0; n], points, u_count: n, v_count: 1, order_u: order.clamp(2, 6).min(n.max(2)), order_v: 2, endpoint: true, cyclic_u: false, resolution: resolution.clamp(2, 256), bevel: 0.0 }
    }
    pub fn surface(u: usize, v: usize, size: f32, order: usize) -> Nurbs {
        let mut points = vec![];
        for j in 0..v {
            for i in 0..u {
                points.push(Vec3::new((i as f32 / (u - 1) as f32 - 0.5) * size, (j as f32 / (v - 1) as f32 - 0.5) * size, 0.0));
            }
        }
        let n = points.len();
        Nurbs { weights: vec![1.0; n], points, u_count: u, v_count: v, order_u: order.min(u), order_v: order.min(v), endpoint: true, cyclic_u: false, resolution: 12, bevel: 0.0 }
    }
    fn eval_dir(cp: &[Vec3], w: &[f32], order: usize, endpoint: bool, t01: f32) -> (Vec3, f32) {
        let n = cp.len();
        let k = order.clamp(2, n.max(2));
        let kn = knots(n, k, endpoint);
        let (t0, t1) = (kn[k - 1], kn[n]);
        let t = t0 + (t1 - t0) * t01.clamp(0.0, 1.0);
        let mut p = Vec3::ZERO;
        let mut ws = 0.0;
        for i in 0..n {
            let b = basis(i, k, t, &kn) * w.get(i).copied().unwrap_or(1.0);
            p += cp[i] * b;
            ws += b;
        }
        (p, ws)
    }
    /// Point on a curve at t in 0..1.
    pub fn curve_point(&self, t: f32) -> Vec3 {
        let (mut cp, mut w) = (self.points.clone(), self.weights.clone());
        if self.cyclic_u {
            for i in 0..self.order_u - 1 {
                cp.push(self.points[i % self.points.len()]);
                w.push(self.weights.get(i).copied().unwrap_or(1.0));
            }
        }
        let (p, ws) = Self::eval_dir(&cp, &w, self.order_u, self.endpoint && !self.cyclic_u, t);
        if ws > 0.0 { p / ws } else { p }
    }
    pub fn surface_point(&self, u: f32, v: f32) -> Vec3 {
        // evaluate along U for each V row, then along V
        let rows: Vec<(Vec3, f32)> = (0..self.v_count)
            .map(|j| {
                let cp: Vec<Vec3> = (0..self.u_count).map(|i| self.points[j * self.u_count + i] * self.weights.get(j * self.u_count + i).copied().unwrap_or(1.0)).collect();
                let w: Vec<f32> = (0..self.u_count).map(|i| self.weights.get(j * self.u_count + i).copied().unwrap_or(1.0)).collect();
                let (p, ws) = Self::eval_dir(&cp, &vec![1.0; cp.len()], self.order_u, self.endpoint, u);
                let (wsum, _) = Self::eval_dir(&w.iter().map(|x| Vec3::splat(*x)).collect::<Vec<_>>(), &vec![1.0; w.len()], self.order_u, self.endpoint, u);
                let _ = ws;
                (p, wsum.x)
            })
            .collect();
        let cp: Vec<Vec3> = rows.iter().map(|r| r.0).collect();
        let ww: Vec<Vec3> = rows.iter().map(|r| Vec3::splat(r.1)).collect();
        let (p, _) = Self::eval_dir(&cp, &vec![1.0; cp.len()], self.order_v, self.endpoint, v);
        let (wv, _) = Self::eval_dir(&ww, &vec![1.0; ww.len()], self.order_v, self.endpoint, v);
        if wv.x.abs() > 1e-8 { p / wv.x } else { p }
    }
    pub fn to_mesh(&self) -> Mesh {
        let res = self.resolution.clamp(2, 256);
        if self.v_count <= 1 {
            let segs = res * self.u_count.max(2);
            let pts: Vec<Vec3> = (0..=segs).map(|i| self.curve_point(i as f32 / segs as f32)).collect();
            let mut c = crate::curve::new_curve(&pts, false);
            c.resolution = 1;
            c.bevel_depth = self.bevel;
            for p in c.points.iter_mut() {
                p.handle_l = p.co;
                p.handle_r = p.co;
            }
            return crate::curve::curve_to_mesh(&c);
        }
        let (nu, nv) = (res * (self.u_count - 1).max(1), res * (self.v_count - 1).max(1));
        let mut m = Mesh::new();
        for j in 0..=nv {
            for i in 0..=nu {
                m.verts.push(self.surface_point(i as f32 / nu as f32, j as f32 / nv as f32));
            }
        }
        let w = (nu + 1) as u32;
        for j in 0..nv as u32 {
            for i in 0..nu as u32 {
                let a = j * w + i;
                let uv = |x: u32, y: u32| Vec2::new(x as f32 / nu as f32, y as f32 / nv as f32);
                let mut f = Face::with_uv(vec![a, a + 1, a + w + 1, a + w], vec![uv(i, j), uv(i + 1, j), uv(i + 1, j + 1), uv(i, j + 1)]);
                f.smooth = true;
                m.faces.push(f);
            }
        }
        m.auto_smooth = 180.0;
        m.fix_arrays();
        m
    }
}

// ---------------------------------------------------------------- modifier context

/// Fill the modifier context with what the 0.5.0 modifiers need (target meshes, lattices).
pub fn prepare_ctx(s: &Scene, o: &Object, w: Mat4, world: &HashMap<u64, Mat4>, ctx: &mut ModContext) {
    for e in &o.modifiers {
        match &e.kind {
            Modifier::Shrinkwrap { target, .. } | Modifier::DataTransfer { object: target, .. } => {
                if let (Some(t), Some(tw)) = (s.object(*target), world.get(target)) {
                    if let Some(mut tm) = crate::eval::base_mesh(&t.data) {
                        let mods: Vec<_> = t.modifiers.iter().filter(|m| m.kind.references().is_none()).cloned().collect();
                        tm = crate::modifiers::apply_stack(&tm, &mods, &ModContext::default());
                        tm.transform(w.inverse() * *tw);
                        ctx.targets.insert(*target, tm);
                    }
                }
            }
            Modifier::Lattice { object } => {
                if let (Some(t), Some(tw)) = (s.object(*object), world.get(object)) {
                    if let ObjectData::Lattice(l) = &t.data {
                        ctx.lattices.insert(*object, (l.clone(), tw.inverse() * w));
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn apply_v5(m: &Mesh, md: &Modifier, ctx: &ModContext) -> Mesh {
    match md {
        Modifier::Remesh { voxel, blocks, smooth } => crate::v5::remesh::voxel_remesh(m, voxel.max(0.005), if *blocks { crate::v5::remesh::RemeshMode::Blocks } else { crate::v5::remesh::RemeshMode::Voxel }, *smooth, true),
        Modifier::Shrinkwrap { target, offset, project } => match ctx.targets.get(target) {
            Some(t) => shrinkwrap(m, t, *offset, *project),
            None => m.clone(),
        },
        Modifier::Displace { strength, mid, tex, axis } => displace(m, *strength, *mid, tex.as_ref(), *axis),
        Modifier::Lattice { object } => match ctx.lattices.get(object) {
            Some((l, to_lat)) => {
                let mut out = m.clone();
                let back = to_lat.inverse();
                out.verts.par_iter_mut().for_each(|v| *v = back.transform_point3(l.deform(to_lat.transform_point3(*v))));
                out
            }
            None => m.clone(),
        },
        Modifier::Screw { angle_deg, steps, axis, offset } => screw(m, *angle_deg, *steps, *axis, *offset),
        Modifier::Wireframe { thickness } => wireframe(m, *thickness),
        Modifier::DataTransfer { object, colors, uvs } => match ctx.targets.get(object) {
            Some(t) => data_transfer(m, t, *colors, *uvs),
            None => m.clone(),
        },
        Modifier::Ocean { settings } => {
            let mut s = settings.clone();
            s.time = ctx.frame / 24.0 * s.time_scale;
            crate::v5::ocean::ocean_mesh(&s)
        }
        _ => m.clone(),
    }
}

pub fn shrinkwrap(m: &Mesh, target: &Mesh, offset: f32, project: bool) -> Mesh {
    let bvh = crate::v5::geom::TriBvh::from_mesh(target);
    let mut out = m.clone();
    let normals = vertex_normals(m);
    out.verts.par_iter_mut().enumerate().for_each(|(i, v)| {
        if project {
            let n = normals[i];
            let a = bvh.raycast(*v, n, f32::MAX);
            let b = bvh.raycast(*v, -n, f32::MAX);
            let hit = match (a, b) {
                (Some(x), Some(y)) => Some(if x.t < y.t { (x, n) } else { (y, -n) }),
                (Some(x), None) => Some((x, n)),
                (None, Some(y)) => Some((y, -n)),
                _ => None,
            };
            if let Some((h, d)) = hit {
                *v = *v + d * h.t + h.normal * offset;
            }
        } else if let Some(nn) = bvh.nearest(*v, f32::MAX) {
            *v = nn.point + nn.normal * offset;
        }
    });
    out
}

pub fn displace(m: &Mesh, strength: f32, mid: f32, tex: Option<&crate::v5::shade::ProcTex>, axis: u8) -> Mesh {
    let mut out = m.clone();
    let normals = vertex_normals(m);
    // per-vertex uv (first corner that uses the vertex)
    let mut vuv = vec![Vec2::ZERO; m.verts.len()];
    for f in &m.faces {
        for (k, &v) in f.v.iter().enumerate() {
            vuv[v as usize] = f.uv.get(k).copied().unwrap_or_default();
        }
    }
    out.verts.par_iter_mut().enumerate().for_each(|(i, v)| {
        let h = tex.map(|t| t.value(*v, vuv[i])).unwrap_or(1.0);
        let d = (h - mid) * strength;
        let dir = match axis {
            1 => Vec3::X,
            2 => Vec3::Y,
            3 => Vec3::Z,
            _ => normals[i],
        };
        *v += dir * d;
    });
    out
}

pub fn screw(m: &Mesh, angle_deg: f32, steps: usize, axis: u8, offset: f32) -> Mesh {
    let steps = steps.clamp(1, 512);
    let ax = match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    };
    let full = (angle_deg - 360.0).abs() < 1e-3 && offset.abs() < 1e-6;
    let rings = if full { steps } else { steps + 1 };
    let mut out = Mesh::new();
    let nv = m.verts.len() as u32;
    for r in 0..rings {
        let t = r as f32 / steps as f32;
        let q = Quat::from_axis_angle(ax, angle_deg.to_radians() * t);
        for v in &m.verts {
            out.verts.push(q * *v + ax * offset * t);
        }
    }
    // profile edges: loose edges (not used by faces) or all boundary edges; else every edge
    let ef = m.edge_faces();
    let mut edges: Vec<(u32, u32)> = m.edges().into_iter().filter(|e| ef.get(e).map(|v| v.len() == 1).unwrap_or(true)).collect();
    if edges.is_empty() {
        edges = m.edges();
    }
    // if the source has no faces, chain consecutive vertices as the profile
    if m.faces.is_empty() && m.verts.len() >= 2 {
        edges = (0..nv - 1).map(|i| (i, i + 1)).collect();
    }
    for r in 0..steps as u32 {
        let r2 = if full { (r + 1) % steps as u32 } else { r + 1 };
        for &(a, b) in &edges {
            let f = Face::with_uv(vec![r * nv + a, r * nv + b, r2 * nv + b, r2 * nv + a], vec![Vec2::new(0.0, r as f32 / steps as f32), Vec2::new(1.0, r as f32 / steps as f32), Vec2::new(1.0, (r + 1) as f32 / steps as f32), Vec2::new(0.0, (r + 1) as f32 / steps as f32)]);
            out.faces.push(f);
        }
    }
    out.fix_arrays();
    out
}

/// Wireframe: a square tube along every edge (joined at shared vertices, so it stays light).
pub fn wireframe(m: &Mesh, thickness: f32) -> Mesh {
    let t = thickness.max(1e-5) * 0.5;
    let mut out = Mesh::new();
    for (a, b) in m.edges() {
        let (pa, pb) = (m.verts[a as usize], m.verts[b as usize]);
        let d = (pb - pa).normalize_or(Vec3::Z);
        let u = d.any_orthonormal_vector() * t;
        let v = d.cross(u).normalize_or(Vec3::Y) * t;
        let base = out.verts.len() as u32;
        for p in [pa, pb] {
            for c in [u + v, -u + v, -u - v, u - v] {
                out.verts.push(p + c);
            }
        }
        for k in 0..4u32 {
            let k2 = (k + 1) % 4;
            out.faces.push(Face::new(vec![base + k, base + k2, base + 4 + k2, base + 4 + k]));
        }
        out.faces.push(Face::new(vec![base + 3, base + 2, base + 1, base]));
        out.faces.push(Face::new(vec![base + 4, base + 5, base + 6, base + 7]));
    }
    out.fix_arrays();
    out
}

/// Data Transfer: vertex colors and/or UVs from the nearest point on the source mesh.
pub fn data_transfer(m: &Mesh, src: &Mesh, colors: bool, uvs: bool) -> Mesh {
    let bvh = crate::v5::geom::TriBvh::from_mesh(src);
    let mut out = m.clone();
    if colors && !src.colors.is_empty() {
        out.colors = m
            .verts
            .par_iter()
            .map(|v| match bvh.nearest(*v, f32::MAX) {
                Some(n) => {
                    let t = bvh.vids[n.tri];
                    let c = |k: usize| glam::Vec4::from(src.colors.get(t[k] as usize).copied().unwrap_or([1.0; 4]));
                    (c(0) * n.bary.x + c(1) * n.bary.y + c(2) * n.bary.z).to_array()
                }
                None => [1.0; 4],
            })
            .collect();
    }
    if uvs {
        // per-face-corner uv from the source face's barycentric uv
        let corner_uv = |n: &crate::v5::geom::Nearest| -> Vec2 {
            let f = &src.faces[bvh.face_of[n.tri] as usize];
            let t = bvh.vids[n.tri];
            let uv_of = |v: u32| f.v.iter().position(|&x| x == v).and_then(|k| f.uv.get(k).copied()).unwrap_or_default();
            uv_of(t[0]) * n.bary.x + uv_of(t[1]) * n.bary.y + uv_of(t[2]) * n.bary.z
        };
        for f in out.faces.iter_mut() {
            f.uv = f.v.iter().map(|&v| bvh.nearest(m.verts[v as usize], f32::MAX).map(|n| corner_uv(&n)).unwrap_or_default()).collect();
        }
    }
    out
}

// ---------------------------------------------------------------- edit ops

/// Edge slide: each selected vertex slides along its connected unselected edge (the one most
/// perpendicular to the selected edge loop), `factor` -1..1.
pub fn edge_slide(m: &mut Mesh, factor: f32) -> usize {
    let sel: HashSet<u32> = m.selected_verts().into_iter().collect();
    let edges = m.edges();
    let sel_edges: Vec<(u32, u32)> = edges.iter().copied().filter(|e| sel.contains(&e.0) && sel.contains(&e.1)).collect();
    let orig = m.verts.clone();
    let mut n = 0;
    for &v in &sel {
        let loop_dir = sel_edges.iter().filter(|e| e.0 == v || e.1 == v).map(|e| (orig[e.1 as usize] - orig[e.0 as usize]).normalize_or_zero()).fold(Vec3::ZERO, |a, d| a + if a.dot(d) < 0.0 { -d } else { d }).normalize_or_zero();
        let cands: Vec<u32> = edges.iter().filter_map(|e| if e.0 == v && !sel.contains(&e.1) { Some(e.1) } else if e.1 == v && !sel.contains(&e.0) { Some(e.0) } else { None }).collect();
        if cands.is_empty() {
            continue;
        }
        // choose by side: factor > 0 picks the neighbour on the "positive" side consistently
        let side = Vec3::new(1.0, 0.37, 0.11).normalize();
        let pick = |want_pos: bool| cands.iter().copied().filter(|&c| ((orig[c as usize] - orig[v as usize]).dot(side) >= 0.0) == want_pos).min_by(|a, b| {
            let da = (orig[*a as usize] - orig[v as usize]).normalize_or_zero().dot(loop_dir).abs();
            let db = (orig[*b as usize] - orig[v as usize]).normalize_or_zero().dot(loop_dir).abs();
            da.partial_cmp(&db).unwrap()
        });
        let target = pick(factor >= 0.0).or_else(|| pick(factor < 0.0));
        if let Some(t) = target {
            m.verts[v as usize] = orig[v as usize].lerp(orig[t as usize], factor.abs().min(1.0));
            n += 1;
        }
    }
    n
}

/// Vertex slide: move the selected vertices toward a neighbour in `direction` by `factor` 0..1.
pub fn vertex_slide(m: &mut Mesh, direction: Vec3, factor: f32) -> usize {
    let sel = m.selected_verts();
    let edges = m.edges();
    let orig = m.verts.clone();
    let mut n = 0;
    for v in sel {
        let best = edges.iter().filter_map(|e| if e.0 == v { Some(e.1) } else if e.1 == v { Some(e.0) } else { None }).max_by(|a, b| {
            let da = (orig[*a as usize] - orig[v as usize]).normalize_or_zero().dot(direction);
            let db = (orig[*b as usize] - orig[v as usize]).normalize_or_zero().dot(direction);
            da.partial_cmp(&db).unwrap()
        });
        if let Some(t) = best {
            m.verts[v as usize] = orig[v as usize].lerp(orig[t as usize], factor.clamp(0.0, 1.0));
            n += 1;
        }
    }
    n
}

/// Dissolve selected vertices (merging their faces into one n-gon each) or selected edges
/// (joining the two faces of each edge). Returns faces removed.
pub fn dissolve(m: &mut Mesh, mode: &str) -> Result<usize, String> {
    let before = m.faces.len();
    match mode {
        "edges" => {
            let sel_edges: Vec<(u32, u32)> = m.selected_edges();
            for e in sel_edges {
                let ef = m.edge_faces();
                let Some(l) = ef.get(&e) else { continue };
                if l.len() != 2 || l[0].0 == l[1].0 {
                    continue;
                }
                let (fa, fb) = (l[0].0, l[1].0);
                if let Some(merged) = merge_faces(&m.faces[fa], &m.faces[fb], e) {
                    let (hi, lo) = (fa.max(fb), fa.min(fb));
                    m.faces.remove(hi);
                    m.faces[lo] = merged;
                }
            }
        }
        "verts" => {
            let sel = m.selected_verts();
            for v in sel {
                let vf: Vec<usize> = m.faces.iter().enumerate().filter(|(_, f)| f.v.contains(&v)).map(|(i, _)| i).collect();
                if vf.len() < 2 {
                    continue;
                }
                // walk the ring of faces around v, collecting the outer boundary
                let mut ring: Vec<u32> = vec![];
                let mut ok = true;
                let mut used = vec![false; vf.len()];
                let mut cur = 0usize;
                for _ in 0..vf.len() {
                    used[cur] = true;
                    let f = &m.faces[vf[cur]];
                    let k = f.v.iter().position(|&x| x == v).unwrap();
                    let n = f.v.len();
                    for j in 1..n {
                        ring.push(f.v[(k + j) % n]);
                    }
                    ring.pop(); // the last one starts the next face
                    let next_start = f.v[(k + n - 1) % n];
                    let nxt = vf.iter().enumerate().position(|(i, &g)| !used[i] && m.faces[g].v.iter().position(|&x| x == v).map(|kk| m.faces[g].v[(kk + 1) % m.faces[g].v.len()] == next_start).unwrap_or(false));
                    match nxt {
                        Some(i) => cur = i,
                        None => {
                            if used.iter().any(|u| !u) {
                                ok = false;
                            }
                            break;
                        }
                    }
                }
                if !ok || ring.len() < 3 {
                    continue;
                }
                let mut vf_sorted = vf.clone();
                vf_sorted.sort_unstable_by(|a, b| b.cmp(a));
                let mat = m.faces[vf[0]].mat;
                let smooth = m.faces[vf[0]].smooth;
                for fi in vf_sorted {
                    m.faces.remove(fi);
                }
                let mut f = Face::new(ring);
                f.mat = mat;
                f.smooth = smooth;
                m.faces.push(f);
            }
            m.remove_unused_verts();
        }
        "faces" => {
            // merge each connected group of selected faces into one n-gon (boundary walk)
            let faces = m.selected_faces();
            let set: HashSet<usize> = faces.iter().copied().collect();
            let mut boundary: HashMap<u32, u32> = HashMap::new();
            let mut count: HashMap<(u32, u32), i32> = HashMap::new();
            for &fi in &faces {
                let f = &m.faces[fi];
                for k in 0..f.v.len() {
                    *count.entry(ek(f.v[k], f.v[(k + 1) % f.v.len()])).or_default() += 1;
                }
            }
            for &fi in &faces {
                let f = &m.faces[fi];
                for k in 0..f.v.len() {
                    let (a, b) = (f.v[k], f.v[(k + 1) % f.v.len()]);
                    if count[&ek(a, b)] == 1 {
                        boundary.insert(a, b);
                    }
                }
            }
            if boundary.is_empty() {
                return Ok(0);
            }
            let mut new_faces = vec![];
            let mut seen: HashSet<u32> = HashSet::new();
            for &start in boundary.keys() {
                if seen.contains(&start) {
                    continue;
                }
                let mut loop_v = vec![start];
                seen.insert(start);
                let mut cur = boundary[&start];
                let mut guard = 0;
                while cur != start && guard < 100_000 {
                    loop_v.push(cur);
                    seen.insert(cur);
                    cur = match boundary.get(&cur) {
                        Some(&n) => n,
                        None => break,
                    };
                    guard += 1;
                }
                if loop_v.len() >= 3 {
                    new_faces.push(Face::new(loop_v));
                }
            }
            let keep: Vec<Face> = m.faces.iter().enumerate().filter(|(i, _)| !set.contains(i)).map(|(_, f)| f.clone()).collect();
            m.faces = keep;
            m.faces.extend(new_faces);
            m.remove_unused_verts();
        }
        _ => return Err(format!("unknown dissolve mode '{mode}' (verts, edges, faces)")),
    }
    m.fix_arrays();
    Ok(before.saturating_sub(m.faces.len()))
}

fn merge_faces(a: &Face, b: &Face, e: (u32, u32)) -> Option<Face> {
    // a contains e as (x,y) in order; b as (y,x)
    let na = a.v.len();
    let ka = (0..na).find(|&k| ek(a.v[k], a.v[(k + 1) % na]) == e)?;
    let (x, y) = (a.v[ka], a.v[(ka + 1) % na]);
    let nb = b.v.len();
    let kb = (0..nb).find(|&k| b.v[k] == y && b.v[(k + 1) % nb] == x)?;
    let mut v = vec![];
    let mut uv = vec![];
    // a from y around to x
    for j in 1..=na {
        let k = (ka + j) % na;
        v.push(a.v[k]);
        uv.push(a.uv.get(k).copied().unwrap_or_default());
        if a.v[k] == x {
            break;
        }
    }
    // b from x (exclusive) around to y (exclusive)
    for j in 2..nb {
        let k = (kb + j) % nb;
        v.push(b.v[k]);
        uv.push(b.uv.get(k).copied().unwrap_or_default());
    }
    let mut f = Face::with_uv(v, uv);
    f.mat = a.mat;
    f.smooth = a.smooth;
    Some(f)
}

/// Grid fill: fill a closed selected edge loop with a quad grid. The loop must have an even
/// number of vertices (2·(a+b)); `span` is the number of edges on the first side.
pub fn grid_fill(m: &mut Mesh, span: Option<usize>) -> Result<usize, String> {
    let chains = crate::ops::edge_chains(&m.selected_edges());
    let (mut lp, closed) = chains.into_iter().max_by_key(|c| c.0.len()).ok_or("select a closed edge loop")?;
    if lp.len() > 1 && lp.first() == lp.last() {
        lp.pop();
    }
    if !closed || lp.len() < 4 || lp.len() % 2 != 0 {
        return Err("grid fill needs one closed edge loop with an even number of vertices".into());
    }
    let n = lp.len();
    let a = span.unwrap_or(n / 4).clamp(1, n / 2 - 1);
    let b = n / 2 - a;
    // sides: bottom lp[0..=a], right lp[a..=a+b], top lp[a+b..=2a+b] (reversed), left lp[2a+b..n]+lp[0] (reversed)
    let at = |i: usize| lp[i % n];
    let bottom: Vec<u32> = (0..=a).map(at).collect();
    let right: Vec<u32> = (a..=a + b).map(at).collect();
    let top: Vec<u32> = (a + b..=2 * a + b).map(at).rev().collect();
    let left: Vec<u32> = (2 * a + b..=n).map(at).rev().collect();
    let vs = m.verts.clone();
    let p = |v: u32| vs[v as usize];
    let mut grid = vec![vec![u32::MAX; a + 1]; b + 1];
    for i in 0..=a {
        grid[0][i] = bottom[i];
        grid[b][i] = top[i];
    }
    for j in 0..=b {
        grid[j][0] = left[j];
        grid[j][a] = right[j];
    }
    // Coons patch for the interior
    for j in 1..b {
        for i in 1..a {
            let (u, v) = (i as f32 / a as f32, j as f32 / b as f32);
            let c = p(left[j]) * (1.0 - u) + p(right[j]) * u + p(bottom[i]) * (1.0 - v) + p(top[i]) * v
                - (p(bottom[0]) * (1.0 - u) * (1.0 - v) + p(bottom[a]) * u * (1.0 - v) + p(top[0]) * (1.0 - u) * v + p(top[a]) * u * v);
            grid[j][i] = m.new_vert(c, None);
        }
    }
    let mut made = 0;
    // orient like the loop's neighbouring faces: faces must use boundary edges opposite to existing ones
    let ef = m.edge_faces();
    let first_dir_used = m.faces.iter().any(|f| {
        let k = f.v.len();
        (0..k).any(|q| f.v[q] == bottom[0] && f.v[(q + 1) % k] == bottom[1])
    });
    let _ = ef;
    for j in 0..b {
        for i in 0..a {
            let q = vec![grid[j][i], grid[j][i + 1], grid[j + 1][i + 1], grid[j + 1][i]];
            let f = if first_dir_used { Face::new(q.into_iter().rev().collect()) } else { Face::new(q) };
            m.faces.push(f);
            made += 1;
        }
    }
    m.fix_arrays();
    Ok(made)
}

/// Rip: disconnect the selected vertices from the faces on one side (the faces whose centre is on
/// the positive side of `direction`), so that region can be pulled apart.
pub fn rip(m: &mut Mesh, direction: Vec3) -> usize {
    let sel = m.selected_verts();
    let mut ripped = 0;
    for v in sel {
        let faces: Vec<usize> = m.faces.iter().enumerate().filter(|(_, f)| f.v.contains(&v)).map(|(i, _)| i).collect();
        if faces.len() < 2 {
            continue;
        }
        let side: Vec<usize> = faces.iter().copied().filter(|&fi| (m.face_center(&m.faces[fi]) - m.verts[v as usize]).dot(direction) > 0.0).collect();
        if side.is_empty() || side.len() == faces.len() {
            continue;
        }
        let nv = m.new_vert(m.verts[v as usize], Some(v));
        for fi in side {
            for x in m.faces[fi].v.iter_mut() {
                if *x == v {
                    *x = nv;
                }
            }
        }
        ripped += 1;
    }
    m.fix_arrays();
    ripped
}

/// Split a mesh into its loose parts (vertex-connected components).
pub fn loose_parts(m: &Mesh) -> Vec<Mesh> {
    let n = m.verts.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut Vec<usize>, x: usize) -> usize {
        let mut r = x;
        while p[r] != r {
            p[r] = p[p[r]];
            r = p[r];
        }
        r
    }
    for f in &m.faces {
        for w in f.v.windows(2) {
            let (a, b) = (find(&mut parent, w[0] as usize), find(&mut parent, w[1] as usize));
            parent[a] = b;
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for (fi, f) in m.faces.iter().enumerate() {
        if let Some(&v) = f.v.first() {
            let r = find(&mut parent, v as usize);
            groups.entry(r).or_default().push(fi);
        }
    }
    let mut keys: Vec<usize> = groups.keys().copied().collect();
    keys.sort();
    keys.into_iter().map(|k| extract_faces(m, &groups[&k])).collect()
}

/// A new mesh with just these faces (vertices renumbered; colors/weights kept).
pub fn extract_faces(m: &Mesh, faces: &[usize]) -> Mesh {
    let mut map: HashMap<u32, u32> = HashMap::new();
    let mut out = Mesh::new();
    out.auto_smooth = m.auto_smooth;
    for &fi in faces {
        let f = &m.faces[fi];
        let mut nf = f.clone();
        for v in nf.v.iter_mut() {
            let o = *v;
            *v = *map.entry(o).or_insert_with(|| {
                out.verts.push(m.verts[o as usize]);
                if !m.colors.is_empty() {
                    out.colors.push(m.colors.get(o as usize).copied().unwrap_or([1.0; 4]));
                }
                if !m.weights.is_empty() {
                    out.weights.push(m.weights.get(o as usize).cloned().unwrap_or_default());
                }
                (out.verts.len() - 1) as u32
            });
        }
        out.faces.push(nf);
    }
    out.fix_arrays();
    out
}

/// Separate: move the selected faces (or each loose part) into new objects. Returns their ids.
pub fn separate(scene: &mut Scene, id: u64, mode: &str) -> Result<Vec<u64>, String> {
    let o = scene.object(id).ok_or("no object")?.clone();
    let m = o.mesh().ok_or("not a mesh")?.clone();
    let parts: Vec<Mesh> = match mode {
        "selected" | "selection" => {
            let sel = m.selected_faces();
            if sel.is_empty() || sel.len() == m.faces.len() {
                return Err("select some (not all) faces to separate".into());
            }
            let rest: Vec<usize> = (0..m.faces.len()).filter(|f| !sel.contains(f)).collect();
            let a = extract_faces(&m, &rest);
            let b = extract_faces(&m, &sel);
            scene.object_mut(id).unwrap().data = ObjectData::Mesh(a);
            vec![b]
        }
        "loose" | "loose_parts" => {
            let mut parts = loose_parts(&m);
            if parts.len() < 2 {
                return Err("the mesh has only one loose part".into());
            }
            let first = parts.remove(0);
            scene.object_mut(id).unwrap().data = ObjectData::Mesh(first);
            parts
        }
        "material" => {
            let mut mats: Vec<u16> = m.faces.iter().map(|f| f.mat).collect();
            mats.sort();
            mats.dedup();
            if mats.len() < 2 {
                return Err("the mesh uses only one material".into());
            }
            let mut parts: Vec<Mesh> = mats.iter().map(|&k| extract_faces(&m, &(0..m.faces.len()).filter(|&f| m.faces[f].mat == k).collect::<Vec<_>>())).collect();
            let first = parts.remove(0);
            scene.object_mut(id).unwrap().data = ObjectData::Mesh(first);
            parts
        }
        _ => return Err(format!("unknown separate mode '{mode}' (selected, loose, material)")),
    };
    let mut ids = vec![];
    for (k, p) in parts.into_iter().enumerate() {
        let nid = scene.add_object(&format!("{}.{:03}", o.name, k + 1), ObjectData::Mesh(p));
        let no = scene.object_mut(nid).unwrap();
        no.xf = o.xf;
        no.parent = o.parent;
        no.materials = o.materials.clone();
        no.collection = o.collection;
        ids.push(nid);
    }
    Ok(ids)
}

// ---------------------------------------------------------------- UV: UDIM + rotation-aware packing

/// UDIM tile number of a uv (1001 + u + 10·v).
pub fn udim_tile(uv: Vec2) -> u32 {
    let u = uv.x.floor().clamp(0.0, 9.0) as u32;
    let v = uv.y.floor().max(0.0) as u32;
    1001 + u + 10 * v
}

/// Tiles used by a mesh's UVs (by face centre).
pub fn udim_tiles_used(m: &Mesh) -> Vec<u32> {
    let mut t: Vec<u32> = m.faces.iter().filter(|f| !f.uv.is_empty()).map(|f| udim_tile(f.uv.iter().copied().sum::<Vec2>() / f.uv.len() as f32)).collect();
    t.sort();
    t.dedup();
    t
}

fn hull_2d(mut p: Vec<Vec2>) -> Vec<Vec2> {
    p.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap().then(a.y.partial_cmp(&b.y).unwrap()));
    p.dedup_by(|a, b| a.distance(*b) < 1e-9);
    if p.len() < 3 {
        return p;
    }
    let cross = |o: Vec2, a: Vec2, b: Vec2| (a - o).perp_dot(b - o);
    let mut lower: Vec<Vec2> = vec![];
    for &q in &p {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], q) <= 0.0 {
            lower.pop();
        }
        lower.push(q);
    }
    let mut upper: Vec<Vec2> = vec![];
    for &q in p.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], q) <= 0.0 {
            upper.pop();
        }
        upper.push(q);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Pack UV islands: each island is first rotated to its minimum-area bounding box (rotating
/// calipers over its convex hull), then shelf-packed. With `tiles` > 1 the islands are spread
/// over that many UDIM tiles in a row (1001, 1002, …). Returns the packing efficiency (0..1).
pub fn pack_islands_rotated(m: &mut Mesh, margin: f32, rotate: bool, tiles: u32) -> f32 {
    let islands = crate::uv_edit::islands(m);
    if islands.is_empty() {
        return 0.0;
    }
    struct Isl {
        faces: Vec<usize>,
        size: Vec2,
    }
    let mut isl: Vec<Isl> = vec![];
    let mut area_sum = 0.0;
    for faces in islands {
        let pts: Vec<Vec2> = faces.iter().flat_map(|&f| m.faces[f].uv.iter().copied()).collect();
        let hull = hull_2d(pts.clone());
        let mut best = (f32::MAX, 0.0f32);
        if rotate && hull.len() >= 3 {
            for k in 0..hull.len() {
                let e = hull[(k + 1) % hull.len()] - hull[k];
                let ang = -e.y.atan2(e.x);
                let (s, c) = ang.sin_cos();
                let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
                for p in &hull {
                    let r = Vec2::new(p.x * c - p.y * s, p.x * s + p.y * c);
                    lo = lo.min(r);
                    hi = hi.max(r);
                }
                let a = (hi - lo).x * (hi - lo).y;
                if a < best.0 - 1e-9 {
                    best = (a, ang);
                }
            }
        }
        let ang = if rotate { best.1 } else { 0.0 };
        let (s, c) = ang.sin_cos();
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for &f in &faces {
            for u in m.faces[f].uv.iter_mut() {
                *u = Vec2::new(u.x * c - u.y * s, u.x * s + u.y * c);
                lo = lo.min(*u);
                hi = hi.max(*u);
            }
        }
        let mut size = (hi - lo).max(Vec2::splat(1e-6));
        // stand tall islands on their long side
        if rotate && size.y > size.x * 1.0001 {
            for &f in &faces {
                for u in m.faces[f].uv.iter_mut() {
                    *u = Vec2::new(-u.y, u.x);
                }
            }
            size = Vec2::new(size.y, size.x);
        }
        // move to origin
        let (mut lo2, mut _hi2) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for &f in &faces {
            for u in &m.faces[f].uv {
                lo2 = lo2.min(*u);
                _hi2 = _hi2.max(*u);
            }
        }
        for &f in &faces {
            for u in m.faces[f].uv.iter_mut() {
                *u -= lo2;
            }
        }
        // island's own uv area (for efficiency)
        for &f in &faces {
            let uv = &m.faces[f].uv;
            for k in 1..uv.len().saturating_sub(1) {
                area_sum += ((uv[k] - uv[0]).perp_dot(uv[k + 1] - uv[0]) * 0.5).abs();
            }
        }
        isl.push(Isl { faces, size });
    }
    isl.sort_by(|a, b| b.size.y.partial_cmp(&a.size.y).unwrap());
    let total: f32 = isl.iter().map(|i| i.size.x * i.size.y).sum();
    let tiles = tiles.clamp(1, 10);
    let gap = margin.max(0.0) * total.sqrt();
    let width = (total.sqrt() * 1.1 * (tiles as f32).sqrt()).max(isl.iter().map(|i| i.size.x).fold(0.0, f32::max));
    let (mut x, mut y, mut row) = (0.0f32, 0.0f32, 0.0f32);
    let mut place = vec![];
    for i in &isl {
        if x + i.size.x > width && x > 0.0 {
            x = 0.0;
            y += row + gap;
            row = 0.0;
        }
        place.push(Vec2::new(x, y));
        x += i.size.x + gap;
        row = row.max(i.size.y);
    }
    let height = y + row;
    // scale so the layout fits `tiles` unit squares side by side
    let per_tile_h = (height / 1.0).max(width / tiles as f32);
    let scale = 1.0 / per_tile_h.max(1e-6);
    for (i, off) in isl.iter().zip(place) {
        let mut o = off * scale;
        if tiles > 1 {
            // wrap horizontally into tiles
            let t = (o.x.floor()).clamp(0.0, (tiles - 1) as f32);
            o.x = t + (o.x - t).min(0.999);
        }
        for &f in &i.faces {
            for u in m.faces[f].uv.iter_mut() {
                *u = *u * scale + o;
            }
        }
    }
    m.udim_tiles = if tiles > 1 { tiles } else { 0 };
    (area_sum * scale * scale / tiles as f32).min(1.0)
}
