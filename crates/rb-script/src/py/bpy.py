"""bpy (subset): enough of Blender's Python API for simple scripts to run in Rust Blender.

Supported: bpy.data.objects / meshes / materials (new, get, [name], iteration, remove),
bpy.context (scene, object, active_object, selected_objects, collection.objects.link,
view_layer.objects.active), bpy.ops.mesh.primitive_*_add, bpy.ops.object (delete, select_all,
modifier_add, modifier_apply, shade_smooth, shade_flat, light_add, camera_add, text_add,
duplicate, join is NOT supported), bpy.ops.transform (translate, rotate, resize),
bpy.ops.export_scene (gltf, fbx), bpy.ops.wm (obj_export, usd_export, usd_import, obj_import,
open_mainfile for .blend imports), bpy.ops.import_scene (gltf, fbx), bpy.ops.render.render,
Object (name, location, rotation_euler, scale, type, data, parent, modifiers.new/remove,
material_slots / data.materials.append, keyframe_insert, select_set, hide_viewport),
Mesh (from_pydata, vertices / polygons counts), Material (diffuse_color, metallic, roughness,
use_nodes, node_tree.nodes["Principled BSDF"].inputs[...].default_value),
mathutils (Vector, Euler, Matrix, Quaternion basics) and bmesh (new, verts.new, faces.new,
ops.create_cube / create_uvsphere / create_icosphere, to_mesh, free).
Everything goes through the same commands as the MCP tools (rb.call)."""
import math as _m
import rb as _rb

_call = _rb.call

# ---------------------------------------------------------------- mathutils
class Vector:
    def __init__(self, seq=(0.0, 0.0, 0.0), _cb=None):
        self._v = [float(x) for x in seq]
        self._cb = _cb
    def _set(self, i, v):
        self._v[i] = float(v)
        if self._cb: self._cb(self)
    x = property(lambda s: s._v[0], lambda s, v: s._set(0, v))
    y = property(lambda s: s._v[1], lambda s, v: s._set(1, v))
    z = property(lambda s: s._v[2] if len(s._v) > 2 else 0.0, lambda s, v: s._set(2, v))
    def __len__(self): return len(self._v)
    def __iter__(self): return iter(list(self._v))
    def __getitem__(self, i): return self._v[i]
    def __setitem__(self, i, v): self._set(i, v)
    def __repr__(self): return "Vector((%s))" % ", ".join("%.4f" % x for x in self._v)
    def __add__(self, o): return Vector([a + b for a, b in zip(self._v, o)])
    def __sub__(self, o): return Vector([a - b for a, b in zip(self._v, o)])
    def __neg__(self): return Vector([-a for a in self._v])
    def __mul__(self, k):
        if isinstance(k, (int, float)): return Vector([a * k for a in self._v])
        return Vector([a * b for a, b in zip(self._v, k)])
    __rmul__ = __mul__
    def __truediv__(self, k): return Vector([a / k for a in self._v])
    def __eq__(self, o):
        try: return all(abs(a - b) < 1e-6 for a, b in zip(self._v, o)) and len(self._v) == len(list(o))
        except TypeError: return False
    def dot(self, o): return sum(a * b for a, b in zip(self._v, o))
    def cross(self, o):
        a, b = self._v, list(o)
        return Vector((a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]))
    @property
    def length(self): return _m.sqrt(self.dot(self._v))
    def normalized(self):
        l = self.length
        return Vector([a / l for a in self._v]) if l > 0 else Vector(self._v)
    def normalize(self):
        l = self.length
        if l > 0: self._v = [a / l for a in self._v]
    def copy(self): return Vector(self._v)
    def to_tuple(self, precision=None): return tuple(self._v)
    def lerp(self, o, t): return Vector([a + (b - a) * t for a, b in zip(self._v, o)])

class Euler(Vector):
    def __init__(self, seq=(0.0, 0.0, 0.0), order="XYZ", _cb=None):
        Vector.__init__(self, seq, _cb)
        self.order = order
    def __repr__(self): return "Euler((%s), '%s')" % (", ".join("%.4f" % x for x in self._v), self.order)
    def to_matrix(self):
        return Matrix.Rotation(self.z, 3, 'Z') @ Matrix.Rotation(self.y, 3, 'Y') @ Matrix.Rotation(self.x, 3, 'X')

