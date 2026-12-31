//! 0.5.0 geometry kernels shared by remesh, sculpt, volumes, fluids and geometry nodes:
//! a triangle BVH (closest point, ray cast, all-hits for inside tests), dense scalar grids and
//! Surface Nets iso-surfacing (a dual cousin of marching cubes that makes quads, parallel with rayon).
use crate::mesh::{Face, Mesh};
use glam::{Vec2, Vec3};
use rayon::prelude::*;

#[derive(Clone, Copy, Debug)]
struct Node {
    lo: Vec3,
    hi: Vec3,
    /// inner: index of the left child (right = left + 1); leaf: first index into `order`
    start: u32,
    /// leaf: number of triangles; inner: 0
    count: u32,
}

/// Bounding volume hierarchy over triangles (median split on the longest axis).
#[derive(Clone, Debug, Default)]
pub struct TriBvh {
    pub tris: Vec<[Vec3; 3]>,
    /// For each triangle: (face index in the source mesh) when built from a mesh.
    pub face_of: Vec<u32>,
    /// Source vertex indices of each triangle (when built from a mesh).
    pub vids: Vec<[u32; 3]>,
    nodes: Vec<Node>,
    order: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
pub struct Nearest {
    pub point: Vec3,
    pub dist: f32,
    pub tri: usize,
    /// Barycentric weights of `point` on the triangle.
    pub bary: Vec3,
    pub normal: Vec3,
}

#[derive(Clone, Copy, Debug)]
pub struct RayHit5 {
    pub t: f32,
    pub tri: usize,
    pub bary: Vec3,
    pub normal: Vec3,
}

pub fn closest_on_tri_bary(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, Vec3) {
    // Ericson, Real-Time Collision Detection 5.1.5
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, Vec3::new(1.0, 0.0, 0.0));
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, Vec3::new(0.0, 1.0, 0.0));
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, Vec3::new(1.0 - v, v, 0.0));
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, Vec3::new(0.0, 0.0, 1.0));
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, Vec3::new(1.0 - w, 0.0, w));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, Vec3::new(0.0, 1.0 - w, w));
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    (a + ab * v + ac * w, Vec3::new(1.0 - v - w, v, w))
}

fn ray_tri(o: Vec3, d: Vec3, t: &[Vec3; 3]) -> Option<(f32, f32, f32)> {
    let e1 = t[1] - t[0];
    let e2 = t[2] - t[0];
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-14 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - t[0];
    let u = s.dot(p) * inv;
    // small tolerance so rays through shared vertices/edges (e.g. a UV sphere's pole) still hit
    const EPS: f32 = 1e-5;
    if !(-EPS..=1.0 + EPS).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < -EPS || u + v > 1.0 + EPS {
        return None;
    }
    Some((e2.dot(q) * inv, u, v))
}

fn ray_box(o: Vec3, inv: Vec3, lo: Vec3, hi: Vec3, tmax: f32) -> Option<f32> {
    // per-axis slabs; an axis the ray runs parallel to (inv = ±inf) only checks that the origin is
    // inside that slab (0 * inf would be NaN and reject boxes whose face lies on the ray, e.g. a
    // ray straight down the Z axis onto a sphere's pole)
    let mut tn = 0.0f32;
    let mut tf = tmax;
    for k in 0..3 {
        if !inv[k].is_finite() {
            if o[k] < lo[k] || o[k] > hi[k] {
                return None;
            }
            continue;
        }
        let a = (lo[k] - o[k]) * inv[k];
        let b = (hi[k] - o[k]) * inv[k];
        tn = tn.max(a.min(b));
        tf = tf.min(a.max(b));
    }
    (tn <= tf).then_some(tn)
}

fn box_dist2(p: Vec3, lo: Vec3, hi: Vec3) -> f32 {
    let d = (lo - p).max(p - hi).max(Vec3::ZERO);
    d.length_squared()
}

