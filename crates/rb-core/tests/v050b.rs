//! 0.5.0 tests: geometry nodes depth, fluids, hair, force fields, dynamic paint, ocean, rigid-body
//! constraints, shading/render passes/denoise/bake, compositor, animation, modeling, commands.
use glam::{Mat4, Vec3};
use rb_core::commands::{self, Doc};
use rb_core::geonodes::{self, GVal, GeoNodeKind, GeoTree};
use rb_core::scene::{ObjectData, Scene};
use rb_core::v5;
use serde_json::json;

fn tmpdir(n: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("rb050_{n}_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

fn eval_tree(t: &GeoTree, m: &rb_core::mesh::Mesh) -> rb_core::mesh::Mesh {
    geonodes::evaluate(t, m).unwrap()
}

// ---------------------------------------------------------------- geometry nodes

#[test]
fn gn_curves_to_mesh_and_fill() {
    let mut t = GeoTree::default();
    let out = t.add(GeoNodeKind::GroupOutput, [0.0, 0.0]);
    let line = t.add(GeoNodeKind::CurveLine, [0.0, 0.0]);
    let res = t.add(GeoNodeKind::ResampleCurve, [0.0, 0.0]);
    let circ = t.add(GeoNodeKind::CurveCircle, [0.0, 0.0]);
    let c2m = t.add(GeoNodeKind::CurveToMesh, [0.0, 0.0]);
    t.node_mut(circ).unwrap().values.insert("Radius".into(), GVal::F(0.2));
    t.node_mut(circ).unwrap().values.insert("Resolution".into(), GVal::I(8));
    t.node_mut(res).unwrap().values.insert("Count".into(), GVal::I(5));
    t.node_mut(c2m).unwrap().values.insert("Fill Caps".into(), GVal::B(true));
    t.link(line, "Curve", res, "Curve").unwrap();
    t.link(res, "Curve", c2m, "Curve").unwrap();
    t.link(circ, "Curve", c2m, "Profile Curve").unwrap();
    t.link(c2m, "Mesh", out, "Geometry").unwrap();
    let m = eval_tree(&t, &rb_core::primitives::cube(1.0));
    assert_eq!(m.verts.len(), 5 * 8);
    assert_eq!(m.faces.len(), 4 * 8 + 2);
    // a closed tube with caps: every edge used twice
    assert!(m.edge_faces().values().all(|v| v.len() == 2));
    // Fill Curve: circle -> one n-gon
    let mut t2 = GeoTree::default();
    let o2 = t2.add(GeoNodeKind::GroupOutput, [0.0, 0.0]);
    let c = t2.add(GeoNodeKind::CurveCircle, [0.0, 0.0]);
    let fill = t2.add(GeoNodeKind::FillCurve, [0.0, 0.0]);
    t2.link(c, "Curve", fill, "Curve").unwrap();
    t2.link(fill, "Mesh", o2, "Geometry").unwrap();
    let f = eval_tree(&t2, &rb_core::mesh::Mesh::new());
    assert_eq!(f.faces.len(), 1);
    assert_eq!(f.faces[0].v.len(), 32);
    // Mesh to Curve -> Curve to Mesh round trip keeps the loops
    let mut t3 = GeoTree::default();
    let i3 = t3.add(GeoNodeKind::GroupInput, [0.0, 0.0]);
    let o3 = t3.add(GeoNodeKind::GroupOutput, [0.0, 0.0]);
    let m2c = t3.add(GeoNodeKind::MeshToCurve, [0.0, 0.0]);
    t3.link(i3, "Geometry", m2c, "Mesh").unwrap();
    let info = {
        let mut tt = t3.clone();
        let c2 = tt.add(GeoNodeKind::CurveToMesh, [0.0, 0.0]);
        tt.link(m2c, "Curve", c2, "Curve").unwrap();
        tt.link(c2, "Mesh", o3, "Geometry").unwrap();
        geonodes::inspect(&tt, &rb_core::primitives::grid(2.0, 2, 2)).unwrap()
    };
    assert!(info["faces"].as_u64().unwrap() > 0);
}

#[test]
fn gn_boolean_volume_delete_separate_switch() {
    let parse = |n: &str, op: Option<&str>| GeoNodeKind::parse(n, op).unwrap();
    // boolean difference of a cube minus a shifted cube -> half volume
    let mut t = GeoTree::default();
    let gi = t.add(parse("GroupInput", None), [0.0, 0.0]);
    let go = t.add(parse("GroupOutput", None), [0.0, 0.0]);
    let c2 = t.add(parse("MeshCube", None), [0.0, 0.0]);
    let tr = t.add(parse("Transform", None), [0.0, 0.0]);
    let bo = t.add(parse("MeshBoolean", Some("difference")), [0.0, 0.0]);
    t.node_mut(tr).unwrap().values.insert("Translation".into(), GVal::V(Vec3::new(0.5, 0.0, 0.0)));
    t.link(c2, "Mesh", tr, "Geometry").unwrap();
    t.link(gi, "Geometry", bo, "Mesh 1").unwrap();
    t.link(tr, "Geometry", bo, "Mesh 2").unwrap();
    t.link(bo, "Mesh", go, "Geometry").unwrap();
    let m = eval_tree(&t, &rb_core::primitives::cube(1.0));
    let vol = v5::geom::mesh_volume(&m);
    assert!((vol - 0.5).abs() < 0.02, "{vol}");
    // points -> volume -> mesh
    let mut t2 = GeoTree::default();
    let go2 = t2.add(parse("GroupOutput", None), [0.0, 0.0]);
    let line = t2.add(parse("MeshLine", None), [0.0, 0.0]);
    let p2v = t2.add(parse("PointsToVolume", None), [0.0, 0.0]);
    let v2m = t2.add(parse("VolumeToMesh", None), [0.0, 0.0]);
    t2.node_mut(line).unwrap().values.insert("Count".into(), GVal::I(3));
    t2.node_mut(line).unwrap().values.insert("Offset".into(), GVal::V(Vec3::new(0.6, 0.0, 0.0)));
    t2.node_mut(p2v).unwrap().values.insert("Radius".into(), GVal::F(0.4));
    t2.link(line, "Mesh", p2v, "Points").unwrap();
    t2.link(p2v, "Volume", v2m, "Volume").unwrap();
    t2.link(v2m, "Mesh", go2, "Geometry").unwrap();
    let blob = eval_tree(&t2, &rb_core::mesh::Mesh::new());
    assert!(blob.faces.len() > 50);
    assert!(blob.edge_faces().values().all(|v| v.len() == 2));
    let (lo, hi) = blob.bounds();
    assert!(lo.x < -0.3 && hi.x > 1.5, "{lo} {hi}");
    // delete geometry with a Compare(position.z > 0) selection on a sphere
    let mut t3 = GeoTree::default();
    let gi3 = t3.add(parse("GroupInput", None), [0.0, 0.0]);
    let go3 = t3.add(parse("GroupOutput", None), [0.0, 0.0]);
    let pos = t3.add(parse("Position", None), [0.0, 0.0]);
    let sep = t3.add(parse("SeparateXyz", None), [0.0, 0.0]);
    let cmp = t3.add(parse("Compare", Some("gt")), [0.0, 0.0]);
    let del = t3.add(parse("DeleteGeometry", None), [0.0, 0.0]);
    t3.link(pos, "Position", sep, "Vector").unwrap();
    t3.link(sep, "Z", cmp, "A").unwrap();
    t3.link(cmp, "Result", del, "Selection").unwrap();
    t3.link(gi3, "Geometry", del, "Geometry").unwrap();
    t3.link(del, "Geometry", go3, "Geometry").unwrap();
    let half = eval_tree(&t3, &rb_core::primitives::uv_sphere(1.0, 16, 8));
    assert!(half.verts.iter().all(|v| v.z <= 1e-4));
    assert!(!half.faces.is_empty());
    // separate: selection output and inverted output partition the vertices
    let sphere = rb_core::primitives::uv_sphere(1.0, 16, 8);
    let count = |socket: &str| {
        let mut t4 = t3.clone();
        t4.remove(del);
        let sp = t4.add(parse("SeparateGeometry", None), [0.0, 0.0]);
        t4.link(cmp, "Result", sp, "Selection").unwrap();
        t4.link(gi3, "Geometry", sp, "Geometry").unwrap();
        t4.link(sp, socket, go3, "Geometry").unwrap();
        eval_tree(&t4, &sphere).verts.len()
    };
    assert_eq!(count("Selection") + count("Inverted"), sphere.verts.len());
    // switch picks True
    let mut t5 = GeoTree::default();
    let go5 = t5.add(parse("GroupOutput", None), [0.0, 0.0]);
    let a = t5.add(parse("MeshCube", None), [0.0, 0.0]);
    let b = t5.add(parse("MeshIcoSphere", None), [0.0, 0.0]);
    let sw = t5.add(parse("Switch", None), [0.0, 0.0]);
    t5.node_mut(sw).unwrap().values.insert("Switch".into(), GVal::B(true));
    t5.link(a, "Mesh", sw, "False").unwrap();
    t5.link(b, "Mesh", sw, "True").unwrap();
    t5.link(sw, "Output", go5, "Geometry").unwrap();
    // Ico Sphere defaults to 1 subdivision like Blender's node (12 verts); the cube has 8
    assert_eq!(eval_tree(&t5, &rb_core::mesh::Mesh::new()).verts.len(), 12);
}

#[test]
fn gn_fields_raycast_proximity_sample_attributes() {
    let parse = |n: &str, op: Option<&str>| GeoNodeKind::parse(n, op).unwrap();
    // raycast a grid down onto a sphere: hit positions become the new positions where hit
    let mut t = GeoTree::default();
    let gi = t.add(parse("GroupInput", None), [0.0, 0.0]);
    let go = t.add(parse("GroupOutput", None), [0.0, 0.0]);
    let target = t.add(parse("MeshUvSphere", None), [0.0, 0.0]);
    let rc = t.add(parse("Raycast", None), [0.0, 0.0]);
    let sp = t.add(parse("SetPosition", None), [0.0, 0.0]);
    t.link(target, "Mesh", rc, "Target Geometry").unwrap();
    t.link(rc, "Is Hit", sp, "Selection").unwrap();
    t.link(rc, "Hit Position", sp, "Position").unwrap();
    t.link(gi, "Geometry", sp, "Geometry").unwrap();
    t.link(sp, "Geometry", go, "Geometry").unwrap();
    let mut grid = rb_core::primitives::grid(1.0, 4, 4);
    grid.transform(Mat4::from_translation(Vec3::new(0.0, 0.0, 3.0)));
    let m = eval_tree(&t, &grid);
    for v in &m.verts {
        assert!((v.length() - 1.0).abs() < 0.05, "{v}");
    }
    // proximity: distance from points at z=2 to a unit sphere = 1
    let mut t2 = GeoTree::default();
    let gi2 = t2.add(parse("GroupInput", None), [0.0, 0.0]);
    let go2 = t2.add(parse("GroupOutput", None), [0.0, 0.0]);
    let sph = t2.add(parse("MeshUvSphere", None), [0.0, 0.0]);
    let prox = t2.add(parse("GeometryProximity", None), [0.0, 0.0]);
    let store = t2.add(GeoNodeKind::StoreNamedAttribute { name: "dist".into() }, [0.0, 0.0]);
    t2.link(sph, "Mesh", prox, "Target").unwrap();
    t2.link(prox, "Distance", store, "Value").unwrap();
    t2.link(gi2, "Geometry", store, "Geometry").unwrap();
    // read it back with Named Attribute into the Z offset
    let named = t2.add(GeoNodeKind::NamedAttribute { name: "dist".into() }, [0.0, 0.0]);
    let comb = t2.add(parse("CombineXyz", None), [0.0, 0.0]);
    let sp2 = t2.add(parse("SetPosition", None), [0.0, 0.0]);
    t2.link(named, "Attribute", comb, "X").unwrap();
    t2.link(comb, "Vector", sp2, "Offset").unwrap();
    t2.link(store, "Geometry", sp2, "Geometry").unwrap();
    t2.link(sp2, "Geometry", go2, "Geometry").unwrap();
    let mut pts = rb_core::primitives::grid(0.1, 1, 1);
    pts.transform(Mat4::from_translation(Vec3::new(0.0, 0.0, 2.0)));
    let r = eval_tree(&t2, &pts);
    for (a, b) in r.verts.iter().zip(&pts.verts) {
        assert!(((a.x - b.x) - 1.0).abs() < 0.03, "{a} {b}");
    }
    // capture attribute + sample index: every vertex gets vertex 0's position
    let mut t3 = GeoTree::default();
    let gi3 = t3.add(parse("GroupInput", None), [0.0, 0.0]);
    let go3 = t3.add(parse("GroupOutput", None), [0.0, 0.0]);
    let pos = t3.add(parse("Position", None), [0.0, 0.0]);
    let si = t3.add(parse("SampleIndex", None), [0.0, 0.0]);
    let sp3 = t3.add(parse("SetPosition", None), [0.0, 0.0]);
    t3.link(gi3, "Geometry", si, "Geometry").unwrap();
    t3.link(pos, "Position", si, "Value").unwrap();
    t3.link(si, "Value", sp3, "Position").unwrap();
    t3.link(gi3, "Geometry", sp3, "Geometry").unwrap();
    t3.link(sp3, "Geometry", go3, "Geometry").unwrap();
    let cube = rb_core::primitives::cube(1.0);
    let r3 = eval_tree(&t3, &cube);
    assert!(r3.verts.iter().all(|v| v.distance(cube.verts[0]) < 1e-6));
    // capture: capture position, move, then use the captured value to move back
    let mut t4 = GeoTree::default();
    let gi4 = t4.add(parse("GroupInput", None), [0.0, 0.0]);
    let go4 = t4.add(parse("GroupOutput", None), [0.0, 0.0]);
    let pos4 = t4.add(parse("Position", None), [0.0, 0.0]);
    let cap = t4.add(parse("CaptureAttribute", None), [0.0, 0.0]);
    let tr = t4.add(parse("Transform", None), [0.0, 0.0]);
    let sp4 = t4.add(parse("SetPosition", None), [0.0, 0.0]);
    t4.node_mut(tr).unwrap().values.insert("Translation".into(), GVal::V(Vec3::new(5.0, 0.0, 0.0)));
    t4.link(gi4, "Geometry", cap, "Geometry").unwrap();
    t4.link(pos4, "Position", cap, "Value").unwrap();
    t4.link(cap, "Geometry", tr, "Geometry").unwrap();
    t4.link(tr, "Geometry", sp4, "Geometry").unwrap();
    t4.link(cap, "Attribute", sp4, "Position").unwrap();
    t4.link(sp4, "Geometry", go4, "Geometry").unwrap();
    let r4 = eval_tree(&t4, &cube);
    assert!(r4.verts.iter().zip(&cube.verts).all(|(a, b)| a.distance(*b) < 1e-5));
    // map range / boolean math / noise: smoke-test values
    let mut t5 = GeoTree::default();
    let gi5 = t5.add(parse("GroupInput", None), [0.0, 0.0]);
    let go5 = t5.add(parse("GroupOutput", None), [0.0, 0.0]);
    let noise = t5.add(parse("NoiseTexture", None), [0.0, 0.0]);
    let mr = t5.add(parse("MapRange", None), [0.0, 0.0]);
    let comb = t5.add(parse("CombineXyz", None), [0.0, 0.0]);
    let sp5 = t5.add(parse("SetPosition", None), [0.0, 0.0]);
    t5.node_mut(mr).unwrap().values.insert("To Max".into(), GVal::F(0.1));
    // gradient noise is flat on integer lattice points, and grid(2, 10, 10) * scale 5 lands on
    // exactly those, so sample at a non-integer scale
    t5.node_mut(noise).unwrap().values.insert("Scale".into(), GVal::F(3.7));
    t5.link(noise, "Fac", mr, "Value").unwrap();
    t5.link(mr, "Result", comb, "Z").unwrap();
    t5.link(comb, "Vector", sp5, "Offset").unwrap();
    t5.link(gi5, "Geometry", sp5, "Geometry").unwrap();
    t5.link(sp5, "Geometry", go5, "Geometry").unwrap();
    let g = rb_core::primitives::grid(2.0, 10, 10);
    let r5 = eval_tree(&t5, &g);
    let dz: Vec<f32> = r5.verts.iter().zip(&g.verts).map(|(a, b)| a.z - b.z).collect();
    assert!(dz.iter().all(|d| (0.0..=0.1001).contains(d)));
    assert!(dz.iter().any(|d| (*d - dz[0]).abs() > 1e-3), "noise should vary");
}

#[test]
fn gn_repeat_simulation_groups() {
    let parse = |n: &str, op: Option<&str>| GeoNodeKind::parse(n, op).unwrap();
    // body: translate +1 in z
    let mut body = GeoTree::default();
    let bi = body.add(parse("GroupInput", None), [0.0, 0.0]);
    let bo = body.add(parse("GroupOutput", None), [0.0, 0.0]);
    let tr = body.add(parse("Transform", None), [0.0, 0.0]);
    body.node_mut(tr).unwrap().values.insert("Translation".into(), GVal::V(Vec3::new(0.0, 0.0, 1.0)));
    body.link(bi, "Geometry", tr, "Geometry").unwrap();
    body.link(tr, "Geometry", bo, "Geometry").unwrap();
    let mut t = GeoTree::default();
    let gi = t.add(parse("GroupInput", None), [0.0, 0.0]);
    let go = t.add(parse("GroupOutput", None), [0.0, 0.0]);
    let rep = t.add(GeoNodeKind::Repeat { body: Box::new(body.clone()) }, [0.0, 0.0]);
    t.node_mut(rep).unwrap().values.insert("Iterations".into(), GVal::I(4));
    t.link(gi, "Geometry", rep, "Geometry").unwrap();
    t.link(rep, "Geometry", go, "Geometry").unwrap();
    let c = rb_core::primitives::cube(1.0);
    let r = eval_tree(&t, &c);
    assert!((r.verts[0].z - c.verts[0].z - 4.0).abs() < 1e-5);
    // node group: same body as a reusable group used twice
    let mut t2 = GeoTree::default();
    t2.groups.insert("Lift".into(), body.clone());
    let gi2 = t2.add(parse("GroupInput", None), [0.0, 0.0]);
    let go2 = t2.add(parse("GroupOutput", None), [0.0, 0.0]);
    let g1 = t2.add(GeoNodeKind::Group { name: "Lift".into() }, [0.0, 0.0]);
    let g2 = t2.add(GeoNodeKind::Group { name: "Lift".into() }, [0.0, 0.0]);
    t2.link(gi2, "Geometry", g1, "Geometry").unwrap();
    t2.link(g1, "Geometry", g2, "Geometry").unwrap();
    t2.link(g2, "Geometry", go2, "Geometry").unwrap();
    let r2 = eval_tree(&t2, &c);
    assert!((r2.verts[0].z - c.verts[0].z - 2.0).abs() < 1e-5);
    // simulation zone through the scene: +1 z per frame from frame 1
    let mut s = Scene::default();
    let id = s.add_object("Sim", ObjectData::Mesh(c.clone()));
    let mut t3 = GeoTree::default();
    let gi3 = t3.add(parse("GroupInput", None), [0.0, 0.0]);
    let go3 = t3.add(parse("GroupOutput", None), [0.0, 0.0]);
    let sim = t3.add(GeoNodeKind::Simulation { body: Box::new(body) }, [0.0, 0.0]);
    t3.link(gi3, "Geometry", sim, "Geometry").unwrap();
    t3.link(sim, "Geometry", go3, "Geometry").unwrap();
    s.object_mut(id).unwrap().modifiers.push(rb_core::modifiers::ModifierEntry::new(rb_core::modifiers::Modifier::GeometryNodes { tree: t3 }));
    for (f, dz) in [(1.0, 0.0), (5.0, 4.0), (3.0, 2.0), (10.0, 9.0)] {
        let ev = rb_core::eval::evaluate(&s, Some(f), true);
        let m = ev.get(id).unwrap().mesh.as_ref().unwrap();
        assert!((m.verts[0].z - c.verts[0].z - dz).abs() < 1e-4, "frame {f}: {}", m.verts[0].z);
    }
}

// ---------------------------------------------------------------- simulation

#[test]
fn smoke_rises_and_renders_as_volume() {
    let mut s = Scene::default();
    let dom = s.add_object("Domain", ObjectData::Mesh(rb_core::primitives::cube(2.0)));
    s.object_mut(dom).unwrap().xf.loc = Vec3::new(0.0, 0.0, 1.0);
    let src = s.add_object("Emitter", ObjectData::Mesh(rb_core::primitives::uv_sphere(0.25, 12, 6)));
    s.object_mut(src).unwrap().xf.loc = Vec3::new(0.0, 0.0, 0.35);
    v5::forces::ext_mut(s.object_mut(dom).unwrap()).fluid = Some(v5::fluid::FluidSettings::domain(v5::fluid::DomainKind::Smoke, 24));
    v5::forces::ext_mut(s.object_mut(src).unwrap()).fluid = Some(v5::fluid::FluidSettings::Flow { kind: v5::fluid::FlowKind::Both, mode: v5::fluid::FlowMode::Inflow, density: 1.0, temperature: 2.0, fuel: 1.0, velocity: Vec3::ZERO });
    let t = std::time::Instant::now();
    let info = v5::fluid::bake_domain(&mut s, dom, 1, 24).unwrap();
    eprintln!("smoke bake {:?} in {:?}", info, t.elapsed());
    let c = s.object(dom).unwrap().ext5.as_ref().unwrap().caches.smoke.clone().unwrap();
    // centre of mass of the density moves up over time
    let com = |f: i32| {
        let fr = &c.frames[&f];
        let (mut z, mut w) = (0.0f64, 0.0f64);
        for (i, d) in fr.density.iter().enumerate() {
            let k = i / (c.n[0] * c.n[1]);
            z += *d as f64 * (c.origin.z + k as f32 * c.h) as f64;
            w += *d as f64;
        }
        (z / w.max(1e-9)) as f32
    };
    assert!(com(24) > com(4) + 0.1, "{} {}", com(4), com(24));
    assert!(info["fire"].as_bool().unwrap());
    // path tracer sees the volume: a ray through the plume is darker than the bare background
    s.world_color = [1.0, 1.0, 1.0];
    let view = Mat4::look_at_rh(Vec3::new(0.0, -5.0, 1.2), Vec3::new(0.0, 0.0, 1.2), Vec3::Z);
    let ev = rb_core::eval::evaluate(&s, Some(24.0), true);
    let rs = rb_core::render::RenderSettings { width: 32, height: 32, view: Some(view), frame: Some(24.0), ..Default::default() };
    let p = v5::render5::render_passes(&ev, &rs, &v5::render5::PtOpts { samples: 8, bounces: 2, ..Default::default() });
    let centre = p.combined[16 * 32 + 16];
    let corner = p.combined[0];
    assert!(centre.length() < corner.length() * 0.97 || centre.x > corner.x * 1.05, "{centre} vs {corner}");
}

#[test]
fn flip_liquid_falls_and_meshes() {
    let mut s = Scene::default();
    let dom = s.add_object("Tank", ObjectData::Mesh(rb_core::primitives::cube(2.0)));
    let water = s.add_object("Water", ObjectData::Mesh(rb_core::primitives::cube(0.8)));
    s.object_mut(water).unwrap().xf.loc = Vec3::new(0.0, 0.0, 0.4);
    v5::forces::ext_mut(s.object_mut(dom).unwrap()).fluid = Some(v5::fluid::FluidSettings::domain(v5::fluid::DomainKind::Liquid, 20));
    v5::forces::ext_mut(s.object_mut(water).unwrap()).fluid = Some(v5::fluid::FluidSettings::Flow { kind: v5::fluid::FlowKind::Liquid, mode: v5::fluid::FlowMode::Geometry, density: 1.0, temperature: 1.0, fuel: 0.0, velocity: Vec3::ZERO });
    let t = std::time::Instant::now();
    let info = v5::fluid::bake_domain(&mut s, dom, 1, 20).unwrap();
    eprintln!("flip bake {:?} in {:?}", info, t.elapsed());
    let liq = s.object(dom).unwrap().ext5.as_ref().unwrap().caches.liquid.clone().unwrap();
    let top = |f: i32| liq[&f].bounds().1.z;
    let low = |f: i32| liq[&f].bounds().0.z;
    // the block falls to the floor of the tank and spreads
    assert!(top(20) < top(1) - 0.05, "{} {}", top(1), top(20));
    assert!(low(20) < -0.8, "{}", low(20));
    let w = |f: i32| { let (a, b) = liq[&f].bounds(); (b - a).x };
    assert!(w(20) > w(1), "spreads: {} {}", w(1), w(20));
    // the domain shows the baked surface
    let ev = rb_core::eval::evaluate(&s, Some(20.0), true);
    assert_eq!(ev.get(dom).unwrap().mesh.as_ref().unwrap().faces.len(), liq[&20].faces.len());
    // volume roughly conserved (within 35%: FLIP + surfacing are approximate)
    let (v0, v1) = (v5::geom::mesh_volume(&liq[&1]), v5::geom::mesh_volume(&liq[&20]));
    assert!(v1 > v0 * 0.65 && v1 < v0 * 1.35, "{v0} {v1}");
}

#[test]
fn hair_grows_combs_and_falls() {
    let mut s = Scene::default();
    let id = s.add_object("Head", ObjectData::Mesh(rb_core::primitives::uv_sphere(1.0, 16, 8)));
    let mesh = s.object(id).unwrap().mesh().unwrap().clone();
    let mut h = v5::hair::HairSystem { count: 100, length: 0.5, segments: 5, children: 3, ..Default::default() };
    assert_eq!(h.generate(&mesh), 100);
    // roots on the surface, straight along the normal
    let st = h.guide_strands(&mesh);
    for g in &st {
        assert!((g[0].length() - 1.0).abs() < 0.05);
        assert!((g[5].length() - 1.5).abs() < 0.1, "{}", g[5].length());
    }
    let n = h.comb(&mesh, Vec3::new(0.0, 0.0, 1.0), 0.8, Vec3::X, 1.0);
    assert!(n > 0);
    v5::forces::ext_mut(s.object_mut(id).unwrap()).hair = Some(h);
    // hair geometry is appended to the evaluated mesh
    let ev = rb_core::eval::evaluate(&s, Some(1.0), true);
    let em = ev.get(id).unwrap().mesh.as_ref().unwrap();
    assert!(em.faces.len() > mesh.faces.len() + 100 * 4 * 5 * 3 - 10);
    // dynamics: tips drop under gravity
    let c = v5::hair::bake_hair(&s, id, 1, 12).unwrap();
    let tips_z = |f: i32| c[&f].iter().map(|g| g.last().unwrap().z).sum::<f32>() / c[&f].len() as f32;
    assert!(tips_z(12) < tips_z(1) - 0.02, "{} {}", tips_z(1), tips_z(12));
    // strands keep their length
    for g in &c[&12] {
        let l: f32 = g.windows(2).map(|w| w[0].distance(w[1])).sum();
        assert!((l - 0.5).abs() < 0.05, "{l}");
    }
}

#[test]
fn force_fields_push_particles() {
    let mut s = Scene::default();
    let e = s.add_object("Emitter", ObjectData::Mesh(rb_core::primitives::plane(1.0)));
    s.object_mut(e).unwrap().particles = Some(rb_core::particles::ParticleSystem { gravity: 0.0, normal_velocity: 0.0, random: 0.0, ..Default::default() });
    let mean_x = |s: &Scene| {
        let ev = rb_core::eval::evaluate(s, Some(40.0), true);
        let o = ev.scene.object(e).unwrap();
        let ps = o.particles.as_ref().unwrap().simulate(o.mesh(), ev.world[&e], 40.0, 24.0);
        ps.iter().map(|p| p.pos.x).sum::<f32>() / ps.len().max(1) as f32
    };
    let before = mean_x(&s);
    let w = s.add_object("Wind", ObjectData::Empty);
    s.object_mut(w).unwrap().xf.rot = Vec3::new(0.0, std::f32::consts::FRAC_PI_2, 0.0); // +Z -> +X
    v5::forces::ext_mut(s.object_mut(w).unwrap()).force_field = Some(v5::forces::ForceField::new(v5::forces::FieldKind::Wind, 4.0));
    let after = mean_x(&s);
    assert!(after > before + 0.3, "{before} -> {after}");
    let acc = v5::forces::field_accel(&[v5::forces::PlacedField { field: v5::forces::ForceField::new(v5::forces::FieldKind::Vortex, 1.0), world: Mat4::IDENTITY }], Vec3::X, Vec3::ZERO, 0.0);
    assert!((acc - Vec3::Y).length() < 1e-5, "{acc}");
}

#[test]
fn dynamic_paint_marks_canvas() {
    let mut s = Scene::default();
    let canvas = s.add_object("Canvas", ObjectData::Mesh(rb_core::primitives::grid(4.0, 20, 20)));
    let brush = s.add_object("Brush", ObjectData::Empty);
    s.object_mut(brush).unwrap().xf.loc = Vec3::new(-1.5, 0.0, 0.0);
    rb_core::anim::insert_keyframe(&mut s, brush, None, &[rb_core::anim::Channel::Location], 1.0, rb_core::anim::Interp::Linear).unwrap();
    s.object_mut(brush).unwrap().xf.loc = Vec3::new(1.5, 0.0, 0.0);
    rb_core::anim::insert_keyframe(&mut s, brush, None, &[rb_core::anim::Channel::Location], 10.0, rb_core::anim::Interp::Linear).unwrap();
    v5::forces::ext_mut(s.object_mut(canvas).unwrap()).dynpaint = Some(v5::forces::DynPaint::Canvas { dry_speed: 0.5, base_color: [1.0; 4], spread: 0.0 });
    v5::forces::ext_mut(s.object_mut(brush).unwrap()).dynpaint = Some(v5::forces::DynPaint::Brush { radius: 0.4, color: [1.0, 0.0, 0.0, 1.0], strength: 1.0 });
    assert_eq!(v5::forces::bake_dynamic_paint(&mut s, 1, 10).unwrap(), 10);
    let ev = rb_core::eval::evaluate(&s, Some(10.0), true);
    let m = ev.get(canvas).unwrap().mesh.as_ref().unwrap();
    // painted along y = 0 from x = -1.5 to 1.5, untouched at y = 1.5
    let red_on_path = m.verts.iter().zip(&m.colors).filter(|(v, c)| v.y.abs() < 0.1 && v.x.abs() < 1.2 && c[1] < 0.3).count();
    let red_off = m.verts.iter().zip(&m.colors).filter(|(v, c)| v.y.abs() > 1.0 && c[1] < 0.9).count();
    assert!(red_on_path > 10, "{red_on_path}");
    assert_eq!(red_off, 0);
}

#[test]
fn ocean_waves_animate_and_tile() {
    let o = v5::ocean::OceanSettings { resolution: 5, ..Default::default() };
    let (n, d0) = v5::ocean::ocean_displacement(&o);
    assert_eq!(n, 32);
    let hmax = d0.iter().map(|v| v.z.abs()).fold(0.0f32, f32::max);
    eprintln!("ocean max height {hmax}");
    assert!(hmax > 0.01 && hmax < 20.0 && d0.iter().all(|v| v.is_finite()));
    let o2 = v5::ocean::OceanSettings { time: 1.0, ..o.clone() };
    let (_, d1) = v5::ocean::ocean_displacement(&o2);
    assert!(d0.iter().zip(&d1).any(|(a, b)| (a.z - b.z).abs() > 1e-3));
    let m = v5::ocean::ocean_mesh(&o);
    assert_eq!(m.verts.len(), 33 * 33);
    // seamless: first and last column share displacement
    let w = 33;
    for y in 0..33 {
        let (a, b) = (m.verts[y * w], m.verts[y * w + 32]);
        assert!((a.z - b.z).abs() < 1e-4 && ((b.x - a.x) - o.size).abs() < 1e-3);
    }
    // through the modifier, by frame
    let mut s = Scene::default();
    let id = s.add_object("Sea", ObjectData::Mesh(rb_core::primitives::plane(1.0)));
    s.object_mut(id).unwrap().modifiers.push(rb_core::modifiers::ModifierEntry::new(rb_core::modifiers::Modifier::Ocean { settings: o }));
    let a = rb_core::eval::evaluate(&s, Some(1.0), true).get(id).unwrap().mesh.clone().unwrap();
    let b = rb_core::eval::evaluate(&s, Some(30.0), true).get(id).unwrap().mesh.clone().unwrap();
    assert_eq!(a.verts.len(), 33 * 33);
    assert!(a.verts.iter().zip(&b.verts).any(|(p, q)| (p.z - q.z).abs() > 1e-3));
}

#[test]
fn rigid_body_constraints_hold() {
    use rb_core::physics::{RbShape, RbType, RigidBody};
    let mut s = Scene::default();
    let anchor = s.add_object("Anchor", ObjectData::Mesh(rb_core::primitives::cube(0.4)));
    let bob = s.add_object("Bob", ObjectData::Mesh(rb_core::primitives::cube(0.4)));
    s.object_mut(anchor).unwrap().xf.loc = Vec3::new(0.0, 0.0, 3.0);
    s.object_mut(bob).unwrap().xf.loc = Vec3::new(1.0, 0.0, 3.0);
    let mut rb = RigidBody::default();
    rb.kind = RbType::Passive;
    rb.shape = RbShape::Box;
    s.object_mut(anchor).unwrap().rigid_body = Some(rb.clone());
    let mut rb2 = RigidBody::default();
    rb2.kind = RbType::Active;
    rb2.shape = RbShape::Box;
    s.object_mut(bob).unwrap().rigid_body = Some(rb2);
    let pin = s.add_object("Pin", ObjectData::Empty);
    s.object_mut(pin).unwrap().xf.loc = Vec3::new(0.0, 0.0, 3.0);
    s.object_mut(pin).unwrap().xf.rot = Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0); // hinge axis = world -Y/+Y
    v5::forces::ext_mut(s.object_mut(pin).unwrap()).rb_constraint = Some(v5::forces::RbConstraint { kind: v5::forces::RbJointKind::Hinge, object1: Some(anchor), object2: Some(bob), breaking_threshold: 0.0 });
    let res = rb_core::physics::simulate_rigid(&s, 1, 48);
    let path = &res[&bob];
    // a pendulum: stays ~1 m from the pivot, swings down, stays in the XZ plane
    for xf in path {
        let d = xf.loc.distance(Vec3::new(0.0, 0.0, 3.0));
        assert!((d - 1.0).abs() < 0.12, "distance {d}");
        assert!(xf.loc.y.abs() < 0.1, "left the hinge plane: {}", xf.loc);
    }
    assert!(path.iter().any(|x| x.loc.z < 2.5), "never swung down");
    // fixed: the bob doesn't fall
    if let Some(e) = s.object_mut(pin).unwrap().ext5.as_mut() {
        e.rb_constraint.as_mut().unwrap().kind = v5::forces::RbJointKind::Fixed;
    }
    let res = rb_core::physics::simulate_rigid(&s, 1, 24);
    assert!(res[&bob].last().unwrap().loc.distance(Vec3::new(1.0, 0.0, 3.0)) < 0.1, "{}", res[&bob].last().unwrap().loc);
}

// ---------------------------------------------------------------- rendering

fn lit_scene() -> Scene {
    let mut s = Scene::startup();
    let g = s.add_object("Ground", ObjectData::Mesh(rb_core::primitives::plane(10.0)));
    s.object_mut(g).unwrap().xf.loc = Vec3::new(0.0, 0.0, -1.0);
    s.object_mut(g).unwrap().materials = vec![0];
    s
}

#[test]
fn passes_denoise_and_principled_extras() {
    let mut s = lit_scene();
    let cube = s.id_of("Cube").unwrap();
    let mi = s.add_material(rb_core::scene::Material { name: "Glass".into(), base_color: [0.9, 0.95, 1.0, 1.0], roughness: 0.05, ..Default::default() });
    s.materials[mi].ext.transmission = 1.0;
    s.materials[mi].ext.ior = 1.45;
    s.object_mut(cube).unwrap().materials = vec![mi];
    let ev = rb_core::eval::evaluate(&s, None, true);
    let rs = rb_core::render::RenderSettings { width: 48, height: 36, ..Default::default() };
    let p = v5::render5::render_passes(&ev, &rs, &v5::render5::PtOpts { samples: 4, bounces: 6, ..Default::default() });
    let n = 48 * 36;
    assert_eq!(p.combined.len(), n);
    assert!(p.combined.iter().all(|c| c.is_finite()));
    assert!(p.object.iter().any(|&o| o > 0) && p.object.iter().any(|&o| o == 0) || p.object.iter().all(|&o| o > 0));
    assert!(p.normal.iter().any(|v| v.length() > 0.9));
    assert!(p.depth.iter().any(|d| d.is_finite()));
    // denoise reduces pixel-to-pixel noise on the ground
    let noisy = v5::render5::render_passes(&ev, &rs, &v5::render5::PtOpts { samples: 2, bounces: 3, ..Default::default() });
    let den = v5::render5::denoise(&noisy, 5);
    let tv = |px: &[Vec3]| (1..px.len()).filter(|i| i % 48 != 0).map(|i| (px[i] - px[i - 1]).length()).sum::<f32>();
    assert!(tv(&den) < tv(&noisy.combined) * 0.8, "{} vs {}", tv(&den), tv(&noisy.combined));
    // every pass encodes; matte isolates the cube
    for pass in ["combined", "denoised", "albedo", "normal", "depth", "ao", "emission", "alpha", "object"] {
        let im = v5::render5::pass_image(&p, pass, &[]).unwrap();
        assert_eq!(im.rgba.len(), n * 4);
    }
    let matte = v5::render5::pass_image(&p, "matte", &["Cube".into()]).unwrap();
    assert!(matte.rgba.chunks(4).any(|c| c[0] == 255) && matte.rgba.chunks(4).any(|c| c[0] == 0));
    assert!(!v5::render5::combined_exr(&p).unwrap().is_empty());
    // coat / sheen / subsurface / anisotropy / volume materials render finite
    for (k, v) in [("coat", 1.0f32), ("sheen", 1.0), ("subsurface", 1.0), ("anisotropy", 0.8), ("volume_density", 2.0)] {
        let mut s2 = s.clone();
        let m = &mut s2.materials[mi];
        m.ext = Default::default();
        match k {
            "coat" => m.ext.coat = v,
            "sheen" => m.ext.sheen = v,
            "subsurface" => m.ext.subsurface = v,
            "anisotropy" => m.ext.anisotropy = v,
            _ => {
                m.ext.volume_density = v;
                m.ext.transmission = 1.0;
                m.ext.ior = 1.0;
            }
        }
        let img = rb_core::render::render(&s2, &rb_core::render::RenderSettings { width: 24, height: 18, config: Some(rb_core::render::RenderConfig { engine: rb_core::render::Engine::PathTrace, samples: 2, ..Default::default() }), ..Default::default() });
        assert_eq!(img.rgba.len(), 24 * 18 * 4, "{k}");
    }
}

#[test]
fn procedural_textures_and_bake() {
    let mut s = Scene::startup();
    let cube = s.id_of("Cube").unwrap();
    rb_core::uv::smart_project(s.object_mut(cube).unwrap().mesh_mut().unwrap(), 66.0, 0.02);
    let mut t = v5::shade::ProcTex::parse("checker", 2.0).unwrap();
    t.coord = v5::shade::TexCoord::Object;
    s.materials[0].ext.proc_base = Some(t.clone());
    // the checker evaluates to two colors
    let a = t.eval(Vec3::new(0.25, 0.25, 0.25), glam::Vec2::ZERO);
    let b = t.eval(Vec3::new(0.75, 0.25, 0.25), glam::Vec2::ZERO);
    assert_ne!(a, b);
    for k in ["noise", "voronoi", "voronoi_color", "gradient", "spherical", "radial", "wave", "rings"] {
        let tt = v5::shade::ProcTex::parse(k, 3.0).unwrap();
        let c = tt.eval(Vec3::new(0.3, -0.2, 0.7), glam::Vec2::new(0.2, 0.4));
        assert!(c.iter().all(|x| x.is_finite() && *x >= -1e-3 && *x <= 1.001), "{k}: {c:?}");
    }
    // baking: diffuse shows the checker, AO darker in corners than in the middle of faces
    let img = v5::render5::bake(&s, cube, &v5::render5::BakeKind::DiffuseColor, 64, 4).unwrap();
    let mut colors: Vec<[u8; 3]> = img.rgba.chunks(4).map(|c| [c[0], c[1], c[2]]).collect();
    colors.sort();
    colors.dedup();
    assert!(colors.len() >= 2);
    let ao = v5::render5::bake(&s, cube, &v5::render5::BakeKind::Ao, 32, 16).unwrap();
    assert_eq!(ao.rgba.len(), 32 * 32 * 4);
    let cv = v5::render5::bake(&s, cube, &v5::render5::BakeKind::Curvature, 32, 1).unwrap();
    assert!(cv.rgba.chunks(4).any(|c| c[0] > 128));
    // normal: high-poly sphere onto a low-poly sphere -> mostly "up" normals (blue)
    let low = s.add_object("Low", ObjectData::Mesh(rb_core::primitives::uv_sphere(1.0, 8, 4)));
    rb_core::uv::smart_project(s.object_mut(low).unwrap().mesh_mut().unwrap(), 66.0, 0.02);
    let mut hi_m = rb_core::primitives::uv_sphere(1.0, 48, 24);
    for f in hi_m.faces.iter_mut() {
        f.smooth = true;
    }
    hi_m.auto_smooth = 180.0;
    let hi = s.add_object("High", ObjectData::Mesh(hi_m));
    let n = v5::render5::bake(&s, low, &v5::render5::BakeKind::Normal { high: Some(hi), max_distance: 0.0 }, 64, 1).unwrap();
    let blue = n.rgba.chunks(4).filter(|c| c[2] > 200).count();
    assert!(blue > 64 * 64 / 3, "{blue}");
    // procedural baked to an image for the viewport
    let m = s.object(cube).unwrap().mesh().unwrap().clone();
    let im = v5::shade::bake_proc_to_image(&m, &t, 32, "chk");
    assert_eq!(im.width, 32);
}

#[test]
fn compositor_glare_blur_matte() {
    let mut s = lit_scene();
    s.render.engine = rb_core::render::Engine::PathTrace;
    s.render.samples = 2;
    let ev = rb_core::eval::evaluate(&s, None, true);
    let rs = rb_core::render::RenderSettings { width: 40, height: 30, ..Default::default() };
    let p = v5::render5::passes_for(&ev, &rs).unwrap();
    use v5::compositor::*;
    let mut t = CompTree::default();
    let base = run(&t, &p, &s.images).unwrap().0;
    assert_eq!(base.px.len(), 40 * 30);
    // exposure +1 stop doubles
    let rl = t.nodes[0].id;
    let comp = t.nodes[1].id;
    let ex = t.add(CompKind::Exposure { stops: 1.0 }, [0.0, 0.0]);
    t.link(rl, "Image", ex, "Image").unwrap();
    t.link(ex, "Image", comp, "Image").unwrap();
    let e = run(&t, &p, &s.images).unwrap().0;
    let k = 15 * 40 + 20;
    assert!((e.px[k].x - base.px[k].x * 2.0).abs() < 1e-4);
    // blur smooths, glare brightens, cryptomatte keeps only the cube
    for kind in [CompKind::Blur { size: 4.0 }, CompKind::Glare { threshold: 0.1, size: 3.0, strength: 1.0 }, CompKind::ColorBalance { lift: [0.1; 3], gamma: [1.2; 3], gain: [0.9; 3] }, CompKind::Curves { black: [0.05; 3], white: [0.9; 3], gamma: 1.1 }, CompKind::Denoise, CompKind::Cryptomatte { objects: vec!["Cube".into()] }] {
        let mut t2 = CompTree::default();
        let n = t2.add(kind.clone(), [0.0, 0.0]);
        let (rl, comp) = (t2.nodes[0].id, t2.nodes[1].id);
        t2.link(rl, "Image", n, "Image").unwrap();
        t2.link(n, "Image", comp, "Image").unwrap();
        let o = run(&t2, &p, &s.images).unwrap().0;
        assert!(o.px.iter().all(|c| c.is_finite()), "{kind:?}");
        if let CompKind::Glare { .. } = kind {
            let sum = |b: &Buf| b.px.iter().map(|c| c.x + c.y + c.z).sum::<f32>();
            assert!(sum(&o) > sum(&base));
        }
        if let CompKind::Cryptomatte { .. } = kind {
            assert!(o.px.iter().any(|c| c.w == 0.0) && o.px.iter().any(|c| c.w == 1.0));
        }
    }
    // mix + alpha over need two inputs
    let mut t3 = CompTree::default();
    let (rl3, c3) = (t3.nodes[0].id, t3.nodes[1].id);
    let mix = t3.add(CompKind::Mix { mode: MixKind::Add, fac: 1.0 }, [0.0, 0.0]);
    t3.link(rl3, "Image", mix, "A").unwrap();
    t3.link(rl3, "Image", mix, "B").unwrap();
    t3.link(mix, "Image", c3, "Image").unwrap();
    let o3 = run(&t3, &p, &s.images).unwrap().0;
    assert!((o3.px[k].x - base.px[k].x * 2.0).abs() < 1e-4);
    // the scene's compositor runs inside render()
    s.compositor = Some(t);
    let img = rb_core::render::render(&s, &rs);
    assert_eq!(img.width, 40);
}

// ---------------------------------------------------------------- animation & rigging

#[test]
fn constraints_fmodifiers_nla_poses() {
    use v5::anim5::*;
    let mut s = Scene::default();
    let tgt = s.add_object("Target", ObjectData::Empty);
    let o = s.add_object("Follower", ObjectData::Empty);
    s.object_mut(tgt).unwrap().xf.loc = Vec3::new(0.0, 0.0, 5.0);
    s.object_mut(o).unwrap().xf.loc = Vec3::new(0.0, 0.0, -2.0);
    // floor keeps it above the target's z
    s.object_mut(o).unwrap().constraints5.push(Constraint5::Floor { target: tgt, offset: 0.5 });
    let ev = rb_core::eval::evaluate(&s, Some(1.0), true);
    assert!((ev.world[&o].transform_point3(Vec3::ZERO).z - 5.5).abs() < 1e-5);
    // damped track: +Y points at the target
    s.object_mut(o).unwrap().constraints5 = vec![Constraint5::DampedTrack { target: tgt, influence: 1.0 }];
    let ev = rb_core::eval::evaluate(&s, Some(1.0), true);
    let y = ev.world[&o].transform_vector3(Vec3::Y).normalize();
    assert!(y.dot(Vec3::Z) > 0.999, "{y}");
    // stretch to: scale along Y = distance / rest
    s.object_mut(o).unwrap().constraints5 = vec![Constraint5::StretchTo { target: tgt, rest_length: 3.5, volume: false, influence: 1.0 }];
    let ev = rb_core::eval::evaluate(&s, Some(1.0), true);
    assert!((ev.world[&o].transform_vector3(Vec3::Y).length() - 2.0).abs() < 1e-3);
    // child of follows the target's motion
    let inv = s.world_matrix(tgt).inverse();
    s.object_mut(o).unwrap().constraints5 = vec![Constraint5::ChildOf { target: tgt, inverse: inv, influence: 1.0 }];
    s.object_mut(tgt).unwrap().xf.loc = Vec3::new(3.0, 0.0, 5.0);
    let ev = rb_core::eval::evaluate(&s, Some(1.0), true);
    assert!((ev.world[&o].transform_point3(Vec3::ZERO) - Vec3::new(3.0, 0.0, -2.0)).length() < 1e-4);
    // copy transforms, limit rotation / scale
    s.object_mut(o).unwrap().constraints5 = vec![Constraint5::CopyTransforms { target: tgt, influence: 1.0 }];
    let ev = rb_core::eval::evaluate(&s, Some(1.0), true);
    assert!((ev.world[&o].transform_point3(Vec3::ZERO) - Vec3::new(3.0, 0.0, 5.0)).length() < 1e-4);
    s.object_mut(o).unwrap().xf.rot = Vec3::new(0.0, 0.0, 2.0);
    s.object_mut(o).unwrap().xf.scale = Vec3::splat(4.0);
    s.object_mut(o).unwrap().constraints5 = vec![Constraint5::LimitRotation { min: Vec3::splat(-0.5), max: Vec3::splat(0.5), use_axis: [true; 3] }, Constraint5::LimitScale { min: Vec3::splat(0.5), max: Vec3::splat(2.0) }];
    let ev = rb_core::eval::evaluate(&s, Some(1.0), true);
    let (sc, r, _) = ev.world[&o].to_scale_rotation_translation();
    assert!((rb_core::scene::quat_to_euler(r).z - 0.5).abs() < 1e-3 && (sc.x - 2.0).abs() < 1e-3);
    // follow path along a curve
    let c = s.add_object("Path", ObjectData::Curve(rb_core::curve::new_curve(&[Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)], false)));
    s.object_mut(o).unwrap().constraints5 = vec![Constraint5::FollowPath { target: c, start: 1.0, duration: 10.0, follow: false, offset: 0.0 }];
    let ev = rb_core::eval::evaluate(&s, Some(6.0), true);
    assert!((ev.world[&o].transform_point3(Vec3::ZERO).x - 5.0).abs() < 0.3);
    // F-curve modifiers: stepped and cycles, noise, generator
    let mut s2 = Scene::default();
    let a = s2.add_object("A", ObjectData::Empty);
    for (f, x) in [(1.0, 0.0), (11.0, 10.0)] {
        s2.object_mut(a).unwrap().xf.loc.x = x;
        rb_core::anim::insert_keyframe(&mut s2, a, None, &[rb_core::anim::Channel::Location], f, rb_core::anim::Interp::Linear).unwrap();
    }
    let ai = s2.object(a).unwrap().anim.action.unwrap();
    s2.anim5.fmods.push(FModEntry { action: ai, curve: 0, modifier: FModifier::Stepped { step: 4.0, offset: 1.0 }, enabled: true });
    let x_at = |s: &Scene, f: f32| rb_core::eval::evaluate(s, Some(f), true).world[&a].transform_point3(Vec3::ZERO).x;
    assert!((x_at(&s2, 3.0) - 0.0).abs() < 1e-4 && (x_at(&s2, 6.0) - 4.0).abs() < 1e-4);
    s2.anim5.fmods = vec![FModEntry { action: ai, curve: 0, modifier: FModifier::Cycles, enabled: true }];
    assert!((x_at(&s2, 16.0) - 5.0).abs() < 1e-3);
    s2.anim5.fmods = vec![FModEntry { action: ai, curve: 0, modifier: FModifier::Generator { coefficients: vec![1.0, 2.0], additive: false }, enabled: true }];
    assert!((x_at(&s2, 3.0) - 7.0).abs() < 1e-4);
    s2.anim5.fmods = vec![FModEntry { action: ai, curve: 0, modifier: FModifier::Noise { strength: 1.0, scale: 3.0, phase: 2.0, depth: 1 }, enabled: true }];
    assert!((x_at(&s2, 4.3) - 3.3).abs() > 1e-4 || (x_at(&s2, 7.7) - 6.7).abs() > 1e-4);
    // NLA add mode: an Add strip adds on top of the strip below it (like Blender, the active
    // action is evaluated last, on top of the NLA stack, so it is unassigned here)
    s2.anim5.fmods.clear();
    let o2 = s2.object_mut(a).unwrap();
    o2.anim.action = None;
    o2.anim.nla.push(rb_core::anim::NlaStrip { action: ai, start: 1.0, repeat: 1.0, influence: 1.0, mute: false });
    o2.anim.nla.push(rb_core::anim::NlaStrip { action: ai, start: 1.0, repeat: 1.0, influence: 1.0, mute: false });
    s2.anim5.nla_blend.push((a, 1, BlendMode::Add));
    assert!((x_at(&s2, 6.0) - 10.0).abs() < 1e-3, "{}", x_at(&s2, 6.0));
    let o2 = s2.object_mut(a).unwrap();
    o2.anim.nla.clear();
    o2.anim.action = Some(ai);
    s2.anim5.nla_blend.clear();
    // pose library
    let mut s3 = Scene::default();
    let arm = s3.add_object("Arm", ObjectData::Armature(rb_core::scene::Armature { bones: vec![rb_core::scene::Bone { name: "B".into(), parent: None, head: Vec3::ZERO, tail: Vec3::Y, roll: 0.0 }] }));
    s3.object_mut(arm).unwrap().pose = vec![rb_core::scene::Transform { rot: Vec3::new(0.5, 0.0, 0.0), ..Default::default() }];
    assert_eq!(save_pose(&mut s3, arm, "Wave", None).unwrap(), 1);
    s3.object_mut(arm).unwrap().pose[0] = Default::default();
    apply_pose(&mut s3, arm, "Wave", 0.5, Some(1.0)).unwrap();
    assert!((s3.object(arm).unwrap().pose[0].rot.x - 0.25).abs() < 1e-3);
    // motion path & dope sheet
    let mp = motion_path(&s2, a, None, 1, 11, 5);
    assert_eq!(mp.len(), 3);
    let ds = dope_sheet(&s2);
    assert_eq!(ds[0]["object"], "A");
    assert_eq!(move_keys(&mut s2, a, 11.0, 21.0).unwrap(), 3);
}

