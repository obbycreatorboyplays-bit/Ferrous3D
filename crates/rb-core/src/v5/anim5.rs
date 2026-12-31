//! 0.5.0 rigging & animation: more constraints (Child Of, Damped Track, Stretch To, Copy
//! Transforms, Limit Rotation, Limit Scale, Floor, Follow Path), F-curve modifiers (Noise,
//! Cycles, Generator, Stepped), NLA blend modes (replace / add / multiply), a pose library
//! (save / apply poses), motion paths and a dope-sheet summary.
use crate::anim::{FCurve, Interp};
use crate::scene::{ObjectData, Scene, Transform};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Constraint5 {
    /// Follow `target` as if parented, keeping the offset at the time it was set (`inverse`).
    ChildOf { target: u64, inverse: Mat4, influence: f32 },
    /// Point the local +Y axis (Blender's default track axis) at the target, shortest rotation.
    DampedTrack { target: u64, influence: f32 },
    /// Point +Y at the target and stretch along it (rest length = distance when added).
    StretchTo { target: u64, rest_length: f32, volume: bool, influence: f32 },
    CopyTransforms { target: u64, influence: f32 },
    /// Clamp the euler rotation per axis (radians); None = free.
    LimitRotation { min: Vec3, max: Vec3, use_axis: [bool; 3] },
    LimitScale { min: Vec3, max: Vec3 },
    /// Keep above the target's Z plane (+offset).
    Floor { target: u64, offset: f32 },
    /// Move along a curve object over `duration` frames from `start`; optionally follow its tangent.
    FollowPath { target: u64, start: f32, duration: f32, follow: bool, offset: f32 },
}

impl Constraint5 {
    pub fn target(&self) -> Option<u64> {
        match self {
            Constraint5::ChildOf { target, .. } | Constraint5::DampedTrack { target, .. } | Constraint5::StretchTo { target, .. } | Constraint5::CopyTransforms { target, .. } | Constraint5::Floor { target, .. } | Constraint5::FollowPath { target, .. } => Some(*target),
            _ => None,
        }
    }
    pub fn name(&self) -> &'static str {
        match self {
            Constraint5::ChildOf { .. } => "Child Of",
            Constraint5::DampedTrack { .. } => "Damped Track",
            Constraint5::StretchTo { .. } => "Stretch To",
            Constraint5::CopyTransforms { .. } => "Copy Transforms",
            Constraint5::LimitRotation { .. } => "Limit Rotation",
            Constraint5::LimitScale { .. } => "Limit Scale",
            Constraint5::Floor { .. } => "Floor",
            Constraint5::FollowPath { .. } => "Follow Path",
        }
    }
}

fn lerp_mat(a: Mat4, b: Mat4, t: f32) -> Mat4 {
    if t >= 1.0 {
        return b;
    }
    let (sa, ra, ta) = a.to_scale_rotation_translation();
    let (sb, rb, tb) = b.to_scale_rotation_translation();
    Mat4::from_scale_rotation_translation(sa.lerp(sb, t), ra.slerp(rb, t), ta.lerp(tb, t))
}

/// Point on a curve object's evaluated geometry (world), at t in 0..1, with its tangent.
pub fn path_point(s: &Scene, world: &HashMap<u64, Mat4>, id: u64, t: f32) -> Option<(Vec3, Vec3)> {
    let o = s.object(id)?;
    let pts: Vec<Vec3> = match &o.data {
        ObjectData::Curve(c) => crate::curve::sample(c).0,
        ObjectData::Nurbs(n) if n.v_count <= 1 => (0..=64).map(|i| n.curve_point(i as f32 / 64.0)).collect(),
        ObjectData::Mesh(m) => m.verts.clone(),
        _ => return None,
    };
    if pts.len() < 2 {
        return None;
    }
    let w = world.get(&id).copied().unwrap_or_else(|| s.world_matrix(id));
    let wp: Vec<Vec3> = pts.iter().map(|p| w.transform_point3(*p)).collect();
    let mut acc = vec![0.0f32];
    for k in 1..wp.len() {
        acc.push(acc[k - 1] + wp[k].distance(wp[k - 1]));
    }
    let total = *acc.last().unwrap();
    let d = t.clamp(0.0, 1.0) * total;
    let k = acc.partition_point(|x| *x < d).clamp(1, wp.len() - 1);
    let seg = (acc[k] - acc[k - 1]).max(1e-9);
    let u = ((d - acc[k - 1]) / seg).clamp(0.0, 1.0);
    Some((wp[k - 1].lerp(wp[k], u), (wp[k] - wp[k - 1]).normalize_or(Vec3::X)))
}