impl TriBvh {
    pub fn from_mesh(m: &Mesh) -> TriBvh {
        let mut tris = Vec::new();
        let mut face_of = Vec::new();
        let mut vids = Vec::new();
        for (fi, f) in m.faces.iter().enumerate() {
            if f.v.len() < 3 || f.v.iter().any(|&v| v as usize >= m.verts.len()) {
                continue;
            }
            let pts: Vec<Vec3> = f.v.iter().map(|&i| m.verts[i as usize]).collect();
            let tl = if f.v.len() == 3 { vec![[0, 1, 2]] } else if f.v.len() == 4 { vec![[0, 1, 2], [0, 2, 3]] } else { crate::mesh::triangulate(&pts) };
            for t in tl {
                tris.push([pts[t[0]], pts[t[1]], pts[t[2]]]);
                face_of.push(fi as u32);
                vids.push([f.v[t[0]], f.v[t[1]], f.v[t[2]]]);
            }
        }
        let mut b = TriBvh { tris, face_of, vids, nodes: vec![], order: vec![] };
        b.build();
        b
    }

    pub fn from_tris(tris: Vec<[Vec3; 3]>) -> TriBvh {
        let n = tris.len();
        let mut b = TriBvh { tris, face_of: (0..n as u32).collect(), vids: vec![], nodes: vec![], order: vec![] };
        b.build();
        b
    }

    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    fn build(&mut self) {
        let n = self.tris.len();
        self.order = (0..n as u32).collect();
        self.nodes.clear();
        if n == 0 {
            return;
        }
        let cent: Vec<Vec3> = self.tris.iter().map(|t| (t[0] + t[1] + t[2]) / 3.0).collect();
        self.nodes.push(Node { lo: Vec3::ZERO, hi: Vec3::ZERO, start: 0, count: n as u32 });
        let mut stack = vec![(0usize, 0usize, n)];
        while let Some((ni, s, e)) = stack.pop() {
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            let (mut clo, mut chi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for &k in &self.order[s..e] {
                let t = &self.tris[k as usize];
                for p in t {
                    lo = lo.min(*p);
                    hi = hi.max(*p);
                }
                clo = clo.min(cent[k as usize]);
                chi = chi.max(cent[k as usize]);
            }
            self.nodes[ni].lo = lo;
            self.nodes[ni].hi = hi;
            if e - s <= 4 {
                self.nodes[ni].start = s as u32;
                self.nodes[ni].count = (e - s) as u32;
                continue;
            }
            let ext = chi - clo;
            let axis = if ext.x >= ext.y && ext.x >= ext.z { 0 } else if ext.y >= ext.z { 1 } else { 2 };
            let mid = (s + e) / 2;
            self.order[s..e].select_nth_unstable_by(mid - s, |a, b| cent[*a as usize][axis].partial_cmp(&cent[*b as usize][axis]).unwrap_or(std::cmp::Ordering::Equal));
            let l = self.nodes.len();
            self.nodes.push(Node { lo, hi, start: 0, count: 0 });
            self.nodes.push(Node { lo, hi, start: 0, count: 0 });
            self.nodes[ni].start = l as u32;
            self.nodes[ni].count = 0;
            stack.push((l, s, mid));
            stack.push((l + 1, mid, e));
        }
    }

    /// Closest point on the surface within `max_dist` (f32::MAX for unbounded).
    pub fn nearest(&self, p: Vec3, max_dist: f32) -> Option<Nearest> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best_d2 = if max_dist.is_finite() && max_dist < f32::MAX { max_dist * max_dist } else { f32::MAX };
        let mut best: Option<(Vec3, usize, Vec3)> = None;
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let nd = &self.nodes[ni];
            if box_dist2(p, nd.lo, nd.hi) > best_d2 {
                continue;
            }
            if nd.count > 0 {
                for &k in &self.order[nd.start as usize..(nd.start + nd.count) as usize] {
                    let t = &self.tris[k as usize];
                    let (q, bc) = closest_on_tri_bary(p, t[0], t[1], t[2]);
                    let d2 = q.distance_squared(p);
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best = Some((q, k as usize, bc));
                    }
                }
            } else {
                let (a, b) = (nd.start as usize, nd.start as usize + 1);
                let (da, db) = (box_dist2(p, self.nodes[a].lo, self.nodes[a].hi), box_dist2(p, self.nodes[b].lo, self.nodes[b].hi));
                if da < db {
                    stack.push(b);
                    stack.push(a);
                } else {
                    stack.push(a);
                    stack.push(b);
                }
            }
        }
        best.map(|(q, k, bc)| {
            let t = &self.tris[k];
            Nearest { point: q, dist: best_d2.sqrt(), tri: k, bary: bc, normal: (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(Vec3::Z) }
        })
    }

    /// Closest hit along a ray (t in (eps, tmax]).
    pub fn raycast(&self, o: Vec3, d: Vec3, tmax: f32) -> Option<RayHit5> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = Vec3::ONE / d;
        let mut best_t = tmax;
        let mut best = None;
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let nd = &self.nodes[ni];
            if ray_box(o, inv, nd.lo, nd.hi, best_t).is_none() {
                continue;
            }
            if nd.count > 0 {
                for &k in &self.order[nd.start as usize..(nd.start + nd.count) as usize] {
                    if let Some((t, u, v)) = ray_tri(o, d, &self.tris[k as usize]) {
                        if t > 1e-6 && t < best_t {
                            best_t = t;
                            best = Some((k as usize, u, v));
                        }
                    }
                }
            } else {
                stack.push(nd.start as usize);
                stack.push(nd.start as usize + 1);
            }
        }
        best.map(|(k, u, v)| {
            let t = &self.tris[k];
            RayHit5 { t: best_t, tri: k, bary: Vec3::new(1.0 - u - v, u, v), normal: (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(Vec3::Z) }
        })
    }

    /// Every hit distance along a line (both directions not included: t > 0), sorted.
    pub fn all_hits(&self, o: Vec3, d: Vec3) -> Vec<f32> {
        let mut out = Vec::new();
        if self.nodes.is_empty() {
            return out;
        }
        let inv = Vec3::ONE / d;
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let nd = &self.nodes[ni];
            if ray_box(o, inv, nd.lo, nd.hi, f32::MAX).is_none() {
                continue;
            }
            if nd.count > 0 {
                for &k in &self.order[nd.start as usize..(nd.start + nd.count) as usize] {
                    if let Some((t, _, _)) = ray_tri(o, d, &self.tris[k as usize]) {
                        if t > 0.0 {
                            out.push(t);
                        }
                    }
                }
            } else {
                stack.push(nd.start as usize);
                stack.push(nd.start as usize + 1);
            }
        }
        out.sort_by(|a, b| a.partial_cmp(b).unwrap());
        out
    }

    /// Inside test by majority vote of three ray parities (robust to grazing hits and small holes).
    pub fn inside(&self, p: Vec3) -> bool {
        let dirs = [Vec3::new(0.577_215_7, 0.422_784_3, 0.698_1).normalize(), Vec3::new(-0.31, 0.809, -0.5).normalize(), Vec3::new(0.12, -0.33, 0.936).normalize()];
        let votes = dirs.iter().filter(|d| self.all_hits(p, **d).len() % 2 == 1).count();
        votes >= 2
    }

    pub fn bounds(&self) -> (Vec3, Vec3) {
        self.nodes.first().map(|n| (n.lo, n.hi)).unwrap_or((Vec3::ZERO, Vec3::ZERO))
    }
}