class Quaternion:
    def __init__(self, seq=(1.0, 0.0, 0.0, 0.0)):
        self.w, self.x, self.y, self.z = [float(v) for v in seq]
    def __iter__(self): return iter((self.w, self.x, self.y, self.z))
    def to_euler(self, order="XYZ"):
        w, x, y, z = self.w, self.x, self.y, self.z
        ex = _m.atan2(2 * (w * x + y * z), 1 - 2 * (x * x + y * y))
        ey = _m.asin(max(-1.0, min(1.0, 2 * (w * y - z * x))))
        ez = _m.atan2(2 * (w * z + x * y), 1 - 2 * (y * y + z * z))
        return Euler((ex, ey, ez))

class Matrix:
    def __init__(self, rows=None):
        self.rows = [list(map(float, r)) for r in rows] if rows else [[1.0 if i == j else 0.0 for j in range(4)] for i in range(4)]
    def __getitem__(self, i): return self.rows[i]
    def __repr__(self): return "Matrix(%r)" % (self.rows,)
    @staticmethod
    def Identity(n): return Matrix([[1.0 if i == j else 0.0 for j in range(n)] for i in range(n)])
    @staticmethod
    def Translation(v):
        m = Matrix.Identity(4)
        for i in range(3): m.rows[i][3] = float(list(v)[i])
        return m
    @staticmethod
    def Scale(f, n, axis=None):
        m = Matrix.Identity(n)
        for i in range(min(n, 3)): m.rows[i][i] = f
        return m
    @staticmethod
    def Rotation(angle, n, axis):
        c, s = _m.cos(angle), _m.sin(angle)
        if isinstance(axis, str):
            axis = {"X": (1, 0, 0), "Y": (0, 1, 0), "Z": (0, 0, 1)}[axis.upper()]
        x, y, z = Vector(axis).normalized()
        r = [[c + x * x * (1 - c), x * y * (1 - c) - z * s, x * z * (1 - c) + y * s],
             [y * x * (1 - c) + z * s, c + y * y * (1 - c), y * z * (1 - c) - x * s],
             [z * x * (1 - c) - y * s, z * y * (1 - c) + x * s, c + z * z * (1 - c)]]
        m = Matrix.Identity(n)
        for i in range(3):
            for j in range(3): m.rows[i][j] = r[i][j]
        return m
    def __matmul__(self, o):
        if isinstance(o, Matrix):
            n = len(self.rows)
            return Matrix([[sum(self.rows[i][k] * o.rows[k][j] for k in range(n)) for j in range(n)] for i in range(n)])
        v = list(o)
        n = len(self.rows)
        if n == 4 and len(v) == 3:
            r = [sum(self.rows[i][k] * (v + [1.0])[k] for k in range(4)) for i in range(3)]
            return Vector(r)
        return Vector([sum(self.rows[i][k] * v[k] for k in range(len(v))) for i in range(len(v))])
    __mul__ = __matmul__
    def to_translation(self): return Vector((self.rows[0][3], self.rows[1][3], self.rows[2][3]))
    def inverted(self):
        n = len(self.rows)
        a = [r[:] + [1.0 if i == j else 0.0 for j in range(n)] for i, r in enumerate(self.rows)]
        for c in range(n):
            p = max(range(c, n), key=lambda r: abs(a[r][c]))
            a[c], a[p] = a[p], a[c]
            pv = a[c][c]
            if abs(pv) < 1e-12: raise ValueError("matrix is not invertible")
            a[c] = [x / pv for x in a[c]]
            for r in range(n):
                if r != c:
                    f = a[r][c]
                    a[r] = [x - f * y for x, y in zip(a[r], a[c])]
        return Matrix([r[n:] for r in a])

class _MathutilsModule: pass
mathutils = _MathutilsModule()
mathutils.Vector, mathutils.Euler, mathutils.Matrix, mathutils.Quaternion = Vector, Euler, Matrix, Quaternion

# ---------------------------------------------------------------- data proxies
_DEG = 180.0 / _m.pi
_TYPES = {"MESH": "MESH", "LIGHT": "LIGHT", "CAMERA": "CAMERA", "EMPTY": "EMPTY", "ARMATURE": "ARMATURE", "CURVE": "CURVE", "TEXT": "FONT", "GPENCIL": "GPENCIL", "META": "META", "POINTCLOUD": "POINTCLOUD", "SURFACE": "SURFACE", "LATTICE": "LATTICE"}
_MOD = {"SUBSURF": "subsurf", "MIRROR": "mirror", "ARRAY": "array", "SOLIDIFY": "solidify", "BEVEL": "bevel", "DECIMATE": "decimate", "BOOLEAN": "boolean", "REMESH": "remesh", "DISPLACE": "displace", "WIREFRAME": "wireframe", "SCREW": "screw", "SMOOTH": "smooth", "TRIANGULATE": "triangulate", "WELD": "weld", "SHRINKWRAP": "shrinkwrap", "LATTICE": "lattice", "DATA_TRANSFER": "data_transfer", "OCEAN": "ocean", "NODES": "geometry_nodes", "ARMATURE": "armature"}
_MOD_PARAMS = {"levels": "levels", "render_levels": None, "count": "count", "thickness": "thickness", "offset": "offset", "width": "width", "segments": "segments", "ratio": "ratio", "voxel_size": "voxel_size", "strength": "strength", "mid_level": "midlevel", "angle": "angle", "steps": "steps", "factor": "factor", "iterations": "iterations", "merge_threshold": "distance", "use_merge_vertices": "merge", "use_axis": None, "operation": "operation", "object": "object", "target": "target", "use_relative_offset": None, "relative_offset_displace": "relative_offset", "resolution": "resolution", "size": "size", "wind_velocity": "wind_speed", "choppiness": "choppiness"}

