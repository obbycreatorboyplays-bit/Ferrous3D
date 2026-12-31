//! Voxel remesh (also the Remesh modifier and the geometry-node Mesh to Volume / Volume to Mesh
//! path) and metaballs. The mesh is turned into a narrow-band signed distance grid (BVH closest
//! points, ray-parity sign, parallel over rows/slices), iso-surfaced with Surface Nets and the
//! new vertices are projected back onto the original surface.
use super::geom::{mesh_sdf, relax, surface_nets, Grid, TriBvh};
use crate::mesh::Mesh;
use glam::Vec3;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum RemeshMode {
    /// Smooth quad surface from the distance field (Blender's Voxel mode).
    #[default]
    Voxel,
    /// Axis-aligned blocks (Blender's Blocks mode).
    Blocks,
}

pub const MAX_CELLS: usize = 384;

/// Voxel remesh. `voxel` is the cell size in object units; `smooth` relaxes the result
/// (0 = none); `project` snaps the new vertices onto the old surface. Closed input works best
/// (open meshes are treated by ray parity, so holes may leak).
pub fn voxel_remesh(m: &Mesh, voxel: f32, mode: RemeshMode, smooth: usize, project: bool) -> Mesh {
    if m.faces.is_empty() {
        return m.clone();
    }
    let (g, bvh) = mesh_sdf(m, voxel, 2, MAX_CELLS, 2.5);
    let mut out = match mode {
        RemeshMode::Voxel => surface_nets(&g, 0.0),
        RemeshMode::Blocks => blocks(&g),
    };
    if mode == RemeshMode::Voxel {
        if smooth > 0 {
            relax(&mut out, smooth, 0.5);
        }
        if project {
            project_onto(&mut out, &bvh, g.h * 2.0);
        }
    }
    let smooth_faces = m.faces.first().map(|f| f.smooth).unwrap_or(false);
    for f in out.faces.iter_mut() {
        f.smooth = smooth_faces && mode == RemeshMode::Voxel;
    }
    out.auto_smooth = m.auto_smooth;
    crate::v5::geom::box_uvs(&mut out);
    out
}

/// Move each vertex onto the nearest point of the original surface (within `max_d`).
pub fn project_onto(m: &mut Mesh, bvh: &TriBvh, max_d: f32) {
    m.verts.par_iter_mut().for_each(|v| {
        if let Some(n) = bvh.nearest(*v, max_d) {
            *v = n.point;
        }
    });
}

/// Cube faces between inside and outside cells.
pub fn blocks(g: &Grid) -> Mesh {
    use std::collections::HashMap;
    let [nx, ny, nz] = g.n;
    let mut m = Mesh::new();
    let mut vid: HashMap<(usize, usize, usize), u32> = HashMap::new();
    let mut corner = |m: &mut Mesh, i: usize, j: usize, k: usize| -> u32 {
        *vid.entry((i, j, k)).or_insert_with(|| {
            m.verts.push(g.origin + (Vec3::new(i as f32, j as f32, k as f32) - Vec3::splat(0.5)) * g.h);
            (m.verts.len() - 1) as u32
        })
    };
    let inside = |i: i64, j: i64, k: i64| -> bool {
        if i < 0 || j < 0 || k < 0 || i >= nx as i64 || j >= ny as i64 || k >= nz as i64 {
            return false;
        }
        g.at(i as usize, j as usize, k as usize) < 0.0
    };
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                if !inside(i as i64, j as i64, k as i64) {
                    continue;
                }
                let (a, b, c) = (i as i64, j as i64, k as i64);
                // each of 6 directions: (offset, quad corners as (di,dj,dk) in voxel corner space)
                let dirs: [((i64, i64, i64), [(usize, usize, usize); 4]); 6] = [
                    ((1, 0, 0), [(1, 0, 0), (1, 1, 0), (1, 1, 1), (1, 0, 1)]),
                    ((-1, 0, 0), [(0, 0, 0), (0, 0, 1), (0, 1, 1), (0, 1, 0)]),
                    ((0, 1, 0), [(0, 1, 0), (0, 1, 1), (1, 1, 1), (1, 1, 0)]),
                    ((0, -1, 0), [(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1)]),
                    ((0, 0, 1), [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]),
                    ((0, 0, -1), [(0, 0, 0), (0, 1, 0), (1, 1, 0), (1, 0, 0)]),
                ];
                for (d, quad) in dirs {
                    if inside(a + d.0, b + d.1, c + d.2) {
                        continue;
                    }
                    let f: Vec<u32> = quad.iter().map(|&(di, dj, dk)| corner(&mut m, i + di, j + dj, k + dk)).collect();
                    m.faces.push(crate::mesh::Face::new(f));
                }
            }
        }
    }
    m.fix_arrays();
    m
}

