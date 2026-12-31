use glam::{Mat4, Vec3};
use rb_core::anim::{Channel, Interp};
use rb_core::commands::{self, Doc};
use rb_core::mesh::Mesh;
use rb_core::primitives::*;
use rb_core::scene::*;
use serde_json::json;
use std::collections::HashMap;

/// Closed, consistently oriented 2-manifold: each directed edge exactly once and its reverse exactly once.
fn assert_closed_manifold(m: &Mesh, what: &str) {
    let mut directed: HashMap<(u32, u32), usize> = HashMap::new();
    for f in &m.faces {
        for i in 0..f.v.len() {
            *directed.entry((f.v[i], f.v[(i + 1) % f.v.len()])).or_default() += 1;
        }
    }
    for (&(a, b), &c) in &directed {
        assert_eq!(c, 1, "{what}: directed edge {a}->{b} used {c} times");
        assert_eq!(directed.get(&(b, a)), Some(&1), "{what}: edge {a}->{b} has no opposite (hole or flipped face)");
    }
}

fn volume(m: &Mesh) -> f32 {
    rb_core::csg::volume(m)
}

#[test]
fn primitives_are_closed() {
    assert_closed_manifold(&cube(2.0), "cube");
    assert_closed_manifold(&uv_sphere(1.0, 16, 8), "uv sphere");
    assert_closed_manifold(&cylinder(1.0, 2.0, 12), "cylinder");
    assert_closed_manifold(&cone(1.0, 0.0, 2.0, 12), "cone");
    assert_closed_manifold(&torus(1.0, 0.25, 16, 8), "torus");
    assert_closed_manifold(&ico_sphere(1.0, 2), "ico sphere");
    assert!((volume(&cube(2.0)) - 8.0).abs() < 1e-4);
    assert!((volume(&uv_sphere(1.0, 32, 16)) - 4.18879).abs() < 0.15);
    let p = plane(2.0);
    assert_eq!(p.faces.len(), 1);
    assert_eq!(grid(2.0, 4, 4).faces.len(), 16);
}

#[test]
fn extrude_inset_keep_manifold() {
    let mut m = cube(2.0);
    m.select_all(false);
    m.select_face(1, true); // top
    rb_core::ops::extrude(&mut m, 1.0);
    assert_eq!(m.verts.len(), 12);
    assert_eq!(m.faces.len(), 10);
    assert_closed_manifold(&m, "extrude");
    assert!((volume(&m) - 12.0).abs() < 1e-3, "volume {}", volume(&m));
    rb_core::ops::inset(&mut m, 0.25, 0.0);
    assert_eq!(m.faces.len(), 14);
    assert_closed_manifold(&m, "inset");
}

#[test]
fn loop_cut_and_subdivide() {
    let mut m = cube(2.0);
    rb_core::ops::loop_cut(&mut m, 0, 1, 1);
    assert_eq!(m.faces.len(), 10);
    assert_eq!(m.verts.len(), 12);
    assert_closed_manifold(&m, "loop cut");
    let mut m2 = cube(2.0);
    rb_core::ops::loop_cut(&mut m2, 0, 1, 3);
    assert_eq!(m2.faces.len(), 6 - 4 + 16);
    assert_closed_manifold(&m2, "loop cut x3");
    let mut s = cube(2.0);
    s.select_all(true);
    rb_core::ops::subdivide(&mut s, 1);
    assert_eq!(s.faces.len(), 24);
    assert_closed_manifold(&s, "subdivide");
    // partial subdivide keeps neighbours watertight via inserted verts
    let mut p = cube(2.0);
    p.select_all(false);
    p.select_face(1, true);
    rb_core::ops::subdivide(&mut p, 1);
    assert_closed_manifold(&p, "partial subdivide");
}

#[test]
fn merge_remove_doubles_delete() {
    let mut m = cube(2.0);
    let c = cube(2.0);
    m.append(&c);
    m.select_all(false);
    let merged = rb_core::ops::remove_doubles(&mut m, 1e-4);
    assert_eq!(merged, 8);
    assert_eq!(m.verts.len(), 8);
    let mut m = cube(2.0);
    m.select_all(false);
    m.sel[0] = true;
    m.sel[1] = true;
    rb_core::ops::merge_center(&mut m);
    assert_eq!(m.verts.len(), 7);
    assert_closed_manifold(&m, "merge");
    let mut d = cube(2.0);
    d.select_all(false);
    d.select_face(1, true);
    rb_core::ops::delete(&mut d, rb_core::ops::DeleteMode::OnlyFaces);
    assert_eq!(d.faces.len(), 5);
    let mut v = cube(2.0);
    v.select_all(false);
    v.sel[0] = true;
    rb_core::ops::delete_verts(&mut v);
    assert_eq!(v.verts.len(), 7);
    assert_eq!(v.faces.len(), 3);
}