class _Modifier:
    def __init__(self, obj, name, type, index):
        object.__setattr__(self, "_obj", obj)
        object.__setattr__(self, "name", name)
        object.__setattr__(self, "type", type)
        object.__setattr__(self, "_index", index)
        object.__setattr__(self, "_params", {})
    def __setattr__(self, k, v):
        key = _MOD_PARAMS.get(k, k)
        if key is None:
            object.__setattr__(self, k, v)
            return
        if hasattr(v, "name") and not isinstance(v, (str, int, float)):
            v = v.name
        if isinstance(v, (Vector, tuple)):
            v = list(v)
        if k == "operation" and isinstance(v, str):
            v = v.lower()
        self._params[key] = v
        # re-create with the new settings (keeps its place in the stack only when it is last)
        _call("remove_modifier", name=self._obj.name, index=self._index)
        _call("add_modifier", name=self._obj.name, type=_MOD.get(self.type, self.type.lower()), params=self._params)
        object.__setattr__(self, "_index", len(_call("get_object", name=self._obj.name)["modifiers"]) - 1)
        object.__setattr__(self, k, v)

class _Modifiers:
    def __init__(self, obj): self._obj = obj
    def new(self, name, type):
        t = _MOD.get(type.upper())
        if t is None: raise ValueError("modifier type %s is not supported" % type)
        params = {}
        if t in ("boolean", "shrinkwrap", "lattice", "data_transfer", "armature"):
            m = _Modifier(self._obj, name, type.upper(), -1)
            object.__setattr__(m, "_pending", True)
            return _LazyMod(self._obj, name, type.upper())
        r = _call("add_modifier", name=self._obj.name, type=t, params=params)
        return _Modifier(self._obj, name, type.upper(), len(r["modifiers"]) - 1)
    def __len__(self): return len(_call("get_object", name=self._obj.name)["modifiers"])
    def __iter__(self):
        return iter([_Modifier(self._obj, n, n.upper(), i) for i, n in enumerate(_call("get_object", name=self._obj.name)["modifiers"])])
    def remove(self, mod): _call("remove_modifier", name=self._obj.name, index=mod._index)

class _LazyMod:
    """Modifiers that need a target object are created when the target is set."""
    def __init__(self, obj, name, type):
        object.__setattr__(self, "_obj", obj); object.__setattr__(self, "name", name); object.__setattr__(self, "type", type); object.__setattr__(self, "_params", {}); object.__setattr__(self, "_made", None)
    def __setattr__(self, k, v):
        key = _MOD_PARAMS.get(k, k)
        if hasattr(v, "name") and not isinstance(v, (str, int, float)): v = v.name
        if isinstance(v, str) and k == "operation": v = v.lower()
        if key: self._params[key] = v
        object.__setattr__(self, k, v)
        if ("object" in self._params or "target" in self._params) and self._made is None:
            _call("add_modifier", name=self._obj.name, type=_MOD[self.type], params=self._params)
            object.__setattr__(self, "_made", True)

class _Mesh:
    def __init__(self, name, owner=None):
        self.name = name
        self._owner = owner
        self._pending = None
        self.materials = _MatSlots(self)
    def from_pydata(self, vertices, edges, faces):
        self._pending = ([list(v) for v in vertices], [list(f) for f in faces])
        if self._owner:
            _call("delete_object", name=self._owner.name)
            _call("create_mesh", name=self._owner.name, vertices=self._pending[0], faces=self._pending[1])
    def update(self, *a, **k): pass
    def validate(self, *a, **k): return False
    @property
    def vertices(self):
        if self._owner: return [None] * _call("get_object", name=self._owner.name).get("verts", 0)
        return [None] * (len(self._pending[0]) if self._pending else 0)
    @property
    def polygons(self):
        if self._owner: return [None] * _call("get_object", name=self._owner.name).get("faces", 0)
        return [None] * (len(self._pending[1]) if self._pending else 0)

