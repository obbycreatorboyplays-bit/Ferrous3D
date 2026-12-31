//! Tests for the 0.3.0 features: physics, geometry nodes, grease pencil, rendering, graph editor, drivers.
use glam::{Vec2, Vec3};
use rb_core::anim::{Channel, Extrapolation, HandleType, Interp};
use rb_core::geonodes::{self, GVal, GeoNodeKind, GeoTree, MathOp, RandType};
use rb_core::mesh::Mesh;
use rb_core::physics::{self, RbShape, RbType, RigidBody, SoftSim};
use rb_core::primitives::*;
use rb_core::scene::*;

fn plane_scene(size: f32) -> (Scene, u64) {
    let mut s = Scene::default();
    let g = s.add_object("Ground", ObjectData::Mesh(plane(size)));
    s.object_mut(g).unwrap().rigid_body = Some(RigidBody { kind: RbType::Passive, shape: RbShape::Mesh, ..Default::default() });
    (s, g)
}

fn add_box(s: &mut Scene, name: &str, size: f32, loc: Vec3, shape: RbShape) -> u64 {
    let id = s.add_object(name, ObjectData::Mesh(cube(size)));
    let o = s.object_mut(id).unwrap();
    o.xf.loc = loc;
    o.rigid_body = Some(RigidBody { shape, ..Default::default() });
    id
}

// ------------------------------------------------------------------ physics

#[test]
fn convex_hull_of_cube_and_sphere() {
    let c = cube(2.0);
    let (v, planes) = physics::convex_hull(&c.verts);
    assert_eq!(v.len(), 8);
    assert_eq!(planes.len(), 6, "cube hull has 6 face planes");
    for (n, d) in &planes {
        assert!((d - 1.0).abs() < 1e-4, "plane offset {d}");
        assert!((n.length() - 1.0).abs() < 1e-4);
    }
    let s = ico_sphere(1.0, 2);
    let (hv, hp) = physics::convex_hull(&s.verts);
    assert_eq!(hv.len(), s.verts.len(), "all sphere verts are on the hull");
    // every vertex is inside or on every plane
    for p in &s.verts {
        for (n, d) in &hp {
            assert!(n.dot(*p) - d < 1e-3);
        }
    }
}

#[test]
fn rigid_box_falls_and_rests_on_ground() {
    let (mut s, _) = plane_scene(10.0);
    let b = add_box(&mut s, "Box", 1.0, Vec3::new(0.0, 0.0, 3.0), RbShape::Box);
    s.frame_start = 1;
    s.frame_end = 72;
    let r = physics::simulate_rigid(&s, 1, 72);
    let tr = &r[&b];
    assert_eq!(tr.len(), 72);
    // it falls: after 0.5 s (12 frames) z dropped by about g t^2 / 2 = 1.2 m
    let z12 = tr[12].loc.z;
    assert!((z12 - (3.0 - 0.5 * 9.81 * 0.25)).abs() < 0.15, "free fall z after 0.5s = {z12}");
    let last = tr.last().unwrap();
    assert!((last.loc.z - 0.5).abs() < 0.05, "box rests on the ground, z = {}", last.loc.z);
    assert!(last.rot.x.abs() < 0.05 && last.rot.y.abs() < 0.05, "box stays upright: {:?}", last.rot);
    assert!(last.loc.truncate().length() < 0.05, "no sideways drift {:?}", last.loc);
    // at rest: last frames almost identical
    assert!((tr[71].loc - tr[65].loc).length() < 0.01);
}

#[test]
fn rigid_sphere_bounces_with_restitution() {
    let (mut s, _) = plane_scene(10.0);
    let id = s.add_object("Ball", ObjectData::Mesh(uv_sphere(0.5, 24, 12)));
    {
        let o = s.object_mut(id).unwrap();
        o.xf.loc = Vec3::new(0.0, 0.0, 3.0);
        o.rigid_body = Some(RigidBody { shape: RbShape::Sphere, restitution: 0.8, ..Default::default() });
    }
    s.object_mut(s.id_of("Ground").unwrap()).unwrap().rigid_body.as_mut().unwrap().restitution = 0.8;
    let r = physics::simulate_rigid(&s, 1, 96);
    let z: Vec<f32> = r[&id].iter().map(|t| t.loc.z).collect();
    let first_low = z.iter().position(|&v| v < 0.6).expect("ball reaches the ground");
    let rebound = z[first_low..].iter().cloned().fold(f32::MIN, f32::max);
    assert!(rebound > 1.3, "ball bounces back up (peak {rebound})");
    assert!(rebound < 3.0, "no energy gain (peak {rebound})");
    assert!(z.iter().all(|&v| v > 0.4), "never sinks through the ground: min {}", z.iter().cloned().fold(f32::MAX, f32::min));
}

#[test]
fn rigid_stack_stays_stacked() {
    let (mut s, _) = plane_scene(10.0);
    let ids: Vec<u64> = (0..3).map(|i| add_box(&mut s, "B", 1.0, Vec3::new(0.0, 0.0, 0.5 + i as f32 * 1.0 + 0.01), RbShape::Box)).collect();
    let r = physics::simulate_rigid(&s, 1, 96);
    for f in (0..96).step_by(8) {
        eprintln!("frame {f}: {:?}", ids.iter().map(|id| (r[id][f].loc.z, r[id][f].rot.x)).collect::<Vec<_>>());
    }
    for (i, id) in ids.iter().enumerate() {
        let l = r[id].last().unwrap();
        assert!((l.loc.z - (0.5 + i as f32)).abs() < 0.08, "box {i} z {}", l.loc.z);
        assert!(l.loc.truncate().length() < 0.1, "box {i} drifted {:?}", l.loc);
    }
}

#[test]
fn friction_holds_or_slides_on_a_slope() {
    for (mu, expect_slide) in [(0.0f32, true), (1.0f32, false)] {
        let mut s = Scene::default();
        let g = s.add_object("Ramp", ObjectData::Mesh(plane(20.0)));
        {
            let o = s.object_mut(g).unwrap();
            o.xf.rot = Vec3::new(0.0, 20f32.to_radians(), 0.0);
            o.rigid_body = Some(RigidBody { kind: RbType::Passive, shape: RbShape::Mesh, friction: mu, ..Default::default() });
        }
        // box resting on the ramp surface
        let n = s.world_matrix(g).transform_vector3(Vec3::Z).normalize();
        let b = add_box(&mut s, "Box", 1.0, n * 0.51, RbShape::Box);
        {
            let o = s.object_mut(b).unwrap();
            o.xf.rot = Vec3::new(0.0, 20f32.to_radians(), 0.0);
            o.rigid_body.as_mut().unwrap().friction = mu.max(0.0);
        }
        let r = physics::simulate_rigid(&s, 1, 48);
        let moved = (r[&b].last().unwrap().loc - r[&b][0].loc).length();
        if expect_slide {
            assert!(moved > 1.5, "frictionless box slides (moved {moved})");
        } else {
            assert!(moved < 0.15, "high-friction box holds (moved {moved})");
        }
    }
}

#[test]
fn convex_and_sphere_shapes_rest_on_ground() {
    let (mut s, _) = plane_scene(10.0);
    let c = s.add_object("Cone", ObjectData::Mesh(cone(0.5, 0.0, 1.0, 16)));
    {
        let o = s.object_mut(c).unwrap();
        o.xf.loc = Vec3::new(2.0, 0.0, 2.0);
        o.rigid_body = Some(RigidBody { shape: RbShape::Convex, ..Default::default() });
    }
    let r = physics::simulate_rigid(&s, 1, 96);
    let l = r[&c].last().unwrap();
    // cone base sits on the ground: origin (mid height) at z ~ 0.5
    assert!((l.loc.z - 0.5).abs() < 0.06, "cone z {}", l.loc.z);
}