#[test]
fn bevel_edges_and_vertices() {
    let mut m = cube(2.0);
    m.select_all(true);
    let n = rb_core::bevel::bevel(&mut m, 0.2, false);
    assert!(n > 0);
    assert_eq!(m.faces.len(), 26, "6 faces + 12 bevel quads + 8 corner triangles");
    assert_closed_manifold(&m, "bevel all edges");
    assert!(volume(&m) < 8.0 && volume(&m) > 7.0);
    let mut s = cube(2.0);
    s.select_all(false);
    s.sel[0] = true;
    s.sel[1] = true;
    rb_core::bevel::bevel(&mut s, 0.2, false);
    assert_eq!(s.faces.len(), 7);
    assert_closed_manifold(&s, "bevel one edge");
    let mut v = cube(2.0);
    v.select_all(false);
    v.sel[7] = true;
    rb_core::bevel::bevel(&mut v, 0.3, true);
    assert_eq!(v.faces.len(), 7);
    assert_eq!(v.verts.len(), 10);
    assert_closed_manifold(&v, "vertex bevel");
}

#[test]
fn knife_bridge_spin_fill() {
    let mut m = cube(2.0);
    m.select_all(false);
    let cuts = rb_core::ops::bisect(&mut m, Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), false);
    assert_eq!(cuts, 4);
    assert_eq!(m.faces.len(), 10);
    assert_closed_manifold(&m, "bisect");
    // open cylinder (no caps) -> delete caps, bridge back? Use two separate rings:
    let mut c = cylinder(1.0, 2.0, 8);
    c.faces.retain(|f| f.v.len() != 8);
    assert_eq!(c.faces.len(), 8);
    // fill one cap back
    c.select_all(false);
    for v in 0..8 {
        c.sel[v] = true;
    }
    rb_core::ops::fill(&mut c).unwrap();
    c.select_all(false);
    for v in 8..16 {
        c.sel[v] = true;
    }
    rb_core::ops::fill(&mut c).unwrap();
    assert_closed_manifold(&c, "fill caps");
    // bridge: two separate squares
    let mut b = Mesh::new();
    let mut p1 = grid(1.0, 1, 1);
    p1.flip_normals(false);
    let mut p2 = grid(1.0, 1, 1);
    p2.transform(Mat4::from_translation(Vec3::Z * 2.0));
    b.append(&p1);
    b.append(&p2);
    b.select_all(true);
    let made = rb_core::ops::bridge_loops(&mut b).unwrap();
    assert_eq!(made, 4);
    assert_closed_manifold(&b, "bridge");
    // spin a profile edge into a ring
    let mut s = Mesh::new();
    s.verts = vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)];
    s.faces = vec![];
    s.fix_arrays();
    s.select_all(true);
    // spin needs an edge: use a degenerate helper face-free edge via extrude_edges path
    let mut prof = grid(1.0, 1, 1);
    prof.select_all(false);
    prof.sel[1] = true;
    prof.sel[3] = true;
    let made = rb_core::ops::spin(&mut prof, Vec3::ZERO, Vec3::Z, 360.0, 8);
    assert_eq!(made, 8);
}

