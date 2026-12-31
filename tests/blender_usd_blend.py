# blender -b --python tests/blender_usd_blend.py -- in.usda out.blend [fallback.glb]
# Imports our .usda into Blender and saves it as .blend (plain) and *_zstd.blend (compressed).
# Some Blender builds (e.g. Debian/Ubuntu packages) ship without USD support: then it prints
# RB_NOUSD, imports the fallback glTF instead and still saves the .blend files, so the .blend
# reader is checked against files saved by this Blender.
import sys, bpy
a = sys.argv[sys.argv.index("--") + 1:]
bpy.ops.wm.read_factory_settings(use_empty=True)
src = "usda"
if hasattr(bpy.ops.wm, "usd_import") and "usd_import" in dir(bpy.ops.wm):
    try:
        bpy.ops.wm.usd_import(filepath=a[0])
    except (AttributeError, RuntimeError) as e:
        src = None
        print(f"RB_NOUSD usd_import failed: {e}")
else:
    src = None
if src is None:
    print("RB_NOUSD this Blender build has no USD importer")
    if len(a) < 3:
        sys.exit(0)
    bpy.ops.import_scene.gltf(filepath=a[2])
    src = "glb (fallback)"
meshes = [o for o in bpy.data.objects if o.type == "MESH"]
polys = sum(len(o.data.polygons) for o in meshes)
assert meshes and polys > 0, "no meshes imported"
bpy.ops.wm.save_as_mainfile(filepath=a[1], compress=False)
bpy.ops.wm.save_as_mainfile(filepath=a[1].replace(".blend", "_zstd.blend"), compress=True)
print(f"RB_OK blender imported {len(meshes)} meshes / {polys} polygons from {src}")
