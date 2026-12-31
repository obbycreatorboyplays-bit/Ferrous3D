//! Non-destructive modifier stack.
use crate::csg::BoolOp;
use crate::mesh::{ek, Face, Mesh};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

fn one_seg() -> usize {
    1
}
fn half() -> f32 {
    0.5
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Modifier {
    Mirror { axis: [bool; 3], merge: bool, merge_dist: f32 },
    Subsurf { levels: usize },
    Array { count: usize, relative: Vec3, constant: Vec3, merge: bool },
    Solidify { thickness: f32, offset: f32 },
    Boolean { object: u64, op: BoolOp },
    Decimate { ratio: f32 },
    Bevel {
        width: f32,
        angle_deg: f32,
        #[serde(default = "one_seg")]
        segments: usize,
        #[serde(default = "half")]
        profile: f32,
    },
    Armature { object: u64 },
    Triangulate,
    Smooth { factor: f32, iterations: usize },
    Weld { distance: f32 },
    /// Geometry nodes graph (0.3.0).
    GeometryNodes { tree: crate::geonodes::GeoTree },
    // ---- 0.5.0
    /// Voxel remesh (or blocks).
    Remesh { voxel: f32, #[serde(default)] blocks: bool, #[serde(default)] smooth: usize },
    /// Snap onto another object's surface (nearest point, or projected along the normal).
    Shrinkwrap { target: u64, offset: f32, #[serde(default)] project: bool },
    /// Move vertices by a texture (or uniformly); axis 0 = normal, 1/2/3 = X/Y/Z.
    Displace { strength: f32, mid: f32, #[serde(default)] tex: Option<crate::v5::shade::ProcTex>, #[serde(default)] axis: u8 },
    /// Deform with a lattice object.
    Lattice { object: u64 },
    /// Sweep the profile (loose/boundary edges) around an axis.
    Screw { angle_deg: f32, steps: usize, axis: u8, offset: f32 },
    /// Square tubes along every edge.
    Wireframe { thickness: f32 },
    /// Copy vertex colors / UVs from the nearest surface of another object.
    DataTransfer { object: u64, colors: bool, uvs: bool },
    /// Tessendorf FFT ocean surface (replaces the mesh; animated by frame).
    Ocean { settings: crate::v5::ocean::OceanSettings },
}

impl Modifier {
    pub fn name(&self) -> &'static str {
        match self {
            Modifier::Mirror { .. } => "Mirror",
            Modifier::Subsurf { .. } => "Subdivision",
            Modifier::Array { .. } => "Array",
            Modifier::Solidify { .. } => "Solidify",
            Modifier::Boolean { .. } => "Boolean",
            Modifier::Decimate { .. } => "Decimate",
            Modifier::Bevel { .. } => "Bevel",
            Modifier::Armature { .. } => "Armature",
            Modifier::Triangulate => "Triangulate",
            Modifier::Smooth { .. } => "Smooth",
            Modifier::Weld { .. } => "Weld",
            Modifier::GeometryNodes { .. } => "Geometry Nodes",
            Modifier::Remesh { .. } => "Remesh",
            Modifier::Shrinkwrap { .. } => "Shrinkwrap",
            Modifier::Displace { .. } => "Displace",
            Modifier::Lattice { .. } => "Lattice",
            Modifier::Screw { .. } => "Screw",
            Modifier::Wireframe { .. } => "Wireframe",
            Modifier::DataTransfer { .. } => "Data Transfer",
            Modifier::Ocean { .. } => "Ocean",
        }
    }
    pub fn references(&self) -> Option<u64> {
        match self {
            Modifier::Boolean { object, .. } | Modifier::Armature { object } => Some(*object),
            Modifier::Shrinkwrap { target, .. } => Some(*target),
            Modifier::Lattice { object } | Modifier::DataTransfer { object, .. } => Some(*object),
            _ => None,
        }
    }
    pub fn default_for(name: &str) -> Option<Modifier> {
        Some(match name.to_ascii_lowercase().as_str() {
            "mirror" => Modifier::Mirror { axis: [true, false, false], merge: true, merge_dist: 0.001 },
            "subsurf" | "subdivision" | "subdivision_surface" => Modifier::Subsurf { levels: 1 },
            "array" => Modifier::Array { count: 3, relative: Vec3::X, constant: Vec3::ZERO, merge: false },
            "solidify" => Modifier::Solidify { thickness: 0.05, offset: -1.0 },
            "decimate" => Modifier::Decimate { ratio: 0.5 },
            "bevel" => Modifier::Bevel { width: 0.05, angle_deg: 30.0, segments: 1, profile: 0.5 },
            "triangulate" => Modifier::Triangulate,
            "smooth" => Modifier::Smooth { factor: 0.5, iterations: 1 },
            "weld" => Modifier::Weld { distance: 0.001 },
            "geometry_nodes" | "geometrynodes" | "nodes" | "geonodes" => Modifier::GeometryNodes { tree: crate::geonodes::GeoTree::new_default() },
            "remesh" | "voxel_remesh" => Modifier::Remesh { voxel: 0.1, blocks: false, smooth: 0 },
            "displace" => Modifier::Displace { strength: 0.2, mid: 0.5, tex: crate::v5::shade::ProcTex::parse("noise", 2.0), axis: 0 },
            "screw" => Modifier::Screw { angle_deg: 360.0, steps: 16, axis: 2, offset: 0.0 },
            "wireframe" => Modifier::Wireframe { thickness: 0.02 },
            "ocean" => Modifier::Ocean { settings: Default::default() },
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ModifierEntry {
    pub kind: Modifier,
    pub enabled: bool,
}

impl ModifierEntry {
    pub fn new(kind: Modifier) -> Self {
        ModifierEntry { kind, enabled: true }
    }
}

/// External data the stack needs: other objects' meshes in this object's space, skin matrices.
#[derive(Default)]
pub struct ModContext {
    pub bool_meshes: HashMap<u64, Mesh>,
    /// Skin matrices already expressed in the mesh object's local space.
    pub skin: HashMap<u64, Vec<Mat4>>,
    /// 0.5.0: frame being evaluated (Ocean, geometry-node simulation zones).
    pub frame: f32,
    /// 0.5.0: other objects' meshes in this object's space (Shrinkwrap, Data Transfer).
    pub targets: HashMap<u64, Mesh>,
    /// 0.5.0: lattices and the matrix from this object's space into each lattice's space.
    pub lattices: HashMap<u64, (crate::v5::modeling::Lattice, Mat4)>,
}

pub fn apply_stack(base: &Mesh, mods: &[ModifierEntry], ctx: &ModContext) -> Mesh {
    let mut m = base.with_shape_keys().into_owned();
    for e in mods.iter().filter(|e| e.enabled) {
        m = apply_one(&m, &e.kind, ctx);
    }
    m
}

pub fn apply_one(m: &Mesh, md: &Modifier, ctx: &ModContext) -> Mesh {
    match md {
        Modifier::Mirror { axis, merge, merge_dist } => mirror(m, *axis, *merge, *merge_dist),
        Modifier::Subsurf { levels } => crate::subdiv::catmull_clark(m, (*levels).min(4)),
        Modifier::Array { count, relative, constant, merge } => array(m, *count, *relative, *constant, *merge),
        Modifier::Solidify { thickness, offset } => solidify(m, *thickness, *offset),
        Modifier::Boolean { object, op } => match ctx.bool_meshes.get(object) {
            Some(b) => crate::csg::boolean(m, b, *op),
            None => m.clone(),
        },
        Modifier::Decimate { ratio } => crate::decimate::decimate(m, *ratio, None),
        Modifier::Bevel { width, angle_deg, segments, profile } => {
            let mut out = m.clone();
            out.select_all(false);
            let lim = angle_deg.to_radians().cos();
            let sharp: std::collections::HashSet<_> = out
                .edge_faces()
                .iter()
                .filter(|(_, l)| l.len() == 2 && out.face_normal(&out.faces[l[0].0]).dot(out.face_normal(&out.faces[l[1].0])) < lim)
                .map(|(e, _)| *e)
                .collect();
            if !sharp.is_empty() {
                crate::bevel::bevel_edges_ex(&mut out, *width, sharp, *segments, *profile);
            }
            out
        }
        Modifier::Armature { object } => match ctx.skin.get(object) {
            Some(sk) => skin(m, sk),
            None => m.clone(),
        },
        Modifier::Triangulate => {
            let mut out = m.clone();
            out.select_all(false);
            crate::ops::triangulate_faces(&mut out);
            out
        }
        Modifier::Smooth { factor, iterations } => {
            let mut out = m.clone();
            out.select_all(false);
            crate::ops::smooth_verts(&mut out, *factor, *iterations);
            out
        }
        Modifier::GeometryNodes { tree } => crate::geonodes::evaluate(tree, m).unwrap_or_else(|_| m.clone()),
        Modifier::Remesh { .. } | Modifier::Shrinkwrap { .. } | Modifier::Displace { .. } | Modifier::Lattice { .. } | Modifier::Screw { .. } | Modifier::Wireframe { .. } | Modifier::DataTransfer { .. } | Modifier::Ocean { .. } => crate::v5::modeling::apply_v5(m, md, ctx),
        Modifier::Weld { distance } => {
            let mut out = m.clone();
            out.select_all(false);
            crate::ops::remove_doubles(&mut out, *distance);
            out
        }
    }
}

pub fn skin(m: &Mesh, mats: &[Mat4]) -> Mesh {
    let mut out = m.clone();
    if m.weights.is_empty() {
        return out;
    }
    for (i, p) in out.verts.iter_mut().enumerate() {
        let w = &m.weights[i];
        let tw: f32 = w.iter().map(|x| x.1).sum();
        if tw <= 1e-6 {
            continue;
        }
        let mut acc = Vec3::ZERO;
        for &(j, wt) in w {
            if let Some(mx) = mats.get(j as usize) {
                acc += mx.transform_point3(m.verts[i]) * (wt / tw);
            }
        }
        *p = acc;
    }
    out
}

pub fn mirror(m: &Mesh, axis: [bool; 3], merge: bool, dist: f32) -> Mesh {
    let mut out = m.clone();
    for a in 0..3 {
        if !axis[a] {
            continue;
        }
        let mut s = Vec3::ONE;
        s[a] = -1.0;
        let mut copy = out.clone();
        copy.transform(Mat4::from_scale(s));
        let n = out.verts.len();
        out.append(&copy);
        if merge {
            // weld vertices on the mirror plane with their mirrored twin
            let mut target: Vec<u32> = (0..out.verts.len() as u32).collect();
            for i in 0..n {
                if out.verts[i][a].abs() <= dist {
                    target[n + i] = i as u32;
                    out.verts[i][a] = 0.0;
                }
            }
            for f in &mut out.faces {
                for v in f.v.iter_mut() {
                    *v = target[*v as usize];
                }
            }
            out.cleanup_faces();
            out.remove_unused_verts();
        }
    }
    out.select_all(false);
    out
}

pub fn array(m: &Mesh, count: usize, relative: Vec3, constant: Vec3, merge: bool) -> Mesh {
    let (lo, hi) = m.bounds();
    let step = (hi - lo) * relative + constant;
    let mut out = Mesh::new();
    out.auto_smooth = m.auto_smooth;
    for i in 0..count.max(1) {
        let mut c = m.clone();
        c.transform(Mat4::from_translation(step * i as f32));
        out.append(&c);
    }
    if merge {
        out.select_all(false);
        crate::ops::remove_doubles(&mut out, 1e-3);
    }
    out.select_all(false);
    out
}

pub fn vertex_normals(m: &Mesh) -> Vec<Vec3> {
    let mut n = vec![Vec3::ZERO; m.verts.len()];
    for f in &m.faces {
        let fnm = m.face_normal(f);
        for &v in &f.v {
            n[v as usize] += fnm;
        }
    }
    n.into_iter().map(|x| x.normalize_or(Vec3::Z)).collect()
}

pub fn solidify(m: &Mesh, thickness: f32, offset: f32) -> Mesh {
    let normals = vertex_normals(m);
    let n = m.verts.len() as u32;
    let mut out = m.clone();
    // outer shell moves by (offset+1)/2 * t, inner by (offset-1)/2 * t along normal
    let o_out = (offset + 1.0) * 0.5 * thickness;
    let o_in = (offset - 1.0) * 0.5 * thickness;
    for (i, p) in out.verts.iter_mut().enumerate() {
        *p += normals[i] * o_out;
    }
    let mut inner = m.clone();
    for (i, p) in inner.verts.iter_mut().enumerate() {
        *p += normals[i] * o_in;
    }
    inner.flip_normals(false);
    let ef = m.edge_faces();
    out.append(&inner);
    for (e, l) in ef {
        if l.len() == 1 {
            let (fi, k) = l[0];
            let f = &m.faces[fi];
            let (a, b) = (f.v[k], f.v[(k + 1) % f.v.len()]);
            let _ = e;
            out.faces.push(Face::with_uv(vec![b, a, a + n, b + n], vec![glam::Vec2::ZERO; 4]));
        }
    }
    let _ = ek;
    out.select_all(false);
    out
}
