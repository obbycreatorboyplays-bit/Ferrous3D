//! Embedded Python (RustPython) with a bpy-like `rb` module.
use rb_core::commands::{self, Doc};
use rustpython_vm as vm;
use serde_json::{json, Value};
use std::cell::RefCell;
use vm::builtins::PyStrRef;
use vm::{Interpreter, PyResult, VirtualMachine};

thread_local! {
    static CURRENT: RefCell<Option<*mut Doc>> = const { RefCell::new(None) };
}

pub const RB_MODULE: &str = r#"
"""rb: Rust Blender scripting API (bpy-like).

    import rb
    cube = rb.add("cube", name="Box", size=2)
    cube.location = (0, 0, 1)
    cube.edit("select_all"); cube.edit("extrude", distance=0.5)
    cube.modifier_add("subsurf", levels=2)
    cube.material(color=(1, 0.2, 0.1, 1), roughness=0.3)
    cube.key(1); cube.location = (0, 0, 3); cube.key(24)
    rb.export("box.glb")
"""
import json as _json

def call(cmd, **kw):
    """Run any Rust Blender command (same names as the MCP tools)."""
    r = _json.loads(_rb_native(cmd, _json.dumps(kw)))
    if "error" in r:
        raise RuntimeError(r["error"])
    return r["ok"]

class Obj:
    def __init__(self, name):
        self.__dict__["name"] = name
    def __repr__(self):
        return "rb.Obj(%r)" % self.name
    def info(self):
        return call("get_object", name=self.name)
    @property
    def location(self):
        return tuple(self.info()["location"])
    @location.setter
    def location(self, v):
        call("transform", name=self.name, location=list(v))
    @property
    def rotation(self):
        return tuple(self.info()["rotation_deg"])
    @rotation.setter
    def rotation(self, v):
        call("transform", name=self.name, rotation_deg=list(v))
    @property
    def scale(self):
        return tuple(self.info()["scale"])
    @scale.setter
    def scale(self, v):
        if isinstance(v, (int, float)):
            v = (v, v, v)
        call("transform", name=self.name, scale=list(v))
    @property
    def type(self):
        return self.info()["type"]
    def move(self, x=0, y=0, z=0):
        call("transform", name=self.name, location=[x, y, z], relative=True)
    def rotate(self, x=0, y=0, z=0):
        call("transform", name=self.name, rotation_deg=[x, y, z], relative=True)
    def edit(self, op, **params):
        return call("edit_mesh", name=self.name, op=op, params=params)
    def modifier_add(self, type, **params):
        return call("add_modifier", name=self.name, type=type, params=params)
    def modifier_apply(self, index=0):
        return call("apply_modifier", name=self.name, index=index)
    def material(self, **kw):
        return call("set_material", name=self.name, **kw)
    def texture(self, path, channel="base_color"):
        return call("load_texture", name=self.name, path=path, channel=channel)
    def uv(self, method="smart"):
        return call("uv_unwrap", name=self.name, method=method)
    def key(self, frame, channels=("location", "rotation", "scale"), bone=None, interpolation="bezier"):
        kw = dict(name=self.name, frame=frame, channels=list(channels), interpolation=interpolation)
        if bone:
            kw["bone"] = bone
        return call("add_keyframe", **kw)
    def pose(self, bone, location=None, rotation=None, scale=None):
        kw = dict(armature=self.name, bone=bone)
        if location is not None: kw["location"] = list(location)
        if rotation is not None: kw["rotation_deg"] = list(rotation)
        if scale is not None: kw["scale"] = list(scale)
        return call("pose_bone", **kw)
    def decimate(self, ratio=0.5, target_tris=None):
        kw = dict(name=self.name, ratio=ratio)
        if target_tris: kw["target_tris"] = target_tris
        return call("decimate", **kw)
    def particles(self, **params):
        return call("add_particles", name=self.name, params=params)
    def constraint(self, type, target=None, **params):
        return call("add_constraint", name=self.name, type=type, target=target, params=params)
    def sculpt(self, brush, center, radius=0.5, strength=0.5, dabs=1):
        return call("sculpt", name=self.name, brush=brush, center=list(center), radius=radius, strength=strength, dabs=dabs)
    def parent_to(self, other):
        return call("parent", child=self.name, parent=other.name if isinstance(other, Obj) else other)
    def delete(self):
        return call("delete_object", name=self.name)
    def duplicate(self):
        return Obj(call("duplicate_object", name=self.name)["created"])
    # ---- 0.3.0: physics
    def rigid_body(self, type="active", shape="convex", **kw):
        """Add/update a rigid body: type active|passive, shape box|sphere|convex|mesh, mass, friction, restitution, kinematic, velocity."""
        return call("rigid_body", name=self.name, action="add", type=type, shape=shape, **kw)
    def rigid_body_remove(self):
        return call("rigid_body", name=self.name, action="remove")
    def cloth(self, pin=None, **kw):
        """Cloth: pin="top"|"selected"|[indices]; mass, stiffness, shear, bending, damping, iterations."""
        if pin is not None: kw["pin"] = pin
        return call("cloth", name=self.name, action="add", **kw)
    def soft_body(self, pin=None, **kw):
        """Soft body: goal, pressure, stiffness, bending, damping, mass."""
        if pin is not None: kw["pin"] = pin
        return call("soft_body", name=self.name, action="add", **kw)
    def collision(self, shape="mesh", **kw):
        return call("collision", name=self.name, action="add", shape=shape, **kw)
    # ---- 0.3.0: geometry nodes
    def geometry_nodes(self, preset=None):
        """Add a Geometry Nodes modifier (optionally from a preset: scatter, wave, array_line) and return its editor."""
        kw = dict(name=self.name, action="add")
        if preset: kw["preset"] = preset
        r = call("geometry_nodes", **kw)
        return GeoNodes(self.name, r["modifier"])
    def nodes(self, modifier=None):
        """Editor for an existing Geometry Nodes modifier (the last one by default)."""
        kw = dict(name=self.name, action="get")
        if modifier is not None: kw["modifier"] = modifier
        return GeoNodes(self.name, call("geometry_nodes", **kw)["modifier"])
    # ---- 0.3.0: graph editor + drivers
    def fcurves(self):
        return call("fcurve", name=self.name, action="list")
    def fcurve(self, action, **kw):
        return call("fcurve", name=self.name, action=action, **kw)
    def driver(self, channel, index, expression, **variables):
        """Drive channel[index] with a Python expression. Variables: name=("Object", "location", 0) or name=("distance", "A", "B")."""
        vs = []
        for k, v in variables.items():
            if v[0] == "distance":
                vs.append(dict(name=k, type="distance", object=v[1], object2=v[2]))
            else:
                vs.append(dict(name=k, object=v[0], channel=v[1] if len(v) > 1 else "location", index=v[2] if len(v) > 2 else 0))
        return call("driver", name=self.name, action="add", channel=channel, index=index, expression=expression, variables=vs)
    def drivers(self):
        return call("driver", name=self.name, action="list")