// ---------------------------------------------------------------- metaballs

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum MetaKind {
    #[default]
    Ball,
    Capsule,
    Cube,
    Ellipsoid,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MetaElem {
    pub kind: MetaKind,
    pub co: Vec3,
    pub radius: f32,
    /// Capsule half length (X) / cube & ellipsoid half sizes.
    #[serde(default = "ones")]
    pub size: Vec3,
    #[serde(default = "onef")]
    pub stiffness: f32,
    /// Negative elements subtract.
    #[serde(default)]
    pub negative: bool,
}
fn ones() -> Vec3 {
    Vec3::ONE
}
fn onef() -> f32 {
    2.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Metaball {
    pub elements: Vec<MetaElem>,
    /// Surface threshold (Blender default 0.6).
    pub threshold: f32,
    /// Polygonization cell size.
    pub resolution: f32,
}

impl Default for Metaball {
    fn default() -> Self {
        Metaball { elements: vec![MetaElem { kind: MetaKind::Ball, co: Vec3::ZERO, radius: 1.0, size: Vec3::ONE, stiffness: 2.0, negative: false }], threshold: 0.6, resolution: 0.1 }
    }
}

impl MetaElem {
    /// Field contribution (Blender-like falloff (1 - r²/R²)³ scaled by stiffness).
    fn field(&self, p: Vec3) -> f32 {
        let d = p - self.co;
        let dist = match self.kind {
            MetaKind::Ball => d.length(),
            MetaKind::Capsule => {
                let x = d.x.clamp(-self.size.x, self.size.x);
                (d - Vec3::new(x, 0.0, 0.0)).length()
            }
            MetaKind::Cube => {
                let q = d.abs() - self.size * self.radius * 0.5;
                q.max(Vec3::ZERO).length() + q.max_element().min(0.0)
            }
            MetaKind::Ellipsoid => (d / self.size.max(Vec3::splat(1e-3))).length(),
        }
        .max(0.0);
        let r = self.radius * 2.0; // influence radius
        if dist >= r {
            return 0.0;
        }
        let t = 1.0 - (dist * dist) / (r * r);
        let v = t * t * t * self.stiffness;
        if self.negative { -v } else { v }
    }
}

impl Metaball {
    pub fn field(&self, p: Vec3) -> f32 {
        self.elements.iter().map(|e| e.field(p)).sum()
    }
    pub fn to_mesh(&self) -> Mesh {
        if self.elements.is_empty() {
            return Mesh::new();
        }
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for e in &self.elements {
            let r = e.radius * 2.0 * e.size.max_element().max(1.0);
            lo = lo.min(e.co - Vec3::splat(r));
            hi = hi.max(e.co + Vec3::splat(r));
        }
        let mut g = super::geom::grid_for_bounds(lo, hi, self.resolution.max(0.01), 1, 200, 0.0);
        let th = self.threshold;
        // inside = field above threshold -> store threshold - field
        g.fill_par(|p| th - self.field(p));
        let mut m = surface_nets(&g, 0.0);
        for f in m.faces.iter_mut() {
            f.smooth = true;
        }
        m.auto_smooth = 180.0;
        super::geom::box_uvs(&mut m);
        m
    }
}

/// A distance-field "volume" from points (Points to Volume): union of spheres.
pub fn points_to_volume(points: &[Vec3], radius: f32, voxel: f32) -> Grid {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in points {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    if points.is_empty() {
        lo = Vec3::ZERO;
        hi = Vec3::ZERO;
    }
    let mut g = super::geom::grid_for_bounds(lo - Vec3::splat(radius), hi + Vec3::splat(radius), voxel, 2, 256, radius * 4.0);
    // splat into the grid (cell hash keeps it O(points * cells in radius))
    let h = g.h;
    let rc = (radius / h).ceil() as i64 + 1;
    let [nx, ny, nz] = g.n;
    let o = g.origin;
    for p in points {
        let c = ((*p - o) / h).round();
        for dk in -rc..=rc {
            for dj in -rc..=rc {
                for di in -rc..=rc {
                    let (i, j, k) = (c.x as i64 + di, c.y as i64 + dj, c.z as i64 + dk);
                    if i < 0 || j < 0 || k < 0 || i >= nx as i64 || j >= ny as i64 || k >= nz as i64 {
                        continue;
                    }
                    let idx = (k as usize * ny + j as usize) * nx + i as usize;
                    let q = o + Vec3::new(i as f32, j as f32, k as f32) * h;
                    let d = q.distance(*p) - radius;
                    if d < g.data[idx] {
                        g.data[idx] = d;
                    }
                }
            }
        }
    }
    g
}