class _MatSlots(list):
    def __init__(self, mesh):
        list.__init__(self)
        self._mesh = mesh
    def append(self, mat):
        list.append(self, mat)
        o = self._mesh._owner
        if o is not None and mat is not None:
            mat._apply(o.name, len(self) - 1)

class _Socket:
    def __init__(self, mat, name): self._mat, self.name = mat, name
    @property
    def default_value(self): return self._mat._inputs.get(self.name)
    @default_value.setter
    def default_value(self, v):
        self._mat._inputs[self.name] = v
        self._mat._sync()

class _Inputs:
    def __init__(self, mat): self._mat = mat
    def __getitem__(self, k): return _Socket(self._mat, k)
    def get(self, k, d=None): return _Socket(self._mat, k)

class _PNode:
    def __init__(self, mat): self.inputs = _Inputs(mat); self.name = "Principled BSDF"; self.type = "BSDF_PRINCIPLED"

class _Nodes:
    def __init__(self, mat): self._p = _PNode(mat)
    def __getitem__(self, k): return self._p
    def get(self, k, d=None): return self._p
    def __iter__(self): return iter([self._p])

class _Tree:
    def __init__(self, mat): self.nodes = _Nodes(mat); self.links = []

class Material:
    def __init__(self, name):
        object.__setattr__(self, "name", name)
        object.__setattr__(self, "_inputs", {"Base Color": (0.8, 0.8, 0.8, 1.0), "Metallic": 0.0, "Roughness": 0.5})
        object.__setattr__(self, "_users", [])
        object.__setattr__(self, "use_nodes", True)
        object.__setattr__(self, "node_tree", _Tree(self))
    def __setattr__(self, k, v):
        if k == "diffuse_color": self._inputs["Base Color"] = tuple(v)
        elif k == "metallic": self._inputs["Metallic"] = v
        elif k == "roughness": self._inputs["Roughness"] = v
        object.__setattr__(self, k, v)
        if k in ("diffuse_color", "metallic", "roughness"): self._sync()
    @property
    def diffuse_color(self): return self._inputs["Base Color"]
    def _args(self):
        i = self._inputs
        kw = dict(material_name=self.name, color=list(i.get("Base Color", (0.8, 0.8, 0.8, 1.0))), metallic=float(i.get("Metallic", 0.0)), roughness=float(i.get("Roughness", 0.5)))
        e = i.get("Emission Color", i.get("Emission"))
        if e is not None: kw["emission"] = list(e)[:3]
        if "Emission Strength" in i: kw["emission_strength"] = float(i["Emission Strength"])
        return kw
    def _apply(self, obj, slot):
        if (obj, slot) not in self._users: self._users.append((obj, slot))
        _call("set_material", name=obj, slot=slot, **self._args())
        ext = {}
        for k, key in (("Transmission Weight", "transmission"), ("Transmission", "transmission"), ("IOR", "ior"), ("Coat Weight", "coat"), ("Sheen Weight", "sheen"), ("Subsurface Weight", "subsurface"), ("Anisotropic", "anisotropy")):
            if k in self._inputs: ext[key] = float(self._inputs[k])
        if ext: _call("principled", name=obj, slot=slot, **ext)
    def _sync(self):
        for (o, s) in list(self._users):
            try: self._apply(o, s)
            except Exception: pass