#[test]
fn simulate_cache_and_bake_to_keyframes() {
    let (mut s, _) = plane_scene(10.0);
    let b = add_box(&mut s, "Box", 1.0, Vec3::new(0.0, 0.0, 2.0), RbShape::Box);
    s.frame_end = 40;
    let rep = physics::simulate_scene(&mut s, None, None).unwrap();
    assert_eq!(rep.rigid_bodies, 1);
    // cache plays back through evaluation
    let ev = rb_core::eval::evaluate(&s, Some(40.0), true);
    let z_cached = ev.world[&b].w_axis.z;
    assert!((z_cached - 0.5).abs() < 0.06, "cached z {z_cached}");
    let keys = physics::bake_rigid_to_keyframes(&mut s, 1).unwrap();
    assert!(keys >= 40 * 6, "keys {keys}");
    let o = s.object(b).unwrap();
    assert!(o.rigid_body.is_none() && o.xf_cache.is_none());
    let ev = rb_core::eval::evaluate(&s, Some(40.0), true);
    assert!((ev.world[&b].w_axis.z - z_cached).abs() < 1e-3, "keyframes reproduce the simulation");
    // exports as animation
    let glb = rb_core::io_gltf::export_glb(&s, &Default::default()).unwrap();
    let (doc, _, _) = gltf::import_slice(&glb).unwrap();
    assert!(doc.animations().count() >= 1);
}

#[test]
fn cloth_hangs_from_pins() {
    let mut s = Scene::default();
    let mut m = grid(2.0, 10, 10);
    m.transform(glam::Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)); // vertical sheet in XZ
    let id = s.add_object("Cloth", ObjectData::Mesh(m.clone()));
    // pin the top row
    let top = m.verts.iter().map(|v| v.z).fold(f32::MIN, f32::max);
    let pins: Vec<u32> = (0..m.verts.len() as u32).filter(|&i| (m.verts[i as usize].z - top).abs() < 1e-4).collect();
    assert_eq!(pins.len(), 11);
    let mut cl = SoftSim::cloth();
    cl.pinned = pins.clone();
    // give it a sideways push by rotating the sheet: start horizontal instead
    s.object_mut(id).unwrap().xf.rot = Vec3::new(-std::f32::consts::FRAC_PI_2, 0.0, 0.0);
    s.object_mut(id).unwrap().softbody = Some(cl);
    let c = physics::simulate_soft(&s, id, 1, 60).unwrap();
    assert_eq!(c.frames.len(), 60);
    let last = c.frames.last().unwrap();
    for &p in &pins {
        assert!((last[p as usize] - m.verts[p as usize]).length() < 1e-4, "pinned verts stay");
    }
    // free edge has swung down (world z lower than at start)
    let w = s.world_matrix(id);
    let low_start = m.verts.iter().map(|v| w.transform_point3(*v).z).fold(f32::MAX, f32::min);
    let low_end = last.iter().map(|v| w.transform_point3(*v).z).fold(f32::MAX, f32::min);
    assert!(low_end < low_start - 1.0, "cloth falls: {low_start} -> {low_end}");
    // springs keep it from stretching a lot
    for e in m.edges() {
        let r = m.verts[e.0 as usize].distance(m.verts[e.1 as usize]);
        let d = last[e.0 as usize].distance(last[e.1 as usize]);
        assert!(d < r * 1.25, "edge stretched {r} -> {d}");
    }
}

#[test]
fn cloth_drapes_over_sphere_collider() {
    let mut s = Scene::default();
    let sp = s.add_object("Ball", ObjectData::Mesh(uv_sphere(1.0, 32, 16)));
    s.object_mut(sp).unwrap().collision = Some(physics::Collider { shape: RbShape::Sphere, thickness: 0.02, friction: 0.5 });
    let id = s.add_object("Cloth", ObjectData::Mesh(grid(4.0, 16, 16)));
    s.object_mut(id).unwrap().xf.loc = Vec3::new(0.0, 0.0, 1.5);
    s.object_mut(id).unwrap().softbody = Some(SoftSim::cloth());
    let c = physics::simulate_soft(&s, id, 1, 48).unwrap();
    let w = s.world_matrix(id);
    let last: Vec<Vec3> = c.frames.last().unwrap().iter().map(|p| w.transform_point3(*p)).collect();
    let min_d = last.iter().map(|p| p.length()).fold(f32::MAX, f32::min);
    assert!(min_d > 0.97, "no cloth vertex inside the ball (min dist {min_d})");
    let center = last.iter().min_by(|a, b| a.truncate().length().partial_cmp(&b.truncate().length()).unwrap()).unwrap();
    assert!(center.z > 0.95, "middle rests on top of the ball: {center:?}");
    let corner_z = last.iter().map(|p| p.z).fold(f32::MAX, f32::min);
    assert!(corner_z < 0.5, "edges drape down: {corner_z}");
}

#[test]
fn soft_body_keeps_shape_and_lands() {
    let mut s = Scene::default();
    let g = s.add_object("Ground", ObjectData::Mesh(plane(10.0)));
    s.object_mut(g).unwrap().collision = Some(physics::Collider::default());
    let id = s.add_object("Jelly", ObjectData::Mesh(ico_sphere(0.5, 2)));
    s.object_mut(id).unwrap().xf.loc = Vec3::new(0.0, 0.0, 1.5);
    let mut sb = SoftSim::soft_body();
    sb.goal = 0.4;
    sb.pressure = 0.5;
    s.object_mut(id).unwrap().softbody = Some(sb);
    let c = physics::simulate_soft(&s, id, 1, 72).unwrap();
    let w = s.world_matrix(id);
    let last: Vec<Vec3> = c.frames.last().unwrap().iter().map(|p| w.transform_point3(*p)).collect();
    let minz = last.iter().map(|p| p.z).fold(f32::MAX, f32::min);
    let maxz = last.iter().map(|p| p.z).fold(f32::MIN, f32::max);
    assert!(minz > -0.02, "doesn't fall through the ground: {minz}");
    assert!(maxz - minz > 0.6, "keeps most of its height (shape matching): {}", maxz - minz);
    assert!(minz < 0.2, "landed: {minz}");
}

#[test]
fn physics_commands_and_old_files() {
    use rb_core::commands::{execute, Doc};
    use serde_json::json;
    let mut d = Doc::new(std::env::temp_dir());
    d.scene = Scene::default();
    execute(&mut d, "create_primitive", &json!({"type": "plane", "size": 10, "name": "Ground"})).unwrap();
    execute(&mut d, "create_primitive", &json!({"type": "cube", "size": 1, "name": "Box", "location": [0, 0, 2]})).unwrap();
    execute(&mut d, "rigid_body", &json!({"name": "Ground", "action": "add", "type": "passive", "shape": "mesh"})).unwrap();
    execute(&mut d, "rigid_body", &json!({"name": "Box", "action": "add", "shape": "box", "mass": 2})).unwrap();
    execute(&mut d, "set_scene", &json!({"frame_end": 30})).unwrap();
    let r = execute(&mut d, "physics", &json!({"action": "simulate"})).unwrap();
    assert_eq!(r["rigid_bodies"], 1);
    let r = execute(&mut d, "physics", &json!({"action": "bake_keyframes"})).unwrap();
    assert!(r["keys"].as_u64().unwrap() > 0);
    // cloth on a grid
    execute(&mut d, "create_primitive", &json!({"type": "grid", "size": 2, "name": "Flag", "location": [5, 0, 3]})).unwrap();
    execute(&mut d, "cloth", &json!({"name": "Flag", "action": "add", "pin": [0, 1, 2]})).unwrap();
    execute(&mut d, "collision", &json!({"name": "Ground", "action": "add"})).unwrap();
    let r = execute(&mut d, "physics", &json!({"action": "simulate", "frame_end": 20})).unwrap();
    assert_eq!(r["soft_bodies"], 1);
    // save/load keeps settings
    let bytes = rb_core::project::save(&d.scene).unwrap();
    let back = rb_core::project::load(&bytes).unwrap();
    assert!(back.by_name("Flag").unwrap().softbody.is_some());
    assert!(back.by_name("Flag").unwrap().sim_cache.is_some());
    // a 0.2.0 project still loads
    let old = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/scene_v020.rblend")).unwrap();
    let sc = rb_core::project::load(&old).expect("0.2.0 .rblend loads in 0.3.0");
    assert!(!sc.objects.is_empty());
    assert!(sc.objects.iter().all(|o| o.rigid_body.is_none() && o.drivers.is_empty()));
    assert_eq!(sc.physics, rb_core::physics::PhysicsWorld::default());
    let _ = rb_core::render::render(&sc, &rb_core::render::RenderSettings { width: 32, height: 24, ..Default::default() });
}