class GeoNodes:
    """Geometry nodes editor: n = obj.geometry_nodes(); c = n.node("MeshCube", Size=[0.2]*3); n.link(n.input, "Geometry", c, "...")."""
    def __init__(self, obj, modifier):
        self.obj = obj
        self.modifier = modifier
    def _c(self, action, **kw):
        return call("geometry_nodes", name=self.obj, action=action, modifier=self.modifier, **kw)
    def graph(self):
        return self._c("get")["graph"]
    def result(self):
        return self._c("get")["result"]
    def _find(self, t):
        for n in self.graph()["nodes"]:
            if n["type"] == t:
                return n["id"]
    @property
    def input(self):
        return self._find("GroupInput")
    @property
    def output(self):
        return self._find("GroupOutput")
    def node(self, type, operation=None, inputs=None, **kw):
        """Add a node. Socket values as keywords (Size=[1,1,1]) or inputs={"Radius Top": 0.5}."""
        vals = dict(inputs or {})
        vals.update(kw)
        args = dict(type=type, inputs=vals)
        if operation: args["operation"] = operation
        return self._c("add_node", **args)["node"]
    def link(self, a, a_socket, b, b_socket):
        return self._c("link", **{"from": a, "from_socket": a_socket, "to": b, "to_socket": b_socket})["result"]
    def unlink(self, b, b_socket):
        return self._c("unlink", to=b, to_socket=b_socket)
    def set(self, node, socket, value):
        return self._c("set_input", node=node, socket=socket, value=value)["result"]
    def remove(self, node):
        return self._c("remove_node", node=node)
    def preset(self, name):
        return self._c("preset", preset=name)["result"]