// ---------------------------------------------------------------- modeling

#[test]
fn modifiers_v5() {
    use rb_core::modifiers::{apply_one, ModContext, Modifier};
    let sphere = rb_core::primitives::uv_sphere(1.0, 16, 8);
    let ctx = ModContext::default();
    // remesh modifier
    let r = apply_one(&sphere, &Modifier::Remesh { voxel: 0.15, blocks: false, smooth: 1 }, &ctx);
    assert!(r.faces.iter().all(|f| f.v.len() == 4) && r.faces.len() > 200);
    // displace with noise moves along normals
    let d = apply_one(&sphere, &Modifier::Displace { strength: 0.3, mid: 0.5, tex: v5::shade::ProcTex::parse("noise", 3.0), axis: 0 }, &ctx);
    assert!(d.verts.iter().zip(&sphere.verts).any(|(a, b)| a.distance(*b) > 1e-3));
    // screw a 2-vertex profile 360 degrees -> a tube
    let mut prof = rb_core::mesh::Mesh::new();
    prof.verts = vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)];
    prof.fix_arrays();
    let sc = apply_one(&prof, &Modifier::Screw { angle_deg: 360.0, steps: 12, axis: 2, offset: 0.0 }, &ctx);
    assert_eq!(sc.faces.len(), 12);
    assert!(sc.edge_faces().values().all(|v| v.len() <= 2));
    // wireframe
    let wf = apply_one(&rb_core::primitives::cube(1.0), &Modifier::Wireframe { thickness: 0.05 }, &ctx);
    assert_eq!(wf.faces.len(), 12 * 6);
    // shrinkwrap a big sphere onto a unit sphere, via the scene (target lookup)
    let mut s = Scene::default();
    let t = s.add_object("Target", ObjectData::Mesh(rb_core::primitives::uv_sphere(1.0, 32, 16)));
    let mut big = rb_core::primitives::ico_sphere(2.0, 2);
    big.transform(Mat4::IDENTITY);
    let w = s.add_object("Wrap", ObjectData::Mesh(big));
    s.object_mut(w).unwrap().modifiers.push(rb_core::modifiers::ModifierEntry::new(Modifier::Shrinkwrap { target: t, offset: 0.0, project: false }));
    let ev = rb_core::eval::evaluate(&s, None, true);
    assert!(ev.get(w).unwrap().mesh.as_ref().unwrap().verts.iter().all(|v| (v.length() - 1.0).abs() < 0.02));
    // lattice: moving a corner point deforms the mesh inside
    let lat = s.add_object("Lat", ObjectData::Lattice(v5::modeling::Lattice::new([2, 2, 2])));
    s.object_mut(lat).unwrap().xf.scale = Vec3::splat(3.0);
    if let ObjectData::Lattice(l) = &mut s.object_mut(lat).unwrap().data {
        let k = l.idx(1, 1, 1);
        l.points[k] += Vec3::new(0.0, 0.0, 0.5);
    }
    let c = s.add_object("Boxy", ObjectData::Mesh(rb_core::primitives::cube(1.0)));
    s.object_mut(c).unwrap().modifiers.push(rb_core::modifiers::ModifierEntry::new(Modifier::Lattice { object: lat }));
    let ev = rb_core::eval::evaluate(&s, None, true);
    let m = ev.get(c).unwrap().mesh.as_ref().unwrap();
    let top_corner = m.verts.iter().find(|v| v.x > 0.4 && v.y > 0.4 && v.z > 0.4).unwrap();
    assert!(top_corner.z > 0.6, "{top_corner}");
    // data transfer colors
    let mut src = rb_core::primitives::plane(2.0);
    src.colors = vec![[1.0, 0.0, 0.0, 1.0]; src.verts.len()];
    let st = s.add_object("Src", ObjectData::Mesh(src));
    let dst = s.add_object("Dst", ObjectData::Mesh(rb_core::primitives::grid(1.5, 4, 4)));
    s.object_mut(dst).unwrap().modifiers.push(rb_core::modifiers::ModifierEntry::new(Modifier::DataTransfer { object: st, colors: true, uvs: true }));
    let ev = rb_core::eval::evaluate(&s, None, true);
    assert!(ev.get(dst).unwrap().mesh.as_ref().unwrap().colors.iter().all(|c| c[0] > 0.99 && c[1] < 0.01));
}