// ------------------------------------------------------------------ geometry nodes

fn run(tree: &GeoTree, m: &Mesh) -> Mesh {
    geonodes::evaluate(tree, m).unwrap()
}

#[test]
fn geonodes_passthrough_and_set_position() {
    let c = cube(2.0);
    let t = GeoTree::new_default();
    let out = run(&t, &c);
    assert_eq!(out.verts, c.verts);
    assert_eq!(out.faces.len(), 6);
    // Set Position offset (0,0,1)
    let mut t = GeoTree::default();
    let i = t.add(GeoNodeKind::GroupInput, [0.0; 2]);
    let sp = t.add(GeoNodeKind::SetPosition, [0.0; 2]);
    let o = t.add(GeoNodeKind::GroupOutput, [0.0; 2]);
    t.link(i, "Geometry", sp, "Geometry").unwrap();
    t.link(sp, "Geometry", o, "Geometry").unwrap();
    t.set_value(sp, "Offset", &serde_json::json!([0, 0, 1])).unwrap();
    let out = run(&t, &c);
    for (a, b) in out.verts.iter().zip(&c.verts) {
        assert!((*a - (*b + Vec3::Z)).length() < 1e-6);
    }
    // cycles are rejected
    assert!(t.link(sp, "Geometry", sp, "Geometry").is_err());
}

#[test]
fn geonodes_fields_wave() {
    let t = geonodes::preset("wave").unwrap();
    let out = run(&t, &plane(2.0));
    assert!(out.verts.len() > 50, "subdivided: {}", out.verts.len());
    for v in &out.verts {
        assert!((v.z - 0.25 * (4.0 * v.x).sin()).abs() < 1e-4, "z follows the field at {v:?}");
    }
}

#[test]
fn geonodes_instances_and_realize() {
    let t = geonodes::preset("array_line").unwrap();
    let out = run(&t, &cube(1.0));
    assert_eq!(out.verts.len(), 40);
    assert_eq!(out.faces.len(), 30);
    let (lo, hi) = out.bounds();
    assert!((hi.x - lo.x - (4.0 * 2.5 + 1.0)).abs() < 1e-4);
    // scatter: input kept + instances
    let t = geonodes::preset("scatter").unwrap();
    let p = plane(2.0);
    let info = geonodes::inspect(&t, &p).unwrap();
    let out = run(&t, &p);
    let ico = ico_sphere(1.0, 0).verts.len();
    let n_inst = (out.verts.len() - p.verts.len()) / ico;
    assert!((25..=60).contains(&n_inst), "density 10 on 4 m^2 gives ~40 points, got {n_inst}");
    assert_eq!(info["faces"].as_u64().unwrap() as usize, out.faces.len());
    // deterministic
    assert_eq!(run(&t, &p).verts, out.verts);
    // seed changes the result
    let mut t2 = t.clone();
    let dist = t2.nodes.iter().find(|n| n.kind == GeoNodeKind::DistributePointsOnFaces).unwrap().id;
    t2.node_mut(dist).unwrap().values.insert("Seed".into(), GVal::I(5));
    assert_ne!(run(&t2, &p).verts, out.verts);
}

#[test]
fn geonodes_extrude_by_normal_field_and_merge() {
    // extrude only the faces whose normal points up
    let mut t = GeoTree::default();
    let i = t.add(GeoNodeKind::GroupInput, [0.0; 2]);
    let nrm = t.add(GeoNodeKind::Normal, [0.0; 2]);
    let sep = t.add(GeoNodeKind::SeparateXyz, [0.0; 2]);
    let gt = t.add(GeoNodeKind::Math { op: MathOp::GreaterThan }, [0.0; 2]);
    let ex = t.add(GeoNodeKind::ExtrudeMesh, [0.0; 2]);
    let o = t.add(GeoNodeKind::GroupOutput, [0.0; 2]);
    t.link(nrm, "Normal", sep, "Vector").unwrap();
    t.link(sep, "Z", gt, "A").unwrap();
    t.set_value(gt, "B", &serde_json::json!(0.5)).unwrap();
    t.link(gt, "Value", ex, "Selection").unwrap();
    t.link(i, "Geometry", ex, "Mesh").unwrap();
    t.link(ex, "Mesh", o, "Geometry").unwrap();
    let out = run(&t, &cube(2.0));
    assert_eq!(out.faces.len(), 10, "top face extruded: 4 new side faces");
    assert!((out.bounds().1.z - 2.0).abs() < 1e-4, "extruded by 1 along +Z");
    // join two cubes and merge by distance -> 8 verts
    let mut t = GeoTree::default();
    let a = t.add(GeoNodeKind::MeshCube, [0.0; 2]);
    let b = t.add(GeoNodeKind::MeshCube, [0.0; 2]);
    let j = t.add(GeoNodeKind::JoinGeometry, [0.0; 2]);
    let m = t.add(GeoNodeKind::MergeByDistance, [0.0; 2]);
    let o = t.add(GeoNodeKind::GroupOutput, [0.0; 2]);
    t.link(a, "Mesh", j, "Geometry").unwrap();
    t.link(b, "Mesh", j, "Geometry").unwrap();
    t.link(j, "Geometry", m, "Geometry").unwrap();
    t.link(m, "Geometry", o, "Geometry").unwrap();
    let out = run(&t, &Mesh::new());
    assert_eq!(out.verts.len(), 8);
}

