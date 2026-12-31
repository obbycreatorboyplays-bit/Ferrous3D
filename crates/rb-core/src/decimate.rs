//! Quadric edge-collapse decimation (Garland & Heckbert) and LOD generation.
use crate::mesh::{ek, Face, Mesh};
use glam::{DMat3, DVec3, Vec2, Vec3};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

#[derive(Clone, Copy, Default)]
struct Q([f64; 10]);
impl Q {
    fn plane(n: DVec3, d: f64, w: f64) -> Q {
        let (a, b, c) = (n.x, n.y, n.z);
        Q([a * a * w, a * b * w, a * c * w, a * d * w, b * b * w, b * c * w, b * d * w, c * c * w, c * d * w, d * d * w])
    }
    fn add(&mut self, o: &Q) {
        for i in 0..10 {
            self.0[i] += o.0[i];
        }
    }
    fn err(&self, p: DVec3) -> f64 {
        let q = &self.0;
        let (x, y, z) = (p.x, p.y, p.z);
        q[0] * x * x + 2.0 * q[1] * x * y + 2.0 * q[2] * x * z + 2.0 * q[3] * x + q[4] * y * y + 2.0 * q[5] * y * z + 2.0 * q[6] * y + q[7] * z * z + 2.0 * q[8] * z + q[9]
    }
    fn optimal(&self) -> Option<DVec3> {
        let q = &self.0;
        let m = DMat3::from_cols(DVec3::new(q[0], q[1], q[2]), DVec3::new(q[1], q[4], q[5]), DVec3::new(q[2], q[5], q[7]));
        if m.determinant().abs() < 1e-12 {
            return None;
        }
        Some(m.inverse() * DVec3::new(-q[3], -q[6], -q[8]))
    }
}

#[derive(PartialEq)]
struct Cand {
    cost: f64,
    a: u32,
    b: u32,
    va: u32,
    vb: u32,
    pos: DVec3,
}
impl Eq for Cand {}
impl PartialOrd for Cand {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Cand {
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost.partial_cmp(&self.cost).unwrap_or(Ordering::Equal)
    }
}

