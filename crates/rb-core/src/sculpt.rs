//! Sculpt brushes (draw, smooth, grab, inflate, crease, flatten), dyntopo-lite, vertex & texture paint, ray picking.
use crate::mesh::{ek, Face, Mesh};
use crate::modifiers::vertex_normals;
use crate::ops::Falloff;
use crate::scene::ImageTex;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Brush {
    Draw,
    Smooth,
    Grab,
    Inflate,
    Crease,
    Flatten,
}

#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub face: usize,
    pub t: f32,
    pub point: Vec3,
    /// Corner indices within the face (triangle) and barycentric weights.
    pub corners: [usize; 3],
    pub bary: Vec3,
}

pub fn ray_tri(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<(f32, f32, f32)> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 1e-6).then_some((t, u, v))
}

/// Closest ray hit in mesh space.
pub fn raycast(m: &Mesh, o: Vec3, d: Vec3) -> Option<RayHit> {
    let mut best: Option<RayHit> = None;
    for (fi, f) in m.faces.iter().enumerate() {
        let pts: Vec<Vec3> = f.v.iter().map(|&i| m.verts[i as usize]).collect();
        for t in crate::mesh::triangulate(&pts) {
            if let Some((tt, u, v)) = ray_tri(o, d, pts[t[0]], pts[t[1]], pts[t[2]]) {
                if best.map(|b| tt < b.t).unwrap_or(true) {
                    best = Some(RayHit { face: fi, t: tt, point: o + d * tt, corners: t, bary: Vec3::new(1.0 - u - v, u, v) });
                }
            }
        }
    }
    best
}

pub struct Stroke {
    pub brush: Brush,
    pub center: Vec3,
    pub radius: f32,
    pub strength: f32,
    /// For grab: movement since last dab (mesh space).
    pub delta: Vec3,
    /// Invert (Ctrl) direction.
    pub invert: bool,
    /// View direction (mesh space), used for draw fallback normal.
    pub view_dir: Vec3,
}

/// Apply one dab. Returns number of affected verts.
pub fn sculpt_dab(m: &mut Mesh, s: &Stroke) -> usize {
    let normals = vertex_normals(m);
    let r = s.radius.max(1e-5);
    let affected: Vec<(usize, f32)> = (0..m.verts.len())
        .filter_map(|i| {
            let d = m.verts[i].distance(s.center);
            (d < r).then(|| (i, Falloff::Smooth.eval(d / r)))
        })
        .collect();
    if affected.is_empty() {
        return 0;
    }
    let sign = if s.invert { -1.0 } else { 1.0 };
    let area_n = affected.iter().map(|&(i, w)| normals[i] * w).sum::<Vec3>().normalize_or(-s.view_dir);
    let area_c = affected.iter().map(|&(i, w)| m.verts[i] * w).sum::<Vec3>() / affected.iter().map(|x| x.1).sum::<f32>().max(1e-6);
    let neighbours = if matches!(s.brush, Brush::Smooth) { Some(adjacency(m)) } else { None };
    let orig = m.verts.clone();
    for &(i, w) in &affected {
        let p = orig[i];
        let amt = s.strength * w;
        m.verts[i] = match s.brush {
            Brush::Draw => p + area_n * amt * r * 0.1 * sign,
            Brush::Inflate => p + normals[i] * amt * r * 0.1 * sign,
            Brush::Grab => p + s.delta * w,
            Brush::Smooth => {
                let nb = &neighbours.as_ref().unwrap()[i];
                if nb.is_empty() {
                    p
                } else {
                    let avg = nb.iter().map(|&j| orig[j as usize]).sum::<Vec3>() / nb.len() as f32;
                    p.lerp(avg, amt.min(1.0))
                }
            }
            Brush::Flatten => {
                let dist = (p - area_c).dot(area_n);
                p - area_n * dist * amt.min(1.0)
            }
            Brush::Crease => {
                // pinch toward the center and push in along the normal
                let pinch = (s.center - p) * amt * 0.3;
                p + pinch - area_n * amt * r * 0.08 * sign
            }
        };
    }
    affected.len()
}

fn adjacency(m: &Mesh) -> Vec<Vec<u32>> {
    let mut adj = vec![Vec::new(); m.verts.len()];
    for (a, b) in m.edges() {
        adj[a as usize].push(b);
        adj[b as usize].push(a);
    }
    adj
}