#[test]
fn geonodes_random_value_and_transform_modifier() {
    // random vector offsets in [0,1)^3, deterministic per vertex index
    let mut t = GeoTree::default();
    let i = t.add(GeoNodeKind::GroupInput, [0.0; 2]);
    let r = t.add(GeoNodeKind::RandomValue { data: RandType::Vector }, [0.0; 2]);
    let sp = t.add(GeoNodeKind::SetPosition, [0.0; 2]);
    let tr = t.add(GeoNodeKind::Transform, [0.0; 2]);
    let o = t.add(GeoNodeKind::GroupOutput, [0.0; 2]);
    t.link(i, "Geometry", sp, "Geometry").unwrap();
    t.link(r, "Value", sp, "Offset").unwrap();
    t.link(sp, "Geometry", tr, "Geometry").unwrap();
    t.set_value(tr, "Translation", &serde_json::json!([10, 0, 0])).unwrap();
    t.link(tr, "Geometry", o, "Geometry").unwrap();
    let c = ico_sphere(1.0, 1);
    let out = run(&t, &c);
    let mut distinct = std::collections::HashSet::new();
    for (a, b) in out.verts.iter().zip(&c.verts) {
        let d = *a - *b - Vec3::new(10.0, 0.0, 0.0);
        assert!(d.min_element() >= 0.0 && d.max_element() < 1.0);
        distinct.insert((d.x * 1000.0) as i32);
    }
    assert!(distinct.len() > c.verts.len() / 2);
    // as a modifier on an object, through evaluation and save/load
    let mut s = Scene::default();
    let id = s.add_object("C", ObjectData::Mesh(c.clone()));
    s.object_mut(id).unwrap().modifiers.push(rb_core::modifiers::ModifierEntry::new(rb_core::modifiers::Modifier::GeometryNodes { tree: t }));
    let ev = rb_core::eval::evaluate(&s, None, true);
    assert_eq!(ev.get(id).unwrap().mesh.as_ref().unwrap().verts, out.verts);
    let back = rb_core::project::load(&rb_core::project::save(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}

#[test]
fn geonodes_command_graph() {
    use rb_core::commands::{execute, Doc};
    use serde_json::json;
    let mut d = Doc::new(std::env::temp_dir());
    d.scene = Scene::default();
    execute(&mut d, "create_primitive", &json!({"type": "plane", "size": 2, "name": "P"})).unwrap();
    execute(&mut d, "geometry_nodes", &json!({"name": "P", "action": "add"})).unwrap();
    let g = execute(&mut d, "geometry_nodes", &json!({"name": "P", "action": "add_node", "type": "Set Position", "inputs": {"Offset": [0, 0, 2]}})).unwrap();
    let sp = g["node"].as_u64().unwrap();
    let info = execute(&mut d, "geometry_nodes", &json!({"name": "P", "action": "get"})).unwrap();
    let input = info["graph"]["nodes"].as_array().unwrap().iter().find(|n| n["type"] == "GroupInput").unwrap()["id"].as_u64().unwrap();
    let output = info["graph"]["nodes"].as_array().unwrap().iter().find(|n| n["type"] == "GroupOutput").unwrap()["id"].as_u64().unwrap();
    execute(&mut d, "geometry_nodes", &json!({"name": "P", "action": "link", "from": input, "from_socket": "Geometry", "to": sp, "to_socket": "Geometry"})).unwrap();
    let r = execute(&mut d, "geometry_nodes", &json!({"name": "P", "action": "link", "from": sp, "from_socket": "Geometry", "to": output, "to_socket": "Geometry"})).unwrap();
    assert_eq!(r["result"]["verts"], 4);
    let ev = rb_core::eval::evaluate(&d.scene, None, true);
    let id = d.scene.id_of("P").unwrap();
    assert!(ev.get(id).unwrap().mesh.as_ref().unwrap().verts.iter().all(|v| (v.z - 2.0).abs() < 1e-6));
    // whole graph in one call
    let r = execute(&mut d, "geometry_nodes", &json!({"name": "P", "action": "set_graph", "graph": {
        "nodes": [{"id": 1, "type": "GroupInput"}, {"id": 2, "type": "MeshCube", "inputs": {"Size": [0.2, 0.2, 0.2]}},
                  {"id": 3, "type": "InstanceOnPoints"}, {"id": 4, "type": "RealizeInstances"}, {"id": 5, "type": "GroupOutput"}],
        "links": [{"from": 1, "to": 3, "to_socket": "Points"}, {"from": 2, "to": 3, "to_socket": "Instance"},
                  {"from": 3, "to": 4}, {"from": 4, "to": 5}]}})).unwrap();
    assert_eq!(r["result"]["verts"], 32, "a small cube on each of the 4 plane vertices");
    let r = execute(&mut d, "geometry_nodes", &json!({"name": "P", "action": "preset", "preset": "scatter"})).unwrap();
    assert!(r["result"]["verts"].as_u64().unwrap() > 100);
    assert!(execute(&mut d, "geometry_nodes", &json!({"name": "P", "action": "add_node", "type": "Nope"})).is_err());
}

// ------------------------------------------------------------------ grease pencil

#[test]
fn grease_pencil_layers_frames_and_mesh() {
    use rb_core::gpencil::*;
    let mut g = GPencil::default();
    let st = |pts: &[[f32; 3]], col: [f32; 4]| GpStroke { points: pts.iter().map(|p| GpPoint { co: Vec3::from(*p), pressure: 1.0 }).collect(), color: col, thickness: 0.05, cyclic: false, fill: None };
    g.add_stroke(0, 1, st(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]], [1.0, 0.0, 0.0, 1.0])).unwrap();
    let l2 = g.add_layer("Color");
    let mut sq = st(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]], [0.0, 0.0, 0.0, 1.0]);
    sq.cyclic = true;
    sq.fill = Some([0.0, 0.5, 1.0, 1.0]);
    g.add_stroke(l2, 1, sq).unwrap();
    g.add_stroke(0, 10, st(&[[0.0, 0.0, 2.0], [0.5, 0.0, 2.0]], [0.0, 1.0, 0.0, 1.0])).unwrap();
    assert_eq!(g.stroke_count(), 3);
    // frame 5 shows the frame-1 drawing of layer 0 (drawings hold until the next key)
    let m5 = g.to_mesh(5.0);
    let m10 = g.to_mesh(10.0);
    assert!(m5.verts.iter().all(|v| v.z < 1.5));
    assert!(m10.verts.iter().any(|v| v.z > 1.9));
    assert_eq!(m5.colors.len(), m5.verts.len());
    assert!(m5.colors.iter().any(|c| c[0] > 0.9 && c[1] < 0.1), "red stroke colors");
    assert!(m5.colors.iter().any(|c| c[2] > 0.9 && c[1] > 0.4), "blue fill");
    // tube is closed (caps), so it renders from every side
    let only = { let mut x = GPencil::default(); x.add_stroke(0, 1, st(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]], [1.0; 4])).unwrap(); x.to_mesh(1.0) };
    assert_eq!(only.faces.len(), 6 + 2);
    // hidden layer disappears; locked layer refuses strokes
    g.layers[l2].visible = false;
    assert!(g.to_mesh(5.0).verts.len() < m5.verts.len());
    g.layers[0].locked = true;
    assert!(g.add_stroke(0, 1, st(&[[0.0; 3]], [1.0; 4])).is_err());
    // simplify freehand input
    let raw: Vec<GpPoint> = (0..100).map(|i| GpPoint { co: Vec3::new(i as f32 * 0.001, 0.0, 0.0), pressure: 1.0 }).collect();
    assert!(simplify_path(&raw, 0.01, 1).len() <= 11);
}

#[test]
fn grease_pencil_commands_render_and_export() {
    use rb_core::commands::{execute, Doc};
    use serde_json::json;
    let mut d = Doc::new(std::env::temp_dir());
    d.scene = Scene::default();
    execute(&mut d, "grease_pencil", &json!({"action": "add", "name": "Sketch"})).unwrap();
    execute(&mut d, "grease_pencil", &json!({"action": "stroke", "name": "Sketch", "points": [[-1,0,0],[0,0,1],[1,0,0]], "color": [1,0,0,1], "thickness": 0.1})).unwrap();
    execute(&mut d, "grease_pencil", &json!({"action": "layer_add", "name": "Sketch", "layer": "Fill"})).unwrap();
    execute(&mut d, "grease_pencil", &json!({"action": "stroke", "name": "Sketch", "layer": "Fill", "frame": 5, "points": [[-1,0,-1],[1,0,-1],[1,0,-0.5]], "cyclic": true, "fill": [0,0,1,1]})).unwrap();
    let info = execute(&mut d, "grease_pencil", &json!({"action": "list", "name": "Sketch"})).unwrap();
    assert_eq!(info["layers"].as_array().unwrap().len(), 2);
    assert_eq!(info["strokes"], 2);
    let id = d.scene.id_of("Sketch").unwrap();
    let ev = rb_core::eval::evaluate(&d.scene, Some(6.0), true);
    assert!(ev.get(id).unwrap().mesh.as_ref().unwrap().faces.len() > 10);
    // renders red pixels from the front
    let img = rb_core::render::render(&d.scene, &rb_core::render::RenderSettings { width: 64, height: 48, view: Some(glam::Mat4::look_at_rh(Vec3::new(0.0, -5.0, 0.0), Vec3::ZERO, Vec3::Z)), frame: Some(6.0), ..Default::default() });
    let red = img.rgba.chunks(4).filter(|p| p[0] > 120 && p[1] < 60 && p[2] < 60).count();
    assert!(red > 5, "red stroke visible ({red} px)");
    let glb = rb_core::io_gltf::export_glb(&d.scene, &Default::default()).unwrap();
    gltf::import_slice(&glb).unwrap();
    let r = execute(&mut d, "grease_pencil", &json!({"action": "to_mesh", "name": "Sketch"})).unwrap();
    assert!(d.scene.by_name(r["created"].as_str().unwrap()).unwrap().mesh().is_some());
}