class Object:
    def __init__(self, name):
        object.__setattr__(self, "name", name)
    def _info(self): return _call("get_object", name=self.name)
    def __eq__(self, o): return isinstance(o, Object) and o.name == self.name
    def __hash__(self): return hash(self.name)
    def __repr__(self): return "bpy.data.objects['%s']" % self.name
    def __setattr__(self, k, v):
        if k == "name":
            raise AttributeError("renaming objects is not supported")
        if k == "location": _call("transform", name=self.name, location=list(v)); return
        if k == "rotation_euler": _call("transform", name=self.name, rotation_deg=[a * _DEG for a in v]); return
        if k == "scale": _call("transform", name=self.name, scale=list(v)); return
        if k == "parent": _call("parent", child=self.name, parent=(v.name if v else "")); return
        if k == "hide_viewport" or k == "hide_render":
            object.__setattr__(self, k, v); return
        object.__setattr__(self, k, v)
    @property
    def location(self):
        return Vector(self._info()["location"], _cb=lambda vv: _call("transform", name=self.name, location=list(vv)))
    @property
    def rotation_euler(self):
        return Euler([a / _DEG for a in self._info()["rotation_deg"]], _cb=lambda vv: _call("transform", name=self.name, rotation_deg=[a * _DEG for a in vv]))
    @property
    def scale(self):
        return Vector(self._info()["scale"], _cb=lambda vv: _call("transform", name=self.name, scale=list(vv)))
    @property
    def type(self): return _TYPES.get(self._info()["type"], self._info()["type"])
    @property
    def parent(self):
        p = self._info().get("parent")
        return Object(p) if p else None
    @property
    def data(self):
        if self.type == "MESH":
            m = _Mesh(self.name, self)
            return m
        return None
    @property
    def modifiers(self): return _Modifiers(self)
    @property
    def material_slots(self):
        return [None] * len(_call("get_object", name=self.name).get("materials", []))
    @property
    def dimensions(self):
        return Vector(self._info().get("dimensions", [0, 0, 0]))
    def keyframe_insert(self, data_path="location", frame=None, index=-1):
        ch = {"location": "location", "rotation_euler": "rotation", "scale": "scale"}.get(data_path)
        if ch is None: raise ValueError("keyframe_insert: data_path %s not supported" % data_path)
        if frame is None: frame = context.scene.frame_current
        _call("add_keyframe", name=self.name, frame=frame, channels=[ch])
        return True
    def select_set(self, state):
        if state:
            sel = [o.name for o in context.selected_objects if o.name != self.name]
            _call("select", names=[self.name] + sel)
        else:
            _call("select", names=[o.name for o in context.selected_objects if o.name != self.name])
    def select_get(self): return self.name in [o.name for o in context.selected_objects]
    def shade_smooth(self): _call("edit_mesh", name=self.name, op="shade_smooth")

class _Collection:
    def __init__(self, kind): self._kind = kind
    def _names(self):
        if self._kind == "objects": return [o["name"] for o in _call("list_objects")]
        if self._kind == "materials": return _call("scene_info")["materials"]
        if self._kind == "meshes": return [o["name"] for o in _call("list_objects") if o["type"] == "MESH"]
        if self._kind == "images": return _call("scene_info")["images"]
        if self._kind == "actions": return _call("scene_info")["actions"]
        return []
    def _wrap(self, n):
        if self._kind == "objects": return Object(n)
        if self._kind == "materials": return _materials.get(n) or Material(n)
        if self._kind == "meshes": return _Mesh(n, Object(n))
        return n
    def __iter__(self): return iter([self._wrap(n) for n in self._names()])
    def __len__(self): return len(self._names())
    def __contains__(self, n): return (n.name if hasattr(n, "name") else n) in self._names()
    def __getitem__(self, k):
        names = self._names()
        if isinstance(k, int): return self._wrap(names[k])
        if k not in names: raise KeyError(k)
        return self._wrap(k)
    def get(self, k, default=None):
        return self._wrap(k) if k in self._names() else default
    def keys(self): return self._names()
    def values(self): return list(self)
    def items(self): return [(n, self._wrap(n)) for n in self._names()]
    def new(self, name, data=None):
        if self._kind == "materials":
            m = Material(name)
            _materials[name] = m
            return m
        if self._kind == "meshes":
            return _Mesh(name)
        if self._kind == "objects":
            if isinstance(data, _Mesh) and data._pending:
                r = _call("create_mesh", name=name, vertices=data._pending[0], faces=data._pending[1])
                data._owner = Object(r["created"])
                return Object(r["created"])
            if data is None:
                _call("create_mesh", name=name, vertices=[], faces=[])
                return Object(name)
            raise ValueError("bpy.data.objects.new: only meshes (from_pydata) and empties are supported")
        raise ValueError("cannot create %s" % self._kind)
    def remove(self, item, do_unlink=True):
        if self._kind == "objects": _call("delete_object", name=item.name)

_materials = {}

class _Data:
    objects = _Collection("objects")
    meshes = _Collection("meshes")
    materials = _Collection("materials")
    images = _Collection("images")
    actions = _Collection("actions")
data = _Data()

# ---------------------------------------------------------------- context
class _Render:
    def __init__(self):
        object.__setattr__(self, "resolution_x", 640)
        object.__setattr__(self, "resolution_y", 480)
        object.__setattr__(self, "resolution_percentage", 100)
        object.__setattr__(self, "filepath", "render.png")
        object.__setattr__(self, "engine", "BLENDER_EEVEE_NEXT")
    def __setattr__(self, k, v):
        object.__setattr__(self, k, v)
        if k == "engine":
            _call("render_settings", engine="path" if v == "CYCLES" else "raster")