#[test]
fn data_types_and_edit_ops() {
    // NURBS: clamped curve hits its end points; surface is a smooth grid
    let n = v5::modeling::Nurbs::curve(vec![Vec3::ZERO, Vec3::new(1.0, 2.0, 0.0), Vec3::new(3.0, 2.0, 0.0), Vec3::new(4.0, 0.0, 0.0)], 4, 8);
    assert!(n.curve_point(0.0).distance(Vec3::ZERO) < 1e-4 && n.curve_point(1.0).distance(Vec3::new(4.0, 0.0, 0.0)) < 1e-4);
    let mid = n.curve_point(0.5);
    assert!((mid - Vec3::new(2.0, 1.5, 0.0)).length() < 1e-3, "{mid}");
    let mut surf = v5::modeling::Nurbs::surface(4, 4, 2.0, 3);
    let k = 5;
    surf.points[k].z = 1.0;
    let sm = surf.to_mesh();
    assert!(sm.faces.len() > 50 && sm.verts.iter().any(|v| v.z > 0.1));
    // point cloud renders as spheres
    let pc = v5::modeling::PointCloud { points: vec![Vec3::ZERO, Vec3::X], radius: vec![0.1, 0.2], colors: vec![] };
    assert_eq!(pc.to_mesh().faces.len(), 40);
    // separate loose parts
    let mut s = Scene::default();
    let mut two = rb_core::primitives::cube(1.0);
    let mut other = rb_core::primitives::cube(1.0);
    other.transform(Mat4::from_translation(Vec3::X * 3.0));
    two.append(&other);
    let id = s.add_object("Two", ObjectData::Mesh(two));
    let ids = v5::modeling::separate(&mut s, id, "loose").unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(s.object(id).unwrap().mesh().unwrap().faces.len(), 6);
    // dissolve an edge between two faces of a grid -> one face fewer, still a valid mesh
    let mut g = rb_core::primitives::grid(2.0, 2, 1);
    let shared = g.edge_faces().into_iter().find(|(_, f)| f.len() == 2).unwrap().0;
    g.select_all(false);
    g.sel[shared.0 as usize] = true;
    g.sel[shared.1 as usize] = true;
    let removed = v5::modeling::dissolve(&mut g, "edges").unwrap();
    assert_eq!(removed, 1);
    assert_eq!(g.faces.len(), 1);
    assert_eq!(g.faces[0].v.len(), 6);
    // dissolve faces: a 2x2 grid becomes one quad-ish n-gon
    let mut g2 = rb_core::primitives::grid(2.0, 2, 2);
    g2.select_all(true);
    v5::modeling::dissolve(&mut g2, "faces").unwrap();
    assert_eq!(g2.faces.len(), 1);
    // grid fill: an open square loop of 8 boundary verts -> quads, closed
    let mut ring = rb_core::mesh::Mesh::new();
    for (x, y) in [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (2.0, 1.0), (2.0, 2.0), (1.0, 2.0), (0.0, 2.0), (0.0, 1.0)] {
        ring.verts.push(Vec3::new(x, y, 0.0));
    }
    ring.fix_arrays();
    // edges only exist on faces: give it a skirt face per edge so edges() sees the loop
    for k in 0..8u32 {
        let a = k;
        let b = (k + 1) % 8;
        let base = ring.verts.len() as u32;
        let pa = ring.verts[a as usize] + Vec3::Z * -1.0;
        let pb = ring.verts[b as usize] + Vec3::Z * -1.0;
        ring.verts.push(pa);
        ring.verts.push(pb);
        ring.faces.push(rb_core::mesh::Face::new(vec![a, base, base + 1, b]));
    }
    ring.fix_arrays();
    ring.select_all(false);
    for k in 0..8 {
        ring.sel[k] = true;
    }
    let made = v5::modeling::grid_fill(&mut ring, Some(2)).unwrap();
    assert_eq!(made, 4);
    // edge slide / vertex slide / rip run and move things
    let mut c = rb_core::primitives::grid(2.0, 4, 4);
    c.select_all(false);
    for (i, v) in c.verts.clone().iter().enumerate() {
        if v.x.abs() < 1e-4 {
            c.sel[i] = true;
        }
    }
    let before = c.verts.clone();
    assert!(v5::modeling::edge_slide(&mut c, 0.5) > 0);
    assert!(c.verts.iter().zip(&before).any(|(a, b)| a.distance(*b) > 1e-3));
    assert!(v5::modeling::vertex_slide(&mut c, Vec3::Y, 0.3) > 0);
    let nv = c.verts.len();
    assert!(v5::modeling::rip(&mut c, Vec3::X) > 0);
    assert!(c.verts.len() > nv);
}

