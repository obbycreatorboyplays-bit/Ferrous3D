//! Grease pencil (0.3.0): 2D/3D strokes on layers with colors, thickness, pressure and
//! keyframed drawings. Strokes are turned into small tube meshes (vertex colored) for the
//! viewport, the renderers and export; filled closed strokes also get a polygon fill.
use crate::mesh::{Face, Mesh};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct GpPoint {
    pub co: Vec3,
    #[serde(default = "one")]
    pub pressure: f32,
}
fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GpStroke {
    pub points: Vec<GpPoint>,
    /// Line color (linear RGBA).
    pub color: [f32; 4],
    /// Line width in meters at pressure 1.
    pub thickness: f32,
    #[serde(default)]
    pub cyclic: bool,
    /// Fill color for closed strokes.
    #[serde(default)]
    pub fill: Option<[f32; 4]>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GpFrame {
    pub frame: i32,
    pub strokes: Vec<GpStroke>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GpLayer {
    pub name: String,
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
    pub opacity: f32,
    pub frames: Vec<GpFrame>,
}

impl GpLayer {
    pub fn new(name: &str) -> Self {
        GpLayer { name: name.into(), visible: true, locked: false, opacity: 1.0, frames: vec![] }
    }
    /// The drawing shown at `frame`: the last keyframe at or before it (drawings hold, like Blender).
    pub fn frame_at(&self, frame: f32) -> Option<&GpFrame> {
        let mut best: Option<&GpFrame> = None;
        for f in &self.frames {
            if f.frame as f32 <= frame + 1e-4 && best.map(|b| f.frame > b.frame).unwrap_or(true) {
                best = Some(f);
            }
        }
        best.or_else(|| self.frames.iter().min_by_key(|f| f.frame))
    }
    /// Keyframe at exactly `frame`, created (as a copy of the shown drawing when `copy`) if missing.
    pub fn frame_mut(&mut self, frame: i32, copy: bool) -> &mut GpFrame {
        if let Some(i) = self.frames.iter().position(|f| f.frame == frame) {
            return &mut self.frames[i];
        }
        let strokes = if copy { self.frame_at(frame as f32).map(|f| f.strokes.clone()).unwrap_or_default() } else { vec![] };
        self.frames.push(GpFrame { frame, strokes });
        self.frames.sort_by_key(|f| f.frame);
        let i = self.frames.iter().position(|f| f.frame == frame).unwrap();
        &mut self.frames[i]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GPencil {
    pub layers: Vec<GpLayer>,
    pub active_layer: usize,
    /// Sides of the tube built around each stroke.
    #[serde(default = "sides")]
    pub sides: u32,
}
fn sides() -> u32 {
    6
}

impl Default for GPencil {
    fn default() -> Self {
        GPencil { layers: vec![GpLayer::new("Lines")], active_layer: 0, sides: 6 }
    }
}

impl GPencil {
    pub fn layer_index(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|l| l.name == name)
    }
    pub fn add_layer(&mut self, name: &str) -> usize {
        let mut n = name.to_string();
        let mut k = 1;
        while self.layer_index(&n).is_some() {
            n = format!("{name}.{k:03}");
            k += 1;
        }
        self.layers.push(GpLayer::new(&n));
        self.active_layer = self.layers.len() - 1;
        self.active_layer
    }
    pub fn add_stroke(&mut self, layer: usize, frame: i32, stroke: GpStroke) -> Result<usize, String> {
        let l = self.layers.get_mut(layer).ok_or("no such layer")?;
        if l.locked {
            return Err(format!("layer '{}' is locked", l.name));
        }
        if stroke.points.is_empty() {
            return Err("stroke has no points".into());
        }
        let f = l.frame_mut(frame, false);
        f.strokes.push(stroke);
        Ok(f.strokes.len())
    }
    pub fn stroke_count(&self) -> usize {
        self.layers.iter().flat_map(|l| &l.frames).map(|f| f.strokes.len()).sum()
    }

    /// Tube mesh of everything visible at `frame` (object-local space, vertex colors set).
    pub fn to_mesh(&self, frame: f32) -> Mesh {
        let mut m = Mesh::new();
        m.auto_smooth = 180.0;
        let sides = self.sides.clamp(3, 16) as usize;
        for l in self.layers.iter().filter(|l| l.visible) {
            let Some(fr) = l.frame_at(frame) else { continue };
            for s in &fr.strokes {
                let mut col = s.color;
                col[3] *= l.opacity;
                if let Some(fc) = s.fill {
                    if s.points.len() >= 3 {
                        fill_polygon(&mut m, &s.points.iter().map(|p| p.co).collect::<Vec<_>>(), [fc[0], fc[1], fc[2], fc[3] * l.opacity]);
                    }
                }
                tube(&mut m, s, sides, col);
            }
        }
        m.fix_arrays();
        for f in &mut m.faces {
            f.smooth = true;
        }
        m
    }
}

fn push_v(m: &mut Mesh, p: Vec3, c: [f32; 4]) -> u32 {
    m.verts.push(p);
    m.colors.push(c);
    m.sel.push(false);
    (m.verts.len() - 1) as u32
}

fn tube(m: &mut Mesh, s: &GpStroke, sides: usize, col: [f32; 4]) {
    let mut pts: Vec<GpPoint> = s.points.clone();
    pts.dedup_by(|a, b| a.co.distance_squared(b.co) < 1e-12);
    let n = pts.len();
    if m.colors.len() < m.verts.len() {
        m.colors.resize(m.verts.len(), [1.0; 4]);
    }
    let r0 = (s.thickness * 0.5).max(1e-4);
    if n == 1 {
        // a dot: small octahedron
        let c = pts[0].co;
        let r = r0 * pts[0].pressure.max(0.05);
        let base = m.verts.len() as u32;
        for d in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z] {
            push_v(m, c + d * r, col);
        }
        let f = |a: u32, b: u32, c: u32| Face::new(vec![base + a, base + b, base + c]);
        for (a, b) in [(0, 2), (2, 1), (1, 3), (3, 0)] {
            m.faces.push(f(a, b, 4));
            m.faces.push(f(b, a, 5));
        }
        return;
    }
    let cyclic = s.cyclic && n >= 3;
    // parallel-transport frames along the polyline
    let tangent = |i: usize| -> Vec3 {
        let (a, b) = if cyclic {
            (pts[(i + n - 1) % n].co, pts[(i + 1) % n].co)
        } else {
            (pts[i.saturating_sub(1)].co, pts[(i + 1).min(n - 1)].co)
        };
        (b - a).normalize_or(Vec3::X)
    };
    let t0 = tangent(0);
    let mut nrm = if t0.z.abs() < 0.9 { t0.cross(Vec3::Z) } else { t0.cross(Vec3::X) }.normalize();
    let mut rings: Vec<u32> = vec![];
    let mut prev_t = t0;
    for i in 0..n {
        let t = tangent(i);
        // rotate the frame from prev_t to t
        let q = glam::Quat::from_rotation_arc(prev_t, t);
        nrm = (q * nrm).normalize_or(nrm);
        prev_t = t;
        let bin = t.cross(nrm).normalize_or(Vec3::Z);
        let r = r0 * pts[i].pressure.clamp(0.0, 4.0).max(0.02);
        let start = m.verts.len() as u32;
        for k in 0..sides {
            let a = k as f32 / sides as f32 * std::f32::consts::TAU;
            push_v(m, pts[i].co + (nrm * a.cos() + bin * a.sin()) * r, col);
        }
        rings.push(start);
    }
    let seg = if cyclic { n } else { n - 1 };
    for i in 0..seg {
        let (a, b) = (rings[i], rings[(i + 1) % n]);
        for k in 0..sides as u32 {
            let k1 = (k + 1) % sides as u32;
            let mut f = Face::new(vec![a + k, b + k, b + k1, a + k1]);
            f.uv = vec![Vec2::new(i as f32 / seg as f32, k as f32 / sides as f32); 4];
            m.faces.push(f);
        }
    }
    if !cyclic {
        // end caps
        let first: Vec<u32> = (0..sides as u32).rev().map(|k| rings[0] + k).collect();
        let last: Vec<u32> = (0..sides as u32).map(|k| rings[n - 1] + k).collect();
        m.faces.push(Face::new(first));
        m.faces.push(Face::new(last));
    }
}

fn fill_polygon(m: &mut Mesh, pts: &[Vec3], col: [f32; 4]) {
    if m.colors.len() < m.verts.len() {
        m.colors.resize(m.verts.len(), [1.0; 4]);
    }
    let tris = crate::mesh::triangulate(pts);
    let base = m.verts.len() as u32;
    for p in pts {
        push_v(m, *p, col);
    }
    let n = crate::mesh::poly_normal(pts);
    let off = m.verts.len() as u32;
    // back side copy so the fill is visible from both sides (slightly offset)
    for p in pts {
        push_v(m, *p - n * 1e-4, col);
    }
    for t in tris {
        m.faces.push(Face::new(vec![base + t[0] as u32, base + t[1] as u32, base + t[2] as u32]));
        m.faces.push(Face::new(vec![off + t[0] as u32, off + t[2] as u32, off + t[1] as u32]));
    }
}

/// Clean up a freehand input path: drop points closer than `min_dist`, then smooth (Laplacian).
pub fn simplify_path(points: &[GpPoint], min_dist: f32, smooth_iters: usize) -> Vec<GpPoint> {
    let mut out: Vec<GpPoint> = vec![];
    for p in points {
        if out.last().map(|l: &GpPoint| l.co.distance(p.co) >= min_dist).unwrap_or(true) {
            out.push(*p);
        }
    }
    if let (Some(l), Some(p)) = (out.last().copied(), points.last()) {
        if l.co != p.co && out.len() > 1 {
            *out.last_mut().unwrap() = *p;
        }
    }
    for _ in 0..smooth_iters {
        if out.len() < 3 {
            break;
        }
        let prev = out.clone();
        for i in 1..out.len() - 1 {
            out[i].co = prev[i].co * 0.5 + (prev[i - 1].co + prev[i + 1].co) * 0.25;
        }
    }
    out
}