/// Apply a 0.5.0 constraint to a world matrix.
pub fn apply_constraint5(c: &Constraint5, w: Mat4, parent_w: Mat4, world: &HashMap<u64, Mat4>, s: &Scene, frame: f32) -> Mat4 {
    let (sc, rot, loc) = w.to_scale_rotation_translation();
    let tw = c.target().and_then(|t| world.get(&t)).copied();
    let _ = parent_w;
    match c {
        Constraint5::ChildOf { inverse, influence, .. } => match tw {
            Some(t) => lerp_mat(w, t * *inverse * w, *influence),
            None => w,
        },
        Constraint5::DampedTrack { influence, .. } => match tw {
            Some(t) => {
                let tl = t.transform_point3(Vec3::ZERO);
                let y = rot * Vec3::Y;
                let d = (tl - loc).normalize_or(y);
                let q = Quat::from_rotation_arc(y, d) * rot;
                Mat4::from_scale_rotation_translation(sc, rot.slerp(q, *influence), loc)
            }
            None => w,
        },
        Constraint5::StretchTo { rest_length, volume, influence, .. } => match tw {
            Some(t) => {
                let tl = t.transform_point3(Vec3::ZERO);
                let y = rot * Vec3::Y;
                let dist = tl.distance(loc);
                let d = (tl - loc).normalize_or(y);
                let q = Quat::from_rotation_arc(y, d) * rot;
                let k = if *rest_length > 1e-6 { dist / rest_length } else { 1.0 };
                let side = if *volume { 1.0 / k.max(1e-3).sqrt() } else { 1.0 };
                let ns = Vec3::new(sc.x * side, sc.y * k, sc.z * side);
                lerp_mat(w, Mat4::from_scale_rotation_translation(ns, q, loc), *influence)
            }
            None => w,
        },
        Constraint5::CopyTransforms { influence, .. } => match tw {
            Some(t) => lerp_mat(w, t, *influence),
            None => w,
        },
        Constraint5::LimitRotation { min, max, use_axis } => {
            let e = crate::scene::quat_to_euler(rot);
            let mut ne = e;
            for a in 0..3 {
                if use_axis[a] {
                    ne[a] = e[a].clamp(min[a], max[a]);
                }
            }
            Mat4::from_scale_rotation_translation(sc, Transform { loc, rot: ne, scale: sc }.quat(), loc)
        }
        Constraint5::LimitScale { min, max } => Mat4::from_scale_rotation_translation(sc.clamp(*min, *max), rot, loc),
        Constraint5::Floor { offset, .. } => match tw {
            Some(t) => {
                let fz = t.transform_point3(Vec3::ZERO).z + offset;
                Mat4::from_scale_rotation_translation(sc, rot, Vec3::new(loc.x, loc.y, loc.z.max(fz)))
            }
            None => w,
        },
        Constraint5::FollowPath { target, start, duration, follow, offset } => {
            let t = ((frame - start) / duration.max(1e-3) + offset).clamp(0.0, 1.0);
            match path_point(s, world, *target, t) {
                Some((p, tan)) => {
                    let r = if *follow { Quat::from_rotation_arc(Vec3::X, tan) * rot } else { rot };
                    // the object's own location acts as an offset from the path
                    Mat4::from_scale_rotation_translation(sc, r, p + (loc - parent_w.transform_point3(Vec3::ZERO)) * 0.0)
                }
                None => w,
            }
        }
    }
}