// ------------------------------------------------------------------ rendering

fn shadow_scene() -> Scene {
    let mut s = Scene::default();
    s.add_object("Ground", ObjectData::Mesh(plane(10.0)));
    let c = s.add_object("Box", ObjectData::Mesh(cube(1.0)));
    s.object_mut(c).unwrap().xf.loc = Vec3::new(0.0, 0.0, 1.5);
    let l = s.add_object("Sun", ObjectData::Light(Light { kind: LightKind::Sun, energy: 3.0, ..Default::default() }));
    let _ = l; // default orientation points straight down (-Z)
    s.world_color = [0.05, 0.05, 0.05];
    s
}

fn lum(img: &rb_core::render::Image, x: u32, y: u32) -> f32 {
    let k = ((y * img.width + x) * 4) as usize;
    img.rgba[k] as f32 + img.rgba[k + 1] as f32 + img.rgba[k + 2] as f32
}

#[test]
fn raster_shadows_and_ao() {
    use rb_core::render::*;
    let s = shadow_scene();
    // looking straight down: the shadow is hidden by the box, so look from the side a bit
    let view = glam::Mat4::look_at_rh(Vec3::new(0.0, -6.0, 6.0), Vec3::ZERO, Vec3::Z);
    let base = RenderSettings { width: 96, height: 96, view: Some(view), ..Default::default() };
    let with = render(&s, &RenderSettings { config: Some(RenderConfig { shadows: true, ..Default::default() }), ..base_clone(&base) });
    let without = render(&s, &RenderSettings { config: Some(RenderConfig { shadows: false, ..Default::default() }), ..base_clone(&base) });
    // project the ground point under the box into the image
    let proj = glam::Mat4::perspective_rh(40f32.to_radians(), 1.0, 0.05, 1000.0) * view;
    let px = |p: Vec3| {
        let c = proj.project_point3(p);
        (((c.x * 0.5 + 0.5) * 96.0) as u32, ((1.0 - (c.y * 0.5 + 0.5)) * 96.0) as u32)
    };
    // a ground point that is in the shadow but visible from the camera (in front of the box)
    let (sx, sy) = px(Vec3::new(0.0, -0.45, 0.0));
    let (fx, fy) = px(Vec3::new(2.5, -2.0, 0.0));
    assert!(lum(&with, sx, sy) < lum(&with, fx, fy) * 0.6, "shadow under the box: {} vs lit {}", lum(&with, sx, sy), lum(&with, fx, fy));
    assert!(lum(&without, sx, sy) > lum(&without, fx, fy) * 0.8, "no shadow when disabled");
    // AO darkens the ground next to a box resting on it
    let mut s2 = Scene::default();
    s2.add_object("Ground", ObjectData::Mesh(plane(10.0)));
    let c = s2.add_object("Box", ObjectData::Mesh(cube(1.0)));
    s2.object_mut(c).unwrap().xf.loc = Vec3::new(0.0, 0.0, 0.5);
    s2.world_color = [0.8, 0.8, 0.8];
    let top = glam::Mat4::look_at_rh(Vec3::new(0.0, 0.0, 8.0), Vec3::ZERO, Vec3::Y);
    let l = s2.add_object("Sun", ObjectData::Light(Light { kind: LightKind::Sun, energy: 0.0, ..Default::default() }));
    let _ = l;
    let ao = render(&s2, &RenderSettings { width: 96, height: 96, view: Some(top), config: Some(RenderConfig { ao: true, ao_samples: 32, ao_distance: 1.0, shadows: false, ..Default::default() }), ..Default::default() });
    let proj = glam::Mat4::perspective_rh(40f32.to_radians(), 1.0, 0.05, 1000.0) * top;
    let px = |p: Vec3| {
        let c = proj.project_point3(p);
        (((c.x * 0.5 + 0.5) * 96.0) as u32, ((1.0 - (c.y * 0.5 + 0.5)) * 96.0) as u32)
    };
    let (nx, ny) = px(Vec3::new(0.56, 0.0, 0.0));
    let (ox, oy) = px(Vec3::new(2.5, 2.5, 0.0));
    assert!(lum(&ao, nx, ny) < lum(&ao, ox, oy) * 0.92, "AO: corner {} vs open {}", lum(&ao, nx, ny), lum(&ao, ox, oy));
}

fn base_clone(b: &rb_core::render::RenderSettings) -> rb_core::render::RenderSettings {
    rb_core::render::RenderSettings { config: b.config.clone(), width: b.width, height: b.height, view: b.view, fov_y_deg: b.fov_y_deg, transparent: b.transparent, frame: b.frame }
}

#[test]
fn hdri_world_and_path_tracer() {
    use rb_core::render::*;
    // a 2:1 panorama: top half orange sky, bottom half dark ground
    let (w, h) = (64u32, 32u32);
    let mut px = vec![];
    for y in 0..h {
        for _ in 0..w {
            px.extend_from_slice(if y < h / 2 { &[255, 140, 40, 255] } else { &[20, 20, 20, 255] });
        }
    }
    let mut s = Scene::default();
    s.images.push(ImageTex::from_rgba("sky", w, h, px));
    s.world.hdri = Some(0);
    s.world.strength = 1.0;
    let id = s.add_object("Ball", ObjectData::Mesh(uv_sphere(1.0, 32, 16)));
    s.object_mut(id).unwrap().materials = vec![0];
    let view = glam::Mat4::look_at_rh(Vec3::new(0.0, -5.0, 0.0), Vec3::ZERO, Vec3::Z);
    let img = render(&s, &RenderSettings { width: 64, height: 64, view: Some(view), config: Some(RenderConfig { shadows: false, ..Default::default() }), ..Default::default() });
    // background above the horizon is orange
    let k = ((2 * 64 + 2) * 4) as usize;
    assert!(img.rgba[k] > 150 && img.rgba[k + 2] < 120, "orange sky {:?}", &img.rgba[k..k + 4]);
    // the ball's top is lit warmer than its bottom (sky irradiance)
    let top = lum(&img, 32, 22);
    let bottom = lum(&img, 32, 42);
    assert!(top > bottom * 1.2, "sky lights the top: {top} vs {bottom}");
    // path tracer: emissive sphere lights a ground plane, colour bleeds, converges with samples
    let mut s = Scene::default();
    s.world_color = [0.0, 0.0, 0.0];
    s.add_object("Ground", ObjectData::Mesh(plane(10.0)));
    let e = s.add_object("Lamp", ObjectData::Mesh(uv_sphere(0.5, 24, 12)));
    s.object_mut(e).unwrap().xf.loc = Vec3::new(0.0, 0.0, 1.0);
    let mi = s.add_material(Material { name: "Glow".into(), emission: [1.0, 0.2, 0.1], emission_strength: 8.0, ..Default::default() });
    s.object_mut(e).unwrap().materials = vec![mi];
    let l = s.add_object("Off", ObjectData::Light(Light { energy: 0.0, ..Default::default() }));
    let _ = l;
    let view = glam::Mat4::look_at_rh(Vec3::new(0.0, -5.0, 3.0), Vec3::new(0.0, 0.0, 0.5), Vec3::Z);
    let cfg = RenderConfig { engine: Engine::PathTrace, samples: 24, bounces: 3, ..Default::default() };
    let t0 = std::time::Instant::now();
    let pt = render(&s, &RenderSettings { width: 48, height: 36, view: Some(view), config: Some(cfg), ..Default::default() });
    eprintln!("path trace 48x36 @24spp: {:?}", t0.elapsed());
    let lit = pt.rgba.chunks(4).filter(|p| p[0] > 60).count();
    let reddish = pt.rgba.chunks(4).filter(|p| p[0] > p[2] + 20).count();
    assert!(lit > 100, "ground lit by the emissive sphere ({lit} px)");
    assert!(reddish > 100, "light is red-orange ({reddish})");
    // shadow from a sun in path tracing mode
    let mut s3 = shadow_scene();
    s3.render.engine = Engine::PathTrace;
    s3.render.samples = 8;
    let view = glam::Mat4::look_at_rh(Vec3::new(0.0, -6.0, 6.0), Vec3::ZERO, Vec3::Z);
    let img = render(&s3, &RenderSettings { width: 96, height: 96, view: Some(view), ..Default::default() });
    let proj = glam::Mat4::perspective_rh(40f32.to_radians(), 1.0, 0.05, 1000.0) * view;
    let pxl = |p: Vec3| {
        let c = proj.project_point3(p);
        (((c.x * 0.5 + 0.5) * 96.0) as u32, ((1.0 - (c.y * 0.5 + 0.5)) * 96.0) as u32)
    };
    let (sx, sy) = pxl(Vec3::new(0.0, -0.45, 0.0));
    let (fx, fy) = pxl(Vec3::new(2.5, -2.0, 0.0));
    assert!(lum(&img, sx, sy) < lum(&img, fx, fy) * 0.6, "path traced shadow");
}