#[test]
fn subsurf_mirror_array_solidify_boolean() {
    let c = cube(2.0);
    let s = rb_core::subdiv::catmull_clark(&c, 1);
    assert_eq!(s.faces.len(), 24);
    assert_eq!(s.verts.len(), 26);
    assert_closed_manifold(&s, "subsurf");
    assert!(volume(&s) < 8.0);
    let s2 = rb_core::subdiv::catmull_clark(&c, 2);
    assert_eq!(s2.faces.len(), 96);
    // mirror a half cube (open at x=0)
    let mut half = cube(2.0);
    half.transform(Mat4::from_translation(Vec3::new(1.0, 0.0, 0.0)));
    half.select_all(false);
    let left: Vec<usize> = (0..half.faces.len()).filter(|&i| half.faces[i].v.iter().all(|&v| half.verts[v as usize].x.abs() < 1e-5)).collect();
    for &f in &left {
        half.select_face(f, true);
    }
    rb_core::ops::delete(&mut half, rb_core::ops::DeleteMode::OnlyFaces);
    let full = rb_core::modifiers::mirror(&half, [true, false, false], true, 0.001);
    assert_eq!(full.verts.len(), 12);
    assert_closed_manifold(&full, "mirror merge");
    let arr = rb_core::modifiers::array(&c, 3, Vec3::X, Vec3::ZERO, false);
    assert_eq!(arr.faces.len(), 18);
    let sol = rb_core::modifiers::solidify(&plane(2.0), 0.1, -1.0);
    assert_eq!(sol.faces.len(), 6);
    assert_closed_manifold(&sol, "solidify");
    let mut b = cube(2.0);
    b.transform(Mat4::from_translation(Vec3::new(1.0, 1.0, 1.0)));
    let diff = rb_core::csg::boolean(&c, &b, rb_core::csg::BoolOp::Difference);
    assert!((volume(&diff) - 7.0).abs() < 0.01, "difference volume {}", volume(&diff));
    let uni = rb_core::csg::boolean(&c, &b, rb_core::csg::BoolOp::Union);
    assert!((volume(&uni) - 15.0).abs() < 0.01, "union volume {}", volume(&uni));
    let inter = rb_core::csg::boolean(&c, &b, rb_core::csg::BoolOp::Intersect);
    assert!((volume(&inter) - 1.0).abs() < 0.01, "intersect volume {}", volume(&inter));
}

#[test]
fn decimate_reduces_and_lods() {
    let s = uv_sphere(1.0, 48, 24);
    let before = s.tri_count();
    let d = rb_core::decimate::decimate(&s, 0.25, None);
    assert!(d.tri_count() <= before / 4 + 4, "{} -> {}", before, d.tri_count());
    assert!(d.tri_count() > 20);
    assert_closed_manifold(&d, "decimated sphere");
    assert!((volume(&d) - volume(&s)).abs() / volume(&s) < 0.15);
    let t = rb_core::decimate::decimate(&s, 1.0, Some(500));
    assert!(t.tri_count() <= 504);
    let l = rb_core::decimate::lods(&s, &[0.5, 0.1]);
    assert!(l[0].tri_count() > l[1].tri_count());
}

#[test]
fn uv_projections_and_lscm() {
    let mut c = cube(2.0);
    let charts = rb_core::uv::smart_project(&mut c, 66.0, 0.02);
    assert_eq!(charts, 6);
    for f in &c.faces {
        for u in &f.uv {
            assert!(u.x >= -1e-4 && u.x <= 1.0001 && u.y >= -1e-4 && u.y <= 1.0001);
        }
    }
    let mut g = grid(2.0, 6, 6);
    for f in g.faces.iter_mut() {
        for u in f.uv.iter_mut() {
            *u = glam::Vec2::ZERO;
        }
    }
    let n = rb_core::uv::unwrap_lscm(&mut g, 0.0);
    assert_eq!(n, 1);
    assert!(rb_core::uv::area_distortion(&g) < 0.02, "lscm distortion {}", rb_core::uv::area_distortion(&g));
    let mut cyl = cylinder(1.0, 2.0, 16);
    rb_core::uv::cylinder_project(&mut cyl);
    let mut sph = uv_sphere(1.0, 16, 8);
    rb_core::uv::sphere_project(&mut sph, false);
    rb_core::uv::cube_project(&mut sph, 2.0);
}

