//! Rigging: automatic weights, weight painting, IK, R15 template.
use crate::mesh::Mesh;
use crate::modifiers::{Modifier, ModifierEntry};
use crate::scene::{Armature, Bone, ObjectData, Scene, Transform};
use glam::{Mat4, Quat, Vec3};

pub fn dist_point_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Automatic weights (distance/envelope with inverse-square falloff), max 4 influences.
/// `to_arm` maps mesh-local positions into armature space.
pub fn auto_weights(mesh: &mut Mesh, arm: &Armature, to_arm: Mat4) {
    let n = mesh.verts.len();
    mesh.weights = vec![Vec::new(); n];
    if arm.bones.is_empty() {
        return;
    }
    for i in 0..n {
        let p = to_arm.transform_point3(mesh.verts[i]);
        let mut ws: Vec<(u16, f32)> = arm
            .bones
            .iter()
            .enumerate()
            .map(|(j, b)| {
                let d = dist_point_segment(p, b.head, b.tail);
                let scale = b.length().max(1e-3) * 0.25;
                let x = d / scale;
                (j as u16, 1.0 / (1.0 + x * x * x * x))
            })
            .collect();
        ws.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        ws.truncate(4);
        let best = ws[0].1;
        ws.retain(|w| w.1 > best * 0.05);
        let s: f32 = ws.iter().map(|w| w.1).sum();
        for w in ws.iter_mut() {
            w.1 /= s;
        }
        mesh.weights[i] = ws;
    }
}

/// Parent mesh to armature with automatic weights + Armature modifier.
pub fn parent_with_auto_weights(scene: &mut Scene, mesh_id: u64, arm_id: u64) -> Result<(), String> {
    let arm_world = scene.world_matrix(arm_id);
    let mesh_world = scene.world_matrix(mesh_id);
    let arm = scene.object(arm_id).and_then(|o| o.armature()).ok_or("target is not an armature")?.clone();
    let o = scene.object_mut(mesh_id).ok_or("no mesh")?;
    let m = o.mesh_mut().ok_or("not a mesh")?;
    auto_weights(m, &arm, arm_world.inverse() * mesh_world);
    // keep world placement: new local = arm^-1 * world
    o.parent = Some(arm_id);
    o.xf = Transform::from_matrix(arm_world.inverse() * mesh_world);
    o.modifiers.retain(|m| !matches!(m.kind, Modifier::Armature { .. }));
    o.modifiers.insert(0, ModifierEntry::new(Modifier::Armature { object: arm_id }));
    Ok(())
}

/// Weight-paint brush: add (or subtract) weight for `bone` around `center` (mesh space).
pub fn paint_weight(mesh: &mut Mesh, bone: u16, center: Vec3, radius: f32, strength: f32, subtract: bool) -> usize {
    if mesh.weights.len() != mesh.verts.len() {
        mesh.weights.resize(mesh.verts.len(), Vec::new());
    }
    let mut n = 0;
    for i in 0..mesh.verts.len() {
        let d = mesh.verts[i].distance(center);
        if d > radius {
            continue;
        }
        let f = crate::ops::Falloff::Smooth.eval(d / radius) * strength;
        let w = &mut mesh.weights[i];
        let cur = w.iter().find(|x| x.0 == bone).map(|x| x.1).unwrap_or(0.0);
        let target = if subtract { (cur - f).max(0.0) } else { (cur + f).min(1.0) };
        // set bone weight to target and scale others to fill the rest
        let others: f32 = w.iter().filter(|x| x.0 != bone).map(|x| x.1).sum();
        let rest = 1.0 - target;
        for x in w.iter_mut() {
            if x.0 != bone && others > 0.0 {
                x.1 = x.1 / others * rest;
            }
        }
        match w.iter_mut().find(|x| x.0 == bone) {
            Some(x) => x.1 = target,
            None => w.push((bone, target)),
        }
        w.retain(|x| x.1 > 1e-4);
        if w.len() > 4 {
            w.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
            w.truncate(4);
            let s: f32 = w.iter().map(|x| x.1).sum();
            w.iter_mut().for_each(|x| x.1 /= s);
        }
        n += 1;
    }
    n
}