/// Dense scalar grid. Sample i,j,k sits at `origin + (i,j,k) * h`.
#[derive(Clone, Debug)]
pub struct Grid {
    pub n: [usize; 3],
    pub origin: Vec3,
    pub h: f32,
    pub data: Vec<f32>,
}

impl Grid {
    pub fn new(n: [usize; 3], origin: Vec3, h: f32, fill: f32) -> Grid {
        Grid { n, origin, h, data: vec![fill; n[0] * n[1] * n[2]] }
    }
    #[inline]
    pub fn idx(&self, i: usize, j: usize, k: usize) -> usize {
        (k * self.n[1] + j) * self.n[0] + i
    }
    #[inline]
    pub fn at(&self, i: usize, j: usize, k: usize) -> f32 {
        self.data[self.idx(i, j, k)]
    }
    pub fn pos(&self, i: usize, j: usize, k: usize) -> Vec3 {
        self.origin + Vec3::new(i as f32, j as f32, k as f32) * self.h
    }
    /// Trilinear sample (clamped at the borders).
    pub fn sample(&self, p: Vec3) -> f32 {
        let g = (p - self.origin) / self.h;
        let mx = |a: usize| (a as f32 - 1.001).max(0.0);
        let x = g.x.clamp(0.0, mx(self.n[0]));
        let y = g.y.clamp(0.0, mx(self.n[1]));
        let z = g.z.clamp(0.0, mx(self.n[2]));
        let (i, j, k) = (x as usize, y as usize, z as usize);
        let (fx, fy, fz) = (x - i as f32, y - j as f32, z - k as f32);
        let (i1, j1, k1) = ((i + 1).min(self.n[0] - 1), (j + 1).min(self.n[1] - 1), (k + 1).min(self.n[2] - 1));
        let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let c00 = l(self.at(i, j, k), self.at(i1, j, k), fx);
        let c10 = l(self.at(i, j1, k), self.at(i1, j1, k), fx);
        let c01 = l(self.at(i, j, k1), self.at(i1, j, k1), fx);
        let c11 = l(self.at(i, j1, k1), self.at(i1, j1, k1), fx);
        l(l(c00, c10, fy), l(c01, c11, fy), fz)
    }
    pub fn gradient(&self, p: Vec3) -> Vec3 {
        let e = self.h * 0.5;
        Vec3::new(
            self.sample(p + Vec3::X * e) - self.sample(p - Vec3::X * e),
            self.sample(p + Vec3::Y * e) - self.sample(p - Vec3::Y * e),
            self.sample(p + Vec3::Z * e) - self.sample(p - Vec3::Z * e),
        ) / (2.0 * e)
    }
    /// Fill every sample from a function of its position (parallel over z slices).
    pub fn fill_par(&mut self, f: impl Fn(Vec3) -> f32 + Sync) {
        let (nx, ny) = (self.n[0], self.n[1]);
        let (o, h) = (self.origin, self.h);
        self.data.par_chunks_mut(nx * ny).enumerate().for_each(|(k, sl)| {
            for j in 0..ny {
                for i in 0..nx {
                    sl[j * nx + i] = f(o + Vec3::new(i as f32, j as f32, k as f32) * h);
                }
            }
        });
    }
}