/// Dyntopo-lite: split edges longer than `detail` inside the brush, keeping triangles.
pub fn dyntopo(m: &mut Mesh, center: Vec3, radius: f32, detail: f32, max_splits: usize) -> usize {
    // triangulate faces touching the brush
    let mut touched: Vec<usize> = Vec::new();
    for (fi, f) in m.faces.iter().enumerate() {
        if f.v.iter().any(|&v| m.verts[v as usize].distance(center) < radius) {
            touched.push(fi);
        }
    }
    if touched.is_empty() {
        return 0;
    }
    let tset: HashSet<usize> = touched.iter().copied().collect();
    let mut faces = Vec::new();
    for (fi, f) in m.faces.iter().enumerate() {
        if tset.contains(&fi) && f.v.len() > 3 {
            let pts: Vec<Vec3> = f.v.iter().map(|&v| m.verts[v as usize]).collect();
            for t in crate::mesh::triangulate(&pts) {
                faces.push(Face { v: t.iter().map(|&k| f.v[k]).collect(), uv: t.iter().map(|&k| f.uv[k]).collect(), mat: f.mat, smooth: f.smooth });
            }
        } else {
            faces.push(f.clone());
        }
    }
    m.faces = faces;
    let mut splits = 0;
    for _ in 0..4 {
        let mut long: Vec<(f32, (u32, u32))> = m
            .edges()
            .into_iter()
            .filter_map(|(a, b)| {
                let (pa, pb) = (m.verts[a as usize], m.verts[b as usize]);
                let mid = (pa + pb) * 0.5;
                let l = pa.distance(pb);
                (l > detail && mid.distance(center) < radius).then_some((l, (a, b)))
            })
            .collect();
        if long.is_empty() || splits >= max_splits {
            break;
        }
        long.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        let mut done: HashSet<u32> = HashSet::new();
        for (_, (a, b)) in long {
            if splits >= max_splits || done.contains(&a) || done.contains(&b) {
                continue;
            }
            let ef = m.edge_faces();
            let Some(list) = ef.get(&ek(a, b)) else { continue };
            if list.iter().any(|(fi, _)| m.faces[*fi].v.len() != 3) {
                continue;
            }
            let mid = m.lerp_vert(a, b, 0.5);
            let mut newf = Vec::new();
            for &(fi, k) in list {
                let f = m.faces[fi].clone();
                let (x, y, z) = (f.v[k], f.v[(k + 1) % 3], f.v[(k + 2) % 3]);
                let (ux, uy, uz) = (f.uv[k], f.uv[(k + 1) % 3], f.uv[(k + 2) % 3]);
                let um = ux.lerp(uy, 0.5);
                m.faces[fi] = Face { v: vec![x, mid, z], uv: vec![ux, um, uz], mat: f.mat, smooth: f.smooth };
                newf.push(Face { v: vec![mid, y, z], uv: vec![um, uy, uz], mat: f.mat, smooth: f.smooth });
            }
            m.faces.extend(newf);
            done.insert(a);
            done.insert(b);
            splits += 1;
        }
    }
    splits
}

/// Vertex paint: blend `color` into vertex colors around `center`.
pub fn vertex_paint(m: &mut Mesh, center: Vec3, radius: f32, color: [f32; 4], strength: f32) -> usize {
    if m.colors.len() != m.verts.len() {
        m.colors = vec![[1.0; 4]; m.verts.len()];
    }
    let mut n = 0;
    for i in 0..m.verts.len() {
        let d = m.verts[i].distance(center);
        if d < radius {
            let w = Falloff::Smooth.eval(d / radius) * strength;
            for k in 0..4 {
                m.colors[i][k] += (color[k] - m.colors[i][k]) * w.min(1.0);
            }
            n += 1;
        }
    }
    n
}

/// Texture paint: paint a soft dot into `img` at the UV under `hit`. `radius_px` in pixels.
pub fn texture_paint(m: &Mesh, hit: &RayHit, img: &mut ImageTex, radius_px: f32, color: [f32; 4], strength: f32) -> Vec2 {
    let f = &m.faces[hit.face];
    let uv = f.uv[hit.corners[0]] * hit.bary.x + f.uv[hit.corners[1]] * hit.bary.y + f.uv[hit.corners[2]] * hit.bary.z;
    let (w, h) = (img.width as i32, img.height as i32);
    let cx = uv.x.rem_euclid(1.0) * w as f32;
    let cy = (1.0 - uv.y.rem_euclid(1.0)) * h as f32;
    let r = radius_px.max(1.0);
    let px = std::sync::Arc::make_mut(&mut img.rgba);
    for y in (cy - r) as i32..=(cy + r) as i32 {
        for x in (cx - r) as i32..=(cx + r) as i32 {
            if x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d > r {
                continue;
            }
            let a = Falloff::Smooth.eval(d / r) * strength;
            let i = ((y * w + x) * 4) as usize;
            for k in 0..4 {
                let cur = px[i + k] as f32 / 255.0;
                px[i + k] = ((cur + (color[k] - cur) * a.min(1.0)) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    uv
}

/// Mask helper used by tests: count verts moved between two meshes.
pub fn moved_count(a: &Mesh, b: &Mesh) -> usize {
    a.verts.iter().zip(&b.verts).filter(|(x, y)| x.distance(**y) > 1e-4).count()
}

pub fn _unused(_: HashMap<u32, u32>) {}