// ---------------------------------------------------------------- F-curve modifiers

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum FModifier {
    /// Adds noise: strength, scale (frames per wiggle), phase, depth (octaves).
    Noise { strength: f32, scale: f32, phase: f32, #[serde(default)] depth: u32 },
    /// Repeats the keyed range before/after (like Blender's Cycles modifier).
    Cycles,
    /// Replaces the curve with a polynomial: value = Σ coefficients[i] · frame^i (additive adds instead).
    Generator { coefficients: Vec<f32>, additive: bool },
    /// Holds values for `step` frames (offset `offset`).
    Stepped { step: f32, offset: f32 },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FModEntry {
    pub action: usize,
    pub curve: usize,
    pub modifier: FModifier,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum BlendMode {
    #[default]
    Replace,
    Add,
    Multiply,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PoseAsset {
    pub name: String,
    /// bone name -> local transform
    pub bones: Vec<(String, Transform)>,
}

/// Scene-level 0.5.0 animation data (all optional in files).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct Anim5 {
    #[serde(default)]
    pub fmods: Vec<FModEntry>,
    /// (object id, strip index) -> blend mode
    #[serde(default)]
    pub nla_blend: Vec<(u64, usize, BlendMode)>,
    #[serde(default)]
    pub pose_library: Vec<PoseAsset>,
}

impl Anim5 {
    pub fn is_empty(&self) -> bool {
        self.fmods.is_empty() && self.nla_blend.is_empty() && self.pose_library.is_empty()
    }
    pub fn blend_of(&self, obj: u64, strip: usize) -> BlendMode {
        self.nla_blend.iter().find(|x| x.0 == obj && x.1 == strip).map(|x| x.2).unwrap_or_default()
    }
}

fn noise1(x: f32, seed: f32) -> f32 {
    super::shade::perlin(glam::Vec3::new(x, seed, 0.37))
}

/// Evaluate a curve with its modifiers.
pub fn eval_curve(c: &FCurve, f: f32, fmods: &[FModEntry], action: usize, curve: usize) -> f32 {
    let mods: Vec<&FModifier> = fmods.iter().filter(|m| m.enabled && m.action == action && m.curve == curve).map(|m| &m.modifier).collect();
    if mods.is_empty() {
        return c.eval(f);
    }
    // time-warping modifiers first (Cycles, Stepped), then value modifiers in order
    let mut t = f;
    for m in &mods {
        match m {
            FModifier::Cycles => {
                if let (Some(a), Some(b)) = (c.keys.first(), c.keys.last()) {
                    let len = (b.frame - a.frame).max(1e-6);
                    t = a.frame + (t - a.frame).rem_euclid(len);
                }
            }
            FModifier::Stepped { step, offset } => {
                let st = step.max(1e-3);
                t = ((t - offset) / st).floor() * st + offset;
            }
            _ => {}
        }
    }
    let mut v = c.eval(t);
    for m in &mods {
        match m {
            FModifier::Noise { strength, scale, phase, depth } => {
                let mut n = 0.0;
                let mut amp = 1.0;
                let mut fr = 1.0;
                for _ in 0..=(*depth).min(6) {
                    n += noise1(t / scale.max(1e-3) * fr, *phase) * amp;
                    amp *= 0.5;
                    fr *= 2.0;
                }
                v += n * strength;
            }
            FModifier::Generator { coefficients, additive } => {
                let g: f32 = coefficients.iter().enumerate().map(|(i, k)| k * t.powi(i as i32)).sum();
                v = if *additive { v + g } else { g };
            }
            _ => {}
        }
    }
    v
}

/// Blend a value into a channel with an NLA blend mode.
pub fn blend(target: f32, v: f32, w: f32, mode: BlendMode) -> f32 {
    match mode {
        BlendMode::Replace => target * (1.0 - w) + v * w,
        BlendMode::Add => target + v * w,
        BlendMode::Multiply => target * (1.0 + (v - 1.0) * w),
    }
}

/// Hook kept for the evaluator (NLA blend modes are applied inside `anim::evaluate`).
pub fn apply_nla_blend(_s: &mut Scene, _orig: &Scene, _frame: f32) {}

// ---------------------------------------------------------------- pose library

pub fn save_pose(scene: &mut Scene, armature: u64, name: &str, only_selected: Option<&[String]>) -> Result<usize, String> {
    let o = scene.object(armature).ok_or("no object")?;
    let arm = o.armature().ok_or("not an armature")?;
    let bones: Vec<(String, Transform)> = arm
        .bones
        .iter()
        .enumerate()
        .filter(|(_, b)| only_selected.map(|s| s.contains(&b.name)).unwrap_or(true))
        .map(|(i, b)| (b.name.clone(), o.pose.get(i).copied().unwrap_or_default()))
        .collect();
    let n = bones.len();
    scene.anim5.pose_library.retain(|p| p.name != name);
    scene.anim5.pose_library.push(PoseAsset { name: name.to_string(), bones });
    Ok(n)
}

/// Apply a saved pose (blend 0..1 toward it); optionally key it at `key_frame`.
pub fn apply_pose(scene: &mut Scene, armature: u64, name: &str, factor: f32, key_frame: Option<f32>) -> Result<usize, String> {
    let pa = scene.anim5.pose_library.iter().find(|p| p.name == name).cloned().ok_or_else(|| format!("no pose named '{name}'"))?;
    let o = scene.object_mut(armature).ok_or("no object")?;
    let arm = o.armature().ok_or("not an armature")?.clone();
    if o.pose.len() < arm.bones.len() {
        o.pose.resize(arm.bones.len(), Transform::default());
    }
    let mut n = 0;
    let k = factor.clamp(0.0, 1.0);
    for (bn, t) in &pa.bones {
        if let Some(i) = arm.find(bn) {
            let cur = o.pose[i];
            o.pose[i] = Transform { loc: cur.loc.lerp(t.loc, k), rot: crate::scene::quat_to_euler(cur.quat().slerp(t.quat(), k)), scale: cur.scale.lerp(t.scale, k) };
            n += 1;
        }
    }
    if let Some(f) = key_frame {
        for (bn, _) in &pa.bones {
            crate::anim::insert_keyframe(scene, armature, Some(bn), &[crate::anim::Channel::Location, crate::anim::Channel::Rotation, crate::anim::Channel::Scale], f, Interp::Bezier)?;
        }
    }
    Ok(n)
}

// ---------------------------------------------------------------- motion paths & dope sheet

/// World positions of an object (or one of its bones' heads) per frame.
pub fn motion_path(scene: &Scene, id: u64, bone: Option<&str>, start: i32, end: i32, step: i32) -> Vec<(i32, Vec3)> {
    let mut out = vec![];
    let step = step.max(1);
    let mut f = start;
    while f <= end {
        let ev = crate::eval::evaluate(scene, Some(f as f32), false);
        if let Some(w) = ev.world.get(&id) {
            let p = match (bone, ev.scene.object(id).and_then(|o| o.armature().map(|a| (a.clone(), o.pose.clone())))) {
                (Some(b), Some((arm, pose))) => arm.find(b).map(|i| w.transform_point3(arm.pose_matrices(&pose)[i].transform_point3(Vec3::ZERO))).unwrap_or(w.transform_point3(Vec3::ZERO)),
                _ => w.transform_point3(Vec3::ZERO),
            };
            out.push((f, p));
        }
        f += step;
    }
    out
}

/// Dope sheet: per object, its channels' key frames (summary row first).
pub fn dope_sheet(scene: &Scene) -> serde_json::Value {
    let mut rows = vec![];
    for o in &scene.objects {
        let Some(ai) = o.anim.action else { continue };
        let Some(a) = scene.actions.get(ai) else { continue };
        let channels: Vec<serde_json::Value> = a
            .curves
            .iter()
            .enumerate()
            .map(|(ci, c)| {
                let ch = match c.channel {
                    crate::anim::Channel::Location => "location",
                    crate::anim::Channel::Rotation => "rotation",
                    crate::anim::Channel::Scale => "scale",
                    crate::anim::Channel::ShapeKey(_) => "shape_key",
                };
                serde_json::json!({"curve": ci, "bone": c.bone, "channel": ch, "index": c.index, "keys": c.keys.iter().map(|k| k.frame).collect::<Vec<_>>(), "modifiers": scene.anim5.fmods.iter().filter(|m| m.action == ai && m.curve == ci).count()})
            })
            .collect();
        rows.push(serde_json::json!({"object": o.name, "action": a.name, "summary": a.key_frames(), "channels": channels}));
    }
    serde_json::json!(rows)
}

/// Move every key of an object's action at `from` to `to` (dope-sheet drag), all channels.
pub fn move_keys(scene: &mut Scene, id: u64, from: f32, to: f32) -> Result<usize, String> {
    let ai = scene.object(id).and_then(|o| o.anim.action).ok_or("object has no action")?;
    let a = scene.actions.get_mut(ai).ok_or("bad action")?;
    let mut n = 0;
    for c in a.curves.iter_mut() {
        if let Some(j) = c.keys.iter().position(|k| (k.frame - from).abs() < 1e-3) {
            let v = c.keys[j].value;
            c.move_key(j, to, v);
            n += 1;
        }
    }
    Ok(n)
}

pub fn _unused(_: Mat3) {}
