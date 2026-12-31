//! Shared helpers for importing skeletons, skins and animation (glTF and FBX, 0.4.0).
use crate::anim::{Action, Channel, Interp};
use crate::scene::{Armature, Bone, Transform};
use glam::{Mat4, Quat, Vec3};

pub struct ImportBone {
    pub name: String,
    pub parent: Option<usize>,
    /// Rest (bind) matrix in armature space, Rust Blender axes (Z-up). Scale is ignored.
    pub rest: Mat4,
}

/// Rotation + translation of a matrix (scale and shear dropped).
pub fn rigid(m: Mat4) -> (Quat, Vec3) {
    let (_, q, t) = m.to_scale_rotation_translation();
    (q.normalize(), t)
}

/// Build an armature whose bones reproduce the given rest matrices exactly (rotation + position):
/// each bone's +Y axis points from head to tail like Blender's, with the roll carrying the twist.
pub fn make_armature(bones: &[ImportBone]) -> Armature {
    let mut out = Armature::default();
    let heads: Vec<Vec3> = bones.iter().map(|b| rigid(b.rest).1).collect();
    let mut scale = 0.0f32;
    for (i, b) in bones.iter().enumerate() {
        if let Some(p) = b.parent {
            scale = scale.max(heads[i].distance(heads[p]));
        }
    }
    let fallback = if scale > 0.0 { scale * 0.25 } else { 0.1 };
    for (i, b) in bones.iter().enumerate() {
        let (q, head) = rigid(b.rest);
        let dir = q * Vec3::Y;
        // length: to the nearest child head that lies roughly ahead, else the fallback
        let mut len = f32::MAX;
        for (j, c) in bones.iter().enumerate() {
            if c.parent == Some(i) {
                let d = heads[j] - head;
                if d.length() > 1e-5 && d.normalize().dot(dir) > 0.5 {
                    len = len.min(d.length());
                }
            }
        }
        if len == f32::MAX {
            len = b.parent.map(|p| out.bones.get(p).map(|pb: &Bone| pb.length()).unwrap_or(fallback)).unwrap_or(fallback).max(1e-3);
        }
        let q0 = Quat::from_rotation_arc(Vec3::Y, dir.normalize_or(Vec3::Y));
        let qr = q0.inverse() * q;
        let roll = 2.0 * qr.y.atan2(qr.w);
        out.bones.push(Bone { name: b.name.clone(), parent: b.parent, head, tail: head + dir * len, roll });
    }
    out
}

/// Pose transforms that put each bone at the given armature-space global matrix.
pub fn pose_from_globals(arm: &Armature, globals: &[Mat4]) -> Vec<Transform> {
    let n = arm.bones.len();
    let mut pose = vec![Transform::default(); n];
    let mut g = vec![Mat4::IDENTITY; n];
    for i in arm.order() {
        let base = match arm.bones[i].parent {
            Some(p) => g[p] * arm.rest_local(i),
            None => arm.rest_local(i),
        };
        let mut xf = Transform::from_matrix(base.inverse() * globals[i]);
        if (xf.scale - Vec3::ONE).abs().max_element() < 1e-4 {
            xf.scale = Vec3::ONE;
        }
        g[i] = base * xf.matrix();
        pose[i] = xf;
    }
    pose
}

/// Keyframes recorder: keeps Euler angles continuous between keys.
#[derive(Default)]
pub struct KeyWriter {
    prev: std::collections::HashMap<Option<String>, Vec3>,
}

impl KeyWriter {
    pub fn key(&mut self, act: &mut Action, bone: Option<&str>, frame: f32, xf: Transform, channels: [bool; 3]) {
        let mut rot = xf.rot;
        let k = bone.map(|s| s.to_string());
        if let Some(p) = self.prev.get(&k) {
            for a in 0..3 {
                while rot[a] - p[a] > std::f32::consts::PI {
                    rot[a] -= 2.0 * std::f32::consts::PI;
                }
                while rot[a] - p[a] < -std::f32::consts::PI {
                    rot[a] += 2.0 * std::f32::consts::PI;
                }
            }
        }
        self.prev.insert(k, rot);
        for (ci, (ch, v)) in [(Channel::Location, xf.loc), (Channel::Rotation, rot), (Channel::Scale, xf.scale)].into_iter().enumerate() {
            if !channels[ci] {
                continue;
            }
            for a in 0..3 {
                act.curve_mut(bone, ch, a as u8).insert(frame, v[a], Interp::Linear);
            }
        }
    }
}

/// Keep at most 4 influences per vertex and normalize them (Roblox and glTF limits).
pub fn normalize_weights(w: &mut Vec<(u16, f32)>) {
    w.retain(|x| x.1 > 1e-5);
    w.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut merged: Vec<(u16, f32)> = vec![];
    for (b, x) in w.drain(..) {
        match merged.iter_mut().find(|m| m.0 == b) {
            Some(m) => m.1 += x,
            None => merged.push((b, x)),
        }
    }
    merged.truncate(4);
    let s: f32 = merged.iter().map(|x| x.1).sum();
    if s > 0.0 {
        for m in &mut merged {
            m.1 /= s;
        }
    }
    *w = merged;
}
