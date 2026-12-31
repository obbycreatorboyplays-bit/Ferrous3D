//! BSP-tree constructive solid geometry (port of the csg.js algorithm).
use crate::mesh::{Face, Mesh};
use glam::{Vec2, Vec3};

const EPS: f32 = 1e-5;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum BoolOp {
    Union,
    Difference,
    Intersect,
}

#[derive(Clone, Copy)]
struct Plane {
    n: Vec3,
    w: f32,
}

#[derive(Clone)]
struct Poly {
    v: Vec<(Vec3, Vec2)>,
    plane: Plane,
    mat: u16,
    smooth: bool,
}

impl Plane {
    fn from_points(a: Vec3, b: Vec3, c: Vec3) -> Option<Plane> {
        let n = (b - a).cross(c - a);
        if n.length_squared() < 1e-20 {
            return None;
        }
        let n = n.normalize();
        Some(Plane { n, w: n.dot(a) })
    }
    fn flip(&mut self) {
        self.n = -self.n;
        self.w = -self.w;
    }
    fn split(&self, p: &Poly, cf: &mut Vec<Poly>, cb: &mut Vec<Poly>, f: &mut Vec<Poly>, b: &mut Vec<Poly>) {
        const COP: u8 = 0;
        const FR: u8 = 1;
        const BK: u8 = 2;
        let mut ptype = 0u8;
        let types: Vec<u8> = p
            .v
            .iter()
            .map(|(pos, _)| {
                let t = self.n.dot(*pos) - self.w;
                let ty = if t < -EPS { BK } else if t > EPS { FR } else { COP };
                ptype |= ty;
                ty
            })
            .collect();
        match ptype {
            COP => {
                if self.n.dot(p.plane.n) > 0.0 { cf.push(p.clone()) } else { cb.push(p.clone()) }
            }
            FR => f.push(p.clone()),
            BK => b.push(p.clone()),
            _ => {
                let mut fv = Vec::new();
                let mut bv = Vec::new();
                let n = p.v.len();
                for i in 0..n {
                    let j = (i + 1) % n;
                    let (ti, tj) = (types[i], types[j]);
                    let (vi, vj) = (p.v[i], p.v[j]);
                    if ti != BK {
                        fv.push(vi);
                    }
                    if ti != FR {
                        bv.push(vi);
                    }
                    if (ti | tj) == 3 {
                        let t = (self.w - self.n.dot(vi.0)) / self.n.dot(vj.0 - vi.0);
                        let v = (vi.0.lerp(vj.0, t), vi.1.lerp(vj.1, t));
                        fv.push(v);
                        bv.push(v);
                    }
                }
                if fv.len() >= 3 {
                    f.push(Poly { v: fv, plane: p.plane, mat: p.mat, smooth: p.smooth });
                }
                if bv.len() >= 3 {
                    b.push(Poly { v: bv, plane: p.plane, mat: p.mat, smooth: p.smooth });
                }
            }
        }
    }
}

impl Poly {
    fn flip(&mut self) {
        self.v.reverse();
        self.plane.flip();
    }
}

#[derive(Default)]
struct Node {
    plane: Option<Plane>,
    front: Option<Box<Node>>,
    back: Option<Box<Node>>,
    polys: Vec<Poly>,
}