pub fn weight_of(mesh: &Mesh, v: usize, bone: u16) -> f32 {
    mesh.weights.get(v).and_then(|w| w.iter().find(|x| x.0 == bone)).map(|x| x.1).unwrap_or(0.0)
}

/// CCD inverse kinematics on a bone chain. Modifies `pose` so `bone`'s tail reaches `target` (armature space).
pub fn solve_ik(arm: &Armature, pose: &mut Vec<Transform>, bone: usize, target: Vec3, chain_len: usize, iterations: usize) {
    if pose.len() < arm.bones.len() {
        pose.resize(arm.bones.len(), Transform::default());
    }
    let mut chain = vec![bone];
    let mut cur = bone;
    while let Some(p) = arm.bones[cur].parent {
        if chain_len != 0 && chain.len() >= chain_len {
            break;
        }
        chain.push(p);
        cur = p;
    }
    let len = arm.bones[bone].length();
    for _ in 0..iterations.max(1) {
        for &j in &chain {
            let g = arm.pose_matrices(pose);
            let tip = g[bone].transform_point3(Vec3::new(0.0, len, 0.0));
            if tip.distance(target) < 1e-4 {
                return;
            }
            let joint = g[j].transform_point3(Vec3::ZERO);
            let a = (tip - joint).normalize_or_zero();
            let b = (target - joint).normalize_or_zero();
            if a.length_squared() < 0.5 || b.length_squared() < 0.5 {
                continue;
            }
            let world_rot = Quat::from_rotation_arc(a, b);
            // convert to bone local rotation: local' = parentInv * worldRot * current
            let (_, jq, _) = g[j].to_scale_rotation_translation();
            let local_delta = jq.inverse() * world_rot * jq;
            let q = pose[j].quat() * local_delta;
            pose[j].rot = crate::scene::quat_to_euler(q.normalize());
        }
    }
}

/// Roblox R15 rig template (bone names/hierarchy match R15), in studs scaled by `s`. Z-up.
pub fn r15_armature(s: f32) -> Armature {
    let mut bones: Vec<Bone> = Vec::new();
    let mut add = |name: &str, parent: Option<&str>, head: [f32; 3], tail: [f32; 3], bones: &mut Vec<Bone>| {
        let p = parent.and_then(|pn| bones.iter().position(|b| b.name == pn));
        bones.push(Bone { name: name.into(), parent: p, head: Vec3::from(head) * s, tail: Vec3::from(tail) * s, roll: 0.0 });
    };
    // heights in studs (feet at z=0, ~5.2 studs tall)
    add("HumanoidRootPart", None, [0.0, 0.0, 2.35], [0.0, 0.0, 3.0], &mut bones);
    add("LowerTorso", Some("HumanoidRootPart"), [0.0, 0.0, 2.0], [0.0, 0.0, 2.6], &mut bones);
    add("UpperTorso", Some("LowerTorso"), [0.0, 0.0, 2.6], [0.0, 0.0, 4.0], &mut bones);
    add("Head", Some("UpperTorso"), [0.0, 0.0, 4.0], [0.0, 0.0, 5.2], &mut bones);
    for (side, x) in [("Left", -1.0f32), ("Right", 1.0f32)] {
        add(&format!("{side}UpperArm"), Some("UpperTorso"), [1.25 * x, 0.0, 3.85], [1.5 * x, 0.0, 3.0], &mut bones);
        add(&format!("{side}LowerArm"), Some(&format!("{side}UpperArm")), [1.5 * x, 0.0, 3.0], [1.5 * x, 0.0, 2.2], &mut bones);
        add(&format!("{side}Hand"), Some(&format!("{side}LowerArm")), [1.5 * x, 0.0, 2.2], [1.5 * x, 0.0, 1.8], &mut bones);
        add(&format!("{side}UpperLeg"), Some("LowerTorso"), [0.5 * x, 0.0, 2.0], [0.5 * x, 0.0, 1.1], &mut bones);
        add(&format!("{side}LowerLeg"), Some(&format!("{side}UpperLeg")), [0.5 * x, 0.0, 1.1], [0.5 * x, 0.0, 0.3], &mut bones);
        add(&format!("{side}Foot"), Some(&format!("{side}LowerLeg")), [0.5 * x, 0.0, 0.3], [0.5 * x, -0.4, 0.0], &mut bones);
    }
    Armature { bones }
}