#[test]
fn rigging_weights_skinning_ik() {
    let arm = rb_core::rig::r15_armature(1.0);
    assert_eq!(arm.bones.len(), 16);
    let mut body = rb_core::rig::r15_body(&arm, 1.0);
    rb_core::rig::auto_weights(&mut body, &arm, Mat4::IDENTITY);
    for w in &body.weights {
        let s: f32 = w.iter().map(|x| x.1).sum();
        assert!((s - 1.0).abs() < 1e-4 && w.len() <= 4);
    }
    // pose the right upper arm and skin
    let mut pose = vec![Transform::default(); arm.bones.len()];
    let ra = arm.find("RightUpperArm").unwrap();
    pose[ra].rot = Vec3::new(1.2, 0.0, 0.0);
    let sk = arm.skin_matrices(&pose);
    let skinned = rb_core::modifiers::skin(&body, &sk);
    let moved = rb_core::sculpt::moved_count(&body, &skinned);
    assert!(moved > 0 && moved < body.verts.len());
    // rest pose skin is identity
    let rest = arm.skin_matrices(&vec![Transform::default(); arm.bones.len()]);
    assert_eq!(rb_core::sculpt::moved_count(&body, &rb_core::modifiers::skin(&body, &rest)), 0);
    // IK reaches a target
    let mut pose = vec![Transform::default(); arm.bones.len()];
    let hand = arm.find("RightLowerArm").unwrap();
    let target = Vec3::new(2.2, -0.8, 3.0);
    rb_core::rig::solve_ik(&arm, &mut pose, hand, target, 2, 30);
    let g = arm.pose_matrices(&pose);
    let tip = g[hand].transform_point3(Vec3::new(0.0, arm.bones[hand].length(), 0.0));
    assert!(tip.distance(target) < 0.15, "ik tip {:?}", tip);
    // weight paint
    let mut m = cube(2.0);
    m.weights = vec![vec![(0, 1.0)]; 8];
    rb_core::rig::paint_weight(&mut m, 1, Vec3::new(1.0, 1.0, 1.0), 0.5, 1.0, false);
    assert!(rb_core::rig::weight_of(&m, 7, 1) > 0.9);
}

#[test]
fn animation_curves_and_nla() {
    let mut s = Scene::default();
    let id = s.add_object("Box", ObjectData::Mesh(cube(1.0)));
    s.object_mut(id).unwrap().xf.loc = Vec3::ZERO;
    rb_core::anim::insert_keyframe(&mut s, id, None, &[Channel::Location], 1.0, Interp::Bezier).unwrap();
    s.object_mut(id).unwrap().xf.loc = Vec3::new(0.0, 0.0, 10.0);
    rb_core::anim::insert_keyframe(&mut s, id, None, &[Channel::Location], 11.0, Interp::Bezier).unwrap();
    rb_core::anim::evaluate(&mut s, 6.0);
    let z = s.object(id).unwrap().xf.loc.z;
    assert!((z - 5.0).abs() < 0.01, "bezier midpoint {z}");
    rb_core::anim::evaluate(&mut s, 3.0);
    let z3 = s.object(id).unwrap().xf.loc.z;
    assert!(z3 < 2.0, "ease-in: {z3}");
    rb_core::anim::set_interpolation(&mut s, id, Interp::Linear);
    rb_core::anim::evaluate(&mut s, 3.0);
    assert!((s.object(id).unwrap().xf.loc.z - 2.0).abs() < 1e-3);
    // NLA strip repeat
    let a = s.object_mut(id).unwrap().anim.action.take().unwrap();
    s.object_mut(id).unwrap().anim.nla.push(rb_core::anim::NlaStrip { action: a, start: 101.0, repeat: 2.0, influence: 1.0, mute: false });
    rb_core::anim::evaluate(&mut s, 106.0);
    assert!((s.object(id).unwrap().xf.loc.z - 5.0).abs() < 0.01);
    rb_core::anim::evaluate(&mut s, 116.0);
    assert!((s.object(id).unwrap().xf.loc.z - 5.0).abs() < 0.01, "repeat");
}

#[test]
fn particles_and_bake() {
    let mut s = Scene::default();
    let id = s.add_object("E", ObjectData::Mesh(plane(1.0)));
    let ps = rb_core::particles::ParticleSystem { rate: 24.0, frame_start: 1.0, frame_end: 25.0, lifetime: 10.0, ..Default::default() };
    s.object_mut(id).unwrap().particles = Some(ps.clone());
    let p1 = ps.simulate(s.object(id).unwrap().mesh(), Mat4::IDENTITY, 12.0, 24.0);
    let p2 = ps.simulate(s.object(id).unwrap().mesh(), Mat4::IDENTITY, 12.0, 24.0);
    assert_eq!(p1.len(), p2.len());
    assert!(p1.len() >= 9 && p1.len() <= 11, "alive {}", p1.len());
    let ids = rb_core::particles::bake_to_instances(&mut s, id, 50).unwrap();
    assert_eq!(ids.len(), 24);
    assert!(s.object(ids[0]).unwrap().anim.action.is_some());
}