impl Node {
    fn new(polys: Vec<Poly>) -> Node {
        let mut n = Node::default();
        n.build(polys, 0);
        n
    }
    fn invert(&mut self) {
        for p in &mut self.polys {
            p.flip();
        }
        if let Some(pl) = &mut self.plane {
            pl.flip();
        }
        if let Some(f) = &mut self.front {
            f.invert();
        }
        if let Some(b) = &mut self.back {
            b.invert();
        }
        std::mem::swap(&mut self.front, &mut self.back);
    }
    fn clip_polygons(&self, polys: Vec<Poly>) -> Vec<Poly> {
        let Some(pl) = self.plane else { return polys };
        let (mut f, mut b) = (Vec::new(), Vec::new());
        for p in &polys {
            let (mut cf, mut cb) = (Vec::new(), Vec::new());
            pl.split(p, &mut cf, &mut cb, &mut f, &mut b);
            f.extend(cf);
            b.extend(cb);
        }
        let f = match &self.front {
            Some(n) => n.clip_polygons(f),
            None => f,
        };
        let b = match &self.back {
            Some(n) => n.clip_polygons(b),
            None => Vec::new(),
        };
        let mut out = f;
        out.extend(b);
        out
    }
    fn clip_to(&mut self, other: &Node) {
        self.polys = other.clip_polygons(std::mem::take(&mut self.polys));
        if let Some(f) = &mut self.front {
            f.clip_to(other);
        }
        if let Some(b) = &mut self.back {
            b.clip_to(other);
        }
    }
    fn all(&self) -> Vec<Poly> {
        let mut v = self.polys.clone();
        if let Some(f) = &self.front {
            v.extend(f.all());
        }
        if let Some(b) = &self.back {
            v.extend(b.all());
        }
        v
    }
    fn build(&mut self, polys: Vec<Poly>, depth: usize) {
        if polys.is_empty() {
            return;
        }
        if self.plane.is_none() {
            self.plane = Some(polys[0].plane);
        }
        let pl = self.plane.unwrap();
        let (mut f, mut b) = (Vec::new(), Vec::new());
        for p in &polys {
            let (mut cf, mut cb) = (Vec::new(), Vec::new());
            pl.split(p, &mut cf, &mut cb, &mut f, &mut b);
            self.polys.extend(cf);
            self.polys.extend(cb);
        }
        if depth > 400 {
            self.polys.extend(f);
            self.polys.extend(b);
            return;
        }
        if !f.is_empty() {
            self.front.get_or_insert_with(Default::default).build(f, depth + 1);
        }
        if !b.is_empty() {
            self.back.get_or_insert_with(Default::default).build(b, depth + 1);
        }
    }
}

fn to_polys(m: &Mesh) -> Vec<Poly> {
    let mut out = Vec::new();
    for f in &m.faces {
        let pts: Vec<Vec3> = f.v.iter().map(|&i| m.verts[i as usize]).collect();
        for t in crate::mesh::triangulate(&pts) {
            let v: Vec<(Vec3, Vec2)> = t.iter().map(|&k| (pts[k], f.uv[k])).collect();
            if let Some(pl) = Plane::from_points(v[0].0, v[1].0, v[2].0) {
                out.push(Poly { v, plane: pl, mat: f.mat, smooth: f.smooth });
            }
        }
    }
    out
}

fn from_polys(polys: Vec<Poly>) -> Mesh {
    let mut m = Mesh::new();
    for p in polys {
        let base = m.verts.len() as u32;
        let mut f = Face { v: vec![], uv: vec![], mat: p.mat, smooth: p.smooth };
        for (i, (pos, uv)) in p.v.iter().enumerate() {
            m.verts.push(*pos);
            f.v.push(base + i as u32);
            f.uv.push(*uv);
        }
        m.faces.push(f);
    }
    m.fix_arrays();
    crate::ops::remove_doubles(&mut m, 1e-4);
    m.select_all(false);
    m
}

/// Boolean of `a` with `b` (both in the same space). `b`'s material slots are offset by `b_mat_offset`.
pub fn boolean(a: &Mesh, b: &Mesh, op: BoolOp) -> Mesh {
    let mut na = Node::new(to_polys(a));
    let mut nb = Node::new(to_polys(b));
    let polys = match op {
        BoolOp::Union => {
            na.clip_to(&nb);
            nb.clip_to(&na);
            nb.invert();
            nb.clip_to(&na);
            nb.invert();
            let mut all = na.all();
            all.extend(nb.all());
            all
        }
        BoolOp::Difference => {
            na.invert();
            na.clip_to(&nb);
            nb.clip_to(&na);
            nb.invert();
            nb.clip_to(&na);
            nb.invert();
            let mut all = na.all();
            all.extend(nb.all());
            let mut n = Node::new(all);
            n.invert();
            n.all()
        }
        BoolOp::Intersect => {
            na.invert();
            nb.clip_to(&na);
            nb.invert();
            na.clip_to(&nb);
            nb.clip_to(&na);
            let mut all = na.all();
            all.extend(nb.all());
            let mut n = Node::new(all);
            n.invert();
            n.all()
        }
    };
    let mut m = from_polys(polys);
    m.auto_smooth = a.auto_smooth;
    m
}

/// Signed volume (for tests).
pub fn volume(m: &Mesh) -> f32 {
    m.triangles()
        .iter()
        .map(|t| {
            let (a, b, c) = (m.verts[t[0] as usize], m.verts[t[1] as usize], m.verts[t[2] as usize]);
            a.dot(b.cross(c)) / 6.0
        })
        .sum()
}
