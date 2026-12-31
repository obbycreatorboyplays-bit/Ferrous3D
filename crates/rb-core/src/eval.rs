//! Dependency evaluation: animation, constraints, IK, parenting, modifier stacks.
use crate::mesh::Mesh;
use crate::modifiers::{apply_stack, ModContext, Modifier};
use crate::scene::{Constraint, ObjectData, Scene};
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct EvalObject {
    pub id: u64,
    pub world: Mat4,
    /// Evaluated mesh in object-local space (meshes, curves, text).
    pub mesh: Option<Mesh>,
}

pub struct Evaluated {
    pub scene: Scene,
    pub objects: Vec<EvalObject>,
    pub world: HashMap<u64, Mat4>,
}

impl Evaluated {
    pub fn get(&self, id: u64) -> Option<&EvalObject> {
        self.objects.iter().find(|o| o.id == id)
    }
}

/// Base (pre-modifier) mesh for any geometry object.
pub fn base_mesh(data: &ObjectData) -> Option<Mesh> {
    base_mesh_at(data, 1.0)
}

/// Base mesh at a frame (grease pencil drawings change over time).
pub fn base_mesh_at(data: &ObjectData, frame: f32) -> Option<Mesh> {
    match data {
        ObjectData::GreasePencil(g) => Some(g.to_mesh(frame)),
        ObjectData::Mesh(m) => Some(m.clone()),
        ObjectData::Curve(c) => Some(crate::curve::curve_to_mesh(c)),
        ObjectData::Text(t) => Some(crate::curve::text_to_mesh(t)),
        ObjectData::Metaball(mb) => Some(mb.to_mesh()),
        ObjectData::PointCloud(pc) => Some(pc.to_mesh()),
        ObjectData::Nurbs(n) => Some(n.to_mesh()),
        _ => None,
    }
}

pub fn evaluate(scene: &Scene, frame: Option<f32>, with_modifiers: bool) -> Evaluated {
    evaluate_ex(scene, frame, with_modifiers, true)
}

