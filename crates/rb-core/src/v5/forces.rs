//! 0.5.0 per-object simulation settings that hang off `Object::ext5`: force fields (wind,
//! vortex, turbulence, point force, drag), rigid-body constraints (fixed, point, hinge), dynamic
//! paint (lite: canvas vertex colors / wet maps from brush objects), plus the caches the 0.5.0
//! simulators fill (kept in memory, not saved: re-bake after loading, like Blender's caches).
use crate::scene::{ObjectData, Scene};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum FieldKind {
    /// Constant push along the object's local +Z.
    Wind,
    /// Swirl around the object's local Z axis.
    Vortex,
    /// Noise-based random force.
    Turbulence,
    /// Attract (strength > 0 pushes away, like Blender) to / from the object's origin.
    Force,
    /// Slows things down (linear drag).
    Drag,
}

impl FieldKind {
    pub fn parse(s: &str) -> Option<FieldKind> {
        Some(match s.to_ascii_lowercase().as_str() {
            "wind" => FieldKind::Wind,
            "vortex" => FieldKind::Vortex,
            "turbulence" | "noise" => FieldKind::Turbulence,
            "force" | "point" => FieldKind::Force,
            "drag" => FieldKind::Drag,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ForceField {
    pub kind: FieldKind,
    pub strength: f32,
    /// Falloff power with distance (0 = none).
    #[serde(default)]
    pub falloff: f32,
    /// Maximum distance (0 = unlimited).
    #[serde(default)]
    pub max_distance: f32,
    /// Turbulence noise size.
    #[serde(default = "one")]
    pub size: f32,
    #[serde(default)]
    pub seed: u32,
}
fn one() -> f32 {
    1.0
}

impl ForceField {
    pub fn new(kind: FieldKind, strength: f32) -> Self {
        ForceField { kind, strength, falloff: 0.0, max_distance: 0.0, size: 1.0, seed: 0 }
    }
}

/// Force fields of the scene evaluated last (read by particle systems).
pub static FIELDS: std::sync::RwLock<Vec<PlacedField>> = std::sync::RwLock::new(Vec::new());

/// A field placed in the world.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedField {
    pub field: ForceField,
    pub world: Mat4,
}

/// Every force field in the scene (at the scene's current evaluation of transforms).
pub fn scene_fields(scene: &Scene, world: &std::collections::HashMap<u64, Mat4>) -> Vec<PlacedField> {
    scene
        .objects
        .iter()
        .filter_map(|o| {
            let f = o.ext5.as_ref()?.force_field.clone()?;
            Some(PlacedField { field: f, world: world.get(&o.id).copied().unwrap_or_else(|| scene.world_matrix(o.id)) })
        })
        .collect()
}

/// Acceleration from all fields at position `p` with velocity `v` and time `t` (seconds).
pub fn field_accel(fields: &[PlacedField], p: Vec3, v: Vec3, t: f32) -> Vec3 {
    let mut a = Vec3::ZERO;
    for pf in fields {
        let f = &pf.field;
        let o = pf.world.transform_point3(Vec3::ZERO);
        let z = pf.world.transform_vector3(Vec3::Z).normalize_or(Vec3::Z);
        let d = p - o;
        let dist = d.length();
        if f.max_distance > 0.0 && dist > f.max_distance {
            continue;
        }
        let fall = if f.falloff > 0.0 { 1.0 / dist.max(0.1).powf(f.falloff) } else { 1.0 };
        a += match f.kind {
            FieldKind::Wind => z * f.strength * fall,
            FieldKind::Vortex => {
                let r = d - z * d.dot(z);
                z.cross(r).normalize_or_zero() * f.strength * fall
            }
            FieldKind::Force => d.normalize_or_zero() * f.strength * fall,
            FieldKind::Turbulence => {
                let q = p / f.size.max(1e-3) + Vec3::splat(f.seed as f32 * 7.31) + Vec3::new(0.0, 0.0, t * 0.5);
                use super::shade::perlin;
                Vec3::new(perlin(q), perlin(q + Vec3::splat(19.1)), perlin(q + Vec3::splat(-37.7))) * f.strength * fall
            }
            FieldKind::Drag => -v * f.strength * fall,
        };
    }
    a
}

// ---------------------------------------------------------------- rigid body constraints

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum RbJointKind {
    /// Glue the two bodies together.
    Fixed,
    /// Ball joint at the pivot.
    Point,
    /// Rotate only around the constraint object's local Z axis.
    Hinge,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RbConstraint {
    pub kind: RbJointKind,
    pub object1: Option<u64>,
    pub object2: Option<u64>,
    /// Break when the impulse in one step exceeds this (0 = unbreakable).
    #[serde(default)]
    pub breaking_threshold: f32,
}

// ---------------------------------------------------------------- dynamic paint (lite)

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum DynPaint {
    /// Receives paint into its vertex colors; `dry_speed` per second fades the wet map.
    Canvas { dry_speed: f32, base_color: [f32; 4], #[serde(default)] spread: f32 },
    /// Paints within `radius` of its surface.
    Brush { radius: f32, color: [f32; 4], #[serde(default = "one")] strength: f32 },
}

// ---------------------------------------------------------------- object extension

/// Baked results of the 0.5.0 simulators (in memory only).
#[derive(Clone, Debug, Default)]
pub struct Caches5 {
    /// Smoke/fire volume frames.
    pub smoke: Option<Arc<super::fluid::SmokeCache>>,
    /// Liquid surface meshes per frame.
    pub liquid: Option<Arc<BTreeMap<i32, crate::mesh::Mesh>>>,
    /// Hair strand positions per frame (object space).
    pub hair: Option<Arc<BTreeMap<i32, Vec<Vec<Vec3>>>>>,
    /// Dynamic paint vertex colors per frame.
    pub paint: Option<Arc<BTreeMap<i32, Vec<[f32; 4]>>>>,
}

impl PartialEq for Caches5 {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ObjExt5 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_field: Option<ForceField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluid: Option<super::fluid::FluidSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair: Option<super::hair::HairSystem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynpaint: Option<DynPaint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rb_constraint: Option<RbConstraint>,
    #[serde(skip)]
    pub caches: Caches5,
}

pub fn ext_mut(o: &mut crate::scene::Object) -> &mut ObjExt5 {
    o.ext5.get_or_insert_with(Default::default)
}

/// Bake dynamic paint for every canvas over a frame range. Returns frames baked per canvas.
pub fn bake_dynamic_paint(scene: &mut Scene, start: i32, end: i32) -> Result<usize, String> {
    let canvases: Vec<u64> = scene.objects.iter().filter(|o| matches!(o.ext5.as_ref().and_then(|e| e.dynpaint.as_ref()), Some(DynPaint::Canvas { .. }))).map(|o| o.id).collect();
    if canvases.is_empty() {
        return Err("no dynamic paint canvas (add one with dynamic_paint{role:canvas})".into());
    }
    let fps = scene.fps.max(1.0);
    let mut results: Vec<(u64, BTreeMap<i32, Vec<[f32; 4]>>)> = vec![];
    for &cid in &canvases {
        let (dry, base, spread) = match scene.object(cid).and_then(|o| o.ext5.as_ref()).and_then(|e| e.dynpaint.clone()) {
            Some(DynPaint::Canvas { dry_speed, base_color, spread }) => (dry_speed, base_color, spread),
            _ => continue,
        };
        let mut frames = BTreeMap::new();
        let mut paint: Vec<[f32; 4]> = vec![];
        let mut wet: Vec<f32> = vec![];
        for f in start..=end {
            let ev = crate::eval::evaluate(scene, Some(f as f32), true);
            let Some(ce) = ev.get(cid) else { break };
            let Some(cm) = &ce.mesh else { break };
            if paint.len() != cm.verts.len() {
                paint = vec![base; cm.verts.len()];
                wet = vec![0.0; cm.verts.len()];
            }
            let cw: Vec<Vec3> = cm.verts.iter().map(|v| ce.world.transform_point3(*v)).collect();
            // brushes
            for o in &scene.objects {
                let Some(DynPaint::Brush { radius, color, strength }) = o.ext5.as_ref().and_then(|e| e.dynpaint.clone()) else { continue };
                let Some(be) = ev.get(o.id) else { continue };
                let pts: Vec<Vec3> = match &be.mesh {
                    Some(m) if !m.faces.is_empty() => {
                        let mut wm = m.clone();
                        wm.transform(be.world);
                        let bvh = super::geom::TriBvh::from_mesh(&wm);
                        for (i, p) in cw.iter().enumerate() {
                            if let Some(n) = bvh.nearest(*p, radius) {
                                let k = (1.0 - n.dist / radius.max(1e-5)).clamp(0.0, 1.0) * strength;
                                for c in 0..4 {
                                    paint[i][c] += (color[c] - paint[i][c]) * k;
                                }
                                wet[i] = wet[i].max(k);
                            }
                        }
                        vec![]
                    }
                    _ => vec![be.world.transform_point3(Vec3::ZERO)],
                };
                for bp in pts {
                    for (i, p) in cw.iter().enumerate() {
                        let d = p.distance(bp);
                        if d < radius {
                            let k = (1.0 - d / radius).clamp(0.0, 1.0) * strength;
                            for c in 0..4 {
                                paint[i][c] += (color[c] - paint[i][c]) * k;
                            }
                            wet[i] = wet[i].max(k);
                        }
                    }
                }
            }
            // spread (smooth wet paint to neighbours) and drying
            if spread > 0.0 {
                let cur = paint.clone();
                for (a, b) in cm.edges() {
                    let (a, b) = (a as usize, b as usize);
                    let k = spread * 0.5 * wet[a].max(wet[b]);
                    for c in 0..4 {
                        let d = cur[b][c] - cur[a][c];
                        paint[a][c] += d * k * 0.5;
                        paint[b][c] -= d * k * 0.5;
                    }
                }
            }
            for w in wet.iter_mut() {
                *w = (*w - dry / fps).max(0.0);
            }
            // store paint with the wet map in alpha
            frames.insert(f, paint.iter().zip(&wet).map(|(p, w)| [p[0], p[1], p[2], *w]).collect());
        }
        results.push((cid, frames));
    }
    let n = results.iter().map(|r| r.1.len()).max().unwrap_or(0);
    for (cid, frames) in results {
        if let Some(o) = scene.object_mut(cid) {
            ext_mut(o).caches.paint = Some(Arc::new(frames));
        }
    }
    Ok(n)
}

/// Is this object a fluid domain whose cache replaces its geometry?
pub fn cached_mesh(o: &crate::scene::Object, frame: f32) -> Option<crate::mesh::Mesh> {
    let e = o.ext5.as_ref()?;
    if let Some(l) = &e.caches.liquid {
        let f = frame.round() as i32;
        return l.range(..=f).next_back().or_else(|| l.iter().next()).map(|(_, m)| m.clone());
    }
    None
}

/// Apply baked dynamic paint colors (by frame) to an evaluated mesh.
pub fn apply_paint(o: &crate::scene::Object, frame: f32, m: &mut crate::mesh::Mesh) {
    let Some(p) = o.ext5.as_ref().and_then(|e| e.caches.paint.as_ref()) else { return };
    let f = frame.round() as i32;
    if let Some((_, cols)) = p.range(..=f).next_back() {
        if cols.len() == m.verts.len() {
            m.colors = cols.iter().map(|c| [c[0], c[1], c[2], 1.0]).collect();
        }
    }
}

pub fn is_smoke_domain(o: &crate::scene::Object) -> bool {
    matches!(o.ext5.as_ref().and_then(|e| e.fluid.as_ref()), Some(super::fluid::FluidSettings::Domain { kind: super::fluid::DomainKind::Smoke, .. })) && matches!(o.data, ObjectData::Mesh(_))
}