#[test]
fn uv_pack_rotation_and_udim() {
    let mut m = rb_core::primitives::cube(2.0);
    rb_core::uv::smart_project(&mut m, 66.0, 0.02);
    // rotate every island 30 degrees, then pack: rotation-aware packing must re-straighten them
    for f in m.faces.iter_mut() {
        for u in f.uv.iter_mut() {
            let (s, c) = (30f32.to_radians().sin(), 30f32.to_radians().cos());
            *u = glam::Vec2::new(u.x * c - u.y * s, u.x * s + u.y * c);
        }
    }
    let eff_rot = v5::modeling::pack_islands_rotated(&mut m.clone(), 0.01, true, 1);
    let eff_plain = v5::modeling::pack_islands_rotated(&mut m.clone(), 0.01, false, 1);
    assert!(eff_rot > eff_plain, "{eff_rot} vs {eff_plain}");
    let mut mm = m.clone();
    v5::modeling::pack_islands_rotated(&mut mm, 0.01, true, 1);
    assert!(mm.faces.iter().all(|f| f.uv.iter().all(|u| u.x >= -1e-4 && u.x <= 1.0001 && u.y >= -1e-4 && u.y <= 1.0001)));
    let mut ud = m.clone();
    v5::modeling::pack_islands_rotated(&mut ud, 0.01, true, 3);
    let tiles = v5::modeling::udim_tiles_used(&ud);
    assert!(tiles.len() >= 2 && tiles.iter().all(|t| (1001..=1003).contains(t)), "{tiles:?}");
    assert_eq!(v5::modeling::udim_tile(glam::Vec2::new(1.5, 1.2)), 1012);
}