/// Grid covering `lo..hi` padded by `pad` cells with cell size `h` (limited to `max_cells` per axis).
pub fn grid_for_bounds(lo: Vec3, hi: Vec3, h: f32, pad: usize, max_cells: usize, fill: f32) -> Grid {
    let ext = (hi - lo).max(Vec3::splat(1e-4));
    let mut h = h.max(1e-5);
    let need = |h: f32| ext / h + Vec3::splat(2.0 * pad as f32 + 1.0);
    while need(h).max_element() > max_cells as f32 {
        h *= 1.25;
    }
    let n = need(h);
    let n = [n.x.ceil() as usize + 1, n.y.ceil() as usize + 1, n.z.ceil() as usize + 1];
    let origin = lo - Vec3::splat(h * pad as f32);
    Grid::new(n, origin, h, fill)
}

/// Iso-surface of `g` at level `iso` with Surface Nets: one vertex per cell the surface crosses
/// (the mean of its edge crossings), one quad per crossed grid edge. "Inside" is value < iso;
/// faces point outward. The result is closed when the field is outside (>= iso) on the border.
pub fn surface_nets(g: &Grid, iso: f32) -> Mesh {
    let [nx, ny, nz] = g.n;
    if nx < 2 || ny < 2 || nz < 2 {
        return Mesh::new();
    }
    let (cx, cy, cz) = (nx - 1, ny - 1, nz - 1);
    // per z-slice of cells: list of (cell index, vertex position)
    let slices: Vec<Vec<(usize, Vec3)>> = (0..cz)
        .into_par_iter()
        .map(|k| {
            let mut out = Vec::new();
            for j in 0..cy {
                for i in 0..cx {
                    let mut vals = [0f32; 8];
                    let mut mask = 0u8;
                    for c in 0..8 {
                        let (di, dj, dk) = (c & 1, (c >> 1) & 1, (c >> 2) & 1);
                        vals[c] = g.at(i + di, j + dj, k + dk) - iso;
                        if vals[c] < 0.0 {
                            mask |= 1 << c;
                        }
                    }
                    if mask == 0 || mask == 255 {
                        continue;
                    }
                    let mut acc = Vec3::ZERO;
                    let mut cnt = 0.0;
                    for (a, b) in CUBE_EDGES {
                        let (va, vb) = (vals[a], vals[b]);
                        if (va < 0.0) != (vb < 0.0) {
                            let t = va / (va - vb);
                            let pa = Vec3::new((a & 1) as f32, ((a >> 1) & 1) as f32, ((a >> 2) & 1) as f32);
                            let pb = Vec3::new((b & 1) as f32, ((b >> 1) & 1) as f32, ((b >> 2) & 1) as f32);
                            acc += pa + (pb - pa) * t;
                            cnt += 1.0;
                        }
                    }
                    let local = acc / cnt;
                    out.push(((k * cy + j) * cx + i, g.origin + (Vec3::new(i as f32, j as f32, k as f32) + local) * g.h));
                }
            }
            out
        })
        .collect();
    let mut cell_vert = vec![u32::MAX; cx * cy * cz];
    let mut m = Mesh::new();
    for sl in slices {
        for (ci, p) in sl {
            cell_vert[ci] = m.verts.len() as u32;
            m.verts.push(p);
        }
    }
    let cell = |i: usize, j: usize, k: usize| cell_vert[(k * cy + j) * cx + i];
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let faces: Vec<Vec<u32>> = (0..nz)
            .into_par_iter()
            .flat_map_iter(|k| {
                let mut out = Vec::new();
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        if p[axis] + 1 >= g.n[axis] || p[u] == 0 || p[v] == 0 || p[u] >= g.n[u] - 1 || p[v] >= g.n[v] - 1 {
                            continue;
                        }
                        let mut q = p;
                        q[axis] += 1;
                        let (a, b) = (g.at(p[0], p[1], p[2]) - iso, g.at(q[0], q[1], q[2]) - iso);
                        if (a < 0.0) == (b < 0.0) {
                            continue;
                        }
                        let mut cs = [0u32; 4];
                        let offs = [(1usize, 1usize), (0, 1), (0, 0), (1, 0)];
                        let mut ok = true;
                        for (n, (du, dv)) in offs.iter().enumerate() {
                            let mut c = p;
                            c[u] -= du;
                            c[v] -= dv;
                            let id = cell(c[0], c[1], c[2]);
                            if id == u32::MAX {
                                ok = false;
                            }
                            cs[n] = id;
                        }
                        if !ok {
                            continue;
                        }
                        // inside at p => surface faces +axis
                        if a < 0.0 {
                            out.push(vec![cs[0], cs[1], cs[2], cs[3]]);
                        } else {
                            out.push(vec![cs[3], cs[2], cs[1], cs[0]]);
                        }
                    }
                }
                out
            })
            .collect();
        for f in faces {
            m.faces.push(Face::new(f));
        }
    }
    m.fix_arrays();
    m
}