#[test]
fn sculpt_brushes_and_dyntopo() {
    for b in [rb_core::sculpt::Brush::Draw, rb_core::sculpt::Brush::Inflate, rb_core::sculpt::Brush::Smooth, rb_core::sculpt::Brush::Flatten, rb_core::sculpt::Brush::Crease, rb_core::sculpt::Brush::Grab] {
        let mut m = ico_sphere(1.0, 3);
        let before = m.clone();
        let c = Vec3::new(0.0, 0.0, 1.0);
        let n = rb_core::sculpt::sculpt_dab(&mut m, &rb_core::sculpt::Stroke { brush: b, center: c, radius: 0.5, strength: 0.8, delta: Vec3::new(0.1, 0.0, 0.0), invert: false, view_dir: Vec3::NEG_Z });
        assert!(n > 0);
        assert!(rb_core::sculpt::moved_count(&before, &m) > 0, "{b:?} moved nothing");
    }
    let mut m = ico_sphere(1.0, 1);
    let before = m.verts.len();
    let s = rb_core::sculpt::dyntopo(&mut m, Vec3::Z, 0.8, 0.2, 500);
    assert!(s > 0 && m.verts.len() > before);
    assert_closed_manifold(&m, "dyntopo");
    let hit = rb_core::sculpt::raycast(&cube(2.0), Vec3::new(0.0, 0.0, 5.0), Vec3::NEG_Z).unwrap();
    assert!((hit.point.z - 1.0).abs() < 1e-4);
    let mut img = ImageTex::new_blank("t", 32, 32, [0, 0, 0, 255]);
    let mut c = cube(2.0);
    rb_core::uv::smart_project(&mut c, 66.0, 0.0);
    rb_core::sculpt::texture_paint(&c, &hit, &mut img, 4.0, [1.0, 0.0, 0.0, 1.0], 1.0);
    assert!(img.rgba.chunks(4).any(|p| p[0] > 200));
    let mut vp = cube(2.0);
    rb_core::sculpt::vertex_paint(&mut vp, Vec3::new(1.0, 1.0, 1.0), 0.5, [0.0, 1.0, 0.0, 1.0], 1.0);
    assert_eq!(vp.colors.len(), 8);
}

#[test]
fn curves_text_nodes() {
    let mut c = rb_core::curve::new_curve(&[Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0), Vec3::new(2.0, 0.0, 0.0)], false);
    c.bevel_depth = 0.1;
    let m = rb_core::curve::curve_to_mesh(&c);
    assert_closed_manifold(&m, "curve tube");
    let t = rb_core::curve::text_to_mesh(&TextObj { body: "RB 1".into(), size: 1.0, extrude: 0.2, spacing: 1.0 });
    assert!(t.faces.len() > 50);
    // pixel glyphs can touch diagonally (non-manifold edges), but must stay watertight
    let mut d: HashMap<(u32, u32), i32> = HashMap::new();
    for f in &t.faces {
        for i in 0..f.v.len() {
            let (a, b) = (f.v[i], f.v[(i + 1) % f.v.len()]);
            *d.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
        }
    }
    assert!(d.values().all(|&x| x == 0), "text mesh has holes");
    let base = Material::default();
    let mut tree = rb_core::nodes::NodeTree::default_for(&base);
    let rgb = tree.add(rb_core::nodes::NodeKind::Rgb { color: [0.1, 0.2, 0.3, 1.0] }, [0.0, 0.0]);
    let p = tree.nodes.iter().find(|n| matches!(n.kind, rb_core::nodes::NodeKind::Principled { .. })).unwrap().id;
    tree.link(rgb, p, "Base Color");
    let v = tree.add(rb_core::nodes::NodeKind::Value { value: 0.9 }, [0.0, 0.0]);
    tree.link(v, p, "Metallic");
    let m = tree.compile(&base);
    assert_eq!(m.base_color, [0.1, 0.2, 0.3, 1.0]);
    assert!((m.metallic - 0.9).abs() < 1e-6);
}