class GPencil(Obj):
    """Grease pencil object: g = rb.gpencil("Sketch"); g.stroke([(0,0,0),(1,0,1)], color=(1,0,0,1))."""
    def layer(self, name):
        return call("grease_pencil", name=self.name, action="layer_add", layer=name)
    def stroke(self, points, color=(0, 0, 0, 1), thickness=0.03, layer=None, frame=None, cyclic=False, fill=None):
        kw = dict(name=self.name, action="stroke", points=[list(p) for p in points], color=list(color), thickness=thickness, cyclic=cyclic)
        if layer: kw["layer"] = layer
        if frame is not None: kw["frame"] = frame
        if fill is not None: kw["fill"] = list(fill)
        return call("grease_pencil", **kw)
    def layers(self):
        return call("grease_pencil", name=self.name, action="list")
    def to_mesh(self):
        return Obj(call("grease_pencil", name=self.name, action="to_mesh")["created"])

def objects():
    return [Obj(o["name"]) for o in call("list_objects")]

def obj(name):
    call("get_object", name=name)
    return Obj(name)

def add(type="cube", name=None, size=2.0, location=None, segments=32):
    kw = dict(type=type, size=size, segments=segments)
    if name: kw["name"] = name
    if location is not None: kw["location"] = list(location)
    return Obj(call("create_primitive", **kw)["created"])

def mesh(name, vertices, faces):
    return Obj(call("create_mesh", name=name, vertices=[list(v) for v in vertices], faces=[list(f) for f in faces])["created"])

def light(type="point", energy=1000, location=(0, 0, 5)):
    return Obj(call("add_light", type=type, energy=energy, location=list(location))["created"])

def camera(location=(7, -7, 5), rotation=(63, 0, 45)):
    return Obj(call("add_camera", location=list(location), rotation_deg=list(rotation))["created"])

def text(body, size=1.0, extrude=0.1):
    return Obj(call("add_text", text=body, size=size, extrude=extrude)["created"])

def curve(points, closed=False, bevel_depth=0.0):
    return Obj(call("add_curve", points=[list(p) for p in points], closed=closed, bevel_depth=bevel_depth)["created"])

def frame(n=None):
    if n is None:
        return call("scene_info")["frame"]
    call("set_frame", frame=n)

def scene():
    return call("scene_info")

def export(path, format=None, selected_only=False):
    if format is None:
        format = path.rsplit(".", 1)[-1].lower()
    return call("export", format=format, path=path, selected_only=selected_only)

def export_roblox(path="RobloxExport", format="fbx"):
    return call("export_for_roblox", path=path, format=format)

def export_rustudio(name=None, format="fbx", selected_only=False, fix=True):
    """0.4.0: one file for Rustudio's import_asset (studs, fixed limits). Returns the path."""
    kw = dict(format=format, selected_only=selected_only, fix=fix)
    if name: kw["name"] = name
    return call("export_rustudio", **kw)

def connected_ais():
    """0.4.0: the AI clients connected over the cloud link / local network right now."""
    return call("connected_ais")

def render(path="render.png", width=640, height=480, engine=None, samples=None):
    kw = dict(path=path, width=width, height=height)
    if engine: kw["engine"] = engine
    if samples: kw["samples"] = samples
    return call("render", **kw)

def undo():
    return call("undo")

def redo():
    return call("redo")

def gpencil(name="Stroke", location=(0, 0, 0)):
    return GPencil(call("grease_pencil", action="add", name=name, location=list(location))["created"])

def simulate(frame_start=None, frame_end=None):
    """Run rigid body, cloth and soft body simulations into caches."""
    kw = dict(action="simulate")
    if frame_start is not None: kw["frame_start"] = frame_start
    if frame_end is not None: kw["frame_end"] = frame_end
    return call("physics", **kw)

def bake_keyframes(step=1):
    """Turn simulated rigid bodies into keyframes."""
    return call("physics", action="bake_keyframes", step=step)

def physics_free():
    return call("physics", action="free")