const CUBE_EDGES: [(usize, usize); 12] = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];

/// Signed distance grid of a closed mesh (negative inside). Sign from ray parity along X per row
/// (jittered to avoid grazing hits), exact distance in a narrow band of `band` cells.
pub fn mesh_sdf(m: &Mesh, h: f32, pad: usize, max_cells: usize, band: f32) -> (Grid, TriBvh) {
    let bvh = TriBvh::from_mesh(m);
    let (lo, hi) = m.bounds();
    let mut g = grid_for_bounds(lo, hi, h, pad, max_cells, 1.0);
    let [nx, ny, nz] = g.n;
    let (o, hh) = (g.origin, g.h);
    // inside flags per row
    let inside: Vec<Vec<bool>> = (0..ny * nz)
        .into_par_iter()
        .map(|r| {
            let (j, k) = (r % ny, r / ny);
            let start = o + Vec3::new(-hh * 0.5, j as f32 * hh + hh * 1.37e-3, k as f32 * hh + hh * 2.91e-3);
            let hits = bvh.all_hits(start, Vec3::X);
            let mut row = vec![false; nx];
            let mut hi_ = 0;
            for (i, cell) in row.iter_mut().enumerate() {
                let t = hh * 0.5 + i as f32 * hh;
                while hi_ < hits.len() && hits[hi_] < t {
                    hi_ += 1;
                }
                *cell = hi_ % 2 == 1;
            }
            row
        })
        .collect();
    let lim = band * hh;
    g.data.par_chunks_mut(nx * ny).enumerate().for_each(|(k, sl)| {
        for j in 0..ny {
            let row = &inside[k * ny + j];
            for i in 0..nx {
                let p = o + Vec3::new(i as f32, j as f32, k as f32) * hh;
                let s = if row[i] { -1.0 } else { 1.0 };
                let d = bvh.nearest(p, lim).map(|n| n.dist).unwrap_or(lim);
                sl[j * nx + i] = s * d;
            }
        }
    });
    (g, bvh)
}