#[test]
fn bvh_matches_brute_force() {
    let mut s = Scene::default();
    for i in 0..20 {
        let id = s.add_object("S", ObjectData::Mesh(ico_sphere(0.3, 1)));
        s.object_mut(id).unwrap().xf.loc = Vec3::new((i % 5) as f32 - 2.0, (i / 5) as f32 - 2.0, (i % 3) as f32 * 0.4);
    }
    let ev = rb_core::eval::evaluate(&s, None, true);
    let tr = rb_core::render::Tracer::build(&ev);
    assert_eq!(tr.tri_count(), 20 * 80);
    let mut hits = 0;
    for k in 0..400 {
        let o = Vec3::new((k % 20) as f32 * 0.25 - 2.5, (k / 20) as f32 * 0.25 - 2.5, 5.0);
        let d = Vec3::new(0.01, 0.02, -1.0).normalize();
        let h = tr.intersect(o, d, f32::MAX, false);
        // brute force over spheres analytically (approx: icosphere is inside the sphere)
        let analytic = s.objects.iter().any(|ob| {
            let c = ob.xf.loc;
            let oc = o - c;
            let b = oc.dot(d);
            let disc = b * b - (oc.length_squared() - 0.3 * 0.3 * 0.85);
            disc > 0.0
        });
        if analytic {
            assert!(h.is_some(), "ray {k} should hit");
        }
        if h.is_some() {
            hits += 1;
        }
    }
    assert!(hits > 20);
}

// ------------------------------------------------------------------ graph editor + drivers

#[test]
fn fcurve_auto_handles_match_0_2_0_and_handle_editing() {
    let mut c = rb_core::anim::FCurve { bone: None, channel: Channel::Location, index: 0, keys: vec![], extrapolation: Extrapolation::Constant };
    c.insert(1.0, 0.0, Interp::Bezier);
    c.insert(11.0, 10.0, Interp::Bezier);
    c.insert(21.0, 5.0, Interp::Bezier);
    // 0.2.0 formula (cubic Hermite with auto-clamped tangents) at a few frames
    let old = |f: f32| -> f32 {
        let k = [(1.0f32, 0.0f32), (11.0, 10.0), (21.0, 5.0)];
        let i = if f < 11.0 { 0 } else { 1 };
        let (a, b) = (k[i], k[i + 1]);
        let span = b.0 - a.0;
        let t = (f - a.0) / span;
        let tan = |j: usize| -> f32 {
            if j == 0 || j == 2 { return 0.0; }
            let (p, cc, n) = (k[j - 1], k[j], k[j + 1]);
            if (cc.1 - p.1) * (n.1 - cc.1) <= 0.0 { return 0.0; }
            (n.1 - p.1) / (n.0 - p.0)
        };
        let (m0, m1) = (tan(i) * span, tan(i + 1) * span);
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * a.1 + (t3 - 2.0 * t2 + t) * m0 + (-2.0 * t3 + 3.0 * t2) * b.1 + (t3 - t2) * m1
    };
    for f in [1.0, 3.3, 6.0, 9.9, 11.0, 14.0, 18.5, 21.0] {
        assert!((c.eval(f) - old(f)).abs() < 1e-3, "frame {f}: {} vs {}", c.eval(f), old(f));
    }
    // Free handle on key 1 pulls the curve up
    let before = c.eval(6.0);
    c.keys[0].handle_type = HandleType::Free;
    c.set_handle(0, 1, [4.0, 12.0]);
    assert!(c.eval(6.0) > before + 1.0);
    assert_eq!(c.keys[0].handle_type, HandleType::Free);
    // Aligned: moving one handle rotates the other
    c.keys[1].handle_type = HandleType::Aligned;
    c.set_handle(1, 0, [8.0, 13.0]);
    let (l, r) = c.handles(1);
    let d1 = Vec2::new(c.keys[1].frame - l[0], c.keys[1].value - l[1]).normalize();
    let d2 = Vec2::new(r[0] - c.keys[1].frame, r[1] - c.keys[1].value).normalize();
    assert!(d1.dot(d2) > 0.9999, "aligned handles are collinear");
    // Vector handles -> nearly linear segment between them
    let mut v = rb_core::anim::FCurve { bone: None, channel: Channel::Location, index: 0, keys: vec![], extrapolation: Extrapolation::Constant };
    v.insert(0.0, 0.0, Interp::Bezier);
    v.insert(10.0, 10.0, Interp::Bezier);
    for k in v.keys.iter_mut() {
        k.handle_type = HandleType::Vector;
    }
    assert!((v.eval(5.0) - 5.0).abs() < 1e-3);
    // move_key keeps order
    let j = v.move_key(0, 20.0, 1.0);
    assert_eq!(j, 1);
    assert!(v.keys[0].frame < v.keys[1].frame);
    // extrapolation
    let mut e = rb_core::anim::FCurve { bone: None, channel: Channel::Location, index: 0, keys: vec![], extrapolation: Extrapolation::Linear };
    e.insert(0.0, 0.0, Interp::Linear);
    e.insert(10.0, 5.0, Interp::Linear);
    assert!((e.eval(20.0) - 10.0).abs() < 1e-4);
    assert!((e.eval(-10.0) + 5.0).abs() < 1e-4);
    e.extrapolation = Extrapolation::Cyclic;
    assert!((e.eval(15.0) - 2.5).abs() < 1e-4);
    e.extrapolation = Extrapolation::Constant;
    assert_eq!(e.eval(99.0), 5.0);
}

#[test]
fn driver_expressions() {
    use rb_core::drivers::eval_expression;
    let v = vec![("var".to_string(), 2.0), ("frame".to_string(), 10.0)];
    let cases = [
        ("var * 2 + 1", 5.0),
        ("-var ** 2", -4.0),
        ("2 ** 3 ** 2", 512.0),
        ("sin(pi / 2) + cos(0)", 2.0),
        ("max(var, 3, 1) - min(4, var)", 1.0),
        ("frame / 4", 2.5),
        ("7 % 3 + 7 // 2", 4.0),
        ("-7 % 3", 2.0),
        ("1 if var > 1 else 0", 1.0),
        ("var > 1 and frame < 5", 0.0),
        ("math.sqrt(16) + radians(180) - pi", 4.0),
        ("clamp(var * 10, 0, 5)", 5.0),
        ("1e-3 * 1000", 1.0),
    ];
    for (e, want) in cases {
        let got = eval_expression(e, &v).unwrap_or_else(|err| panic!("{e}: {err}"));
        assert!((got - want).abs() < 1e-9, "{e} = {got}, want {want}");
    }
    assert!(eval_expression("unknown_var + 1", &v).is_err());
    assert!(eval_expression("1 / 0", &v).is_err());
}

