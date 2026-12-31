//! Snapping (0.4.0): find the vertex, edge, edge midpoint or face point nearest to a screen
//! position, and turn a snapped point into a move, a rotation angle or a scale factor.
use crate::mesh::Mesh;
use glam::{Mat4, Vec2, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapTarget {
    Increment,
    Vertex,
    Edge,
    EdgeMidpoint,
    Face,
}

impl SnapTarget {
    pub const ALL: [SnapTarget; 5] = [SnapTarget::Increment, SnapTarget::Vertex, SnapTarget::Edge, SnapTarget::EdgeMidpoint, SnapTarget::Face];
    pub fn label(self) -> &'static str {
        match self {
            SnapTarget::Increment => "Increment",
            SnapTarget::Vertex => "Vertex",
            SnapTarget::Edge => "Edge",
            SnapTarget::EdgeMidpoint => "Edge Center",
            SnapTarget::Face => "Face",
        }
    }
    pub fn from_index(i: u8) -> SnapTarget {
        *Self::ALL.get(i as usize).unwrap_or(&SnapTarget::Increment)
    }
}

/// Closest point on segment ab to the ray (o, d): returns (point on segment, ray distance squared).
pub fn closest_on_segment_to_ray(a: Vec3, b: Vec3, o: Vec3, d: Vec3) -> Vec3 {
    let u = b - a;
    let d = d.normalize_or(Vec3::NEG_Z);
    let w = a - o;
    let (uu, ud, dd) = (u.dot(u), u.dot(d), d.dot(d));
    let (uw, dw) = (u.dot(w), d.dot(w));
    let den = uu * dd - ud * ud;
    let t = if den.abs() < 1e-12 || uu < 1e-12 { 0.0 } else { ((ud * dw - dd * uw) / den).clamp(0.0, 1.0) };
    a + u * t
}

/// Find the snap point under screen position `p`. `meshes` are (world matrix, mesh) pairs to snap
/// to; `project` maps a world point to screen pixels; `ray` is the view ray through `p` (world);
/// `radius_px` limits how far (on screen) a vertex/edge may be. Face snapping returns the nearest
/// ray hit on any face.
pub fn find(meshes: &[(Mat4, &Mesh)], target: SnapTarget, p: Vec2, ray: (Vec3, Vec3), project: &dyn Fn(Vec3) -> Option<Vec2>, radius_px: f32) -> Option<Vec3> {
    let mut best: Option<(f32, Vec3)> = None;
    let mut consider = |q: Vec3, best: &mut Option<(f32, Vec3)>| {
        if let Some(s) = project(q) {
            let d = s.distance(p);
            let depth = q.distance(ray.0);
            // prefer nearer-to-finger, then nearer-to-camera
            let score = d + depth * 1e-4;
            if d <= radius_px && best.map(|b| score < b.0).unwrap_or(true) {
                *best = Some((score, q));
            }
        }
    };
    match target {
        SnapTarget::Increment => return None,
        SnapTarget::Vertex => {
            for (w, m) in meshes {
                for v in &m.verts {
                    consider(w.transform_point3(*v), &mut best);
                }
            }
        }
        SnapTarget::Edge | SnapTarget::EdgeMidpoint => {
            for (w, m) in meshes {
                for (a, b) in m.edges() {
                    let (pa, pb) = (w.transform_point3(m.verts[a as usize]), w.transform_point3(m.verts[b as usize]));
                    let q = if target == SnapTarget::EdgeMidpoint { (pa + pb) * 0.5 } else { closest_on_segment_to_ray(pa, pb, ray.0, ray.1) };
                    consider(q, &mut best);
                }
            }
        }
        SnapTarget::Face => {
            let mut hit: Option<(f32, Vec3)> = None;
            for (w, m) in meshes {
                for t in m.triangles() {
                    let (a, b, c) = (w.transform_point3(m.verts[t[0] as usize]), w.transform_point3(m.verts[t[1] as usize]), w.transform_point3(m.verts[t[2] as usize]));
                    if let Some(d) = ray_tri(ray.0, ray.1, a, b, c) {
                        if hit.map(|h| d < h.0).unwrap_or(true) {
                            hit = Some((d, ray.0 + ray.1 * d));
                        }
                    }
                }
            }
            return hit.map(|h| h.1);
        }
    }
    best.map(|b| b.1)
}

pub fn ray_tri(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let pv = d.cross(e2);
    let det = e1.dot(pv);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = o - a;
    let u = tv.dot(pv) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qv = tv.cross(e1);
    let v = d.dot(qv) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(qv) * inv;
    (t > 1e-6).then_some(t)
}

/// Rotation (radians, right-handed about `axis`) that turns `from` around `pivot` so it points at `to`,
/// both projected onto the plane perpendicular to `axis`.
pub fn rotation_to(pivot: Vec3, axis: Vec3, from: Vec3, to: Vec3) -> f32 {
    let ax = axis.normalize_or(Vec3::Z);
    let flat = |v: Vec3| v - ax * v.dot(ax);
    let (a, b) = (flat(from - pivot), flat(to - pivot));
    if a.length_squared() < 1e-12 || b.length_squared() < 1e-12 {
        return 0.0;
    }
    let s = ax.dot(a.cross(b));
    let c = a.dot(b);
    s.atan2(c)
}

/// Scale (per axis) around `pivot` that moves `from` onto `to`. With `axis` locked only that axis
/// changes; otherwise the scale is uniform (distance ratio).
pub fn scale_to(pivot: Vec3, from: Vec3, to: Vec3, axis: Option<usize>) -> Vec3 {
    match axis {
        Some(k) => {
            let (a, b) = ((from - pivot)[k], (to - pivot)[k]);
            let mut s = Vec3::ONE;
            if a.abs() > 1e-9 {
                s[k] = b / a;
            }
            s
        }
        None => {
            let a = from.distance(pivot);
            if a < 1e-9 {
                Vec3::ONE
            } else {
                Vec3::splat(to.distance(pivot) / a)
            }
        }
    }
}