/// Taubin-style smoothing (shrink-free) of a mesh's vertices, parallel.
pub fn relax(m: &mut Mesh, iterations: usize, factor: f32) {
    let n = m.verts.len();
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); n];
    for f in &m.faces {
        let k = f.v.len();
        for i in 0..k {
            let (a, b) = (f.v[i], f.v[(i + 1) % k]);
            if !nb[a as usize].contains(&b) {
                nb[a as usize].push(b);
            }
            if !nb[b as usize].contains(&a) {
                nb[b as usize].push(a);
            }
        }
    }
    for it in 0..iterations * 2 {
        let lam = if it % 2 == 0 { factor } else { -factor * 1.04 };
        let cur = m.verts.clone();
        m.verts.par_iter_mut().enumerate().for_each(|(i, v)| {
            let ns = &nb[i];
            if ns.is_empty() {
                return;
            }
            let avg = ns.iter().map(|&j| cur[j as usize]).sum::<Vec3>() / ns.len() as f32;
            *v = cur[i] + (avg - cur[i]) * lam;
        });
    }
}

/// Planar UV for meshes that come out of iso-surfacing (box projection per face normal).
pub fn box_uvs(m: &mut Mesh) {
    let (lo, hi) = m.bounds();
    let ext = (hi - lo).max(Vec3::splat(1e-6));
    for fi in 0..m.faces.len() {
        let n = m.face_normal(&m.faces[fi]).abs();
        let f = &m.faces[fi];
        let uv: Vec<Vec2> = f
            .v
            .iter()
            .map(|&v| {
                let p = (m.verts[v as usize] - lo) / ext;
                if n.z >= n.x && n.z >= n.y { Vec2::new(p.x, p.y) } else if n.x >= n.y { Vec2::new(p.y, p.z) } else { Vec2::new(p.x, p.z) }
            })
            .collect();
        m.faces[fi].uv = uv;
    }
}

/// Small deterministic hash -> [0,1).
#[inline]
pub fn hash01(a: u32, b: u32, c: u32) -> f32 {
    let mut x = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77) ^ c.wrapping_mul(0xC2B2_AE3D);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// Volume enclosed by a closed mesh (divergence theorem).
pub fn mesh_volume(m: &Mesh) -> f32 {
    let mut v = 0.0;
    for t in m.triangles() {
        let (a, b, c) = (m.verts[t[0] as usize], m.verts[t[1] as usize], m.verts[t[2] as usize]);
        v += a.dot(b.cross(c)) / 6.0;
    }
    v
}

/// True when every edge is shared by exactly two faces with opposite directions.
pub fn is_closed_manifold(m: &Mesh) -> bool {
    use std::collections::HashMap;
    let mut e: HashMap<(u32, u32), i32> = HashMap::new();
    for f in &m.faces {
        let k = f.v.len();
        for i in 0..k {
            let (a, b) = (f.v[i], f.v[(i + 1) % k]);
            *e.entry((a, b)).or_default() += 1;
        }
    }
    e.iter().all(|(&(a, b), &c)| c == 1 && e.get(&(b, a)) == Some(&1))
}