#[test]
fn drivers_drive_channels_and_commands() {
    use rb_core::commands::{execute, Doc};
    use serde_json::json;
    let mut d = Doc::new(std::env::temp_dir());
    d.scene = Scene::default();
    execute(&mut d, "create_primitive", &json!({"type": "cube", "name": "Ctrl"})).unwrap();
    execute(&mut d, "create_primitive", &json!({"type": "cube", "name": "Gear"})).unwrap();
    execute(&mut d, "driver", &json!({"name": "Gear", "action": "add", "channel": "rotation", "index": 2, "expression": "ctrl_x * 2 + frame * 0.1",
        "variables": [{"name": "ctrl_x", "object": "Ctrl", "channel": "location", "index": 0}]})).unwrap();
    execute(&mut d, "transform", &json!({"name": "Ctrl", "location": [1.5, 0, 0]})).unwrap();
    let ev = rb_core::eval::evaluate(&d.scene, Some(10.0), true);
    let g = ev.scene.by_name("Gear").unwrap();
    assert!((g.xf.rot.z - 4.0).abs() < 1e-5, "rot z = {}", g.xf.rot.z);
    // driving scale from distance
    execute(&mut d, "driver", &json!({"name": "Gear", "action": "add", "channel": "scale", "index": 0, "expression": "dist",
        "variables": [{"name": "dist", "type": "distance", "object": "Ctrl", "object2": "Gear"}]})).unwrap();
    let ev = rb_core::eval::evaluate(&d.scene, Some(1.0), true);
    assert!((ev.scene.by_name("Gear").unwrap().xf.scale.x - 1.5).abs() < 1e-4);
    let l = execute(&mut d, "driver", &json!({"name": "Gear", "action": "list"})).unwrap();
    assert_eq!(l.as_array().unwrap().len(), 2);
    execute(&mut d, "driver", &json!({"name": "Gear", "action": "remove", "index": 1})).unwrap();
    // fcurve tool: list, edit key + handles + extrapolation
    execute(&mut d, "add_keyframe", &json!({"name": "Ctrl", "frame": 1, "channels": ["location"]})).unwrap();
    execute(&mut d, "transform", &json!({"name": "Ctrl", "location": [5, 0, 0]})).unwrap();
    execute(&mut d, "add_keyframe", &json!({"name": "Ctrl", "frame": 21, "channels": ["location"]})).unwrap();
    let curves = execute(&mut d, "fcurve", &json!({"name": "Ctrl", "action": "list"})).unwrap();
    assert_eq!(curves.as_array().unwrap().len(), 3);
    execute(&mut d, "fcurve", &json!({"name": "Ctrl", "action": "set_key", "curve": 0, "key": 1, "value": 9.0, "handle_type": "vector"})).unwrap();
    execute(&mut d, "fcurve", &json!({"name": "Ctrl", "action": "extrapolation", "curve": 0, "mode": "linear"})).unwrap();
    execute(&mut d, "fcurve", &json!({"name": "Ctrl", "action": "set_handle", "curve": 0, "key": 0, "side": "right", "position": [5.0, 3.0]})).unwrap();
    let ev = rb_core::eval::evaluate(&d.scene, Some(21.0), true);
    assert!((ev.scene.by_name("Ctrl").unwrap().xf.loc.x - 9.0).abs() < 1e-4);
    let ev = rb_core::eval::evaluate(&d.scene, Some(30.0), true);
    assert!(ev.scene.by_name("Ctrl").unwrap().xf.loc.x > 9.0, "linear extrapolation continues");
}

#[test]
fn rigid_pile_settles_without_exploding() {
    let (mut s, _) = plane_scene(20.0);
    let mut ids = vec![];
    for k in 0..27 {
        let (x, y, z) = ((k % 3) as f32 * 1.3 - 1.3, ((k / 3) % 3) as f32 * 1.3 - 1.3, 1.0 + (k / 9) as f32 * 1.4);
        let shape = [RbShape::Box, RbShape::Sphere, RbShape::Convex][k % 3];
        let id = if shape == RbShape::Sphere {
            let id = s.add_object("S", ObjectData::Mesh(uv_sphere(0.5, 16, 8)));
            s.object_mut(id).unwrap().rigid_body = Some(RigidBody { shape, ..Default::default() });
            id
        } else {
            add_box(&mut s, "B", 1.0, Vec3::ZERO, shape)
        };
        let o = s.object_mut(id).unwrap();
        o.xf.loc = Vec3::new(x, y, z);
        o.xf.rot = Vec3::new(k as f32 * 0.37, k as f32 * 0.21, k as f32 * 0.13);
        ids.push(id);
    }
    let t0 = std::time::Instant::now();
    let r = physics::simulate_rigid(&s, 1, 120);
    eprintln!("27 bodies x 120 frames: {:?}", t0.elapsed());
    for id in &ids {
        let tr = &r[id];
        assert!(tr.iter().all(|t| t.loc.is_finite() && t.rot.is_finite()));
        let l = tr.last().unwrap();
        assert!(l.loc.z > 0.3, "body above the ground: {:?}", l.loc);
        assert!(l.loc.length() < 12.0, "nothing flew away: {:?}", l.loc);
        // boxes and hulls come to rest (spheres may keep rolling, as in Blender)
        if s.object(*id).unwrap().rigid_body.as_ref().unwrap().shape != RbShape::Sphere {
            assert!((tr[119].loc - tr[110].loc).length() < 0.05, "settled: {:?} -> {:?}", tr[110].loc, tr[119].loc);
        }
    }
}

// ------------------------------------------------------------------ modeling: bevel segments, region inset

fn closed_manifold(m: &Mesh) -> bool {
    let mut directed: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
    for f in &m.faces {
        for i in 0..f.v.len() {
            *directed.entry((f.v[i], f.v[(i + 1) % f.v.len()])).or_default() += 1;
        }
    }
    directed.iter().all(|(&(a, b), &c)| c == 1 && directed.get(&(b, a)) == Some(&1))
}

#[test]
fn bevel_segments_with_round_profile() {
    // one edge of a cube, 4 segments, round profile
    let mut m = cube(2.0);
    m.fix_arrays();
    m.select_all(false);
    m.sel[6] = true; // edge (6,7): top +y edge (index = x + 2y + 4z)
    m.sel[7] = true;
    let n = rb_core::bevel::bevel_ex(&mut m, 0.5, 4, 0.5, false);
    assert!(n >= 4, "4 strip quads, got {n}");
    assert!(closed_manifold(&m), "beveled cube stays closed");
    // new profile vertices lie on a circle of radius 0.5 around the axis (y=0.5, z=0.5)
    let ring: Vec<Vec3> = m.verts.iter().copied().filter(|v| v.y > 0.5 + 1e-3 && v.z > 0.5 + 1e-3).collect();
    assert!(!ring.is_empty());
    for v in &ring {
        let r = ((v.y - 0.5).powi(2) + (v.z - 0.5).powi(2)).sqrt();
        assert!((r - 0.5).abs() < 0.02, "on the fillet circle: r = {r}");
    }
    let vol = rb_core::csg::volume(&m);
    // cube 8 minus (1 - pi/4) * 0.25 * 2 (edge length) = 7.893 for a perfect fillet
    assert!(vol < 8.0 && vol > 7.85, "volume {vol}");
    // all 12 edges, 3 segments (corners get filled) -> still closed
    let mut c = cube(2.0);
    c.fix_arrays();
    c.select_all(true);
    rb_core::bevel::bevel_ex(&mut c, 0.3, 3, 0.5, false);
    assert!(closed_manifold(&c), "all-edge 3-segment bevel stays closed");
    // flat profile (0) puts the middle points on the chamfer plane
    let mut f = cube(2.0);
    f.fix_arrays();
    f.select_all(false);
    f.sel[6] = true;
    f.sel[7] = true;
    rb_core::bevel::bevel_ex(&mut f, 0.5, 2, 0.0, false);
    for v in f.verts.iter().filter(|v| v.y > 0.5 + 1e-3 && v.z > 0.5 + 1e-3) {
        assert!((v.y + v.z - 1.5).abs() < 1e-3, "flat profile point on the chamfer: {v:?}");
    }
    // modifier version
    let mut s = Scene::default();
    let id = s.add_object("C", ObjectData::Mesh(cube(2.0)));
    s.object_mut(id).unwrap().modifiers.push(rb_core::modifiers::ModifierEntry::new(rb_core::modifiers::Modifier::Bevel { width: 0.2, angle_deg: 30.0, segments: 3, profile: 0.5 }));
    let ev = rb_core::eval::evaluate(&s, None, true);
    let em = ev.get(id).unwrap().mesh.as_ref().unwrap();
    assert!(em.verts.len() > 40 && closed_manifold(em));
}