/// Decimate to `ratio` (0..1] of the triangle count, or to `target_tris` if given.
pub fn decimate(m: &Mesh, ratio: f32, target_tris: Option<usize>) -> Mesh {
    // triangulate
    let mut tris: Vec<[u32; 3]> = Vec::new();
    let mut tuv: Vec<[Vec2; 3]> = Vec::new();
    let mut tmat: Vec<(u16, bool)> = Vec::new();
    for f in &m.faces {
        let pts: Vec<Vec3> = f.v.iter().map(|&i| m.verts[i as usize]).collect();
        for t in crate::mesh::triangulate(&pts) {
            tris.push([f.v[t[0]], f.v[t[1]], f.v[t[2]]]);
            tuv.push([f.uv[t[0]], f.uv[t[1]], f.uv[t[2]]]);
            tmat.push((f.mat, f.smooth));
        }
    }
    let total = tris.len();
    let target = target_tris.unwrap_or(((total as f32) * ratio.clamp(0.0, 1.0)) as usize).max(4);
    if target >= total {
        let mut out = m.clone();
        crate::ops::triangulate_faces(&mut out);
        return out;
    }
    let mut pos: Vec<DVec3> = m.verts.iter().map(|v| v.as_dvec3()).collect();
    let nv = pos.len();
    let mut quad = vec![Q::default(); nv];
    let mut vtris: Vec<HashSet<u32>> = vec![HashSet::new(); nv];
    for (ti, t) in tris.iter().enumerate() {
        let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        let n = (b - a).cross(c - a);
        let area = n.length();
        if area < 1e-14 {
            for &v in t {
                vtris[v as usize].insert(ti as u32);
            }
            continue;
        }
        let n = n / area;
        let q = Q::plane(n, -n.dot(a), area);
        for &v in t {
            quad[v as usize].add(&q);
            vtris[v as usize].insert(ti as u32);
        }
    }
    // boundary edges: add perpendicular constraint planes
    let mut ecount: HashMap<(u32, u32), (u32, usize)> = HashMap::new();
    for (ti, t) in tris.iter().enumerate() {
        for i in 0..3 {
            let e = ek(t[i], t[(i + 1) % 3]);
            let ent = ecount.entry(e).or_insert((0, ti));
            ent.0 += 1;
        }
    }
    for (e, (c, ti)) in &ecount {
        if *c == 1 {
            let t = tris[*ti];
            let (a, b, cc) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
            let fnrm = (b - a).cross(cc - a).normalize_or_zero();
            let (p0, p1) = (pos[e.0 as usize], pos[e.1 as usize]);
            let en = (p1 - p0).cross(fnrm).normalize_or_zero();
            let q = Q::plane(en, -en.dot(p0), 1000.0 * (p1 - p0).length_squared().max(1e-9));
            quad[e.0 as usize].add(&q);
            quad[e.1 as usize].add(&q);
        }
    }
    let mut version = vec![0u32; nv];
    let mut alive_t = vec![true; tris.len()];
    let mut alive_v = vec![true; nv];
    let mut heap = BinaryHeap::new();
    let make = |a: u32, b: u32, pos: &Vec<DVec3>, quad: &Vec<Q>, version: &Vec<u32>| -> Cand {
        let mut q = quad[a as usize];
        q.add(&quad[b as usize]);
        let (pa, pb) = (pos[a as usize], pos[b as usize]);
        let mid = (pa + pb) * 0.5;
        let mut best = (q.err(mid), mid);
        for p in [pa, pb] {
            let e = q.err(p);
            if e < best.0 {
                best = (e, p);
            }
        }
        if let Some(o) = q.optimal() {
            // keep optimum near the edge to avoid spikes
            if o.distance(mid) < (pa - pb).length() * 2.0 + 1e-9 {
                let e = q.err(o);
                if e < best.0 {
                    best = (e, o);
                }
            }
        }
        Cand { cost: best.0.max(0.0), a, b, va: version[a as usize], vb: version[b as usize], pos: best.1 }
    };
    for e in ecount.keys() {
        heap.push(make(e.0, e.1, &pos, &quad, &version));
    }
    let mut alive_count = total;
    while alive_count > target {
        let Some(c) = heap.pop() else { break };
        let (a, b) = (c.a as usize, c.b as usize);
        if !alive_v[a] || !alive_v[b] || version[a] != c.va || version[b] != c.vb {
            continue;
        }
        // flip check
        let mut bad = false;
        for &v in [a, b].iter() {
            for &ti in &vtris[v] {
                let t = tris[ti as usize];
                if !alive_t[ti as usize] || (t.contains(&(a as u32)) && t.contains(&(b as u32))) {
                    continue;
                }
                let p: Vec<DVec3> = t.iter().map(|&x| pos[x as usize]).collect();
                let n0 = (p[1] - p[0]).cross(p[2] - p[0]);
                let q: Vec<DVec3> = t.iter().map(|&x| if x as usize == a || x as usize == b { c.pos } else { pos[x as usize] }).collect();
                let n1 = (q[1] - q[0]).cross(q[2] - q[0]);
                if n0.dot(n1) <= 1e-12 * n0.length() * n1.length() || n1.length() < 1e-14 {
                    bad = true;
                    break;
                }
            }
            if bad {
                break;
            }
        }
        if bad {
            continue;
        }
        // collapse b -> a
        pos[a] = c.pos;
        let qb = quad[b];
        quad[a].add(&qb);
        alive_v[b] = false;
        let btris: Vec<u32> = vtris[b].iter().copied().collect();
        for ti in btris {
            let t = &mut tris[ti as usize];
            if !alive_t[ti as usize] {
                continue;
            }
            if t.contains(&(a as u32)) {
                alive_t[ti as usize] = false;
                alive_count -= 1;
                for &x in t.iter() {
                    vtris[x as usize].remove(&ti);
                }
            } else {
                for x in t.iter_mut() {
                    if *x as usize == b {
                        *x = a as u32;
                    }
                }
                vtris[a].insert(ti);
            }
        }
        vtris[b].clear();
        version[a] += 1;
        let mut nb: HashSet<u32> = HashSet::new();
        for &ti in &vtris[a] {
            for &x in &tris[ti as usize] {
                if x as usize != a {
                    nb.insert(x);
                }
            }
        }
        for x in nb {
            version[x as usize] += 1;
        }
        let nbs: HashSet<u32> = vtris[a].iter().flat_map(|&ti| tris[ti as usize]).filter(|&x| x as usize != a).collect();
        for x in nbs {
            heap.push(make(a as u32, x, &pos, &quad, &version));
            // refresh neighbours' other edges lazily: they get re-pushed when touched
            let others: HashSet<u32> = vtris[x as usize].iter().flat_map(|&ti| tris[ti as usize]).filter(|&y| y != x && y as usize != a).collect();
            for y in others {
                heap.push(make(x, y, &pos, &quad, &version));
            }
        }
    }
    let mut out = Mesh::new();
    out.auto_smooth = m.auto_smooth;
    out.verts = pos.iter().map(|p| p.as_vec3()).collect();
    out.weights = m.weights.clone();
    out.colors = m.colors.clone();
    for (ti, t) in tris.iter().enumerate() {
        if alive_t[ti] && t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
            out.faces.push(Face { v: t.to_vec(), uv: tuv[ti].to_vec(), mat: tmat[ti].0, smooth: tmat[ti].1 });
        }
    }
    out.fix_arrays();
    out.remove_unused_verts();
    out
}

/// Generate LOD meshes at the given ratios.
pub fn lods(m: &Mesh, ratios: &[f32]) -> Vec<Mesh> {
    ratios.iter().map(|&r| decimate(m, r, None)).collect()
}