class _Scene:
    def __init__(self): self.render = _Render(); self.name = "Scene"
    @property
    def frame_current(self): return int(_call("scene_info")["frame"])
    @frame_current.setter
    def frame_current(self, v): _call("set_frame", frame=v)
    def frame_set(self, f): _call("set_frame", frame=f)
    @property
    def frame_start(self): return _call("scene_info")["frame_start"]
    @frame_start.setter
    def frame_start(self, v): _call("set_scene", frame_start=v)
    @property
    def frame_end(self): return _call("scene_info")["frame_end"]
    @frame_end.setter
    def frame_end(self, v): _call("set_scene", frame_end=v)
    @property
    def objects(self): return data.objects
    @property
    def camera(self):
        cams = [o for o in data.objects if o.type == "CAMERA"]
        return cams[0] if cams else None

class _CollObjects:
    def link(self, obj): pass
    def unlink(self, obj): pass
    def __iter__(self): return iter(data.objects)

class _CollectionCtx:
    objects = _CollObjects()
    name = "Collection"

class _LayerObjects:
    @property
    def active(self):
        a = _call("scene_info")["active"]
        return Object(a) if a else None
    @active.setter
    def active(self, o):
        sel = [x.name for x in context.selected_objects if x.name != o.name]
        _call("select", names=[o.name] + sel)

class _ViewLayer:
    objects = _LayerObjects()
    def update(self): pass

class _Context:
    scene = _Scene()
    collection = _CollectionCtx()
    view_layer = _ViewLayer()
    @property
    def object(self):
        a = _call("scene_info")["active"]
        return Object(a) if a else None
    active_object = object
    @property
    def selected_objects(self): return [Object(n) for n in _call("scene_info")["selected"]]
context = _Context()

# ---------------------------------------------------------------- ops
def _loc(kw): return list(kw.get("location", (0, 0, 0)))
def _rot(kw): return [a * _DEG for a in kw.get("rotation", (0, 0, 0))]

def _prim(t, size_key=None, default=2.0, **kw):
    size = kw.get(size_key, default) if size_key else default
    if size_key == "radius": size = size * 2.0 if t in ("sphere", "ico_sphere", "cylinder", "cone") else size
    r = _call("create_primitive", type=t, size=size, location=_loc(kw), segments=kw.get("segments", kw.get("vertices", 32)))
    n = r["created"]
    if any(kw.get("rotation", (0, 0, 0))): _call("transform", name=n, rotation_deg=_rot(kw))
    if "scale" in kw: _call("transform", name=n, scale=list(kw["scale"]))
    _call("select", names=[n])
    return {"FINISHED"}

class _MeshOps:
    def primitive_cube_add(self, size=2.0, **kw): return _prim("cube", "size", size, size=size, **kw)
    def primitive_uv_sphere_add(self, radius=1.0, **kw): return _prim("sphere", "radius", radius, radius=radius, **kw)
    def primitive_ico_sphere_add(self, radius=1.0, **kw): return _prim("ico_sphere", "radius", radius, radius=radius, **kw)
    def primitive_cylinder_add(self, radius=1.0, **kw): return _prim("cylinder", "radius", radius, radius=radius, **kw)
    def primitive_cone_add(self, radius1=1.0, **kw): return _prim("cone", "radius", radius1, radius=radius1, **kw)
    def primitive_plane_add(self, size=2.0, **kw): return _prim("plane", "size", size, size=size, **kw)
    def primitive_grid_add(self, size=2.0, **kw): return _prim("grid", "size", size, size=size, **kw)
    def primitive_torus_add(self, **kw): return _prim("torus", None, 2.0, **kw)
    def subdivide(self, number_cuts=1, **kw):
        o = context.object; _call("edit_mesh", name=o.name, op="subdivide", params={"cuts": number_cuts}); return {"FINISHED"}
    def select_all(self, action="SELECT"):
        o = context.object; _call("edit_mesh", name=o.name, op="select_all" if action in ("SELECT", "TOGGLE") else "deselect_all"); return {"FINISHED"}
    def extrude_region_move(self, TRANSFORM_OT_translate=None, **kw):
        o = context.object
        d = (TRANSFORM_OT_translate or {}).get("value", (0, 0, 1))
        _call("edit_mesh", name=o.name, op="extrude", params={"distance": Vector(d).length}); return {"FINISHED"}
    def remove_doubles(self, threshold=0.0001, **kw):
        o = context.object; _call("edit_mesh", name=o.name, op="remove_doubles", params={"distance": threshold}); return {"FINISHED"}