/// Blocky R15 body mesh rigidly weighted to the R15 armature.
pub fn r15_body(arm: &Armature, s: f32) -> Mesh {
    let parts: &[(&str, [f32; 3], [f32; 3])] = &[
        ("LowerTorso", [0.0, 0.0, 2.3], [2.0, 1.0, 0.6]),
        ("UpperTorso", [0.0, 0.0, 3.3], [2.0, 1.0, 1.4]),
        ("Head", [0.0, 0.0, 4.6], [1.2, 1.2, 1.2]),
        ("LeftUpperArm", [-1.5, 0.0, 3.45], [1.0, 1.0, 0.9]),
        ("LeftLowerArm", [-1.5, 0.0, 2.6], [1.0, 1.0, 0.8]),
        ("LeftHand", [-1.5, 0.0, 2.0], [1.0, 1.0, 0.4]),
        ("RightUpperArm", [1.5, 0.0, 3.45], [1.0, 1.0, 0.9]),
        ("RightLowerArm", [1.5, 0.0, 2.6], [1.0, 1.0, 0.8]),
        ("RightHand", [1.5, 0.0, 2.0], [1.0, 1.0, 0.4]),
        ("LeftUpperLeg", [-0.5, 0.0, 1.55], [1.0, 1.0, 0.9]),
        ("LeftLowerLeg", [-0.5, 0.0, 0.7], [1.0, 1.0, 0.8]),
        ("LeftFoot", [-0.5, 0.0, 0.15], [1.0, 1.0, 0.3]),
        ("RightUpperLeg", [0.5, 0.0, 1.55], [1.0, 1.0, 0.9]),
        ("RightLowerLeg", [0.5, 0.0, 0.7], [1.0, 1.0, 0.8]),
        ("RightFoot", [0.5, 0.0, 0.15], [1.0, 1.0, 0.3]),
    ];
    let mut out = Mesh::new();
    out.weights = Vec::new();
    for (name, c, size) in parts {
        let mut b = crate::primitives::cube(1.0);
        b.transform(Mat4::from_scale_rotation_translation(Vec3::from(*size) * s, Quat::IDENTITY, Vec3::from(*c) * s));
        let bi = arm.find(name).unwrap_or(0) as u16;
        b.weights = vec![vec![(bi, 1.0)]; b.verts.len()];
        out.append(&b);
    }
    out.select_all(false);
    out
}

/// Add an R15 rig + body to the scene. Returns (armature id, body id).
pub fn add_r15(scene: &mut Scene) -> (u64, u64) {
    let s = if scene.units == crate::scene::Units::Studs { 1.0 } else { 0.28 };
    let arm = r15_armature(s);
    let body = r15_body(&arm, s);
    let aid = scene.add_object("R15Rig", ObjectData::Armature(arm));
    let bid = scene.add_object("R15Body", ObjectData::Mesh(body));
    let o = scene.object_mut(bid).unwrap();
    o.parent = Some(aid);
    o.materials = vec![0];
    o.modifiers.push(ModifierEntry::new(Modifier::Armature { object: aid }));
    let n = scene.object(aid).unwrap().armature().unwrap().bones.len();
    scene.object_mut(aid).unwrap().pose = vec![Transform::default(); n];
    (aid, bid)
}

pub const R15_BONES: [&str; 16] = [
    "HumanoidRootPart", "LowerTorso", "UpperTorso", "Head",
    "LeftUpperArm", "LeftLowerArm", "LeftHand", "RightUpperArm", "RightLowerArm", "RightHand",
    "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "RightUpperLeg", "RightLowerLeg", "RightFoot",
];