/// `skin=false` leaves Armature modifiers unapplied (rest pose geometry, for skinned export).
pub fn evaluate_ex(scene: &Scene, frame: Option<f32>, with_modifiers: bool, skin: bool) -> Evaluated {
    let mut s = scene.clone();
    if let Some(f) = frame {
        crate::anim::evaluate(&mut s, f);
    }
    let cur = frame.unwrap_or(scene.frame);
    // simulated rigid bodies override their animation (0.3.0)
    for o in s.objects.iter_mut() {
        if let Some(xf) = o.xf_cache.as_ref().and_then(|c| c.at(cur)) {
            o.xf = xf;
        }
    }
    crate::drivers::apply_drivers(&mut s, cur);
    let order = s.hierarchy_order();
    let mut world: HashMap<u64, Mat4> = HashMap::new();
    let mut pose_cache: HashMap<u64, Vec<Mat4>> = HashMap::new();
    // two passes so IK targets/constraint targets placed later in order are available
    for pass in 0..2 {
        for &id in &order {
            let o = s.object(id).unwrap().clone();
            let parent_w = match o.parent {
                Some(p) => {
                    let pw = world.get(&p).copied().unwrap_or_else(|| s.world_matrix(p));
                    match (&o.parent_bone, s.object(p).and_then(|po| po.armature())) {
                        (Some(bn), Some(arm)) => {
                            let pm = pose_cache.get(&p).cloned().unwrap_or_else(|| arm.pose_matrices(&s.object(p).unwrap().pose));
                            match arm.find(bn) {
                                Some(bi) => pw * pm[bi] * Mat4::from_translation(Vec3::new(0.0, arm.bones[bi].length(), 0.0)),
                                None => pw,
                            }
                        }
                        _ => pw,
                    }
                }
                None => Mat4::IDENTITY,
            };
            let mut w = parent_w * o.xf.matrix();
            for c in &o.constraints {
                w = apply_constraint(c, w, &world, &s);
            }
            for c in o.constraints5.iter() {
                w = crate::v5::anim5::apply_constraint5(c, w, parent_w, &world, &s, cur);
            }
            world.insert(id, w);
            // IK on armatures
            if let Some(arm) = o.armature() {
                let mut pose = o.pose.clone();
                for c in &o.constraints {
                    if let Constraint::Ik { bone, target, chain_len, iterations } = c {
                        if let (Some(bi), Some(tw)) = (arm.find(bone), world.get(target)) {
                            let t_arm = w.inverse().transform_point3(tw.transform_point3(Vec3::ZERO));
                            crate::rig::solve_ik(arm, &mut pose, bi, t_arm, *chain_len, *iterations);
                        }
                    }
                }
                pose_cache.insert(id, arm.pose_matrices(&pose));
                if pass == 1 {
                    s.object_mut(id).unwrap().pose = pose;
                }
            }
        }
    }
    if let Ok(mut f) = crate::v5::forces::FIELDS.write() {
        *f = crate::v5::forces::scene_fields(&s, &world);
    }
    let mut objects = Vec::new();
    for o in &s.objects {
        let w = world[&o.id];
        let mesh = base_mesh_at(&o.data, cur).map(|mut base| {
            // cloth / soft body playback (0.3.0)
            if let Some(pts) = o.sim_cache.as_ref().and_then(|c| c.at(cur)) {
                if pts.len() == base.verts.len() {
                    base.shape_keys.clear();
                    base.verts = pts;
                }
            }
            // 0.5.0: baked liquid replaces the domain's geometry
            if let Some(lm) = crate::v5::forces::cached_mesh(o, cur) {
                base = lm;
            }
            if !with_modifiers {
                return base;
            }
            let mut ctx = ModContext::default();
            for e in &o.modifiers {
                match &e.kind {
                    Modifier::Boolean { object, .. } => {
                        if let Some(t) = s.object(*object) {
                            if let Some(mut tm) = base_mesh(&t.data) {
                                // target's non-boolean modifiers
                                let mods: Vec<_> = t.modifiers.iter().filter(|m| !matches!(m.kind, Modifier::Boolean { .. })).cloned().collect();
                                tm = apply_stack(&tm, &mods, &ModContext::default());
                                tm.transform(w.inverse() * world[object]);
                                ctx.bool_meshes.insert(*object, tm);
                            }
                        }
                    }
                    Modifier::Armature { object } if skin => {
                        if let (Some(a), Some(aw)) = (s.object(*object), world.get(object)) {
                            if let Some(arm) = a.armature() {
                                let pm = pose_cache.get(object).cloned().unwrap_or_else(|| arm.pose_matrices(&a.pose));
                                let to_arm = aw.inverse() * w;
                                let sk: Vec<Mat4> = arm.bones.iter().zip(pm).map(|(b, p)| to_arm.inverse() * p * b.rest_matrix().inverse() * to_arm).collect();
                                ctx.skin.insert(*object, sk);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Ok(mut g) = crate::geonodes::EVAL_FRAME.lock() {
                *g = (cur, s.fps);
            }
            ctx.frame = cur;
            crate::v5::modeling::prepare_ctx(&s, o, w, &world, &mut ctx);
            let mut out = apply_stack(&base, &o.modifiers, &ctx);
            if o.ext5.is_some() {
                crate::v5::forces::apply_paint(o, cur, &mut out);
                if let Some(h) = crate::v5::hair::hair_mesh_for(o, &out, cur) {
                    out.append(&h);
                }
            }
            out
        });
        objects.push(EvalObject { id: o.id, world: w, mesh });
    }
    Evaluated { scene: s, objects, world }
}

fn apply_constraint(c: &Constraint, w: Mat4, world: &HashMap<u64, Mat4>, _s: &Scene) -> Mat4 {
    let (sc, rot, loc) = w.to_scale_rotation_translation();
    match c {
        Constraint::CopyLocation { target, axes, offset, influence } => {
            let Some(t) = world.get(target) else { return w };
            let tl = t.transform_point3(Vec3::ZERO);
            let mut nl = loc;
            for i in 0..3 {
                if axes[i] {
                    nl[i] = if *offset { loc[i] + tl[i] } else { tl[i] };
                }
            }
            Mat4::from_scale_rotation_translation(sc, rot, loc.lerp(nl, *influence))
        }
        Constraint::CopyRotation { target, influence } => {
            let Some(t) = world.get(target) else { return w };
            let (_, tr, _) = t.to_scale_rotation_translation();
            Mat4::from_scale_rotation_translation(sc, rot.slerp(tr, *influence), loc)
        }
        Constraint::CopyScale { target, influence } => {
            let Some(t) = world.get(target) else { return w };
            let (ts, _, _) = t.to_scale_rotation_translation();
            Mat4::from_scale_rotation_translation(sc.lerp(ts, *influence), rot, loc)
        }
        Constraint::TrackTo { target, influence } => {
            let Some(t) = world.get(target) else { return w };
            let tl = t.transform_point3(Vec3::ZERO);
            let dir = (tl - loc).normalize_or(Vec3::NEG_Z);
            // -Z toward target, +Y up (Blender's default for cameras/lights)
            let z = -dir;
            let x = Vec3::Z.cross(z).normalize_or(Vec3::X);
            let y = z.cross(x);
            let q = Quat::from_mat3(&glam::Mat3::from_cols(x, y, z));
            Mat4::from_scale_rotation_translation(sc, rot.slerp(q, *influence), loc)
        }
        Constraint::LimitLocation { min, max } => Mat4::from_scale_rotation_translation(sc, rot, loc.clamp(*min, *max)),
        Constraint::Ik { .. } => w,
    }
}