class _ObjectOps:
    def delete(self, use_global=False, **kw):
        for o in context.selected_objects: _call("delete_object", name=o.name)
        return {"FINISHED"}
    def select_all(self, action="SELECT"):
        if action == "DESELECT": _call("select", names=[])
        else: _call("select", names=[o.name for o in data.objects])
        return {"FINISHED"}
    def modifier_add(self, type="SUBSURF"):
        context.object.modifiers.new(type.title(), type); return {"FINISHED"}
    def modifier_apply(self, modifier=None, **kw):
        o = context.object
        mods = _call("get_object", name=o.name)["modifiers"]
        idx = 0
        if modifier is not None:
            for i, n in enumerate(mods):
                if n.lower().replace(" ", "") == str(modifier).lower().replace(" ", ""): idx = i
        _call("apply_modifier", name=o.name, index=idx); return {"FINISHED"}
    def shade_smooth(self, **kw):
        for o in context.selected_objects: _call("edit_mesh", name=o.name, op="shade_smooth")
        return {"FINISHED"}
    def shade_flat(self, **kw):
        for o in context.selected_objects: _call("edit_mesh", name=o.name, op="shade_flat")
        return {"FINISHED"}
    def light_add(self, type="POINT", location=(0, 0, 0), **kw):
        r = _call("add_light", type=type.lower() if type != "AREA" else "point", location=list(location))
        _call("select", names=[r["created"]]); return {"FINISHED"}
    def camera_add(self, location=(0, 0, 0), rotation=(0, 0, 0), **kw):
        r = _call("add_camera", location=list(location), rotation_deg=[a * _DEG for a in rotation])
        _call("select", names=[r["created"]]); return {"FINISHED"}
    def text_add(self, location=(0, 0, 0), **kw):
        r = _call("add_text", text="Text"); _call("transform", name=r["created"], location=list(location)); _call("select", names=[r["created"]]); return {"FINISHED"}
    def empty_add(self, location=(0, 0, 0), **kw):
        r = _call("create_mesh", name="Empty", vertices=[], faces=[])
        _call("transform", name=r["created"], location=list(location)); _call("select", names=[r["created"]]); return {"FINISHED"}
    def duplicate(self, **kw):
        names = []
        for o in context.selected_objects: names.append(_call("duplicate_object", name=o.name)["created"])
        if names: _call("select", names=names)
        return {"FINISHED"}
    def mode_set(self, mode="OBJECT"): return {"FINISHED"}
    def origin_set(self, **kw): return {"FINISHED"}

class _TransformOps:
    def translate(self, value=(0, 0, 0), **kw):
        for o in context.selected_objects: _call("transform", name=o.name, location=list(value), relative=True)
        return {"FINISHED"}
    def rotate(self, value=0.0, orient_axis="Z", **kw):
        r = [0.0, 0.0, 0.0]; r["XYZ".index(orient_axis)] = value * _DEG
        for o in context.selected_objects: _call("transform", name=o.name, rotation_deg=r, relative=True)
        return {"FINISHED"}
    def resize(self, value=(1, 1, 1), **kw):
        for o in context.selected_objects:
            s = o.scale; _call("transform", name=o.name, scale=[a * b for a, b in zip(s, value)])
        return {"FINISHED"}

class _ExportOps:
    def gltf(self, filepath="scene.glb", export_format="GLB", use_selection=False, **kw):
        fmt = "gltf" if export_format == "GLTF_SEPARATE" or filepath.endswith(".gltf") else "glb"
        _call("export", format=fmt, path=filepath, selected_only=use_selection); return {"FINISHED"}
    def fbx(self, filepath="scene.fbx", use_selection=False, **kw):
        _call("export", format="fbx", path=filepath, selected_only=use_selection); return {"FINISHED"}
    def obj(self, filepath="scene.obj", use_selection=False, **kw):
        _call("export", format="obj", path=filepath, selected_only=use_selection); return {"FINISHED"}

class _ImportOps:
    def gltf(self, filepath, **kw): _call("import", path=filepath); return {"FINISHED"}
    def fbx(self, filepath, **kw): _call("import", path=filepath); return {"FINISHED"}
    def obj(self, filepath, **kw): _call("import", path=filepath); return {"FINISHED"}

