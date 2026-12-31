//! Particle emitter (analytic ballistic simulation, deterministic per seed).
use crate::anim::{Action, Channel, FCurve, Interp, Key};
use crate::mesh::Mesh;
use crate::scene::{ObjectData, Scene};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum EmitFrom {
    Origin,
    Verts,
    Faces,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ParticleSystem {
    /// Particles per second.
    pub rate: f32,
    pub frame_start: f32,
    pub frame_end: f32,
    /// Lifetime in frames.
    pub lifetime: f32,
    pub velocity: Vec3,
    pub normal_velocity: f32,
    pub random: f32,
    pub gravity: f32,
    pub size_start: f32,
    pub size_end: f32,
    pub seed: u32,
    pub emit_from: EmitFrom,
    pub color: [f32; 4],
    pub max_particles: usize,
}

impl Default for ParticleSystem {
    fn default() -> Self {
        ParticleSystem {
            rate: 30.0,
            frame_start: 1.0,
            frame_end: 100.0,
            lifetime: 50.0,
            velocity: Vec3::ZERO,
            normal_velocity: 1.0,
            random: 0.3,
            gravity: 9.81,
            size_start: 0.1,
            size_end: 0.02,
            seed: 1,
            emit_from: EmitFrom::Faces,
            color: [1.0, 0.6, 0.2, 1.0],
            max_particles: 2000,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub index: usize,
    pub pos: Vec3,
    pub size: f32,
    pub age: f32,
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^= x >> 16;
    x
}
fn rnd(seed: u32, i: usize, k: u32) -> f32 {
    (hash(seed.wrapping_mul(9781).wrapping_add((i as u32).wrapping_mul(6271)).wrapping_add(k.wrapping_mul(26699))) as f32) / u32::MAX as f32
}

impl ParticleSystem {
    pub fn total(&self, fps: f32) -> usize {
        let secs = ((self.frame_end - self.frame_start).max(0.0)) / fps.max(1.0);
        ((secs * self.rate) as usize).min(self.max_particles)
    }

    /// Particle states at `frame` for an emitter mesh with world matrix `world`.
    pub fn simulate(&self, mesh: Option<&Mesh>, world: Mat4, frame: f32, fps: f32) -> Vec<Particle> {
        let total = self.total(fps);
        let mut out = Vec::new();
        let tris = mesh.map(|m| m.triangles()).unwrap_or_default();
        let fps = fps.max(1.0);
        for i in 0..total {
            let birth = self.frame_start + i as f32 * fps / self.rate.max(1e-3);
            let age = frame - birth;
            if age < 0.0 || age > self.lifetime {
                continue;
            }
            let (p0, n0) = self.emit_point(mesh, &tris, i);
            let p0 = world.transform_point3(p0);
            let n0 = world.transform_vector3(n0).normalize_or(Vec3::Z);
            let r = Vec3::new(rnd(self.seed, i, 3) - 0.5, rnd(self.seed, i, 4) - 0.5, rnd(self.seed, i, 5) - 0.5) * 2.0;
            let v = self.velocity + n0 * self.normal_velocity + r * self.random * (self.normal_velocity.abs() + self.velocity.length()).max(1.0);
            let t = age / fps;
            let mut pos = p0 + v * t + Vec3::new(0.0, 0.0, -0.5 * self.gravity * t * t);
            // 0.5.0: force fields -> integrate numerically from birth
            if let Ok(fields) = crate::v5::forces::FIELDS.read() {
                if !fields.is_empty() {
                    let steps = ((age.max(0.0)) * 2.0).ceil().max(1.0) as usize;
                    let h = t / steps as f32;
                    let (mut p, mut vv) = (p0, v);
                    for k in 0..steps {
                        let a = Vec3::new(0.0, 0.0, -self.gravity) + crate::v5::forces::field_accel(&fields, p, vv, k as f32 * h);
                        vv += a * h;
                        p += vv * h;
                    }
                    pos = p;
                }
            }
            let k = age / self.lifetime.max(1e-3);
            out.push(Particle { index: i, pos, size: self.size_start + (self.size_end - self.size_start) * k, age });
        }
        out
    }

    fn emit_point(&self, mesh: Option<&Mesh>, tris: &[[u32; 3]], i: usize) -> (Vec3, Vec3) {
        let Some(m) = mesh else { return (Vec3::ZERO, Vec3::Z) };
        match self.emit_from {
            EmitFrom::Origin => (Vec3::ZERO, Vec3::Z),
            EmitFrom::Verts if !m.verts.is_empty() => {
                let k = (rnd(self.seed, i, 1) * m.verts.len() as f32) as usize % m.verts.len();
                let n = crate::modifiers::vertex_normals(m);
                (m.verts[k], n[k])
            }
            _ if !tris.is_empty() => {
                let t = tris[(rnd(self.seed, i, 1) * tris.len() as f32) as usize % tris.len()];
                let (a, b, c) = (m.verts[t[0] as usize], m.verts[t[1] as usize], m.verts[t[2] as usize]);
                let (mut u, mut v) = (rnd(self.seed, i, 6), rnd(self.seed, i, 7));
                if u + v > 1.0 {
                    u = 1.0 - u;
                    v = 1.0 - v;
                }
                (a + (b - a) * u + (c - a) * v, (b - a).cross(c - a).normalize_or(Vec3::Z))
            }
            _ => (Vec3::ZERO, Vec3::Z),
        }
    }
}

/// Bake an emitter's particles to animated mesh-instance objects (exportable to glTF/FBX).
/// Returns the ids of created objects.
pub fn bake_to_instances(scene: &mut Scene, emitter: u64, max_instances: usize) -> Result<Vec<u64>, String> {
    let o = scene.object(emitter).ok_or("no emitter")?;
    let ps = o.particles.clone().ok_or("object has no particle system")?;
    let mesh = o.mesh().cloned();
    let world = scene.world_matrix(emitter);
    let fps = scene.fps;
    let total = ps.total(fps).min(max_instances.max(1));
    let mut curves: Vec<Vec<(f32, Vec3, f32)>> = vec![Vec::new(); total];
    let (f0, f1) = (ps.frame_start.floor() as i32, (ps.frame_end + ps.lifetime).ceil() as i32);
    for f in f0..=f1 {
        let alive = ps.simulate(mesh.as_ref(), world, f as f32, fps);
        for p in alive {
            if p.index < total {
                curves[p.index].push((f as f32, p.pos, p.size));
            }
        }
    }
    let mat = scene.add_material(crate::scene::Material {
        name: "ParticleMat".into(),
        base_color: ps.color,
        emission: [ps.color[0], ps.color[1], ps.color[2]],
        emission_strength: 0.5,
        ..Default::default()
    });
    let parent = scene.add_object(&format!("{}_ParticlesBaked", o_name(scene, emitter)), ObjectData::Empty);
    let mut ids = vec![];
    let proto = crate::primitives::ico_sphere(1.0, 0);
    for (i, track) in curves.into_iter().enumerate() {
        if track.is_empty() {
            continue;
        }
        let id = scene.add_object(&format!("Particle{i:04}"), ObjectData::Mesh(proto.clone()));
        let mut act = Action { name: format!("Particle{i:04}Action"), curves: vec![] };
        let first = track[0].0;
        let last = track[track.len() - 1].0;
        for axis in 0..3u8 {
            let mut c = FCurve { bone: None, channel: Channel::Location, index: axis, keys: vec![], extrapolation: Default::default() };
            for (f, p, _) in &track {
                c.keys.push(Key::new(*f, p[axis as usize], Interp::Linear));
            }
            act.curves.push(c);
            let mut s = FCurve { bone: None, channel: Channel::Scale, index: axis, keys: vec![], extrapolation: Default::default() };
            s.keys.push(Key::new(first - 1.0, 0.0, Interp::Constant));
            for (f, _, sz) in &track {
                s.keys.push(Key::new(*f, *sz, Interp::Linear));
            }
            s.keys.push(Key::new(last + 1.0, 0.0, Interp::Constant));
            act.curves.push(s);
        }
        scene.actions.push(act);
        let ai = scene.actions.len() - 1;
        let ob = scene.object_mut(id).unwrap();
        ob.anim.action = Some(ai);
        ob.parent = Some(parent);
        ob.materials = vec![mat];
        ob.xf.loc = track[0].1;
        ob.xf.scale = Vec3::ZERO;
        ids.push(id);
    }
    Ok(ids)
}

fn o_name(s: &Scene, id: u64) -> String {
    s.object(id).map(|o| o.name.clone()).unwrap_or_default()
}
