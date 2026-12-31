//! Physics (0.3.0): rigid bodies (impulse solver), cloth (mass-spring / PBD with pinning),
//! soft body lite (springs + shape matching), simple colliders, point caches and bake to keyframes.
//!
//! Units are meters/seconds, Z up, like Blender. Simulations run from the scene's frame_start to
//! frame_end and store their result in per-object caches (`Object::xf_cache` for rigid bodies,
//! `Object::sim_cache` for cloth / soft body), which `eval` plays back. `bake_rigid_to_keyframes`
//! turns a rigid-body cache into ordinary location/rotation keyframes (exportable to glTF/FBX).
use crate::mesh::{ek, Mesh};
use crate::scene::{quat_to_euler, ObjectData, Scene, Transform};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------- settings (stored in .rblend)

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum RbType {
    Active,
    Passive,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum RbShape {
    Box,
    Sphere,
    /// Convex hull of the mesh vertices.
    Convex,
    /// Triangle mesh (exact surface). Used as-is for passive bodies; active bodies use its convex hull.
    Mesh,
}

impl RbShape {
    pub fn parse(s: &str) -> Option<RbShape> {
        Some(match s.to_ascii_lowercase().as_str() {
            "box" | "cube" => RbShape::Box,
            "sphere" | "ball" => RbShape::Sphere,
            "convex" | "convex_hull" | "hull" => RbShape::Convex,
            "mesh" | "trimesh" => RbShape::Mesh,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RigidBody {
    pub kind: RbType,
    pub shape: RbShape,
    pub mass: f32,
    pub friction: f32,
    pub restitution: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
    /// Passive body that follows its animation (Blender's "Animated").
    #[serde(default)]
    pub kinematic: bool,
    /// Collision margin (m).
    #[serde(default = "default_margin")]
    pub margin: f32,
    /// Initial linear velocity (m/s), handy for throwing things from scripts.
    #[serde(default)]
    pub initial_velocity: Vec3,
}
fn default_margin() -> f32 {
    0.002
}

impl Default for RigidBody {
    fn default() -> Self {
        RigidBody { kind: RbType::Active, shape: RbShape::Convex, mass: 1.0, friction: 0.5, restitution: 0.0, linear_damping: 0.04, angular_damping: 0.1, kinematic: false, margin: 0.002, initial_velocity: Vec3::ZERO }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum SoftKind {
    Cloth,
    SoftBody,
}

/// Cloth and soft body settings (both are particle systems on the mesh vertices).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SoftSim {
    pub kind: SoftKind,
    /// Mass per vertex (kg).
    pub mass: f32,
    /// Structural (edge) spring stiffness 0..1.
    pub stiffness: f32,
    /// Shear (face diagonal) stiffness 0..1.
    pub shear: f32,
    /// Bending stiffness 0..1.
    pub bending: f32,
    /// Velocity damping per second 0..1.
    pub damping: f32,
    /// Soft body: pull toward the rest shape (shape matching) 0..1. Cloth ignores it.
    pub goal: f32,
    /// Soft body: inner pressure (volume preservation) 0..1.
    #[serde(default)]
    pub pressure: f32,
    /// Pinned vertex indices (they follow the object, like Blender's pin group).
    pub pinned: Vec<u32>,
    /// Constraint iterations per substep (quality).
    pub iterations: u32,
    /// Distance kept from colliders (m).
    pub collision_distance: f32,
    pub friction: f32,
}

impl SoftSim {
    pub fn cloth() -> Self {
        SoftSim { kind: SoftKind::Cloth, mass: 0.3, stiffness: 0.95, shear: 0.6, bending: 0.05, damping: 0.05, goal: 0.0, pressure: 0.0, pinned: vec![], iterations: 8, collision_distance: 0.015, friction: 0.5 }
    }
    pub fn soft_body() -> Self {
        SoftSim { kind: SoftKind::SoftBody, mass: 1.0, stiffness: 0.5, shear: 0.5, bending: 0.2, damping: 0.1, goal: 0.3, pressure: 0.0, pinned: vec![], iterations: 6, collision_distance: 0.01, friction: 0.5 }
    }
}

/// Marks an object as an obstacle for cloth / soft bodies.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Collider {
    /// Shape used for collisions (Mesh = exact surface).
    pub shape: RbShape,
    /// Extra outer thickness (m).
    pub thickness: f32,
    pub friction: f32,
}

impl Default for Collider {
    fn default() -> Self {
        Collider { shape: RbShape::Mesh, thickness: 0.02, friction: 0.5 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PhysicsWorld {
    pub gravity: Vec3,
    /// Simulation substeps per frame.
    pub substeps: u32,
    /// Velocity solver iterations (rigid bodies).
    pub iterations: u32,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        PhysicsWorld { gravity: Vec3::new(0.0, 0.0, -9.81), substeps: 10, iterations: 10 }
    }
}

/// Per-frame vertex positions (object-local) for cloth / soft body playback.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct PointCache {
    pub start: i32,
    pub frames: Vec<Vec<Vec3>>,
}

impl PointCache {
    pub fn at(&self, frame: f32) -> Option<Vec<Vec3>> {
        if self.frames.is_empty() {
            return None;
        }
        let f = (frame - self.start as f32).clamp(0.0, (self.frames.len() - 1) as f32);
        let i = f.floor() as usize;
        let t = f - i as f32;
        if t < 1e-4 || i + 1 >= self.frames.len() {
            return Some(self.frames[i].clone());
        }
        Some(self.frames[i].iter().zip(&self.frames[i + 1]).map(|(a, b)| a.lerp(*b, t)).collect())
    }
}

/// Per-frame object transforms for rigid-body playback.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct XfCache {
    pub start: i32,
    pub frames: Vec<Transform>,
}

impl XfCache {
    pub fn at(&self, frame: f32) -> Option<Transform> {
        if self.frames.is_empty() {
            return None;
        }
        let f = (frame - self.start as f32).clamp(0.0, (self.frames.len() - 1) as f32);
        let i = f.floor() as usize;
        let t = f - i as f32;
        if t < 1e-4 || i + 1 >= self.frames.len() {
            return Some(self.frames[i]);
        }
        let (a, b) = (self.frames[i], self.frames[i + 1]);
        let q = a.quat().slerp(b.quat(), t);
        Some(Transform { loc: a.loc.lerp(b.loc, t), rot: quat_to_euler(q), scale: a.scale.lerp(b.scale, t) })
    }
}

// ---------------------------------------------------------------- collision shapes

#[derive(Clone, Debug)]
pub enum Shape {
    Sphere { r: f32 },
    Box { h: Vec3 },
    Convex { planes: Vec<(Vec3, f32)>, pts: Vec<Vec3> },
    Mesh { tris: Vec<[Vec3; 3]>, normals: Vec<Vec3>, lo: Vec3, hi: Vec3 },
}

impl Shape {
    /// Signed distance and outward normal at `p` (shape-local coordinates).
    pub fn sdf(&self, p: Vec3) -> (f32, Vec3) {
        self.sdf_hint(p, Vec3::ZERO)
    }

    /// Like `sdf`, but when a point is (almost) equally close to several faces — e.g. the corner of
    /// a box resting exactly flush on another box — pick the face that points toward `hint`
    /// (the direction to the other body), instead of an arbitrary side face.
    pub fn sdf_hint(&self, p: Vec3, hint: Vec3) -> (f32, Vec3) {
        const TIE: f32 = 0.02;
        match self {
            Shape::Box { h } if hint != Vec3::ZERO => {
                let q = p.abs() - *h;
                if q.max(Vec3::ZERO).length_squared() > 0.0 {
                    return self.sdf_hint(p, Vec3::ZERO);
                }
                let mx = q.max_element();
                let mut best = (f32::MIN, 0usize);
                for ax in 0..3 {
                    if q[ax] >= mx - TIE {
                        let sgn = if p[ax] >= 0.0 { 1.0 } else { -1.0 };
                        let score = hint[ax] * sgn;
                        if score > best.0 {
                            best = (score, ax);
                        }
                    }
                }
                let mut n = Vec3::ZERO;
                n[best.1] = if p[best.1] >= 0.0 { 1.0 } else { -1.0 };
                return (q[best.1], n);
            }
            Shape::Convex { planes, .. } if hint != Vec3::ZERO => {
                let mx = planes.iter().map(|(n, d)| n.dot(p) - d).fold(f32::MIN, f32::max);
                if mx > 0.0 {
                    return self.sdf_hint(p, Vec3::ZERO);
                }
                let mut best = (f32::MIN, mx, Vec3::Z);
                for (n, d) in planes {
                    let s = n.dot(p) - d;
                    if s >= mx - TIE {
                        let score = n.dot(hint);
                        if score > best.0 {
                            best = (score, s, *n);
                        }
                    }
                }
                return (best.1, best.2);
            }
            _ => {}
        }
        match self {
            Shape::Sphere { r } => {
                let l = p.length();
                (l - r, if l > 1e-6 { p / l } else { Vec3::Z })
            }
            Shape::Box { h } => {
                let q = p.abs() - *h;
                let outside = q.max(Vec3::ZERO);
                if outside.length_squared() > 0.0 {
                    let n = (outside * p.signum()).normalize_or(Vec3::Z);
                    (outside.length(), n)
                } else {
                    // inside: nearest face
                    let (ax, d) = if q.x >= q.y && q.x >= q.z { (0, q.x) } else if q.y >= q.z { (1, q.y) } else { (2, q.z) };
                    let mut n = Vec3::ZERO;
                    n[ax] = if p[ax] >= 0.0 { 1.0 } else { -1.0 };
                    (d, n)
                }
            }
            Shape::Convex { planes, .. } => {
                let mut best = (f32::MIN, Vec3::Z);
                for (n, d) in planes {
                    let s = n.dot(p) - d;
                    if s > best.0 {
                        best = (s, *n);
                    }
                }
                best
            }
            Shape::Mesh { tris, normals, lo, hi } => {
                let mut best = (f32::MAX, Vec3::Z, Vec3::ZERO);
                // quick reject for far points
                let margin = 1.0;
                if p.cmplt(*lo - Vec3::splat(margin)).any() || p.cmpgt(*hi + Vec3::splat(margin)).any() {
                    // distance to the bounding box is a lower bound of the distance to the surface
                    let q = (*lo - p).max(p - *hi).max(Vec3::ZERO);
                    return (q.length(), q.normalize_or(Vec3::Z));
                }
                for (t, n) in tris.iter().zip(normals) {
                    let q = closest_on_tri(p, t[0], t[1], t[2]);
                    let d2 = (p - q).length_squared();
                    if d2 < best.0 {
                        best = (d2, *n, q);
                    }
                }
                let d = best.0.sqrt();
                let side = (p - best.2).dot(best.1);
                if d < 1e-6 {
                    return (0.0, best.1);
                }
                if side >= 0.0 {
                    (d, ((p - best.2) / d + best.1 * 0.5).normalize_or(best.1))
                } else {
                    (-d, best.1)
                }
            }
        }
    }

    /// Bounding radius around the shape origin.
    pub fn radius(&self) -> f32 {
        match self {
            Shape::Sphere { r } => *r,
            Shape::Box { h } => h.length(),
            Shape::Convex { pts, .. } => pts.iter().map(|p| p.length()).fold(0.0, f32::max),
            Shape::Mesh { lo, hi, .. } => lo.length().max(hi.length()).max((*hi - *lo).length()),
        }
    }

    /// Points used to generate contacts against other shapes.
    pub fn samples(&self) -> Vec<Vec3> {
        match self {
            Shape::Sphere { .. } => vec![],
            Shape::Box { h } => {
                let mut v = vec![];
                for i in 0..8 {
                    v.push(Vec3::new(if i & 1 == 0 { -h.x } else { h.x }, if i & 2 == 0 { -h.y } else { h.y }, if i & 4 == 0 { -h.z } else { h.z }));
                }
                // edge midpoints help edge contacts
                for a in 0..3 {
                    let (b, c) = ((a + 1) % 3, (a + 2) % 3);
                    for sb in [-1.0f32, 1.0] {
                        for sc in [-1.0f32, 1.0] {
                            let mut p = Vec3::ZERO;
                            p[b] = h[b] * sb;
                            p[c] = h[c] * sc;
                            v.push(p);
                        }
                    }
                }
                v
            }
            Shape::Convex { pts, .. } => pts.clone(),
            Shape::Mesh { tris, .. } => {
                let mut s: Vec<Vec3> = tris.iter().flat_map(|t| t.iter().copied()).collect();
                s.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap().then(a.y.partial_cmp(&b.y).unwrap()).then(a.z.partial_cmp(&b.z).unwrap()));
                s.dedup_by(|a, b| a.distance_squared(*b) < 1e-10);
                if s.len() > 256 {
                    let step = s.len() as f32 / 256.0;
                    s = (0..256).map(|i| s[(i as f32 * step) as usize]).collect();
                }
                s
            }
        }
    }

    /// Volume and diagonal inertia for unit density.
    fn mass_props(&self) -> (f32, Vec3) {
        match self {
            Shape::Sphere { r } => {
                let v = 4.0 / 3.0 * std::f32::consts::PI * r * r * r;
                (v, Vec3::splat(0.4 * r * r))
            }
            Shape::Box { h } => {
                let d = *h * 2.0;
                (d.x * d.y * d.z, Vec3::new(d.y * d.y + d.z * d.z, d.x * d.x + d.z * d.z, d.x * d.x + d.y * d.y) / 12.0)
            }
            Shape::Convex { pts, .. } => {
                let (lo, hi) = bounds(pts);
                Shape::Box { h: ((hi - lo) * 0.5).max(Vec3::splat(1e-3)) }.mass_props()
            }
            Shape::Mesh { lo, hi, .. } => Shape::Box { h: ((*hi - *lo) * 0.5).max(Vec3::splat(1e-3)) }.mass_props(),
        }
    }
}

fn bounds(p: &[Vec3]) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for v in p {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    if p.is_empty() {
        (Vec3::ZERO, Vec3::ZERO)
    } else {
        (lo, hi)
    }
}

pub fn closest_on_tri(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    // Ericson, Real-Time Collision Detection 5.1.5
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// Convex hull (incremental). Returns hull vertices and outward planes (normal, offset).
pub fn convex_hull(points: &[Vec3]) -> (Vec<Vec3>, Vec<(Vec3, f32)>) {
    let mut pts: Vec<Vec3> = points.to_vec();
    pts.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap().then(a.y.partial_cmp(&b.y).unwrap()).then(a.z.partial_cmp(&b.z).unwrap()));
    pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-12);
    if pts.len() > 400 {
        // keep extreme points along many directions
        let mut keep = HashSet::new();
        for i in 0..200 {
            let t = i as f32 / 200.0;
            let z = 1.0 - 2.0 * t;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let phi = i as f32 * 2.399_963;
            let d = Vec3::new(r * phi.cos(), r * phi.sin(), z);
            let (mut bi, mut bv) = (0, f32::MIN);
            for (k, p) in pts.iter().enumerate() {
                let v = p.dot(d);
                if v > bv {
                    bv = v;
                    bi = k;
                }
            }
            keep.insert(bi);
        }
        let mut k: Vec<usize> = keep.into_iter().collect();
        k.sort();
        pts = k.into_iter().map(|i| pts[i]).collect();
    }
    let (lo, hi) = bounds(&pts);
    let fallback = || {
        let h = ((hi - lo) * 0.5).max(Vec3::splat(1e-3));
        let c = (hi + lo) * 0.5;
        let planes = vec![(Vec3::X, c.x + h.x), (Vec3::NEG_X, -(c.x - h.x)), (Vec3::Y, c.y + h.y), (Vec3::NEG_Y, -(c.y - h.y)), (Vec3::Z, c.z + h.z), (Vec3::NEG_Z, -(c.z - h.z))];
        let mut v = vec![];
        for i in 0..8 {
            v.push(c + Vec3::new(if i & 1 == 0 { -h.x } else { h.x }, if i & 2 == 0 { -h.y } else { h.y }, if i & 4 == 0 { -h.z } else { h.z }));
        }
        (v, planes)
    };
    if pts.len() < 4 {
        return fallback();
    }
    let eps = 1e-5 * (hi - lo).length().max(1e-3);
    // initial tetrahedron
    let i0 = 0;
    let i1 = (0..pts.len()).max_by(|&a, &b| pts[a].distance_squared(pts[i0]).partial_cmp(&pts[b].distance_squared(pts[i0])).unwrap()).unwrap();
    let line = |p: Vec3| (p - pts[i0]).cross(pts[i1] - pts[i0]).length_squared();
    let i2 = (0..pts.len()).max_by(|&a, &b| line(pts[a]).partial_cmp(&line(pts[b])).unwrap()).unwrap();
    let nrm = (pts[i1] - pts[i0]).cross(pts[i2] - pts[i0]);
    if nrm.length_squared() < eps * eps {
        return fallback();
    }
    let pl = |p: Vec3| (p - pts[i0]).dot(nrm).abs();
    let i3 = (0..pts.len()).max_by(|&a, &b| pl(pts[a]).partial_cmp(&pl(pts[b])).unwrap()).unwrap();
    if pl(pts[i3]) < eps * nrm.length() {
        return fallback();
    }
    let mut faces: Vec<[usize; 3]> = vec![[i0, i1, i2], [i0, i1, i3], [i1, i2, i3], [i0, i2, i3]];
    let centroid = (pts[i0] + pts[i1] + pts[i2] + pts[i3]) / 4.0;
    let orient = |f: &mut [usize; 3], pts: &[Vec3]| {
        let n = (pts[f[1]] - pts[f[0]]).cross(pts[f[2]] - pts[f[0]]);
        if n.dot(pts[f[0]] - centroid) < 0.0 {
            f.swap(1, 2);
        }
    };
    for f in faces.iter_mut() {
        orient(f, &pts);
    }
    for (pi, &p) in pts.iter().enumerate() {
        if [i0, i1, i2, i3].contains(&pi) {
            continue;
        }
        let visible: Vec<usize> = (0..faces.len())
            .filter(|&k| {
                let f = faces[k];
                let n = (pts[f[1]] - pts[f[0]]).cross(pts[f[2]] - pts[f[0]]).normalize_or(Vec3::Z);
                n.dot(p - pts[f[0]]) > eps
            })
            .collect();
        if visible.is_empty() {
            continue;
        }
        // horizon edges: edges of visible faces not shared with another visible face
        let mut edge_count: HashMap<(usize, usize), i32> = HashMap::new();
        for &k in &visible {
            let f = faces[k];
            for e in 0..3 {
                let (a, b) = (f[e], f[(e + 1) % 3]);
                *edge_count.entry((a, b)).or_insert(0) += 1;
            }
        }
        let horizon: Vec<(usize, usize)> = edge_count.keys().filter(|&&(a, b)| !edge_count.contains_key(&(b, a))).copied().collect();
        let vis: HashSet<usize> = visible.into_iter().collect();
        faces = faces.into_iter().enumerate().filter(|(k, _)| !vis.contains(k)).map(|(_, f)| f).collect();
        for (a, b) in horizon {
            faces.push([a, b, pi]);
        }
    }
    let mut used: Vec<usize> = faces.iter().flat_map(|f| f.iter().copied()).collect();
    used.sort();
    used.dedup();
    let verts: Vec<Vec3> = used.iter().map(|&i| pts[i]).collect();
    let mut planes: Vec<(Vec3, f32)> = vec![];
    for f in &faces {
        let n = (pts[f[1]] - pts[f[0]]).cross(pts[f[2]] - pts[f[0]]);
        if n.length_squared() < 1e-20 {
            continue;
        }
        let n = n.normalize();
        let d = n.dot(pts[f[0]]);
        if !planes.iter().any(|(m, e)| m.dot(n) > 0.9999 && (e - d).abs() < eps * 10.0) {
            planes.push((n, d));
        }
    }
    (verts, planes)
}

/// Build a collision shape for an object (in its scaled local space, relative to `center`).
/// Returns (shape, center offset in scaled-local space).
pub fn build_shape(mesh: &Mesh, scale: Vec3, shape: RbShape, active: bool) -> (Shape, Vec3) {
    let pts: Vec<Vec3> = mesh.verts.iter().map(|v| *v * scale).collect();
    let (lo, hi) = bounds(&pts);
    let c = (lo + hi) * 0.5;
    match shape {
        RbShape::Box => (Shape::Box { h: ((hi - lo) * 0.5).max(Vec3::splat(1e-3)) }, c),
        RbShape::Sphere => (Shape::Sphere { r: ((hi - lo).max_element() * 0.5).max(1e-3) }, c),
        RbShape::Mesh if !active => {
            let mut tris = vec![];
            let mut normals = vec![];
            for t in mesh.triangles() {
                let tr = [pts[t[0] as usize] - c, pts[t[1] as usize] - c, pts[t[2] as usize] - c];
                let n = (tr[1] - tr[0]).cross(tr[2] - tr[0]);
                if n.length_squared() < 1e-20 {
                    continue;
                }
                normals.push(n.normalize());
                tris.push(tr);
            }
            (Shape::Mesh { tris, normals, lo: lo - c, hi: hi - c }, c)
        }
        _ => {
            let local: Vec<Vec3> = pts.iter().map(|p| *p - c).collect();
            let (verts, planes) = convex_hull(&local);
            (Shape::Convex { planes, pts: verts }, c)
        }
    }
}

// ---------------------------------------------------------------- rigid body solver

struct Body {
    id: u64,
    dynamic: bool,
    inv_mass: f32,
    inv_inertia: Vec3,
    pos: Vec3,
    rot: Quat,
    v: Vec3,
    w: Vec3,
    /// COM offset in (scaled) local space; origin = pos - rot * com.
    com: Vec3,
    scale: Vec3,
    shape: Shape,
    samples: Vec<Vec3>,
    radius: f32,
    friction: f32,
    restitution: f32,
    lin_damp: f32,
    ang_damp: f32,
    margin: f32,
    still: u32,
    asleep: bool,
}

impl Body {
    fn inv_i_world(&self, x: Vec3) -> Vec3 {
        let r = Mat3::from_quat(self.rot);
        r * (self.inv_inertia * (r.transpose() * x))
    }
    fn vel_at(&self, p: Vec3) -> Vec3 {
        self.v + self.w.cross(p - self.pos)
    }
    fn apply(&mut self, imp: Vec3, p: Vec3) {
        if !self.dynamic {
            return;
        }
        self.v += imp * self.inv_mass;
        self.w += self.inv_i_world((p - self.pos).cross(imp));
    }
    fn to_local(&self, p: Vec3) -> Vec3 {
        self.rot.inverse() * (p - self.pos)
    }
    fn origin_xf(&self) -> Transform {
        Transform { loc: self.pos - self.rot * self.com, rot: quat_to_euler(self.rot), scale: self.scale }
    }
}

struct Contact {
    a: usize,
    b: usize,
    p: Vec3,
    n: Vec3,
    depth: f32,
    jn: f32,
    jt: [f32; 2],
    t: [Vec3; 2],
    bias_v: f32,
    mass_n: f32,
    mass_t: [f32; 2],
    jp: f32,
}

fn tangents(n: Vec3) -> [Vec3; 2] {
    let t1 = if n.x.abs() < 0.57 { Vec3::X.cross(n) } else { Vec3::Y.cross(n) }.normalize();
    [t1, n.cross(t1)]
}

fn collide(bodies: &[Body], a: usize, b: usize, out: &mut Vec<Contact>) {
    let (ba, bb) = (&bodies[a], &bodies[b]);
    if (ba.pos - bb.pos).length() > ba.radius + bb.radius + 0.05 {
        return;
    }
    let margin = ba.margin + bb.margin;
    let mut push = |a: usize, b: usize, p: Vec3, n: Vec3, depth: f32, out: &mut Vec<Contact>| {
        out.push(Contact { a, b, p, n, depth, jn: 0.0, jt: [0.0; 2], t: tangents(n), bias_v: 0.0, mass_n: 0.0, mass_t: [0.0; 2], jp: 0.0 });
    };
    match (&ba.shape, &bb.shape) {
        (Shape::Sphere { r: ra }, Shape::Sphere { r: rb }) => {
            let d = ba.pos - bb.pos;
            let l = d.length();
            if l < ra + rb + margin {
                let n = if l > 1e-6 { d / l } else { Vec3::Z };
                push(a, b, bb.pos + n * *rb, n, ra + rb - l, out);
            }
            return;
        }
        _ => {}
    }
    // spheres against anything: center vs other's SDF
    for (s, o, flip) in [(a, b, false), (b, a, true)] {
        let (bs, bo) = (&bodies[s], &bodies[o]);
        if let Shape::Sphere { r } = bs.shape {
            if matches!(bo.shape, Shape::Sphere { .. }) {
                continue;
            }
            let (d, nl) = bo.shape.sdf(bo.to_local(bs.pos));
            let d = d - r;
            if d < margin {
                let n = bo.rot * nl;
                let p = bs.pos - n * r;
                let (ca, cb, cn) = if flip { (o, s, -n) } else { (s, o, n) };
                push(ca, cb, p, cn, -d, out);
            }
        }
    }
    // sample points of each against the other's SDF
    for (s, o, flip) in [(a, b, false), (b, a, true)] {
        let (bs, bo) = (&bodies[s], &bodies[o]);
        if matches!(bs.shape, Shape::Sphere { .. }) {
            continue;
        }
        if matches!(bs.shape, Shape::Mesh { .. }) && matches!(bo.shape, Shape::Mesh { .. }) {
            continue;
        }
        let hint = (bo.rot.inverse() * (bs.pos - bo.pos)).normalize_or_zero();
        for sp in &bs.samples {
            let pw = bs.pos + bs.rot * *sp;
            let (d, nl) = bo.shape.sdf_hint(bo.to_local(pw), hint);
            if d < margin && d > -bo.radius.max(0.25) {
                let n = bo.rot * nl;
                let (ca, cb, cn) = if flip { (o, s, -n) } else { (s, o, n) };
                push(ca, cb, pw, cn, -d, out);
            }
        }
    }
}

/// Result of a rigid body simulation: per object, transforms for frame_start..=frame_end.
pub type RigidResult = HashMap<u64, Vec<Transform>>;

fn shape_mesh(o: &crate::scene::Object) -> Option<Mesh> {
    crate::eval::base_mesh(&o.data).map(|m| m.with_shape_keys().into_owned())
}

/// Simulate all rigid bodies between `start` and `end` (inclusive).
pub fn simulate_rigid(scene: &Scene, start: i32, end: i32) -> RigidResult {
    let world = &scene.physics;
    let sub = world.substeps.clamp(1, 100) as usize;
    let iters = world.iterations.clamp(1, 100) as usize;
    let dt = 1.0 / scene.fps.max(1.0) / sub as f32;
    let ev0 = crate::eval::evaluate(scene, Some(start as f32), false);
    let mut bodies: Vec<Body> = vec![];
    for o in &scene.objects {
        let Some(rb) = &o.rigid_body else { continue };
        let Some(mesh) = shape_mesh(o) else { continue };
        if mesh.verts.is_empty() {
            continue;
        }
        let wm = ev0.world.get(&o.id).copied().unwrap_or(Mat4::IDENTITY);
        let (scale, rot, loc) = wm.to_scale_rotation_translation();
        let dynamic = rb.kind == RbType::Active;
        let (shape, com) = build_shape(&mesh, scale.abs(), rb.shape, dynamic);
        let (vol, inertia_unit) = shape.mass_props();
        let mass = rb.mass.max(1e-4);
        let _ = vol;
        let inertia = inertia_unit * mass;
        let samples = shape.samples();
        bodies.push(Body {
            id: o.id,
            dynamic,
            inv_mass: if dynamic { 1.0 / mass } else { 0.0 },
            inv_inertia: if dynamic { Vec3::ONE / inertia.max(Vec3::splat(1e-6)) } else { Vec3::ZERO },
            pos: loc + rot * com,
            rot,
            v: if dynamic { rb.initial_velocity } else { Vec3::ZERO },
            w: Vec3::ZERO,
            com,
            scale,
            radius: shape.radius() + rb.margin,
            shape,
            samples,
            friction: rb.friction.max(0.0),
            restitution: rb.restitution.clamp(0.0, 1.0),
            lin_damp: rb.linear_damping.clamp(0.0, 1.0),
            ang_damp: rb.angular_damping.clamp(0.0, 1.0),
            margin: rb.margin.max(0.0),
            still: 0,
            asleep: false,
        });
    }
    let kinematic: Vec<bool> = bodies.iter().map(|b| scene.object(b.id).and_then(|o| o.rigid_body.as_ref()).map(|r| r.kinematic).unwrap_or(false)).collect();
    // 0.5.0 rigid-body constraints (fixed / point / hinge) placed on any object (usually an empty)
    let mut joints: Vec<Joint> = build_joints(scene, &ev0, &bodies);
    for j in &joints {
        for k in [j.a, j.b].into_iter().flatten() {
            bodies[k].still = 0;
        }
    }
    let mut out: RigidResult = HashMap::new();
    for b in &bodies {
        out.insert(b.id, vec![b.origin_xf()]);
    }
    let n = bodies.len();
    for frame in (start + 1)..=end {
        // animated passive bodies: target transform at this frame
        let kin_targets: HashMap<usize, (Vec3, Quat)> = if kinematic.iter().any(|k| *k) {
            let ev = crate::eval::evaluate(scene, Some(frame as f32), false);
            bodies
                .iter()
                .enumerate()
                .filter(|(i, _)| kinematic[*i])
                .filter_map(|(i, b)| ev.world.get(&b.id).map(|w| (i, w.to_scale_rotation_translation())))
                .map(|(i, (_, r, t))| (i, (t + r * bodies[i].com, r)))
                .collect()
        } else {
            HashMap::new()
        };
        let kin_start: HashMap<usize, (Vec3, Quat)> = kin_targets.keys().map(|&i| (i, (bodies[i].pos, bodies[i].rot))).collect();
        for s in 0..sub {
            // kinematic bodies move along their animation; give them velocity for friction
            for (&i, &(tp, tr)) in &kin_targets {
                let (sp, sr) = kin_start[&i];
                let t1 = (s + 1) as f32 / sub as f32;
                let np = sp.lerp(tp, t1);
                let nr = sr.slerp(tr, t1);
                let b = &mut bodies[i];
                b.v = (np - b.pos) / dt;
                let dq = nr * b.rot.inverse();
                let (axis, ang) = dq.to_axis_angle();
                b.w = if ang.is_finite() { axis * (if ang > std::f32::consts::PI { ang - 2.0 * std::f32::consts::PI } else { ang }) / dt } else { Vec3::ZERO };
            }
            for b in bodies.iter_mut() {
                if b.dynamic && !b.asleep {
                    b.v += world.gravity * dt;
                    b.v *= (1.0 - b.lin_damp).powf(dt);
                    b.w *= (1.0 - b.ang_damp).powf(dt);
                }
            }
            let mut contacts: Vec<Contact> = vec![];
            for a in 0..n {
                for b in (a + 1)..n {
                    if !bodies[a].dynamic && !bodies[b].dynamic {
                        continue;
                    }
                    if (bodies[a].asleep || !bodies[a].dynamic) && (bodies[b].asleep || !bodies[b].dynamic) {
                        continue;
                    }
                    collide(&bodies, a, b, &mut contacts);
                }
            }
            // wake sleepers touched by awake dynamic bodies
            for c in &contacts {
                let (aa, bb) = (bodies[c.a].asleep, bodies[c.b].asleep);
                if aa != bb {
                    let other = if aa { c.b } else { c.a };
                    if bodies[other].dynamic && (bodies[other].v.length() > 0.3 || bodies[other].w.length() > 0.5) {
                        let k = if aa { c.a } else { c.b };
                        bodies[k].asleep = false;
                        bodies[k].still = 0;
                    }
                }
            }
            // prepare
            for c in contacts.iter_mut() {
                let (ba, bb) = (&bodies[c.a], &bodies[c.b]);
                let ra = c.p - ba.pos;
                let rb = c.p - bb.pos;
                let k = |d: Vec3| -> f32 {
                    let mut k = 0.0;
                    if ba.dynamic && !ba.asleep {
                        k += ba.inv_mass + d.dot(ba.inv_i_world(ra.cross(d)).cross(ra));
                    }
                    if bb.dynamic && !bb.asleep {
                        k += bb.inv_mass + d.dot(bb.inv_i_world(rb.cross(d)).cross(rb));
                    }
                    if k > 1e-9 { 1.0 / k } else { 0.0 }
                };
                c.mass_n = k(c.n);
                c.mass_t = [k(c.t[0]), k(c.t[1])];
                let vn = (ba.vel_at(c.p) - bb.vel_at(c.p)).dot(c.n);
                let e = ba.restitution.max(bb.restitution);
                c.bias_v = if vn < -0.5 { -e * vn } else { 0.0 };
            }
            let mu = |c: &Contact, bodies: &[Body]| (bodies[c.a].friction * bodies[c.b].friction).sqrt();
            // velocity iterations
            for _ in 0..iters {
                for ci in 0..contacts.len() {
                    let (a, b) = (contacts[ci].a, contacts[ci].b);
                    let c = &contacts[ci];
                    let (sa, sb) = (bodies[a].asleep, bodies[b].asleep);
                    let va = if sa { Vec3::ZERO } else { bodies[a].vel_at(c.p) };
                    let vb = if sb { Vec3::ZERO } else { bodies[b].vel_at(c.p) };
                    let dv = va - vb;
                    let vn = dv.dot(c.n);
                    let mut dj = c.mass_n * (-vn + c.bias_v);
                    let old = c.jn;
                    let newj = (old + dj).max(0.0);
                    dj = newj - old;
                    let (p, n) = (c.p, c.n);
                    contacts[ci].jn = newj;
                    if !sa {
                        bodies[a].apply(n * dj, p);
                    }
                    if !sb {
                        bodies[b].apply(-n * dj, p);
                    }
                    // friction
                    let m = mu(&contacts[ci], &bodies);
                    for k in 0..2 {
                        let c = &contacts[ci];
                        let t = c.t[k];
                        let va = if sa { Vec3::ZERO } else { bodies[a].vel_at(p) };
                        let vb = if sb { Vec3::ZERO } else { bodies[b].vel_at(p) };
                        let vt = (va - vb).dot(t);
                        let lim = m * c.jn;
                        let old = c.jt[k];
                        let newj = (old - c.mass_t[k] * vt).clamp(-lim, lim);
                        let dj = newj - old;
                        contacts[ci].jt[k] = newj;
                        if !sa {
                            bodies[a].apply(t * dj, p);
                        }
                        if !sb {
                            bodies[b].apply(-t * dj, p);
                        }
                    }
                }
            }
            // joints keep their bodies awake
            for j in &joints {
                for k in [j.a, j.b].into_iter().flatten() {
                    if bodies[k].dynamic {
                        bodies[k].asleep = false;
                        bodies[k].still = 0;
                    }
                }
            }
            for _ in 0..iters {
                solve_joints(&mut bodies, &mut joints, dt);
            }
            // integrate
            for (i, b) in bodies.iter_mut().enumerate() {
                if kinematic[i] {
                    b.pos += b.v * dt;
                    let wq = Quat::from_xyzw(b.w.x, b.w.y, b.w.z, 0.0) * b.rot;
                    b.rot = (b.rot + wq * (0.5 * dt)).normalize();
                    continue;
                }
                if !b.dynamic || b.asleep {
                    continue;
                }
                b.pos += b.v * dt;
                let wq = Quat::from_xyzw(b.w.x, b.w.y, b.w.z, 0.0) * b.rot;
                b.rot = (b.rot + wq * (0.5 * dt)).normalize();
            }
            // position correction (split impulse: moves positions only, keeps velocities)
            let slop = 0.002;
            for _ in 0..3 {
                for c in &contacts {
                    let (ba, bb) = (&bodies[c.a], &bodies[c.b]);
                    let wa = if ba.dynamic && !ba.asleep { ba.inv_mass } else { 0.0 };
                    let wb = if bb.dynamic && !bb.asleep { bb.inv_mass } else { 0.0 };
                    if wa + wb <= 0.0 {
                        continue;
                    }
                    // re-measure depth along the normal from the stored contact (linear estimate)
                    let corr = ((c.depth - slop).max(0.0) * 0.2) / (wa + wb) / 3.0;
                    if corr <= 0.0 {
                        continue;
                    }
                    let (n, a, b) = (c.n, c.a, c.b);
                    bodies[a].pos += n * corr * wa;
                    bodies[b].pos -= n * corr * wb;
                }
            }
            for c in &contacts {
                let _ = c.jp;
            }
            // sleeping
            for b in bodies.iter_mut() {
                if !b.dynamic || b.asleep {
                    continue;
                }
                if b.v.length() < 0.06 && b.w.length() < 0.08 {
                    b.still += 1;
                    if b.still as f32 * dt > 0.6 {
                        b.asleep = true;
                        b.v = Vec3::ZERO;
                        b.w = Vec3::ZERO;
                    }
                } else {
                    b.still = 0;
                }
            }
        }
        for b in &bodies {
            let mut xf = b.origin_xf();
            let list = out.get_mut(&b.id).unwrap();
            if let Some(prev) = list.last() {
                xf.rot = compatible_euler(xf.rot, prev.rot);
            }
            list.push(xf);
        }
    }
    // express in parent space when parented
    for o in &scene.objects {
        if let (Some(p), Some(list)) = (o.parent, out.get_mut(&o.id)) {
            if let Some(pw) = ev0.world.get(&p) {
                let inv = pw.inverse();
                for xf in list.iter_mut() {
                    let prev = xf.rot;
                    *xf = Transform::from_matrix(inv * xf.matrix());
                    xf.rot = compatible_euler(xf.rot, prev);
                }
            }
        }
    }
    out
}

/// Euler angles equivalent to `e` that are closest to `prev` (avoids flips in keyframes).
pub fn compatible_euler(e: Vec3, prev: Vec3) -> Vec3 {
    use std::f32::consts::PI;
    let wrap = |mut a: f32, p: f32| {
        while a - p > PI {
            a -= 2.0 * PI;
        }
        while a - p < -PI {
            a += 2.0 * PI;
        }
        a
    };
    let c1 = Vec3::new(wrap(e.x, prev.x), wrap(e.y, prev.y), wrap(e.z, prev.z));
    let alt = Vec3::new(e.x + PI, PI - e.y, e.z + PI);
    let c2 = Vec3::new(wrap(alt.x, prev.x), wrap(alt.y, prev.y), wrap(alt.z, prev.z));
    if (c2 - prev).length_squared() < (c1 - prev).length_squared() { c2 } else { c1 }
}

// ---------------------------------------------------------------- cloth / soft body (PBD)

struct Collision {
    shape: Shape,
    /// world matrix (rigid part) per frame, from start..=end
    frames: Vec<(Vec3, Quat)>,
    thickness: f32,
    friction: f32,
}

fn colliders(scene: &Scene, start: i32, end: i32, exclude: u64) -> Vec<Collision> {
    let mut out = vec![];
    let ids: Vec<u64> = scene.objects.iter().filter(|o| o.id != exclude && o.collision.is_some() && o.visible).map(|o| o.id).collect();
    if ids.is_empty() {
        return out;
    }
    let mut frames: HashMap<u64, Vec<(Vec3, Quat, Vec3)>> = HashMap::new();
    for f in start..=end {
        let ev = crate::eval::evaluate(scene, Some(f as f32), false);
        for id in &ids {
            let w = ev.world.get(id).copied().unwrap_or(Mat4::IDENTITY);
            let (s, r, t) = w.to_scale_rotation_translation();
            frames.entry(*id).or_default().push((t, r, s));
        }
    }
    for id in ids {
        let o = scene.object(id).unwrap();
        let c = o.collision.clone().unwrap();
        let Some(mesh) = shape_mesh(o) else { continue };
        let fr = &frames[&id];
        let scale = fr[0].2.abs();
        let (shape, com) = build_shape(&mesh, scale, c.shape, false);
        out.push(Collision { shape, frames: fr.iter().map(|(t, r, _)| (*t + *r * com, *r)).collect(), thickness: c.thickness.max(0.0), friction: c.friction });
    }
    out
}

struct Spring {
    a: usize,
    b: usize,
    rest: f32,
    k: f32,
}

fn polar_rotation(a: Mat3, mut q: Quat) -> Quat {
    // Müller et al. 2016, "A Robust Method to Extract the Rotational Part of Deformations"
    for _ in 0..20 {
        let r = Mat3::from_quat(q);
        let num = r.x_axis.cross(a.x_axis) + r.y_axis.cross(a.y_axis) + r.z_axis.cross(a.z_axis);
        let den = (r.x_axis.dot(a.x_axis) + r.y_axis.dot(a.y_axis) + r.z_axis.dot(a.z_axis)).abs() + 1e-9;
        let w = num / den;
        let ang = w.length();
        if ang < 1e-9 {
            break;
        }
        q = (Quat::from_axis_angle(w / ang, ang) * q).normalize();
    }
    q
}

/// Simulate one cloth / soft body object. Returns object-local vertex positions per frame.
pub fn simulate_soft(scene: &Scene, id: u64, start: i32, end: i32) -> Result<PointCache, String> {
    let o = scene.object(id).ok_or("no object")?;
    let st = o.softbody.clone().ok_or("object has no cloth / soft body")?;
    let mesh = match &o.data {
        ObjectData::Mesh(m) => m.with_shape_keys().into_owned(),
        _ => return Err("cloth / soft body needs a mesh object".into()),
    };
    let n = mesh.verts.len();
    if n == 0 {
        return Err("empty mesh".into());
    }
    let sub = scene.physics.substeps.clamp(1, 100) as usize;
    let dt = 1.0 / scene.fps.max(1.0) / sub as f32;
    let gravity = scene.physics.gravity;
    // object world matrix per frame (pinned verts follow it)
    let mut obj_w: Vec<Mat4> = vec![];
    for f in start..=end {
        let ev = crate::eval::evaluate(scene, Some(f as f32), false);
        obj_w.push(ev.world.get(&id).copied().unwrap_or(Mat4::IDENTITY));
    }
    let cols = colliders(scene, start, end, id);
    let rest_local = mesh.verts.clone();
    let mut x: Vec<Vec3> = rest_local.iter().map(|p| obj_w[0].transform_point3(*p)).collect();
    let rest_world = x.clone();
    let mut v = vec![Vec3::ZERO; n];
    let pinned: HashSet<usize> = st.pinned.iter().map(|&i| i as usize).filter(|&i| i < n).collect();
    let inv_m: Vec<f32> = (0..n).map(|i| if pinned.contains(&i) { 0.0 } else { 1.0 / st.mass.max(1e-4) }).collect();
    // springs
    let iters = st.iterations.clamp(1, 50) as usize;
    let per_iter = |k: f32| 1.0 - (1.0 - k.clamp(0.0, 1.0)).powf(1.0 / iters as f32);
    let mut springs: Vec<Spring> = vec![];
    let mut seen = HashSet::new();
    let mut add = |a: u32, b: u32, k: f32, springs: &mut Vec<Spring>| {
        if a == b || k <= 0.0 || !seen.insert(ek(a, b)) {
            return;
        }
        let rest = rest_world[a as usize].distance(rest_world[b as usize]);
        springs.push(Spring { a: a as usize, b: b as usize, rest, k: per_iter(k) });
    };
    for e in mesh.edges() {
        add(e.0, e.1, st.stiffness, &mut springs);
    }
    for f in &mesh.faces {
        let m = f.v.len();
        if m == 4 {
            add(f.v[0], f.v[2], st.shear, &mut springs);
            add(f.v[1], f.v[3], st.shear, &mut springs);
        } else if m > 4 {
            for i in 0..m {
                add(f.v[i], f.v[(i + 2) % m], st.shear, &mut springs);
            }
        }
    }
    // bending: opposite vertices of faces sharing an edge
    for (e, fl) in mesh.edge_faces() {
        if fl.len() != 2 {
            continue;
        }
        let opp = |fi: usize| -> Option<u32> {
            let f = &mesh.faces[fi];
            f.v.iter().copied().filter(|&q| q != e.0 && q != e.1).max_by(|&p, &q| {
                let c = (rest_world[e.0 as usize] + rest_world[e.1 as usize]) * 0.5;
                rest_world[p as usize].distance(c).partial_cmp(&rest_world[q as usize].distance(c)).unwrap()
            })
        };
        if let (Some(a), Some(b)) = (opp(fl[0].0), opp(fl[1].0)) {
            add(a, b, st.bending, &mut springs);
        }
    }
    // shape matching data (soft body)
    let soft = st.kind == SoftKind::SoftBody;
    let goal_k = if soft { per_iter(st.goal) } else { 0.0 };
    let rest_c = rest_local.iter().copied().sum::<Vec3>() / n as f32;
    let q_rest: Vec<Vec3> = rest_local.iter().map(|p| *p - rest_c).collect();
    let rest_volume = mesh_volume(&rest_world, &mesh);
    let mut rot_guess = Quat::IDENTITY;
    let mut cache = PointCache { start, frames: vec![rest_local.clone()] };
    let damp = (1.0 - st.damping.clamp(0.0, 1.0)).powf(dt * 10.0);
    let tris = mesh.triangles();
    for fi in 0..(end - start).max(0) as usize {
        let (w0, w1) = (obj_w[fi], obj_w[fi + 1]);
        for s in 0..sub {
            let t = (s + 1) as f32 / sub as f32;
            // pinned targets: blend the object's world matrix across the frame
            let (s0, r0, t0) = w0.to_scale_rotation_translation();
            let (s1, r1, t1) = w1.to_scale_rotation_translation();
            let wm = Mat4::from_scale_rotation_translation(s0.lerp(s1, t), r0.slerp(r1, t), t0.lerp(t1, t));
            let mut p: Vec<Vec3> = x.clone();
            for i in 0..n {
                if inv_m[i] == 0.0 {
                    p[i] = wm.transform_point3(rest_local[i]);
                } else {
                    v[i] += gravity * dt;
                    v[i] *= damp;
                    p[i] = x[i] + v[i] * dt;
                }
            }
            for _ in 0..iters {
                for sp in &springs {
                    let (wa, wb) = (inv_m[sp.a], inv_m[sp.b]);
                    if wa + wb == 0.0 {
                        continue;
                    }
                    let d = p[sp.a] - p[sp.b];
                    let l = d.length();
                    if l < 1e-9 {
                        continue;
                    }
                    let c = (l - sp.rest) / l * sp.k / (wa + wb);
                    p[sp.a] -= d * (c * wa);
                    p[sp.b] += d * (c * wb);
                }
                if soft && goal_k > 0.0 {
                    let cm = p.iter().copied().sum::<Vec3>() / n as f32;
                    let mut apq = Mat3::ZERO;
                    for i in 0..n {
                        let pi = p[i] - cm;
                        let qi = wm.transform_vector3(q_rest[i]);
                        apq += Mat3::from_cols(pi * qi.x, pi * qi.y, pi * qi.z);
                    }
                    rot_guess = polar_rotation(apq, rot_guess);
                    for i in 0..n {
                        if inv_m[i] == 0.0 {
                            continue;
                        }
                        let g = cm + rot_guess * wm.transform_vector3(q_rest[i]);
                        let d = g - p[i];
                        p[i] += d * goal_k;
                    }
                }
                if soft && st.pressure > 0.0 && rest_volume.abs() > 1e-8 {
                    let vol = mesh_volume(&p, &mesh);
                    let mut grads = vec![Vec3::ZERO; n];
                    for t in &tris {
                        let (a, b, c) = (p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]);
                        grads[t[0] as usize] += b.cross(c) / 6.0;
                        grads[t[1] as usize] += c.cross(a) / 6.0;
                        grads[t[2] as usize] += a.cross(b) / 6.0;
                    }
                    let denom: f32 = (0..n).map(|i| inv_m[i] * grads[i].length_squared()).sum();
                    if denom > 1e-12 {
                        let lambda = -(vol - rest_volume) / denom * st.pressure.clamp(0.0, 1.0);
                        for i in 0..n {
                            p[i] += grads[i] * (lambda * inv_m[i]);
                        }
                    }
                }
            }
            // collisions
            for c in &cols {
                let (pa, ra) = c.frames[fi];
                let (pb, rb) = c.frames[fi + 1];
                let cp = pa.lerp(pb, t);
                let cr = ra.slerp(rb, t);
                let cprev = pa.lerp(pb, s as f32 / sub as f32);
                let inv = cr.inverse();
                let reach = st.collision_distance + c.thickness;
                let radius = c.shape.radius() + reach + 0.1;
                for i in 0..n {
                    if inv_m[i] == 0.0 || (p[i] - cp).length() > radius {
                        continue;
                    }
                    let (d, nl) = c.shape.sdf(inv * (p[i] - cp));
                    if d < reach && d > -c.shape.radius().max(0.2) {
                        let nw = cr * nl;
                        p[i] += nw * (reach - d);
                        // friction: cancel part of the tangential motion relative to the collider
                        let coll_move = cp - cprev;
                        let mv = (p[i] - x[i]) - coll_move;
                        let tang = mv - nw * mv.dot(nw);
                        let mu = (st.friction * c.friction).sqrt().clamp(0.0, 1.0);
                        p[i] -= tang * mu;
                    }
                }
            }
            for i in 0..n {
                if inv_m[i] != 0.0 {
                    v[i] = (p[i] - x[i]) / dt;
                }
                x[i] = p[i];
            }
        }
        let inv = w1.inverse();
        cache.frames.push(x.iter().map(|p| inv.transform_point3(*p)).collect());
    }
    Ok(cache)
}

fn mesh_volume(p: &[Vec3], m: &Mesh) -> f32 {
    m.triangles().iter().map(|t| p[t[0] as usize].dot(p[t[1] as usize].cross(p[t[2] as usize])) / 6.0).sum()
}

// ---------------------------------------------------------------- scene-level operations

pub struct SimReport {
    pub rigid_bodies: usize,
    pub soft_bodies: usize,
    pub frames: usize,
}

/// Run every simulation in the scene for start..=end and store the results in the caches.
pub fn simulate_scene(scene: &mut Scene, start: Option<i32>, end: Option<i32>) -> Result<SimReport, String> {
    let start = start.unwrap_or(scene.frame_start);
    let end = end.unwrap_or(scene.frame_end).max(start);
    if end - start > 5000 {
        return Err("frame range too long (max 5000 frames)".into());
    }
    // simulate from a scene without old caches so playback doesn't feed back into the sim
    let mut clean = scene.clone();
    for o in clean.objects.iter_mut() {
        o.xf_cache = None;
        o.sim_cache = None;
    }
    let rig = simulate_rigid(&clean, start, end);
    let mut nr = 0;
    for (id, frames) in rig {
        let Some(o) = scene.object_mut(id) else { continue };
        if o.rigid_body.as_ref().map(|r| r.kind == RbType::Active).unwrap_or(false) {
            o.xf_cache = Some(XfCache { start, frames });
            nr += 1;
        } else {
            o.xf_cache = None;
        }
    }
    // soft bodies collide with the (now simulated) rigid bodies when those are colliders too
    let mut with_rigid = clean.clone();
    for o in with_rigid.objects.iter_mut() {
        o.xf_cache = scene.objects.iter().find(|x| x.id == o.id).and_then(|x| x.xf_cache.clone());
    }
    let soft_ids: Vec<u64> = scene.objects.iter().filter(|o| o.softbody.is_some()).map(|o| o.id).collect();
    let mut ns = 0;
    for id in soft_ids {
        let c = simulate_soft(&with_rigid, id, start, end)?;
        scene.object_mut(id).unwrap().sim_cache = Some(c);
        ns += 1;
    }
    Ok(SimReport { rigid_bodies: nr, soft_bodies: ns, frames: (end - start + 1) as usize })
}

pub fn free_caches(scene: &mut Scene) -> usize {
    let mut n = 0;
    for o in scene.objects.iter_mut() {
        if o.xf_cache.take().is_some() {
            n += 1;
        }
        if o.sim_cache.take().is_some() {
            n += 1;
        }
    }
    n
}

/// Convert rigid-body caches into location/rotation keyframes (like Blender's "Bake to Keyframes").
/// The rigid body settings are removed from the baked objects afterwards, as in Blender.
pub fn bake_rigid_to_keyframes(scene: &mut Scene, step: usize) -> Result<usize, String> {
    let step = step.max(1);
    let ids: Vec<u64> = scene.objects.iter().filter(|o| o.xf_cache.is_some()).map(|o| o.id).collect();
    if ids.is_empty() {
        return Err("nothing simulated yet: run physics simulate first".into());
    }
    let mut keys = 0;
    for id in &ids {
        let cache = scene.object(*id).unwrap().xf_cache.clone().unwrap();
        let last = cache.frames.len() - 1;
        for (k, xf) in cache.frames.iter().enumerate() {
            if k % step != 0 && k != last {
                continue;
            }
            let f = (cache.start + k as i32) as f32;
            scene.object_mut(*id).unwrap().xf = *xf;
            keys += crate::anim::insert_keyframe(scene, *id, None, &[crate::anim::Channel::Location, crate::anim::Channel::Rotation], f, crate::anim::Interp::Linear)?;
        }
        let o = scene.object_mut(*id).unwrap();
        o.xf = cache.frames[0];
        o.xf_cache = None;
        o.rigid_body = None;
    }
    Ok(keys)
}

/// Freeze the cloth / soft body shape at `frame` into the mesh (like applying the modifier).
pub fn apply_soft_frame(scene: &mut Scene, id: u64, frame: f32) -> Result<(), String> {
    let o = scene.object_mut(id).ok_or("no object")?;
    let pts = o.sim_cache.as_ref().and_then(|c| c.at(frame)).ok_or("no simulation cache")?;
    let m = o.mesh_mut().ok_or("not a mesh")?;
    if m.verts.len() != pts.len() {
        return Err("cache does not match the mesh".into());
    }
    m.verts = pts;
    o.sim_cache = None;
    o.softbody = None;
    Ok(())
}

// ---------------------------------------------------------------- 0.5.0 joints

struct Joint {
    kind: crate::v5::forces::RbJointKind,
    /// body indices (None = the world)
    a: Option<usize>,
    b: Option<usize>,
    /// anchor in each body's local frame (or world point for the world)
    la: Vec3,
    lb: Vec3,
    /// hinge axis in each body's local frame (world axis for the world)
    axa: Vec3,
    axb: Vec3,
    /// relative rotation at rest: inv(rot_a) * rot_b
    rel: Quat,
    breaking: f32,
    broken: bool,
}

fn build_joints(scene: &Scene, ev0: &crate::eval::Evaluated, bodies: &[Body]) -> Vec<Joint> {
    let mut out = vec![];
    for o in &scene.objects {
        let Some(c) = o.ext5.as_ref().and_then(|e| e.rb_constraint.clone()) else { continue };
        let w = ev0.world.get(&o.id).copied().unwrap_or(Mat4::IDENTITY);
        let pivot = w.transform_point3(Vec3::ZERO);
        let axis = w.transform_vector3(Vec3::Z).normalize_or(Vec3::Z);
        let find = |id: Option<u64>| id.and_then(|i| bodies.iter().position(|b| b.id == i));
        let (a, b) = (find(c.object1), find(c.object2));
        if a.is_none() && b.is_none() {
            continue;
        }
        let local = |k: Option<usize>, p: Vec3| k.map(|k| bodies[k].rot.inverse() * (p - bodies[k].pos)).unwrap_or(p);
        let laxis = |k: Option<usize>, v: Vec3| k.map(|k| bodies[k].rot.inverse() * v).unwrap_or(v);
        let ra = a.map(|k| bodies[k].rot).unwrap_or(Quat::IDENTITY);
        let rb = b.map(|k| bodies[k].rot).unwrap_or(Quat::IDENTITY);
        out.push(Joint { kind: c.kind, a, b, la: local(a, pivot), lb: local(b, pivot), axa: laxis(a, axis), axb: laxis(b, axis), rel: ra.inverse() * rb, breaking: c.breaking_threshold, broken: false });
    }
    out
}

fn solve_joints(bodies: &mut [Body], joints: &mut [Joint], dt: f32) {
    use crate::v5::forces::RbJointKind;
    let beta = 0.2 / dt;
    for j in joints.iter_mut() {
        if j.broken {
            continue;
        }
        let (pa, ra) = match j.a {
            Some(k) => {
                let r = bodies[k].rot * j.la;
                (bodies[k].pos + r, r)
            }
            None => (j.la, Vec3::ZERO),
        };
        let (pb, rb) = match j.b {
            Some(k) => {
                let r = bodies[k].rot * j.lb;
                (bodies[k].pos + r, r)
            }
            None => (j.lb, Vec3::ZERO),
        };
        let err = pa - pb;
        let mut total = 0.0;
        // point constraint, one axis at a time
        for d in [Vec3::X, Vec3::Y, Vec3::Z] {
            let va = j.a.map(|k| bodies[k].vel_at(pa)).unwrap_or(Vec3::ZERO);
            let vb = j.b.map(|k| bodies[k].vel_at(pb)).unwrap_or(Vec3::ZERO);
            let mut kk = 0.0;
            if let Some(k) = j.a {
                let b = &bodies[k];
                if b.dynamic {
                    kk += b.inv_mass + d.dot(b.inv_i_world(ra.cross(d)).cross(ra));
                }
            }
            if let Some(k) = j.b {
                let b = &bodies[k];
                if b.dynamic {
                    kk += b.inv_mass + d.dot(b.inv_i_world(rb.cross(d)).cross(rb));
                }
            }
            if kk <= 1e-9 {
                continue;
            }
            let lambda = -((va - vb).dot(d) + beta * err.dot(d)) / kk;
            total += lambda.abs();
            if let Some(k) = j.a {
                bodies[k].apply(d * lambda, pa);
            }
            if let Some(k) = j.b {
                bodies[k].apply(-d * lambda, pb);
            }
        }
        // angular part
        let rot_a = j.a.map(|k| bodies[k].rot).unwrap_or(Quat::IDENTITY);
        let rot_b = j.b.map(|k| bodies[k].rot).unwrap_or(Quat::IDENTITY);
        let axes: Vec<(Vec3, f32)> = match j.kind {
            RbJointKind::Point => vec![],
            RbJointKind::Fixed => {
                // rotation error: target rot_b = rot_a * rel
                let q = (rot_a * j.rel) * rot_b.inverse();
                let (ax, ang) = q.to_axis_angle();
                let ang = if ang > std::f32::consts::PI { ang - 2.0 * std::f32::consts::PI } else { ang };
                let e = if ang.is_finite() { ax * ang } else { Vec3::ZERO };
                [Vec3::X, Vec3::Y, Vec3::Z].iter().map(|d| (*d, -e.dot(*d))).collect()
            }
            RbJointKind::Hinge => {
                let wa = j.a.map(|_| rot_a * j.axa).unwrap_or(j.axa);
                let wb = j.b.map(|_| rot_b * j.axb).unwrap_or(j.axb);
                let e = wb.cross(wa);
                let t1 = wa.any_orthonormal_vector();
                let t2 = wa.cross(t1);
                vec![(t1, -e.dot(t1)), (t2, -e.dot(t2))]
            }
        };
        for (d, e) in axes {
            let wa = j.a.map(|k| bodies[k].w).unwrap_or(Vec3::ZERO);
            let wb = j.b.map(|k| bodies[k].w).unwrap_or(Vec3::ZERO);
            let mut kk = 0.0;
            if let Some(k) = j.a {
                if bodies[k].dynamic {
                    kk += d.dot(bodies[k].inv_i_world(d));
                }
            }
            if let Some(k) = j.b {
                if bodies[k].dynamic {
                    kk += d.dot(bodies[k].inv_i_world(d));
                }
            }
            if kk <= 1e-9 {
                continue;
            }
            let lambda = -((wa - wb).dot(d) - beta * e) / kk;
            total += lambda.abs();
            if let Some(k) = j.a {
                if bodies[k].dynamic {
                    let dw = bodies[k].inv_i_world(d * lambda);
                    bodies[k].w += dw;
                }
            }
            if let Some(k) = j.b {
                if bodies[k].dynamic {
                    let dw = bodies[k].inv_i_world(-d * lambda);
                    bodies[k].w += dw;
                }
            }
        }
        if j.breaking > 0.0 && total > j.breaking {
            j.broken = true;
        }
    }
}
