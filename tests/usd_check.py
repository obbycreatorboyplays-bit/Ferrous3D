"""USD checks for validate_exports.sh (needs usd-core: pip install usd-core)."""
import sys
from pxr import Usd, UsdGeom, Sdf

def validate(path):
    st = Usd.Stage.Open(path)
    assert st, "stage failed to open"
    meshes = [p for p in st.Traverse() if p.IsA(UsdGeom.Mesh)]
    assert meshes, "no UsdGeom.Mesh prims"
    tris = 0
    for p in meshes:
        m = UsdGeom.Mesh(p)
        pts = m.GetPointsAttr().Get() or []
        cnt = m.GetFaceVertexCountsAttr().Get() or []
        idx = m.GetFaceVertexIndicesAttr().Get() or []
        assert sum(cnt) == len(idx), f"{p.GetPath()}: counts/indices mismatch"
        assert all(0 <= i < len(pts) for i in idx), f"{p.GetPath()}: index out of range"
        tris += sum(c - 2 for c in cnt)
    up = UsdGeom.GetStageUpAxis(st)
    print(f"   pxr: {len(meshes)} meshes, {tris} triangles, upAxis={up}, metersPerUnit={UsdGeom.GetStageMetersPerUnit(st)}")

def write(path):
    st = Usd.Stage.CreateNew(path)
    UsdGeom.SetStageUpAxis(st, UsdGeom.Tokens.z)
    UsdGeom.Xform.Define(st, "/World")
    m = UsdGeom.Mesh.Define(st, "/World/PxrQuadPyramid")
    m.GetPointsAttr().Set([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0.5, 0.5, 1)])
    m.GetFaceVertexCountsAttr().Set([4, 3, 3, 3, 3])
    m.GetFaceVertexIndicesAttr().Set([0, 3, 2, 1, 0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4])
    UsdGeom.XformCommonAPI(m).SetTranslate((2, 0, 0))
    st.GetRootLayer().Save()

if __name__ == "__main__":
    {"validate": validate, "write": write}[sys.argv[1]](sys.argv[2])