fn rich_scene() -> Doc {
    let dir = std::env::temp_dir().join(format!("rbtest{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut d = Doc::new(dir);
    commands::execute(&mut d, "set_material", &json!({"name": "Cube", "color": [1, 0, 0, 1]})).unwrap();
    d.scene.images.push(ImageTex::new_blank("checker", 8, 8, [255, 0, 255, 255]));
    d.scene.materials[1].base_color_tex = Some(0);
    commands::execute(&mut d, "add_r15_rig", &json!({})).unwrap();
    for (f, r) in [(1, 0), (10, 60)] {
        commands::execute(&mut d, "pose_bone", &json!({"armature": "R15Rig", "bone": "LeftUpperArm", "rotation_deg": [r, 0, 0]})).unwrap();
        commands::execute(&mut d, "add_keyframe", &json!({"name": "R15Rig", "bone": "LeftUpperArm", "frame": f, "channels": ["rotation"]})).unwrap();
    }
    commands::execute(&mut d, "add_keyframe", &json!({"name": "Cube", "frame": 1})).unwrap();
    commands::execute(&mut d, "transform", &json!({"name": "Cube", "location": [0, 0, 3], "rotation_deg": [0, 0, 90]})).unwrap();
    commands::execute(&mut d, "add_keyframe", &json!({"name": "Cube", "frame": 20})).unwrap();
    commands::execute(&mut d, "shape_key", &json!({"name": "Cube", "action": "add", "key": "Squash"})).unwrap();
    d
}

#[test]
fn gltf_export_validates_with_parser() {
    let d = rich_scene();
    let glb = rb_core::io_gltf::export_glb(&d.scene, &Default::default()).unwrap();
    let (doc, buffers, images) = gltf::import_slice(&glb).expect("gltf crate must load our GLB");
    assert_eq!(doc.skins().count(), 1);
    assert_eq!(doc.skins().next().unwrap().joints().count(), 16);
    assert!(doc.animations().count() >= 2);
    assert_eq!(images.len(), 1);
    assert!(doc.meshes().count() >= 2);
    for m in doc.meshes() {
        for p in m.primitives() {
            let r = p.reader(|b| Some(&buffers[b.index()]));
            let n = r.read_positions().unwrap().count();
            assert!(r.read_indices().unwrap().into_u32().all(|i| (i as usize) < n));
            if let Some(w) = r.read_weights(0) {
                for q in w.into_f32() {
                    assert!((q.iter().sum::<f32>() - 1.0).abs() < 1e-3);
                }
            }
        }
    }
    let gltf_text = rb_core::io_gltf::export_gltf(&d.scene, &Default::default()).unwrap();
    gltf::Gltf::from_slice(gltf_text.as_bytes()).expect("gltf json parses");
    // round trip import
    let mut s2 = Scene::default();
    let ids = rb_core::io_gltf::import(&mut s2, &glb, "rt").unwrap();
    assert!(ids.len() >= 3);
    let tris: usize = s2.objects.iter().filter_map(|o| o.mesh()).map(|m| m.tri_count()).sum();
    assert!(tris >= 12);
}

#[test]
fn fbx_export_structure() {
    let d = rich_scene();
    let out = rb_core::io_fbx::export_fbx(&d.scene, &Default::default()).unwrap();
    let nodes = rb_core::io_fbx::parse(&out.fbx).expect("our FBX reader parses the file");
    let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    for want in ["FBXHeaderExtension", "GlobalSettings", "Definitions", "Objects", "Connections", "Takes"] {
        assert!(names.contains(&want), "missing {want}");
    }
    let objs = nodes.iter().find(|n| n.name == "Objects").unwrap();
    let count = |k: &str, c: &str| objs.children.iter().filter(|n| n.name == k && n.props.get(2).map(|p| p == c).unwrap_or(c.is_empty())).count();
    assert!(count("Geometry", "Mesh") >= 2);
    assert_eq!(count("Model", "LimbNode"), 16);
    assert_eq!(count("Deformer", "Skin"), 1);
    assert_eq!(count("Deformer", "Cluster"), 16);
    assert!(objs.children.iter().any(|n| n.name == "AnimationCurve"));
    assert!(objs.children.iter().any(|n| n.name == "Video"));
    assert_eq!(&out.fbx[out.fbx.len() - 16..], &[0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29, 0x0b]);
    assert_eq!(out.textures.len(), 1);
}

#[test]
fn obj_roundtrip_and_project() {
    let d = rich_scene();
    let (obj, mtl) = rb_core::io_obj::export_obj(&d.scene, &Default::default(), "t.mtl").unwrap();
    let mut s = Scene::default();
    let ids = rb_core::io_obj::import_obj(&mut s, &obj, Some(&mtl), "t").unwrap();
    assert!(ids.len() >= 2);
    let saved = rb_core::project::save(&d.scene).unwrap();
    let loaded = rb_core::project::load(&saved).unwrap();
    assert_eq!(loaded, d.scene);
}

#[test]
fn commands_undo_redo_and_roblox() {
    let mut d = Doc::new(std::env::temp_dir());
    let n0 = d.scene.objects.len();
    commands::execute(&mut d, "create_primitive", &json!({"type": "torus"})).unwrap();
    commands::execute(&mut d, "edit_mesh", &json!({"name": "Torus", "op": "select_all"})).unwrap();
    commands::execute(&mut d, "edit_mesh", &json!({"name": "Torus", "op": "subdivide"})).unwrap();
    assert_eq!(d.scene.objects.len(), n0 + 1);
    commands::execute(&mut d, "undo", &json!({})).unwrap();
    commands::execute(&mut d, "undo", &json!({})).unwrap();
    commands::execute(&mut d, "undo", &json!({})).unwrap();
    assert_eq!(d.scene.objects.len(), n0);
    commands::execute(&mut d, "redo", &json!({})).unwrap();
    assert_eq!(d.scene.objects.len(), n0 + 1);
    assert!(commands::execute(&mut d, "edit_mesh", &json!({"name": "Nope", "op": "extrude"})).is_err());
    // big mesh fails roblox validation, decimate fixes it
    commands::execute(&mut d, "create_primitive", &json!({"type": "sphere", "name": "Big", "segments": 160})).unwrap();
    let rep = rb_core::roblox::validate(&d.scene, false);
    assert!(!rep.ok);
    commands::execute(&mut d, "decimate", &json!({"name": "Big", "target_tris": 19000})).unwrap();
    assert!(rb_core::roblox::validate(&d.scene, false).ok);
    let specs = commands::tool_specs();
    assert!(specs.len() >= 40);
    for s in &specs {
        assert_eq!(s.schema["type"], "object");
    }
}

#[test]
fn modifier_stack_evaluation_and_apply() {
    let mut d = Doc::new(std::env::temp_dir());
    commands::execute(&mut d, "add_modifier", &json!({"name": "Cube", "type": "bevel", "params": {"width": 0.1}})).unwrap();
    commands::execute(&mut d, "add_modifier", &json!({"name": "Cube", "type": "array", "params": {"count": 2}})).unwrap();
    commands::execute(&mut d, "create_primitive", &json!({"type": "cylinder", "name": "Hole", "size": 1})).unwrap();
    commands::execute(&mut d, "add_modifier", &json!({"name": "Cube", "type": "boolean", "params": {"object": "Hole"}})).unwrap();
    let ev = rb_core::eval::evaluate(&d.scene, None, true);
    let id = d.scene.id_of("Cube").unwrap();
    let t = ev.get(id).unwrap().mesh.as_ref().unwrap().tri_count();
    assert!(t > 52, "stack produced {t} tris");
    commands::execute(&mut d, "apply_modifier", &json!({"name": "Cube", "index": 0})).unwrap();
    assert_eq!(d.scene.object(id).unwrap().modifiers.len(), 2);
    assert_eq!(d.scene.object(id).unwrap().mesh().unwrap().faces.len(), 26);
}

#[test]
fn constraints_and_render() {
    let mut d = Doc::new(std::env::temp_dir());
    commands::execute(&mut d, "create_primitive", &json!({"type": "sphere", "name": "Target", "location": [3, 0, 0]})).unwrap();
    commands::execute(&mut d, "add_constraint", &json!({"name": "Cube", "type": "copy_location", "target": "Target"})).unwrap();
    commands::execute(&mut d, "add_constraint", &json!({"name": "Camera", "type": "track_to", "target": "Cube"})).unwrap();
    let ev = rb_core::eval::evaluate(&d.scene, None, true);
    let id = d.scene.id_of("Cube").unwrap();
    assert!((ev.world[&id].transform_point3(Vec3::ZERO) - Vec3::new(3.0, 0.0, 0.0)).length() < 1e-4);
    let img = rb_core::render::render(&d.scene, &Default::default());
    let bg = [img.rgba[0] as i32, img.rgba[1] as i32, img.rgba[2] as i32];
    let lit = img.rgba.chunks(4).filter(|p| (p[0] as i32 - bg[0]).abs() + (p[1] as i32 - bg[1]).abs() + (p[2] as i32 - bg[2]).abs() > 30).count();
    assert!(lit > 2000, "lit pixels {lit}");
}