// ---------------------------------------------------------------- commands (MCP surface)

#[test]
fn v5_commands_end_to_end() {
    let dir = tmpdir("cmds");
    let mut d = Doc::new(dir.clone());
    let ex = |d: &mut Doc, c: &str, a: serde_json::Value| commands::execute(d, c, &a).unwrap_or_else(|e| panic!("{c}: {e}"));
    // tool list: 60 (0.4.0, + run_python in rb-script) + 24 new
    let names: Vec<&str> = commands::tool_specs().iter().map(|t| t.name).collect();
    assert_eq!(names.len(), 84);
    for t in rb_core::commands_v5::TOOLS {
        assert!(names.contains(&t), "{t}");
    }
    ex(&mut d, "remesh", json!({"name": "Cube", "voxel_size": 0.2}));
    ex(&mut d, "sculpt_stroke", json!({"name": "Cube", "brush": "clay_strips", "points": [[0, 0, 1], [0.3, 0, 1]], "radius": 0.6, "symmetry": [true, false, false]}));
    ex(&mut d, "sculpt_tools", json!({"name": "Cube", "action": "mask", "op": "fill", "value": 1.0}));
    ex(&mut d, "sculpt_tools", json!({"name": "Cube", "action": "face_set", "op": "normals"}));
    ex(&mut d, "sculpt_tools", json!({"name": "Cube", "action": "filter", "op": "smooth"}));
    ex(&mut d, "create_primitive", json!({"type": "plane", "name": "Floor", "size": 6}));
    ex(&mut d, "uv_unwrap", json!({"name": "Floor", "method": "smart"}));
    ex(&mut d, "principled", json!({"name": "Floor", "coat": 0.5, "sheen": 0.2}));
    ex(&mut d, "procedural_texture", json!({"name": "Floor", "type": "voronoi", "scale": 3, "ramp": [[0, [0, 0, 0, 1]], [1, [1, 0.5, 0, 1]]], "bake_size": 32}));
    let r = ex(&mut d, "bake_texture", json!({"name": "Floor", "type": "ao", "size": 32, "samples": 4, "path": "floor_ao.png"}));
    assert!(dir.join("floor_ao.png").exists(), "{r}");
    let r = ex(&mut d, "render_passes", json!({"path_prefix": "passes/shot", "width": 24, "height": 18, "samples": 2, "denoise": true}));
    assert!(r["files"].as_array().unwrap().len() >= 7);
    assert!(dir.join("passes/shot_combined.exr").exists());
    ex(&mut d, "compositor", json!({"action": "preset", "preset": "bloom"}));
    let r = ex(&mut d, "compositor", json!({"action": "render", "path": "comp.png", "width": 24, "height": 18}));
    assert!(std::path::Path::new(r["path"].as_str().unwrap()).exists());
    ex(&mut d, "compositor", json!({"action": "disable"}));
    ex(&mut d, "force_field", json!({"action": "add", "name": "Gust", "type": "wind", "strength": 3}));
    ex(&mut d, "metaball", json!({"action": "add", "name": "Blob"}));
    let r = ex(&mut d, "metaball", json!({"action": "add_element", "name": "Blob", "co": [1, 0, 0], "radius": 0.8}));
    assert!(r["faces"].as_u64().unwrap() > 50);
    ex(&mut d, "nurbs", json!({"action": "add_surface", "name": "Patch"}));
    ex(&mut d, "nurbs", json!({"action": "set_point", "name": "Patch", "index": 5, "position": [0, 0, 1]}));
    ex(&mut d, "point_cloud", json!({"action": "add", "name": "Dots", "points": [[0, 0, 0], [1, 1, 1]]}));
    ex(&mut d, "lattice", json!({"action": "add", "name": "Cage", "resolution": [3, 3, 3], "scale": [3, 3, 3]}));
    ex(&mut d, "lattice", json!({"action": "set_point", "name": "Cage", "ijk": [2, 2, 2], "position": [0.5, 0.5, 1.0]}));
    ex(&mut d, "lattice", json!({"action": "bind", "name": "Cage", "target": "Cube"}));
    ex(&mut d, "add_modifier", json!({"name": "Floor", "type": "ocean", "params": {"resolution": 4}}));
    // metaballs take no modifiers (as in Blender): wireframe goes on a mesh
    ex(&mut d, "create_primitive", json!({"type": "cube", "name": "Wire", "size": 1}));
    ex(&mut d, "add_modifier", json!({"name": "Wire", "type": "wireframe"}));
    ex(&mut d, "create_primitive", json!({"type": "sphere", "name": "Wrapped", "size": 4}));
    ex(&mut d, "add_modifier", json!({"name": "Wrapped", "type": "shrinkwrap", "params": {"target": "Cube"}}));
    ex(&mut d, "add_constraint", json!({"name": "Wrapped", "type": "damped_track", "target": "Cube"}));
    ex(&mut d, "edit_mesh", json!({"name": "Floor", "op": "select_all"}));
    ex(&mut d, "edit_mesh", json!({"name": "Floor", "op": "dissolve", "params": {"mode": "faces"}}));
    ex(&mut d, "hair", json!({"name": "Wrapped", "action": "add", "count": 30, "children": 1}));
    ex(&mut d, "hair", json!({"name": "Wrapped", "action": "comb", "center": [0, 0, 2], "radius": 2, "direction": [1, 0, 0]}));
    ex(&mut d, "hair", json!({"name": "Wrapped", "action": "bake", "frame_start": 1, "frame_end": 3}));
    ex(&mut d, "uv_pack", json!({"name": "Wrapped", "tiles": 2}));
    ex(&mut d, "add_keyframe", json!({"name": "Wrapped", "frame": 1}));
    ex(&mut d, "transform", json!({"name": "Wrapped", "location": [0, 0, 3]}));
    ex(&mut d, "add_keyframe", json!({"name": "Wrapped", "frame": 10}));
    ex(&mut d, "fcurve_modifier", json!({"name": "Wrapped", "action": "add", "curve": 2, "type": "noise", "strength": 0.2}));
    let mp = ex(&mut d, "motion_path", json!({"name": "Wrapped", "frame_start": 1, "frame_end": 10}));
    assert_eq!(mp.as_array().unwrap().len(), 10);
    let ds = ex(&mut d, "dope_sheet", json!({"action": "get"}));
    assert!(!ds.as_array().unwrap().is_empty());
    // geometry nodes: a group and a repeat zone through the MCP tool
    ex(&mut d, "geometry_nodes", json!({"name": "Cube", "action": "add"}));
    ex(&mut d, "geometry_nodes", json!({"name": "Cube", "action": "set_group", "group": "Up", "graph": {"nodes": [{"id": 0, "type": "GroupInput"}, {"id": 1, "type": "Transform", "inputs": {"Translation": [0, 0, 1]}}, {"id": 2, "type": "GroupOutput"}], "links": [{"from": 0, "to": 1}, {"from": 1, "to": 2}]}}));
    let r = ex(&mut d, "geometry_nodes", json!({"name": "Cube", "action": "add_node", "type": "Group", "operation": "Up"}));
    assert!(r["node"].as_u64().is_some());
    // fluids through commands (tiny)
    ex(&mut d, "create_primitive", json!({"type": "cube", "name": "Box", "size": 2}));
    ex(&mut d, "fluid", json!({"name": "Box", "action": "domain", "kind": "smoke", "resolution": 10}));
    ex(&mut d, "create_primitive", json!({"type": "ico_sphere", "name": "Puff", "size": 0.5}));
    ex(&mut d, "fluid", json!({"name": "Puff", "action": "flow", "flow_type": "smoke"}));
    let r = ex(&mut d, "fluid", json!({"name": "Box", "action": "bake", "frame_start": 1, "frame_end": 4}));
    assert_eq!(r["frames"], 4);
    // USD + .blend through import/export
    ex(&mut d, "export", json!({"format": "usda", "path": "scene.usda"}));
    let txt = std::fs::read_to_string(dir.join("scene.usda")).unwrap();
    assert!(txt.contains("def Mesh"));
    let mut d2 = Doc::new(dir.clone());
    let r = ex(&mut d2, "import", json!({"path": "scene.usda"}));
    assert!(r["imported"].as_array().unwrap().len() > 5);
    std::fs::copy(format!("{}/tests/fixtures/scene_b43.blend", env!("CARGO_MANIFEST_DIR")), dir.join("b43.blend")).unwrap();
    let r = ex(&mut d2, "import", json!({"path": "b43.blend"}));
    assert!(r["imported"].as_array().unwrap().iter().any(|n| n == "RedCube"));
    // the project still saves and loads with all of this in it
    let bytes = rb_core::project::save(&d.scene).unwrap();
    let back = rb_core::project::load(&bytes).unwrap();
    assert_eq!(back.objects.len(), d.scene.objects.len());
    assert!(back.objects.iter().any(|o| o.ext5.as_ref().map(|e| e.hair.is_some()).unwrap_or(false)));
    assert!(back.compositor.is_some());
}