class _WmOps:
    def obj_export(self, filepath="scene.obj", export_selected_objects=False, **kw):
        _call("export", format="obj", path=filepath, selected_only=export_selected_objects); return {"FINISHED"}
    def obj_import(self, filepath, **kw): _call("import", path=filepath); return {"FINISHED"}
    def usd_export(self, filepath="scene.usda", selected_objects_only=False, **kw):
        _call("export", format="usda", path=filepath, selected_only=selected_objects_only); return {"FINISHED"}
    def usd_import(self, filepath, **kw): _call("import", path=filepath); return {"FINISHED"}
    def open_mainfile(self, filepath, **kw):
        for o in list(data.objects): _call("delete_object", name=o.name)
        _call("import", path=filepath); return {"FINISHED"}
    def append(self, filepath=None, directory=None, filename=None, **kw):
        _call("import", path=filepath or directory); return {"FINISHED"}
    def save_as_mainfile(self, filepath="scene.rblend", **kw):
        if filepath.endswith(".blend"): filepath = filepath[:-6] + ".rblend"
        _call("export", format="rblend", path=filepath); return {"FINISHED"}

class _RenderOps:
    def render(self, write_still=False, animation=False, **kw):
        r = context.scene.render
        pct = r.resolution_percentage / 100.0
        path = r.filepath or "render.png"
        if not path.lower().endswith(".png"): path = path + ".png"
        _call("render", path=path, width=int(r.resolution_x * pct), height=int(r.resolution_y * pct))
        return {"FINISHED"}

class _Ops:
    mesh = _MeshOps()
    object = _ObjectOps()
    transform = _TransformOps()
    export_scene = _ExportOps()
    import_scene = _ImportOps()
    wm = _WmOps()
    render = _RenderOps()
ops = _Ops()

# ---------------------------------------------------------------- bmesh (building geometry only)
class _BMVert:
    def __init__(self, co, index): self.co = Vector(co); self.index = index
class _BMFace:
    def __init__(self, verts): self.verts = list(verts)
class _BMSeq(list):
    def __init__(self, bm, kind): list.__init__(self); self._bm = bm; self._kind = kind
    def new(self, arg):
        if self._kind == "v":
            v = _BMVert(arg, len(self)); self.append(v); return v
        f = _BMFace(arg); self.append(f); return f
    def ensure_lookup_table(self): pass
class BMesh:
    def __init__(self): self.verts = _BMSeq(self, "v"); self.faces = _BMSeq(self, "f"); self.edges = []
    def to_mesh(self, mesh):
        verts = [list(v.co) for v in self.verts]
        faces = [[v.index for v in f.verts] for f in self.faces]
        mesh.from_pydata(verts, [], faces)
    def free(self): pass
class _BMOps:
    def _add(self, bm, verts, faces):
        base = len(bm.verts)
        vs = [bm.verts.new(v) for v in verts]
        for f in faces: bm.faces.new([vs[i] for i in f])
        return {"verts": vs}
    def create_cube(self, bm, size=1.0, matrix=None, **kw):
        h = size / 2.0
        v = [(-h, -h, -h), (h, -h, -h), (h, h, -h), (-h, h, -h), (-h, -h, h), (h, -h, h), (h, h, h), (-h, h, h)]
        f = [(0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)]
        return self._add(bm, v, f)
    def create_uvsphere(self, bm, u_segments=16, v_segments=8, radius=1.0, **kw):
        v = [(0, 0, -radius)]
        for j in range(1, v_segments):
            t = _m.pi * j / v_segments
            for i in range(u_segments):
                p = 2 * _m.pi * i / u_segments
                v.append((radius * _m.sin(t) * _m.cos(p), radius * _m.sin(t) * _m.sin(p), -radius * _m.cos(t)))
        v.append((0, 0, radius))
        f = []
        top = len(v) - 1
        for i in range(u_segments): f.append((0, 1 + (i + 1) % u_segments, 1 + i))
        for j in range(v_segments - 2):
            for i in range(u_segments):
                a = 1 + j * u_segments + i; b = 1 + j * u_segments + (i + 1) % u_segments
                f.append((a, b, b + u_segments, a + u_segments))
        last = 1 + (v_segments - 2) * u_segments
        for i in range(u_segments): f.append((last + i, last + (i + 1) % u_segments, top))
        return self._add(bm, v, f)
    def create_icosphere(self, bm, subdivisions=1, radius=1.0, **kw):
        return self.create_uvsphere(bm, 12 * max(1, subdivisions), 6 * max(1, subdivisions), radius)
class _BmeshModule:
    def new(self): return BMesh()
    ops = _BMOps()
bmesh = _BmeshModule()

class _Types: pass
types = _Types()
types.Object, types.Mesh, types.Material, types.Operator, types.Panel = Object, _Mesh, Material, object, object
app = type("app", (), {"version": (4, 2, 0), "version_string": "4.2.0 (Rust Blender bpy subset)"})()
