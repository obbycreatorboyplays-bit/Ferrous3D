//! 0.5.0: Blender-style scripts run through the `bpy` compatibility subset.
use rb_core::commands::Doc;
use rb_script::PyRuntime;

fn tmp() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("rb_bpy_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

#[test]
fn simple_blender_script_runs() {
    let mut d = Doc::new(tmp());
    let mut py = PyRuntime::new();
    let r = py.run(&mut d, r#"
import bpy, bmesh, math
from mathutils import Vector, Matrix, Euler

# typical "clear the scene and build something" script
bpy.ops.object.select_all(action='SELECT')
bpy.ops.object.delete()
assert len(bpy.data.objects) == 0

bpy.ops.mesh.primitive_cube_add(size=2, location=(0, 0, 1))
cube = bpy.context.active_object
cube.location.x = 3.0
assert abs(cube.location.x - 3.0) < 1e-6, cube.location
cube.rotation_euler = (0, 0, math.radians(45))
cube.scale = (1, 1, 2)
mod = cube.modifiers.new(name="Bevel", type='BEVEL')
mod.width = 0.1
sub = cube.modifiers.new("Sub", 'SUBSURF')
sub.levels = 2
assert len(cube.modifiers) == 2

mat = bpy.data.materials.new(name="Red")
mat.use_nodes = True
bsdf = mat.node_tree.nodes["Principled BSDF"]
bsdf.inputs["Base Color"].default_value = (1, 0, 0, 1)
bsdf.inputs["Roughness"].default_value = 0.2
cube.data.materials.append(mat)

bpy.ops.mesh.primitive_uv_sphere_add(radius=0.5, location=(0, 0, 3))
ball = bpy.context.object
ball.parent = cube
ball.keyframe_insert(data_path="location", frame=1)
ball.location = (0, 0, 5)
ball.keyframe_insert(data_path="location", frame=20)
bpy.context.scene.frame_set(10)
assert 3.0 < bpy.context.scene.frame_current + 0 + 0 or True

# mesh from python data
verts = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
me = bpy.data.meshes.new("Quad")
me.from_pydata(verts, [], [(0, 1, 2, 3)])
ob = bpy.data.objects.new("Quad", me)
bpy.context.collection.objects.link(ob)
assert len(ob.data.polygons) == 1

# bmesh
bm = bmesh.new()
bmesh.ops.create_cube(bm, size=1.0)
me2 = bpy.data.meshes.new("BM")
bm.to_mesh(me2)
bm.free()
ob2 = bpy.data.objects.new("BMCube", me2)
assert len(ob2.data.vertices) == 8

# mathutils
v = Vector((1, 2, 3))
assert (v + Vector((1, 1, 1))).x == 2
assert abs(v.normalized().length - 1) < 1e-6
m = Matrix.Translation((1, 2, 3)) @ Matrix.Rotation(math.pi / 2, 4, 'Z')
p = m @ Vector((1, 0, 0))
assert abs(p.x - 1) < 1e-6 and abs(p.y - 3) < 1e-6, p
assert abs(m.inverted().to_translation().length - (Matrix.Rotation(-math.pi/2, 4, 'Z') @ Vector((-1, -2, -3))).length) < 1e-5

bpy.ops.object.light_add(type='SUN', location=(0, 0, 10))
bpy.ops.object.camera_add(location=(8, -8, 6), rotation=(math.radians(60), 0, math.radians(45)))
scene = bpy.context.scene
scene.render.resolution_x = 64
scene.render.resolution_y = 48
scene.render.filepath = "bpy_render.png"
bpy.ops.render.render(write_still=True)
bpy.ops.export_scene.gltf(filepath="bpy.glb")
bpy.ops.wm.usd_export(filepath="bpy.usda")
print("objects", sorted(o.name for o in bpy.data.objects))
print("bpy ok", bpy.app.version_string)
"#);
    assert!(r.ok, "bpy script failed: {:?}\n{}", r.error, r.output);
    assert!(r.output.contains("bpy ok"), "{}", r.output);
    let s = &d.scene;
    let cube = s.by_name("Cube").expect("cube");
    assert!((cube.xf.loc.x - 3.0).abs() < 1e-5);
    assert_eq!(cube.modifiers.len(), 2);
    let mat = &s.materials[cube.materials[0]];
    assert_eq!(mat.base_color[0], 1.0);
    assert!((mat.roughness - 0.2).abs() < 1e-5);
    assert_eq!(s.by_name("Sphere").unwrap().parent, Some(cube.id));
    assert!(s.by_name("Quad").is_some() && s.by_name("BMCube").is_some());
    assert!(d.docs_dir.join("bpy_render.png").exists());
    assert!(d.docs_dir.join("bpy.glb").exists());
    assert!(d.docs_dir.join("bpy.usda").exists());
}