def physics_settings(**kw):
    return call("physics", action="settings", **kw)

def world(**kw):
    """World: color=(r,g,b), hdri="sky.jpg", strength, rotation_deg, show_background."""
    if "color" in kw: kw["color"] = list(kw["color"])
    return call("world", **kw)

def render_settings(**kw):
    """engine="raster"|"path", samples, bounces, shadows, ao, ao_distance, aa."""
    return call("render_settings", **kw)

def r15():
    r = call("add_r15_rig")
    return Obj(r["armature"]), Obj(r["body"])
"#;

/// 0.5.0: `bpy` compatibility subset (plus `mathutils` and `bmesh`), written on top of `rb`.
pub const BPY_MODULE: &str = include_str!("py/bpy.py");

const BOOT: &str = r#"
import sys, types, io
_rb_mod = types.ModuleType("rb")
exec(_RB_SRC, _rb_mod.__dict__)
sys.modules["rb"] = _rb_mod
rb = _rb_mod
_bpy_mod = types.ModuleType("bpy")
exec(_BPY_SRC, _bpy_mod.__dict__)
sys.modules["bpy"] = _bpy_mod
_mu = types.ModuleType("mathutils")
for _k in ("Vector", "Euler", "Matrix", "Quaternion"):
    setattr(_mu, _k, getattr(_bpy_mod, _k))
sys.modules["mathutils"] = _mu
_bm = types.ModuleType("bmesh")
_bm.new = _bpy_mod.bmesh.new
_bm.ops = _bpy_mod.bmesh.ops
sys.modules["bmesh"] = _bm
"#;

fn native(cmd: PyStrRef, args: PyStrRef, _vm: &VirtualMachine) -> PyResult<String> {
    let a: Value = serde_json::from_str(args.as_str()).unwrap_or(json!({}));
    let out = CURRENT.with(|c| {
        let ptr = *c.borrow();
        match ptr {
            // SAFETY: the pointer is set only for the duration of `PyRuntime::run`, on this thread,
            // while the caller holds `&mut Doc`.
            Some(p) => unsafe { commands::execute(&mut *p, cmd.as_str(), &a) },
            None => Err("no document bound".into()),
        }
    });
    Ok(match out {
        Ok(v) => json!({"ok": v}).to_string(),
        Err(e) => json!({"error": e}).to_string(),
    })
}

thread_local! {
    /// Interpreter used to evaluate driver expressions the built-in evaluator can't handle.
    static DRIVER_PY: RefCell<Option<Interpreter>> = const { RefCell::new(None) };
}

fn py_driver_eval(expr: &str, vars: &[(String, f64)]) -> Result<f64, String> {
    DRIVER_PY.with(|cell| {
        let mut c = cell.borrow_mut();
        if c.is_none() {
            *c = Some(rustpython::InterpreterConfig::new().init_stdlib().interpreter());
        }
        c.as_ref().unwrap().enter(|vm| {
            let scope = vm.new_scope_with_builtins();
            run_src(vm, "from math import *\nimport math\n", scope.clone())?;
            for (k, v) in vars {
                scope.globals.set_item(k.as_str(), vm.ctx.new_float(*v).into(), vm).map_err(|_| "bad variable".to_string())?;
            }
            let code = vm.compile(expr, vm::compiler::Mode::Eval, "<driver>".to_owned()).map_err(|e| format!("SyntaxError: {e}"))?;
            let r = vm.run_code_obj(code, scope).map_err(|exc| {
                let mut s = String::new();
                let _ = vm.write_exception(&mut s, &exc);
                s.trim().lines().last().unwrap_or("error").to_string()
            })?;
            r.try_float(vm).map(|f| f.to_f64()).map_err(|_| "driver expression must return a number".to_string())
        })
    })
}

/// Let drivers fall back to Python for expressions the fast evaluator doesn't understand.
pub fn install_driver_hook() {
    rb_core::drivers::set_python_hook(py_driver_eval);
}

pub struct PyRuntime {
    interp: Interpreter,
    scope: Option<vm::scope::Scope>,
}

#[derive(Debug, Clone)]
pub struct RunResult {
    pub ok: bool,
    pub output: String,
    pub error: Option<String>,
}

