use rb_core::commands::Doc;

fn doc() -> Doc {
    Doc::new(std::env::temp_dir())
}

#[test]
fn rb_module_creates_and_edits_objects() {
    let mut d = doc();
    let mut py = rb_script::PyRuntime::new();
    let r = py.run(&mut d, r#"
import rb
c = rb.add("cube", name="Box", size=2, location=(1, 2, 3))
assert c.location == (1.0, 2.0, 3.0), c.location
c.scale = 2
c.edit("select_faces", indices=[1])
c.edit("extrude", distance=0.5)
c.modifier_add("subsurf", levels=1)
c.material(color=(1, 0, 0, 1), roughness=0.2)
c.key(1)
c.location = (0, 0, 5)
c.key(20)
m = rb.mesh("Tri", [(0,0,0),(1,0,0),(0,1,0)], [(0,1,2)])
print("count", len(rb.objects()), rb.obj("Box").info()["faces"])
"#);
    assert!(r.ok, "python failed: {:?} {}", r.error, r.output);
    assert!(r.output.contains("count"), "{}", r.output);
    let b = d.scene.by_name("Box").unwrap();
    assert_eq!(b.mesh().unwrap().faces.len(), 10);
    assert_eq!(b.modifiers.len(), 1);
    assert!(b.anim.action.is_some());
    assert!(d.scene.by_name("Tri").is_some());
}

#[test]
fn errors_and_console_and_stdlib() {
    let mut d = doc();
    let mut py = rb_script::PyRuntime::new();
    let r = py.run(&mut d, "import rb\nrb.obj('does-not-exist')\n");
    assert!(!r.ok);
    assert!(r.error.unwrap().contains("no object named"));
    let r = py.console(&mut d, "1 + 2");
    assert_eq!(r.output.trim(), "3");
    // state persists between runs (console session)
    py.run(&mut d, "x = 41");
    let r = py.console(&mut d, "x + 1");
    assert_eq!(r.output.trim(), "42");
    let r = py.run(&mut d, "import math, json\nprint(json.dumps({'pi': round(math.pi, 3)}))");
    assert!(r.ok, "{:?}", r.error);
    assert!(r.output.contains("3.142"));
}

#[test]
fn run_python_command_and_export() {
    let mut d = doc();
    let mut py = rb_script::PyRuntime::new();
    let out = std::env::temp_dir().join("rb_py_export.glb");
    let code = format!("import rb\nrb.add('torus')\nrb.export({:?})\nprint('ok')", out.display().to_string());
    let v = rb_script::execute(&mut py, &mut d, "run_python", &serde_json::json!({"code": code})).unwrap();
    assert!(v["output"].as_str().unwrap().contains("ok"));
    assert!(std::fs::metadata(&out).unwrap().len() > 1000);
    assert!(rb_script::tool_specs().iter().any(|t| t.name == "run_python"));
}

#[test]
fn rb_module_v030_features() {
    let mut d = doc();
    d.scene = rb_core::scene::Scene::default();
    let mut py = rb_script::PyRuntime::new();
    let r = py.run(&mut d, r#"
import rb
ground = rb.add("plane", name="Ground", size=10)
ground.rigid_body(type="passive", shape="mesh")
ground.collision()
box = rb.add("cube", name="Box", size=1, location=(0, 0, 3))
box.rigid_body(shape="box", mass=2, restitution=0.1)
flag = rb.add("grid", name="Flag", size=2, location=(4, 0, 3))
flag.cloth(pin=[0, 1, 2], stiffness=0.9)
rb.physics_settings(substeps=8)
r = rb.simulate(1, 24)
assert r["rigid_bodies"] == 1 and r["soft_bodies"] == 1, r
k = rb.bake_keyframes()
assert k["keys"] > 0
# geometry nodes
p = rb.add("plane", name="Scatter", size=2, location=(-4, 0, 0))
n = p.geometry_nodes()
c = n.node("MeshCube", Size=[0.2, 0.2, 0.2])
i = n.node("InstanceOnPoints")
real = n.node("RealizeInstances")
n.link(n.input, "Geometry", i, "Points")
n.link(c, "Mesh", i, "Instance")
n.link(i, "Instances", real, "Geometry")
res = n.link(real, "Geometry", n.output, "Geometry")
assert res["verts"] == 32, res
m = n.node("Math", operation="multiply", B=3)
# grease pencil
g = rb.gpencil("Sketch")
g.layer("Ink")
g.stroke([(0, 0, 0), (1, 0, 1), (2, 0, 0)], color=(1, 0, 0, 1), thickness=0.05, layer="Ink")
assert g.layers()["strokes"] == 1
# world + render
rb.world(color=(0.2, 0.3, 0.4), strength=1.5)
rb.render_settings(engine="raster", shadows=True, ao=True)
# drivers (built-in evaluator) and a Python-only expression (list comprehension -> RustPython)
box.driver("scale", 2, "1 + abs(sin(frame / 10))", )
p.driver("location", 2, "sum([x * 0.1 for x in range(int(h))])", h=("Ground", "location", 0))
rb.obj("Ground").location = (5, 0, 0)
print("drivers", p.drivers())
fc = box.fcurves()
box.fcurve("extrapolation", mode="linear")
print("ok", len(fc))
"#);
    assert!(r.ok, "python failed: {:?} {}", r.error, r.output);
    assert!(r.output.contains("ok"), "{}", r.output);
    // the Python-only driver expression evaluated through the RustPython hook
    let ev = rb_core::eval::evaluate(&d.scene, Some(1.0), true);
    let z = ev.scene.by_name("Scatter").unwrap().xf.loc.z;
    assert!((z - 1.0).abs() < 1e-4, "sum(0..5)*0.1 = 1.0, got {z}");
    let sz = ev.scene.by_name("Box").unwrap().xf.scale.z;
    assert!((sz - (1.0 + (0.1f32).sin())).abs() < 1e-4);
    assert!(d.scene.by_name("Sketch").is_some());
    assert!(rb_script::tool_specs().len() >= 58, "tools: {}", rb_script::tool_specs().len());
}