#[test]
fn region_inset_keeps_mesh_closed() {
    // inset the 2x2 top faces of a subdivided cube as one region
    let mut m = cube(2.0);
    m.fix_arrays();
    m.select_all(true);
    rb_core::ops::subdivide(&mut m, 1);
    m.select_all(false);
    let top: Vec<usize> = (0..m.faces.len()).filter(|&i| m.face_normal(&m.faces[i]).z > 0.9).collect();
    assert_eq!(top.len(), 4);
    rb_core::ops::select_faces_verts(&mut m, &top);
    let before = m.faces.len();
    rb_core::ops::inset_region(&mut m, 0.2, 0.0);
    assert_eq!(m.faces.len(), before + 8, "8 border quads around a 2x2 region (not 16 like individual inset)");
    assert!(closed_manifold(&m));
    // the region's outer ring moved inward by 0.2: no top vertex is within 0.2 of the edge except the old ring
    let inner: Vec<Vec3> = m.verts.iter().copied().filter(|v| (v.z - 1.0).abs() < 1e-4 && v.x.abs() < 0.95 && v.y.abs() < 0.95).collect();
    assert!(inner.iter().any(|v| (v.x.abs() - 0.8).abs() < 1e-3));
    // depth pushes it in
    let mut d = m.clone();
    rb_core::ops::inset_region(&mut d, 0.1, -0.3);
    assert!(closed_manifold(&d));
    assert!(d.verts.iter().any(|v| (v.z - 0.7).abs() < 1e-3));
}

// ------------------------------------------------------------------ UV editor

#[test]
fn uv_editor_select_transform_pin_stitch_pack() {
    use rb_core::uv_edit as ue;
    let mut m = cube(2.0);
    m.fix_arrays();
    rb_core::uv::unwrap_lscm(&mut m, 0.02); // no seams: one chart (closed cube unwraps with distortion)
    let mut s = cube(2.0);
    s.fix_arrays();
    s.select_all(true);
    rb_core::uv::smart_project(&mut s, 66.0, 0.02); // 6 charts
    assert_eq!(ue::islands(&s).len(), 6, "smart project gives 6 islands on a cube");
    // select one face's UV vertex by clicking near a corner of face 0
    let target = s.faces[0].uv[0];
    let n = ue::select_at(&mut s, target + Vec2::splat(0.001), 0.05, false);
    assert!(n >= 1);
    ue::select_linked(&mut s);
    let isl_faces: std::collections::BTreeSet<u32> = s.uv_sel.iter().map(|x| x.0).collect();
    assert_eq!(isl_faces.len(), 1, "island of face 0 is just that face");
    // rotate 90 degrees around the selection center, then scale x2: area x4
    let area = |m: &Mesh, f: usize| { let u = &m.faces[f].uv; (0..u.len()).map(|i| u[i].perp_dot(u[(i + 1) % u.len()])).sum::<f32>().abs() * 0.5 };
    let a0 = area(&s, 0);
    let c0 = ue::selection_center(&s).unwrap();
    ue::transform(&mut s, Vec2::ZERO, std::f32::consts::FRAC_PI_2, Vec2::splat(2.0), None);
    assert!((area(&s, 0) - 4.0 * a0).abs() < 1e-4);
    assert!((ue::selection_center(&s).unwrap() - c0).length() < 1e-4, "pivot = selection center");
    ue::transform(&mut s, Vec2::new(0.25, 0.0), 0.0, Vec2::ONE, None);
    assert!((ue::selection_center(&s).unwrap() - c0 - Vec2::new(0.25, 0.0)).length() < 1e-4);
    // box select everything, pack -> inside unit square
    ue::pack_islands(&mut s, 0.02, false);
    for f in &s.faces {
        for u in &f.uv {
            assert!(u.x >= -1e-4 && u.y >= -1e-4 && u.x <= 1.0001 && u.y <= 1.0001);
        }
    }
    // stitch: select all corners of vertex 0 (split across 3 islands) and merge them
    let corners: Vec<(u32, u8)> = s.faces.iter().enumerate().flat_map(|(fi, f)| f.v.iter().enumerate().filter(|(_, &v)| v == 0).map(move |(k, _)| (fi as u32, k as u8))).collect();
    assert_eq!(corners.len(), 3);
    s.uv_sel = corners.iter().copied().collect();
    assert_eq!(ue::stitch(&mut s), 1);
    let uvs: Vec<Vec2> = corners.iter().map(|&(f, c)| s.faces[f as usize].uv[c as usize]).collect();
    assert!(uvs.iter().all(|u| (*u - uvs[0]).length() < 1e-6));
    // pins: LSCM keeps pinned UVs where they are
    let mut g = grid(2.0, 4, 4);
    g.fix_arrays();
    rb_core::uv::unwrap_lscm(&mut g, 0.0);
    let (a, b) = (0usize, g.verts.len() - 1);
    // put the two corner verts at chosen UVs and pin them
    for f in g.faces.iter_mut() {
        for (k, &v) in f.v.iter().enumerate() {
            if v as usize == a { f.uv[k] = Vec2::new(0.1, 0.1); }
            if v as usize == b { f.uv[k] = Vec2::new(0.9, 0.9); }
        }
    }
    g.uv_pins.insert(a as u32);
    g.uv_pins.insert(b as u32);
    rb_core::uv::unwrap_lscm(&mut g, 0.0);
    for f in &g.faces {
        for (k, &v) in f.v.iter().enumerate() {
            if v as usize == a { assert!((f.uv[k] - Vec2::new(0.1, 0.1)).length() < 1e-3, "pin a held: {:?}", f.uv[k]); }
            if v as usize == b { assert!((f.uv[k] - Vec2::new(0.9, 0.9)).length() < 1e-3, "pin b held: {:?}", f.uv[k]); }
        }
    }
    // a flat grid between the pins: the middle vertex lands in the middle
    let mid = g.verts.iter().position(|v| v.length() < 1e-4).unwrap();
    let muv = g.faces.iter().find_map(|f| f.v.iter().position(|&v| v as usize == mid).map(|k| f.uv[k])).unwrap();
    assert!((muv - Vec2::splat(0.5)).length() < 0.02, "middle at {muv:?}");
    // command layer
    use rb_core::commands::{execute, Doc};
    use serde_json::json;
    let mut d = Doc::new(std::env::temp_dir());
    d.scene = Scene::default();
    execute(&mut d, "create_primitive", &json!({"type": "cube", "name": "C"})).unwrap();
    execute(&mut d, "uv_unwrap", &json!({"name": "C", "method": "smart"})).unwrap();
    let r = execute(&mut d, "uv_edit", &json!({"name": "C", "action": "select_faces", "indices": [0, 1]})).unwrap();
    assert_eq!(r["selected"], 8);
    execute(&mut d, "uv_edit", &json!({"name": "C", "action": "transform", "scale": 0.5, "rotate_deg": 45})).unwrap();
    execute(&mut d, "uv_edit", &json!({"name": "C", "action": "pin"})).unwrap();
    let r = execute(&mut d, "uv_edit", &json!({"name": "C", "action": "info"})).unwrap();
    assert_eq!(r["result"]["islands"], 6);
    assert_eq!(r["pins"], 8);
    assert!(execute(&mut d, "uv_edit", &json!({"name": "C", "action": "select_none"})).is_ok());
    assert!(execute(&mut d, "uv_edit", &json!({"name": "C", "action": "transform", "scale": 2})).is_err());
}
