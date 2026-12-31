# blender -b --factory-startup --python tests/blender_check.py -- file.fbx|file.glb ...
import bpy, sys
files = sys.argv[sys.argv.index("--") + 1:]
ok = True
for f in files:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    try:
        if f.endswith(".fbx"):
            r = bpy.ops.import_scene.fbx(filepath=f)
        elif f.endswith((".glb", ".gltf")):
            r = bpy.ops.import_scene.gltf(filepath=f)
        else:
            r = bpy.ops.wm.obj_import(filepath=f)
    except Exception as e:
        print("RESULT", f, "IMPORT FAILED", e); ok = False; continue
    objs = bpy.data.objects
    meshes = [o for o in objs if o.type == "MESH"]
    arms = [o for o in objs if o.type == "ARMATURE"]
    skinned = [o.name for o in meshes if any(m.type == "ARMATURE" for m in o.modifiers) or o.vertex_groups]
    tris = sum(sum(len(p.vertices) - 2 for p in o.data.polygons) for o in meshes)
    acts = [(a.name, len(a.fcurves) if hasattr(a, "fcurves") else -1, tuple(round(x) for x in a.frame_range)) for a in bpy.data.actions]
    imgs = [i.name for i in bpy.data.images]
    print("RESULT", f.split("/")[-1], r, "meshes", len(meshes), "tris", tris, "armatures", [(a.name, len(a.data.bones)) for a in arms],
          "skinned", skinned[:5], "actions", acts[:6], "images", imgs, "materials", [m.name for m in bpy.data.materials][:6])
print("ALLOK" if ok else "SOMEFAILED")