impl Default for PyRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl PyRuntime {
    pub fn new() -> Self {
        install_driver_hook();
        let interp = rustpython::InterpreterConfig::new().init_stdlib().interpreter();
        PyRuntime { interp, scope: None }
    }

    /// Run `code` against `doc`. Output from print() is captured.
    pub fn run(&mut self, doc: &mut Doc, code: &str) -> RunResult {
        CURRENT.with(|c| *c.borrow_mut() = Some(doc as *mut Doc));
        let scope_slot = &mut self.scope;
        let res = self.interp.enter(|vm| {
            let scope = match scope_slot {
                Some(s) => s.clone(),
                None => {
                    let s = vm.new_scope_with_builtins();
                    let f = vm.new_function("_rb_native", native);
                    let _ = vm.builtins.set_attr("_rb_native", f, vm);
                    let _ = s.globals.set_item("_RB_SRC", vm.ctx.new_str(RB_MODULE).into(), vm);
                    let _ = s.globals.set_item("_BPY_SRC", vm.ctx.new_str(BPY_MODULE).into(), vm);
                    if let Err(e) = run_src(vm, BOOT, s.clone()) {
                        return RunResult { ok: false, output: String::new(), error: Some(format!("boot failed: {e}")) };
                    }
                    *scope_slot = Some(s.clone());
                    s
                }
            };
            let _ = run_src(vm, "import sys as _s, io as _io\n_rb_out = _io.StringIO()\n_s.stdout = _rb_out\n_s.stderr = _rb_out\n", scope.clone());
            let r = run_src(vm, code, scope.clone());
            let captured = run_src(vm, "_s.stdout = _s.__stdout__\n_s.stderr = _s.__stderr__\n", scope.clone())
                .ok()
                .and_then(|_| scope.globals.get_item("_rb_out", vm).ok())
                .and_then(|o| vm.call_method(&o, "getvalue", ()).ok())
                .and_then(|v| v.str(vm).ok().map(|s| s.as_str().to_string()))
                .unwrap_or_default();
            match r {
                Ok(()) => RunResult { ok: true, output: captured, error: None },
                Err(e) => RunResult { ok: false, output: captured, error: Some(e) },
            }
        });
        CURRENT.with(|c| *c.borrow_mut() = None);
        res
    }

    /// Evaluate an expression (console); falls back to exec. Returns repr.
    pub fn console(&mut self, doc: &mut Doc, line: &str) -> RunResult {
        let wrapped = format!("try:\n    _rb_v = eval(compile({:?}, '<console>', 'eval'))\n    if _rb_v is not None: print(repr(_rb_v))\nexcept SyntaxError:\n    exec(compile({:?}, '<console>', 'exec'))\n", line, line);
        self.run(doc, &wrapped)
    }
}

fn run_src(vm: &VirtualMachine, src: &str, scope: vm::scope::Scope) -> Result<(), String> {
    let code = vm
        .compile(src, vm::compiler::Mode::Exec, "<rb-script>".to_owned())
        .map_err(|e| format!("SyntaxError: {e}"))?;
    vm.run_code_obj(code, scope).map(|_| ()).map_err(|exc| {
        let mut s = String::new();
        let _ = vm.write_exception(&mut s, &exc);
        s
    })
}

/// Execute a command, handling `run_python` here (everything else goes to rb_core::commands).
pub fn execute(py: &mut PyRuntime, doc: &mut Doc, cmd: &str, args: &Value) -> Result<Value, String> {
    if cmd == "run_python" {
        let code = args.get("code").and_then(|c| c.as_str()).ok_or("code required")?;
        let r = py.run(doc, code);
        return if r.ok { Ok(json!({"output": r.output})) } else { Err(format!("{}\n{}", r.output, r.error.unwrap_or_default())) };
    }
    commands::execute(doc, cmd, args)
}

/// MCP/AI tool list including run_python.
pub fn tool_specs() -> Vec<commands::ToolSpec> {
    let mut v = commands::tool_specs();
    v.push(commands::ToolSpec {
        name: "run_python",
        description: "Run Python (RustPython) with the bpy-like `rb` module, e.g. `import rb; rb.add('cube').key(1)`. print() output is returned.",
        schema: json!({"type": "object", "properties": {"code": {"type": "string"}}, "required": ["code"]}),
    });
    v
}
