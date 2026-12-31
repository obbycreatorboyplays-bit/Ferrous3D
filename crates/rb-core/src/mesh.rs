//! Polygon mesh with per-corner UVs, per-vertex weights/colors and shape keys.
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::f32::consts::PI;

pub type EdgeKey = (u32, u32);
pub fn ek(a: u32, b: u32) -> EdgeKey {
    if a < b { (a, b) } else { (b, a) }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Face {
    pub v: Vec<u32>,
    pub uv: Vec<Vec2>,
    #[serde(default)]
    pub mat: u16,
    #[serde(default)]
    pub smooth: bool,
}

impl Face {
    pub fn new(v: Vec<u32>) -> Self {
        let n = v.len();
        Face { v, uv: vec![Vec2::ZERO; n], mat: 0, smooth: false }
    }
    pub fn with_uv(v: Vec<u32>, uv: Vec<Vec2>) -> Self {
        Face { v, uv, mat: 0, smooth: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct ShapeKey {
    pub name: String,
    pub verts: Vec<Vec3>,
    pub value: f32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum SelectMode {
    #[default]
    Vertex,
    Edge,
    Face,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct Mesh {
    pub verts: Vec<Vec3>,
    pub faces: Vec<Face>,
    /// Vertex selection (edges/faces are selected when all their verts are).
    #[serde(default)]
    pub sel: Vec<bool>,
    #[serde(default)]
    pub seams: BTreeSet<EdgeKey>,
    /// Per-vertex skin weights: (bone index, weight).
    #[serde(default)]
    pub weights: Vec<Vec<(u16, f32)>>,
    /// Per-vertex colors (empty = none).
    #[serde(default)]
    pub colors: Vec<[f32; 4]>,
    #[serde(default)]
    pub shape_keys: Vec<ShapeKey>,
    /// Auto-smooth angle in degrees (normals split above it). 180 = fully smooth.
    #[serde(default = "default_auto_smooth")]
    pub auto_smooth: f32,
    /// UV editor selection: (face, corner) pairs (0.3.0).
    #[serde(default)]
    pub uv_sel: BTreeSet<(u32, u8)>,
    /// Pinned UVs, by mesh vertex: LSCM unwrap keeps them in place (0.3.0).
    #[serde(default)]
    pub uv_pins: BTreeSet<u32>,
    /// 0.5.0 sculpt mask per vertex (0 = free, 1 = masked); empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask: Vec<f32>,
    /// 0.5.0 sculpt face sets (one id per face); empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub face_sets: Vec<u32>,
    /// 0.5.0 multires-lite: base cage + sculpted displacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multires: Option<Box<crate::v5::sculpt5::Multires>>,
    /// 0.5.0 UDIM: number of UDIM tiles the UVs use (0/1 = ordinary 0..1 UVs).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub udim_tiles: u32,
}

fn is_zero_u32(x: &u32) -> bool {
    *x == 0
}

fn default_auto_smooth() -> f32 {
    30.0
}

/// Triangulated, render/export-ready mesh with split normals.
#[derive(Clone, Debug, Default)]
pub struct RenderMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub colors: Vec<[f32; 4]>,
    /// Source mesh vertex for each render vertex.
    pub src_vert: Vec<u32>,
    /// Triangles grouped by material slot: (material slot, indices).
    pub groups: Vec<(u16, Vec<u32>)>,
}

impl RenderMesh {
    pub fn tri_count(&self) -> usize {
        self.groups.iter().map(|g| g.1.len() / 3).sum()
    }
    pub fn all_indices(&self) -> Vec<u32> {
        self.groups.iter().flat_map(|g| g.1.iter().copied()).collect()
    }
}

impl Mesh {
    pub fn new() -> Self {
        Mesh { auto_smooth: 30.0, ..Default::default() }
    }

    pub fn from_polys(verts: Vec<Vec3>, polys: Vec<Vec<u32>>) -> Self {
        let mut m = Mesh::new();
        m.verts = verts;
        m.faces = polys.into_iter().map(Face::new).collect();
        m.fix_arrays();
        m
    }

    /// Make side arrays match vertex count.
    pub fn fix_arrays(&mut self) {
        let n = self.verts.len();
        self.sel.resize(n, false);
        if !self.weights.is_empty() || n == 0 {
            self.weights.resize(n, Vec::new());
        }
        if !self.colors.is_empty() {
            self.colors.resize(n, [1.0; 4]);
        }
        for k in &mut self.shape_keys {
            let base = &self.verts;
            while k.verts.len() < n {
                k.verts.push(base[k.verts.len()]);
            }
            k.verts.truncate(n);
        }
        for f in &mut self.faces {
            f.uv.resize(f.v.len(), Vec2::ZERO);
        }
    }

    pub fn tri_count(&self) -> usize {
        self.faces.iter().map(|f| f.v.len().saturating_sub(2)).sum()
    }

    pub fn edges(&self) -> Vec<EdgeKey> {
        let mut s = BTreeSet::new();
        for f in &self.faces {
            let n = f.v.len();
            for i in 0..n {
                s.insert(ek(f.v[i], f.v[(i + 1) % n]));
            }
        }
        s.into_iter().collect()
    }

    /// Map edge -> list of (face index, corner index of edge start in face).
    pub fn edge_faces(&self) -> HashMap<EdgeKey, Vec<(usize, usize)>> {
        let mut m: HashMap<EdgeKey, Vec<(usize, usize)>> = HashMap::new();
        for (fi, f) in self.faces.iter().enumerate() {
            let n = f.v.len();
            for i in 0..n {
                m.entry(ek(f.v[i], f.v[(i + 1) % n])).or_default().push((fi, i));
            }
        }
        m
    }

    pub fn vert_faces(&self) -> Vec<Vec<usize>> {
        let mut m = vec![Vec::new(); self.verts.len()];
        for (fi, f) in self.faces.iter().enumerate() {
            for &v in &f.v {
                if (v as usize) < m.len() {
                    m[v as usize].push(fi);
                }
            }
        }
        m
    }

    pub fn face_normal(&self, f: &Face) -> Vec3 {
        poly_normal(&f.v.iter().map(|&i| self.verts[i as usize]).collect::<Vec<_>>())
    }
    pub fn face_center(&self, f: &Face) -> Vec3 {
        f.v.iter().map(|&i| self.verts[i as usize]).sum::<Vec3>() / f.v.len().max(1) as f32
    }

    pub fn bounds(&self) -> (Vec3, Vec3) {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for v in &self.verts {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
        if self.verts.is_empty() {
            (Vec3::ZERO, Vec3::ZERO)
        } else {
            (lo, hi)
        }
    }

    // ---------- selection helpers ----------
    pub fn select_all(&mut self, s: bool) {
        self.sel.resize(self.verts.len(), false);
        self.sel.iter_mut().for_each(|x| *x = s);
    }
    pub fn is_sel(&self, v: u32) -> bool {
        self.sel.get(v as usize).copied().unwrap_or(false)
    }
    pub fn selected_verts(&self) -> Vec<u32> {
        (0..self.verts.len() as u32).filter(|&v| self.is_sel(v)).collect()
    }
    pub fn selected_faces(&self) -> Vec<usize> {
        (0..self.faces.len()).filter(|&i| self.faces[i].v.iter().all(|&v| self.is_sel(v))).collect()
    }
    pub fn selected_edges(&self) -> Vec<EdgeKey> {
        self.edges().into_iter().filter(|&(a, b)| self.is_sel(a) && self.is_sel(b)).collect()
    }
    pub fn select_face(&mut self, fi: usize, s: bool) {
        for v in self.faces[fi].v.clone() {
            self.sel[v as usize] = s;
        }
    }
    pub fn select_linked(&mut self) {
        let vf = self.vert_faces();
        let mut stack: Vec<u32> = self.selected_verts();
        while let Some(v) = stack.pop() {
            for &fi in &vf[v as usize] {
                for &w in &self.faces[fi].v {
                    if !self.sel[w as usize] {
                        self.sel[w as usize] = true;
                        stack.push(w);
                    }
                }
            }
        }
    }

    // ---------- vertex attrs ----------
    pub fn new_vert(&mut self, p: Vec3, copy_from: Option<u32>) -> u32 {
        let i = self.verts.len() as u32;
        self.verts.push(p);
        self.sel.push(false);
        if !self.weights.is_empty() {
            let w = copy_from.map(|c| self.weights[c as usize].clone()).unwrap_or_default();
            self.weights.push(w);
        }
        if !self.colors.is_empty() {
            let c = copy_from.map(|c| self.colors[c as usize]).unwrap_or([1.0; 4]);
            self.colors.push(c);
        }
        for k in &mut self.shape_keys {
            let off = copy_from.map(|c| k.verts[c as usize] - self.verts[c as usize]).unwrap_or(Vec3::ZERO);
            k.verts.push(p + off);
        }
        i
    }

    /// New vertex interpolated between a and b (attrs blended).
    pub fn lerp_vert(&mut self, a: u32, b: u32, t: f32) -> u32 {
        let p = self.verts[a as usize].lerp(self.verts[b as usize], t);
        let i = self.new_vert(p, Some(a));
        if !self.weights.is_empty() {
            self.weights[i as usize] = blend_weights(&self.weights[a as usize], &self.weights[b as usize], t);
        }
        if !self.colors.is_empty() {
            let (ca, cb) = (self.colors[a as usize], self.colors[b as usize]);
            self.colors[i as usize] = std::array::from_fn(|k| ca[k] + (cb[k] - ca[k]) * t);
        }
        for k in &mut self.shape_keys {
            k.verts[i as usize] = k.verts[a as usize].lerp(k.verts[b as usize], t);
        }
        i
    }

    /// Drop vertices no face uses and remap.
    pub fn remove_unused_verts(&mut self) {
        let mut used = vec![false; self.verts.len()];
        for f in &self.faces {
            for &v in &f.v {
                used[v as usize] = true;
            }
        }
        self.remove_verts_where(|i| !used[i]);
    }

    pub fn remove_verts_where(&mut self, drop: impl Fn(usize) -> bool) {
        let n = self.verts.len();
        let mut map = vec![u32::MAX; n];
        let mut j = 0u32;
        for i in 0..n {
            if !drop(i) {
                map[i] = j;
                j += 1;
            }
        }
        let filt = |i: usize| map[i] != u32::MAX;
        self.verts = self.verts.iter().enumerate().filter(|(i, _)| filt(*i)).map(|x| *x.1).collect();
        self.sel = self.sel.iter().enumerate().filter(|(i, _)| filt(*i)).map(|x| *x.1).collect();
        if !self.weights.is_empty() {
            self.weights = self.weights.iter().enumerate().filter(|(i, _)| filt(*i)).map(|x| x.1.clone()).collect();
        }
        if !self.colors.is_empty() {
            self.colors = self.colors.iter().enumerate().filter(|(i, _)| filt(*i)).map(|x| *x.1).collect();
        }
        for k in &mut self.shape_keys {
            k.verts = k.verts.iter().enumerate().filter(|(i, _)| filt(*i)).map(|x| *x.1).collect();
        }
        let mut faces = Vec::new();
        for mut f in std::mem::take(&mut self.faces) {
            let mut nv = Vec::new();
            let mut nuv = Vec::new();
            for (k, &v) in f.v.iter().enumerate() {
                let m = map[v as usize];
                if m != u32::MAX {
                    nv.push(m);
                    nuv.push(f.uv[k]);
                }
            }
            if nv.len() >= 3 {
                f.v = nv;
                f.uv = nuv;
                faces.push(f);
            }
        }
        self.faces = faces;
        self.seams = self
            .seams
            .iter()
            .filter_map(|&(a, b)| {
                let (x, y) = (map[a as usize], map[b as usize]);
                (x != u32::MAX && y != u32::MAX).then(|| ek(x, y))
            })
            .collect();
        self.uv_pins = self.uv_pins.iter().filter_map(|&v| map.get(v as usize).copied().filter(|&x| x != u32::MAX)).collect();
        self.uv_sel.clear();
    }

    /// Remove consecutive duplicate indices and degenerate faces.
    pub fn cleanup_faces(&mut self) {
        let mut out = Vec::new();
        for f in std::mem::take(&mut self.faces) {
            let mut v = Vec::new();
            let mut uv = Vec::new();
            for k in 0..f.v.len() {
                if v.last() != Some(&f.v[k]) {
                    v.push(f.v[k]);
                    uv.push(f.uv[k]);
                }
            }
            while v.len() > 1 && v.first() == v.last() {
                v.pop();
                uv.pop();
            }
            let uniq: BTreeSet<_> = v.iter().collect();
            if uniq.len() >= 3 && uniq.len() == v.len() {
                out.push(Face { v, uv, mat: f.mat, smooth: f.smooth });
            }
        }
        self.faces = out;
    }

    pub fn set_smooth(&mut self, smooth: bool) {
        for f in &mut self.faces {
            f.smooth = smooth;
        }
    }

    pub fn flip_normals(&mut self, only_selected: bool) {
        let sel = self.selected_faces();
        for (i, f) in self.faces.iter_mut().enumerate() {
            if !only_selected || sel.contains(&i) {
                f.v.reverse();
                f.uv.reverse();
            }
        }
    }

    /// Mesh with shape keys applied.
    pub fn with_shape_keys(&self) -> std::borrow::Cow<'_, Mesh> {
        if self.shape_keys.iter().all(|k| k.value == 0.0) {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut m = self.clone();
        for k in &self.shape_keys {
            if k.value != 0.0 {
                for (i, p) in m.verts.iter_mut().enumerate() {
                    *p += (k.verts[i] - self.verts[i]) * k.value;
                }
            }
        }
        std::borrow::Cow::Owned(m)
    }

    /// Triangulate with split normals by smooth flag and auto-smooth angle.
    pub fn to_render(&self) -> RenderMesh {
        let fnorm: Vec<Vec3> = self.faces.iter().map(|f| self.face_normal(f)).collect();
        let vf = self.vert_faces();
        let cos_lim = (self.auto_smooth.clamp(0.0, 180.0) * PI / 180.0).cos();
        let mut rm = RenderMesh::default();
        let mut key: HashMap<(u32, [i32; 3], [i32; 2]), u32> = HashMap::new();
        let mut groups: HashMap<u16, Vec<u32>> = HashMap::new();
        for (fi, f) in self.faces.iter().enumerate() {
            let n0 = fnorm[fi];
            let mut ids = Vec::with_capacity(f.v.len());
            for (k, &v) in f.v.iter().enumerate() {
                let n = if f.smooth {
                    let mut acc = Vec3::ZERO;
                    for &g in &vf[v as usize] {
                        if self.faces[g].smooth && fnorm[g].dot(n0) >= cos_lim - 1e-5 {
                            acc += fnorm[g] * corner_angle(self, g, v);
                        }
                    }
                    acc.normalize_or(n0)
                } else {
                    n0
                };
                let uv = f.uv.get(k).copied().unwrap_or_default();
                let kk = (v, q3(n * 1000.0), [(uv.x * 10000.0) as i32, (uv.y * 10000.0) as i32]);
                let id = *key.entry(kk).or_insert_with(|| {
                    rm.positions.push(self.verts[v as usize]);
                    rm.normals.push(n);
                    rm.uvs.push(uv);
                    rm.colors.push(self.colors.get(v as usize).copied().unwrap_or([1.0; 4]));
                    rm.src_vert.push(v);
                    (rm.positions.len() - 1) as u32
                });
                ids.push(id);
            }
            let pts: Vec<Vec3> = f.v.iter().map(|&i| self.verts[i as usize]).collect();
            let g = groups.entry(f.mat).or_default();
            for t in triangulate(&pts) {
                g.extend_from_slice(&[ids[t[0]], ids[t[1]], ids[t[2]]]);
            }
        }
        let mut gs: Vec<_> = groups.into_iter().collect();
        gs.sort_by_key(|g| g.0);
        rm.groups = gs;
        rm
    }

    /// Simple triangle list (positions, indices) for picking/raster.
    pub fn triangles(&self) -> Vec<[u32; 3]> {
        let mut out = Vec::new();
        for f in &self.faces {
            let pts: Vec<Vec3> = f.v.iter().map(|&i| self.verts[i as usize]).collect();
            for t in triangulate(&pts) {
                out.push([f.v[t[0]], f.v[t[1]], f.v[t[2]]]);
            }
        }
        out
    }

    pub fn append(&mut self, other: &Mesh) {
        let off = self.verts.len() as u32;
        let had_w = !self.weights.is_empty() || !other.weights.is_empty();
        let had_c = !self.colors.is_empty() || !other.colors.is_empty();
        if had_w {
            self.weights.resize(self.verts.len(), Vec::new());
        }
        if had_c {
            self.colors.resize(self.verts.len(), [1.0; 4]);
        }
        self.verts.extend_from_slice(&other.verts);
        self.sel.extend(other.sel.iter().copied().chain(std::iter::repeat(false)).take(other.verts.len()));
        if had_w {
            let mut w = other.weights.clone();
            w.resize(other.verts.len(), Vec::new());
            self.weights.extend(w);
        }
        if had_c {
            let mut c = other.colors.clone();
            c.resize(other.verts.len(), [1.0; 4]);
            self.colors.extend(c);
        }
        for k in &mut self.shape_keys {
            k.verts.extend_from_slice(&other.verts);
        }
        for f in &other.faces {
            let mut g = f.clone();
            g.v.iter_mut().for_each(|v| *v += off);
            self.faces.push(g);
        }
        for &(a, b) in &other.seams {
            self.seams.insert((a + off, b + off));
        }
    }

    pub fn transform(&mut self, m: glam::Mat4) {
        for v in &mut self.verts {
            *v = m.transform_point3(*v);
        }
        for k in &mut self.shape_keys {
            for v in &mut k.verts {
                *v = m.transform_point3(*v);
            }
        }
        if m.determinant() < 0.0 {
            self.flip_normals(false);
        }
    }
}

fn q3(v: Vec3) -> [i32; 3] {
    [v.x as i32, v.y as i32, v.z as i32]
}

fn corner_angle(m: &Mesh, fi: usize, v: u32) -> f32 {
    let f = &m.faces[fi];
    let n = f.v.len();
    let k = f.v.iter().position(|&x| x == v).unwrap_or(0);
    let p = m.verts[v as usize];
    let a = (m.verts[f.v[(k + n - 1) % n] as usize] - p).normalize_or_zero();
    let b = (m.verts[f.v[(k + 1) % n] as usize] - p).normalize_or_zero();
    a.dot(b).clamp(-1.0, 1.0).acos().max(1e-4)
}

pub fn blend_weights(a: &[(u16, f32)], b: &[(u16, f32)], t: f32) -> Vec<(u16, f32)> {
    let mut m: HashMap<u16, f32> = HashMap::new();
    for &(j, w) in a {
        *m.entry(j).or_default() += w * (1.0 - t);
    }
    for &(j, w) in b {
        *m.entry(j).or_default() += w * t;
    }
    let mut v: Vec<_> = m.into_iter().filter(|x| x.1 > 1e-4).collect();
    v.sort_by_key(|x| x.0);
    v
}

/// Newell's method.
pub fn poly_normal(p: &[Vec3]) -> Vec3 {
    let mut n = Vec3::ZERO;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        n.x += (a.y - b.y) * (a.z + b.z);
        n.y += (a.z - b.z) * (a.x + b.x);
        n.z += (a.x - b.x) * (a.y + b.y);
    }
    n.normalize_or(Vec3::Z)
}

/// Ear-clipping triangulation of a (possibly concave) planar polygon. Returns corner indices.
pub fn triangulate(p: &[Vec3]) -> Vec<[usize; 3]> {
    let n = p.len();
    if n < 3 {
        return vec![];
    }
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    let nrm = poly_normal(p);
    let (u, v) = nrm.any_orthonormal_pair();
    let q: Vec<Vec2> = p.iter().map(|x| Vec2::new(x.dot(u), x.dot(v))).collect();
    // ensure CCW in (u,v) space: u x v = nrm, Newell normal implies CCW already.
    if n == 4 {
        // quad: choose shorter diagonal if convex
        let cross = |a: Vec2, b: Vec2, c: Vec2| (b - a).perp_dot(c - a);
        let convex = (0..4).all(|i| cross(q[i], q[(i + 1) % 4], q[(i + 2) % 4]) > 0.0);
        if convex {
            return if (p[0] - p[2]).length_squared() <= (p[1] - p[3]).length_squared() {
                vec![[0, 1, 2], [0, 2, 3]]
            } else {
                vec![[0, 1, 3], [1, 2, 3]]
            };
        }
    }
    let mut idx: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for i in 0..m {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (pa, pb, pc) = (q[a], q[b], q[c]);
            if (pb - pa).perp_dot(pc - pa) <= 1e-12 {
                continue;
            }
            let inside = idx.iter().any(|&j| {
                j != a && j != b && j != c && point_in_tri(q[j], pa, pb, pc)
            });
            if !inside {
                out.push([a, b, c]);
                idx.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // degenerate: fan the rest
            for i in 1..idx.len() - 1 {
                out.push([idx[0], idx[i], idx[i + 1]]);
            }
            return out;
        }
    }
    if idx.len() == 3 {
        out.push([idx[0], idx[1], idx[2]]);
    }
    out
}

fn point_in_tri(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    let d1 = (b - a).perp_dot(p - a);
    let d2 = (c - b).perp_dot(p - b);
    let d3 = (a - c).perp_dot(p - c);
    d1 >= -1e-9 && d2 >= -1e-9 && d3 >= -1e-9
}
