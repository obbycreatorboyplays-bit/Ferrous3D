#!/bin/bash
# Validate exports from `rb-cli smoke <dir>` with external tools.
DIR=${1:-test_out}
cd "$(dirname "$0")/.."
node tests/validate_gltf.js "$DIR"/scene.glb "$DIR"/scene.gltf "$DIR"/roblox_test.glb
for f in "$DIR"/scene.fbx "$DIR"/roblox_test.fbx "$DIR"/scene.obj "$DIR"/scene.glb; do
  echo "== assimp info $(basename "$f")"
  assimp info "$f" 2>&1 | grep -E "Meshes|Faces|Vertices|Bones|Animation|Materials|Textures|Nodes|error|ERROR" | head -12
done

# 0.4.0: import round trips. Assimp (an independent FBX/glTF writer) re-saves our exports, and
# rb-cli imports them back (binary FBX, ASCII FBX, glTF), plus our own FBX/GLB directly.
RB=${RB_CLI:-${CARGO_TARGET_DIR:-/workspace/tools/target-rb}/release/rb-cli}
TMP=$(mktemp -d)
fail=0
assimp export "$DIR"/scene.fbx "$TMP"/assimp_bin.fbx -ffbx >/dev/null 2>&1 || echo "assimp could not write binary FBX"
assimp export "$DIR"/scene.fbx "$TMP"/assimp_ascii.fbx -ffbxa >/dev/null 2>&1 || echo "assimp could not write ASCII FBX"
assimp export "$DIR"/scene.glb "$TMP"/assimp.glb -fglb2 >/dev/null 2>&1 || echo "assimp could not write GLB"
for f in "$DIR"/scene.fbx "$DIR"/scene.glb "$DIR"/roblox_test.fbx "$DIR"/SmokeRig_rustudio.fbx "$TMP"/assimp_bin.fbx "$TMP"/assimp_ascii.fbx "$TMP"/assimp.glb; do
  [ -f "$f" ] || continue
  echo "== rb-cli import $(basename "$f")"
  if out=$("$RB" convert "$f" "$TMP"/rt.rblend 2>&1); then
    echo "$out" | grep imported
    echo "$out" | grep -q " 0 triangles" && { echo "   FAIL: no geometry"; fail=1; }
  else
    echo "   FAIL: $out"; fail=1
  fi
done

# 0.5.0: USD. Our .usda export must open in Pixar's usd-core (pxr) with meshes + valid topology;
# a .usda written by pxr itself must import; Blender 4.x must read our .usda; and .blend files saved
# by Blender (plain + zstd) must import through the SDNA reader.
PY=${PYTHON:-python3}
echo "== rb-cli convert scene.glb -> scene.usda"
if "$RB" convert "$DIR"/scene.glb "$TMP"/scene.usda >/dev/null 2>&1; then
  if $PY tests/usd_check.py validate "$TMP"/scene.usda; then echo "[PASS] pxr opens our .usda"; else echo "[FAIL] pxr validation"; fail=1; fi
  if $PY tests/usd_check.py write "$TMP"/pxr_written.usda && out=$("$RB" convert "$TMP"/pxr_written.usda "$TMP"/pxr_rt.rblend 2>&1); then
    echo "$out" | grep imported
    echo "$out" | grep -q " 0 triangles" && { echo "   FAIL: no geometry from pxr-written usda"; fail=1; }
  else echo "[FAIL] pxr-written usda import"; fail=1; fi
  if command -v blender >/dev/null; then
    if blender -b --factory-startup --python tests/blender_usd_blend.py -- "$TMP"/scene.usda "$TMP"/from_usd.blend "$DIR"/scene.glb >"$TMP"/bl.log 2>&1 && grep -q "RB_OK" "$TMP"/bl.log; then
      grep -q "RB_NOUSD" "$TMP"/bl.log && echo "(SKIP: this Blender build has no USD importer, so Blender did not read our .usda; .blend files were made from scene.glb instead)"
      grep "RB_OK" "$TMP"/bl.log
      for bf in "$TMP"/from_usd.blend "$TMP"/from_usd_zstd.blend; do
        [ -f "$bf" ] || continue
        echo "== rb-cli import $(basename "$bf") (saved by Blender)"
        if out=$("$RB" convert "$bf" "$TMP"/bl_rt.rblend 2>&1); then
          echo "$out" | grep imported
          echo "$out" | grep -q " 0 triangles" && { echo "   FAIL: no geometry"; fail=1; }
        else echo "   FAIL: $out"; fail=1; fi
      done
    else echo "[FAIL] Blender could not import our .usda"; tail -5 "$TMP"/bl.log; fail=1; fi
  else echo "(blender not installed: skipping Blender USD/.blend checks)"; fi
else echo "[FAIL] usda export"; fail=1; fi
head -c 300 "$TMP"/assimp_ascii.fbx 2>/dev/null | grep -q "FBX" && echo "(ASCII FBX written by assimp: $(head -c 40 "$TMP"/assimp_ascii.fbx | tr -d '\n'))"
rm -rf "$TMP"
[ $fail = 0 ] && echo "[PASS] import round trips" || echo "[FAIL] import round trips"
exit $fail
