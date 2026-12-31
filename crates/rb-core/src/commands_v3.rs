//! 0.3.0 commands (MCP tools / Python / AI chat): physics, geometry nodes, grease pencil,
//! world + render settings, graph editor (F-curves) and drivers.
use crate::anim::{Channel, Extrapolation, HandleType, Interp};
use crate::commands::{b, f, find, i, s, v3, Doc};
use crate::geonodes::{self, GeoNodeKind, GeoTree};
use crate::modifiers::{Modifier, ModifierEntry};
use crate::physics::{self, Collider, RbShape, RbType, RigidBody, SoftSim};
use crate::scene::*;
use glam::Vec3;
use serde_json::{json, Value};

fn pin_list(doc: &Doc, id: u64, p: &Value) -> Result<Option<Vec<u32>>, String> {
    let Some(pv) = p.get("pin") else { return Ok(None) };
    let m = doc.scene.object(id).and_then(|o| o.mesh()).ok_or("needs a mesh object")?;
    Ok(Some(match pv {
        Value::String(st) => match st.as_str() {
            "selected" => m.selected_verts(),
            "none" | "" => vec![],
            "top" => {
                let top = m.verts.iter().map(|v| v.z).fold(f32::MIN, f32::max);
                let eps = ((m.bounds().1 - m.bounds().0).length() * 1e-3).max(1e-5);
                (0..m.verts.len() as u32).filter(|&k| (m.verts[k as usize].z - top).abs() <= eps).collect()
            }
            other => return Err(format!("pin must be \"selected\", \"top\", \"none\" or a list of indices, got \"{other}\"")),
        },
        Value::Array(a) => a.iter().filter_map(|x| x.as_u64()).map(|x| x as u32).filter(|&x| (x as usize) < m.verts.len()).collect(),
        _ => return Err("bad pin".into()),
    }))
}

fn rb_summary(r: &RigidBody) -> Value {
    json!({"type": format!("{:?}", r.kind).to_lowercase(), "shape": format!("{:?}", r.shape).to_lowercase(), "mass": r.mass, "friction": r.friction, "restitution": r.restitution, "kinematic": r.kinematic})
}

pub fn physics_cmd(doc: &mut Doc, cmd: &str, a: &Value) -> Result<Value, String> {
    let action = s(a, "action").unwrap_or(if cmd == "physics" { "info" } else { "add" });
    if cmd == "physics" {
        return match action {
            "simulate" | "bake" => {
                let st = i(a, "frame_start").map(|x| x as i32);
                let en = i(a, "frame_end").map(|x| x as i32);
                let r = physics::simulate_scene(&mut doc.scene, st, en)?;
                Ok(json!({"rigid_bodies": r.rigid_bodies, "soft_bodies": r.soft_bodies, "frames": r.frames}))
            }
            "bake_keyframes" | "bake_to_keyframes" => {
                if !doc.scene.objects.iter().any(|o| o.xf_cache.is_some()) {
                    physics::simulate_scene(&mut doc.scene, None, None)?;
                }
                let k = physics::bake_rigid_to_keyframes(&mut doc.scene, i(a, "step").unwrap_or(1).max(1) as usize)?;
                Ok(json!({"keys": k}))
            }
            "free" => Ok(json!({"freed": physics::free_caches(&mut doc.scene)})),
            "apply_soft" => {
                let id = find(doc, s(a, "name").ok_or("name required")?)?;
                let fr = f(a, "frame").unwrap_or(doc.scene.frame);
                physics::apply_soft_frame(&mut doc.scene, id, fr)?;
                Ok(json!({"applied": true}))
            }
            "settings" => {
                let w = &mut doc.scene.physics;
                if let Some(g) = v3(a, "gravity") {
                    w.gravity = g;
                }
                if let Some(n) = i(a, "substeps") {
                    w.substeps = n.clamp(1, 100) as u32;
                }
                if let Some(n) = i(a, "iterations") {
                    w.iterations = n.clamp(1, 100) as u32;
                }
                Ok(json!({"gravity": w.gravity.to_array(), "substeps": w.substeps, "iterations": w.iterations}))
            }
            "info" => {
                let sc = &doc.scene;
                Ok(json!({
                    "gravity": sc.physics.gravity.to_array(), "substeps": sc.physics.substeps, "iterations": sc.physics.iterations,
                    "rigid_bodies": sc.objects.iter().filter_map(|o| o.rigid_body.as_ref().map(|r| { let mut v = rb_summary(r); v["name"] = json!(o.name); v["cached"] = json!(o.xf_cache.is_some()); v })).collect::<Vec<_>>(),
                    "cloth_soft": sc.objects.iter().filter_map(|o| o.softbody.as_ref().map(|c| json!({"name": o.name, "kind": format!("{:?}", c.kind), "pinned": c.pinned.len(), "cached": o.sim_cache.is_some()}))).collect::<Vec<_>>(),
                    "colliders": sc.objects.iter().filter(|o| o.collision.is_some()).map(|o| o.name.clone()).collect::<Vec<_>>(),
                }))
            }
            _ => Err(format!("unknown physics action '{action}'")),
        };
    }
    let id = find(doc, s(a, "name").unwrap_or(""))?;
    let is_geo = matches!(doc.scene.object(id).map(|o| &o.data), Some(ObjectData::Mesh(_)) | Some(ObjectData::Curve(_)) | Some(ObjectData::Text(_)));
    if !is_geo && action != "remove" {
        return Err("physics needs a mesh (or curve/text) object".into());
    }
    match cmd {
        "rigid_body" => {
            if action == "remove" {
                let o = doc.scene.object_mut(id).unwrap();
                o.rigid_body = None;
                o.xf_cache = None;
                return Ok(json!({"removed": true}));
            }
            let o = doc.scene.object_mut(id).unwrap();
            let mut r = if action == "add" { o.rigid_body.clone().unwrap_or_default() } else { o.rigid_body.clone().ok_or("object has no rigid body (use action add)")? };
            if let Some(t) = s(a, "type") {
                r.kind = if t.eq_ignore_ascii_case("passive") { RbType::Passive } else { RbType::Active };
            }
            if let Some(sh) = s(a, "shape") {
                r.shape = RbShape::parse(sh).ok_or_else(|| format!("unknown shape '{sh}'"))?;
            }
            if let Some(x) = f(a, "mass") {
                r.mass = x.max(1e-3);
            }
            if let Some(x) = f(a, "friction") {
                r.friction = x.max(0.0);
            }
            if let Some(x) = f(a, "restitution") {
                r.restitution = x.clamp(0.0, 1.0);
            }
            if let Some(x) = f(a, "linear_damping") {
                r.linear_damping = x.clamp(0.0, 1.0);
            }
            if let Some(x) = f(a, "angular_damping") {
                r.angular_damping = x.clamp(0.0, 1.0);
            }
            if let Some(x) = b(a, "kinematic") {
                r.kinematic = x;
                if x {
                    r.kind = RbType::Passive;
                }
            }
            if let Some(v) = v3(a, "velocity") {
                r.initial_velocity = v;
            }
            let out = rb_summary(&r);
            o.rigid_body = Some(r);
            o.xf_cache = None;
            Ok(out)
        }
        "cloth" | "soft_body" => {
            if action == "remove" {
                let o = doc.scene.object_mut(id).unwrap();
                o.softbody = None;
                o.sim_cache = None;
                return Ok(json!({"removed": true}));
            }
            if doc.scene.object(id).and_then(|o| o.mesh()).is_none() {
                return Err("cloth / soft body needs a mesh object".into());
            }
            let pins = pin_list(doc, id, a)?;
            let o = doc.scene.object_mut(id).unwrap();
            let want = if cmd == "cloth" { physics::SoftKind::Cloth } else { physics::SoftKind::SoftBody };
            let mut c = match (&o.softbody, action) {
                (Some(c), _) if c.kind == want => c.clone(),
                (_, "set") => return Err(format!("object has no {cmd} (use action add)")),
                _ => if cmd == "cloth" { SoftSim::cloth() } else { SoftSim::soft_body() },
            };
            for (k, slot) in [("mass", &mut c.mass), ("stiffness", &mut c.stiffness), ("shear", &mut c.shear), ("bending", &mut c.bending), ("damping", &mut c.damping), ("goal", &mut c.goal), ("pressure", &mut c.pressure), ("collision_distance", &mut c.collision_distance), ("friction", &mut c.friction)] {
                if let Some(x) = f(a, k) {
                    *slot = if k == "mass" || k == "collision_distance" { x.max(0.0) } else { x.clamp(0.0, 1.0) };
                }
            }
            if let Some(x) = i(a, "iterations") {
                c.iterations = x.clamp(1, 50) as u32;
            }
            if let Some(p) = pins {
                c.pinned = p;
            }
            let out = json!({"kind": format!("{:?}", c.kind), "pinned": c.pinned.len(), "stiffness": c.stiffness, "goal": c.goal});
            o.softbody = Some(c);
            o.sim_cache = None;
            Ok(out)
        }
        "collision" => {
            let o = doc.scene.object_mut(id).unwrap();
            if action == "remove" {
                o.collision = None;
                return Ok(json!({"removed": true}));
            }
            let mut c = o.collision.clone().unwrap_or_default();
            if let Some(sh) = s(a, "shape") {
                c.shape = RbShape::parse(sh).ok_or_else(|| format!("unknown shape '{sh}'"))?;
            }
            if let Some(x) = f(a, "thickness") {
                c.thickness = x.max(0.0);
            }
            if let Some(x) = f(a, "friction") {
                c.friction = x.clamp(0.0, 1.0);
            }
            let out = json!({"shape": format!("{:?}", c.shape).to_lowercase(), "thickness": c.thickness, "friction": c.friction});
            o.collision = Some::<Collider>(c);
            Ok(out)
        }
        _ => unreachable!(),
    }
}

// ---------------------------------------------------------------- geometry nodes

fn gn_index(doc: &Doc, id: u64, a: &Value) -> Result<usize, String> {
    let o = doc.scene.object(id).unwrap();
    if let Some(k) = i(a, "modifier") {
        let k = k as usize;
        return match o.modifiers.get(k) {
            Some(ModifierEntry { kind: Modifier::GeometryNodes { .. }, .. }) => Ok(k),
            _ => Err(format!("modifier {k} is not a Geometry Nodes modifier")),
        };
    }
    o.modifiers.iter().rposition(|m| matches!(m.kind, Modifier::GeometryNodes { .. })).ok_or_else(|| "object has no Geometry Nodes modifier (use action add)".into())
}

fn tree_mut(doc: &mut Doc, id: u64, k: usize) -> &mut GeoTree {
    match &mut doc.scene.object_mut(id).unwrap().modifiers[k].kind {
        Modifier::GeometryNodes { tree } => tree,
        _ => unreachable!(),
    }
}

/// Input mesh the modifier sees (stack evaluated up to it).
fn gn_result(doc: &Doc, id: u64, k: usize) -> Result<Value, String> {
    let o = doc.scene.object(id).unwrap();
    let base = crate::eval::base_mesh_at(&o.data, doc.scene.frame).ok_or("object has no geometry")?;
    let before: Vec<ModifierEntry> = o.modifiers[..k].to_vec();
    let input = crate::modifiers::apply_stack(&base, &before, &Default::default());
    let tree = match &o.modifiers[k].kind {
        Modifier::GeometryNodes { tree } => tree,
        _ => unreachable!(),
    };
    geonodes::inspect(tree, &input)
}

/// Build a geometry node tree from a JSON graph {nodes:[{id,type,operation?,inputs?}], links:[...]}.
pub(crate) fn build_tree(g: &Value) -> Result<GeoTree, String> {
    let mut t = GeoTree::default();
    let mut map = std::collections::HashMap::new();
    for (ix, n) in g.get("nodes").and_then(|x| x.as_array()).ok_or("graph.nodes required")?.iter().enumerate() {
        let kind = parse_kind(n)?;
        let nid = t.add(kind, [ix as f32 * 180.0, 0.0]);
        map.insert(n.get("id").and_then(|x| x.as_u64()).unwrap_or(ix as u64), nid);
        apply_inputs(&mut t, nid, n.get("inputs"))?;
    }
    for l in g.get("links").and_then(|x| x.as_array()).map(|x| x.as_slice()).unwrap_or(&[]) {
        let fr = *map.get(&l.get("from").and_then(|x| x.as_u64()).ok_or("link.from required")?).ok_or("link.from: unknown node")?;
        let to = *map.get(&l.get("to").and_then(|x| x.as_u64()).ok_or("link.to required")?).ok_or("link.to: unknown node")?;
        let ts = s(l, "to_socket").map(|x| x.to_string()).unwrap_or_else(|| default_in(&t, to));
        t.link(fr, s(l, "from_socket").unwrap_or(""), to, &ts)?;
    }
    if t.output().is_none() {
        return Err("graph needs a GroupOutput node".into());
    }
    if let Some(gs) = g.get("groups").and_then(|x| x.as_object()) {
        for (name, gg) in gs {
            t.groups.insert(name.clone(), build_tree(gg)?);
        }
    }
    Ok(t)
}

fn parse_kind(a: &Value) -> Result<GeoNodeKind, String> {
    let t = s(a, "type").ok_or("type required")?;
    let op = s(a, "operation").or_else(|| s(a, "data_type"));
    GeoNodeKind::parse(t, op).ok_or_else(|| format!("unknown node type '{t}' (known: {})", GeoNodeKind::ALL_NAMES.join(", ")))
}

fn apply_inputs(tree: &mut GeoTree, node: u32, inputs: Option<&Value>) -> Result<(), String> {
    if let Some(Value::Object(m)) = inputs {
        for (k, v) in m {
            tree.set_value(node, k, v)?;
        }
    }
    Ok(())
}

fn default_in(tree: &GeoTree, node: u32) -> String {
    tree.node(node).and_then(|n| n.kind.inputs().first().map(|s| s.name.to_string())).unwrap_or_default()
}

pub fn geonodes_cmd(doc: &mut Doc, a: &Value) -> Result<Value, String> {
    let id = find(doc, s(a, "name").unwrap_or(""))?;
    if crate::eval::base_mesh(&doc.scene.object(id).unwrap().data).is_none() {
        return Err("geometry nodes need a mesh, curve or text object".into());
    }
    let action = s(a, "action").unwrap_or("get");
    let mut created_node: Option<u32> = None;
    let k = match action {
        "add" => {
            let tree = match s(a, "preset") {
                Some(p) => geonodes::preset(p).ok_or_else(|| format!("unknown preset '{p}' (scatter, wave, array_line, passthrough)"))?,
                None => GeoTree::new_default(),
            };
            let o = doc.scene.object_mut(id).unwrap();
            o.modifiers.push(ModifierEntry::new(Modifier::GeometryNodes { tree }));
            o.modifiers.len() - 1
        }
        "get" => gn_index(doc, id, a)?,
        "preset" => {
            let k = gn_index(doc, id, a)?;
            let p = s(a, "preset").ok_or("preset required")?;
            *tree_mut(doc, id, k) = geonodes::preset(p).ok_or_else(|| format!("unknown preset '{p}'"))?;
            k
        }
        "add_node" => {
            let k = gn_index(doc, id, a)?;
            let kind = parse_kind(a)?;
            let pos = a.get("pos").and_then(|p| p.as_array()).map(|p| [p.first().and_then(|x| x.as_f64()).unwrap_or(0.0) as f32, p.get(1).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32]);
            let t = tree_mut(doc, id, k);
            let pos = pos.unwrap_or([200.0 + 40.0 * t.nodes.len() as f32, 60.0 * t.nodes.len() as f32]);
            let n = t.add(kind, pos);
            if let Err(e) = apply_inputs(t, n, a.get("inputs")) {
                t.remove(n);
                return Err(e);
            }
            created_node = Some(n);
            k
        }
        "remove_node" => {
            let k = gn_index(doc, id, a)?;
            let n = i(a, "node").ok_or("node required")? as u32;
            let t = tree_mut(doc, id, k);
            t.node(n).ok_or_else(|| format!("no node {n}"))?;
            t.remove(n);
            k
        }
        "link" => {
            let k = gn_index(doc, id, a)?;
            let from = i(a, "from").ok_or("from required")? as u32;
            let to = i(a, "to").ok_or("to required")? as u32;
            let t = tree_mut(doc, id, k);
            let ts = s(a, "to_socket").map(|x| x.to_string()).unwrap_or_else(|| default_in(t, to));
            t.link(from, s(a, "from_socket").unwrap_or(""), to, &ts)?;
            k
        }
        "unlink" => {
            let k = gn_index(doc, id, a)?;
            let to = i(a, "to").ok_or("to required")? as u32;
            let t = tree_mut(doc, id, k);
            let ts = s(a, "to_socket").map(|x| x.to_string()).unwrap_or_else(|| default_in(t, to));
            t.unlink(to, &ts);
            k
        }
        "set_input" | "set" => {
            let k = gn_index(doc, id, a)?;
            let n = i(a, "node").ok_or("node required")? as u32;
            let t = tree_mut(doc, id, k);
            if let Some(sock) = s(a, "socket") {
                t.set_value(n, sock, a.get("value").ok_or("value required")?)?;
            }
            apply_inputs(t, n, a.get("inputs"))?;
            k
        }
        "set_graph" => {
            let g = a.get("graph").ok_or("graph required")?;
            let mut t = GeoTree::default();
            let mut map = std::collections::HashMap::new();
            for (ix, n) in g.get("nodes").and_then(|x| x.as_array()).ok_or("graph.nodes required")?.iter().enumerate() {
                let kind = parse_kind(n)?;
                let pos = [ix as f32 * 180.0, 0.0];
                let nid = t.add(kind, pos);
                map.insert(n.get("id").and_then(|x| x.as_u64()).unwrap_or(ix as u64), nid);
                apply_inputs(&mut t, nid, n.get("inputs"))?;
            }
            for l in g.get("links").and_then(|x| x.as_array()).map(|x| x.as_slice()).unwrap_or(&[]) {
                let fr = *map.get(&l.get("from").and_then(|x| x.as_u64()).ok_or("link.from required")?).ok_or("link.from: unknown node")?;
                let to = *map.get(&l.get("to").and_then(|x| x.as_u64()).ok_or("link.to required")?).ok_or("link.to: unknown node")?;
                let ts = s(l, "to_socket").map(|x| x.to_string()).unwrap_or_else(|| default_in(&t, to));
                t.link(fr, s(l, "from_socket").unwrap_or(""), to, &ts)?;
            }
            if t.output().is_none() {
                return Err("graph needs a GroupOutput node".into());
            }
            let k = match gn_index(doc, id, a) {
                Ok(k) => k,
                Err(_) => {
                    let o = doc.scene.object_mut(id).unwrap();
                    o.modifiers.push(ModifierEntry::new(Modifier::GeometryNodes { tree: GeoTree::default() }));
                    o.modifiers.len() - 1
                }
            };
            *tree_mut(doc, id, k) = t;
            k
        }
        other => {
            let k = gn_index(doc, id, a)?;
            let t = tree_mut(doc, id, k);
            crate::commands_v5::geonodes_extra(t, other, a, &build_tree)?;
            k
        }
    };
    let result = gn_result(doc, id, k)?;
    let tree = match &doc.scene.object(id).unwrap().modifiers[k].kind {
        Modifier::GeometryNodes { tree } => tree.to_json(),
        _ => unreachable!(),
    };
    let mut out = json!({"modifier": k, "result": result, "graph": tree});
    if let Some(n) = created_node {
        out["node"] = json!(n);
    }
    Ok(out)
}

// ---------------------------------------------------------------- grease pencil

fn color4(a: &Value, k: &str) -> Option<[f32; 4]> {
    let v = a.get(k)?.as_array()?;
    let g = |i: usize, d: f32| v.get(i).and_then(|x| x.as_f64()).map(|x| x as f32).unwrap_or(d);
    Some([g(0, 0.0), g(1, 0.0), g(2, 0.0), g(3, 1.0)])
}

pub fn gpencil_cmd(doc: &mut Doc, a: &Value) -> Result<Value, String> {
    use crate::gpencil::*;
    let action = s(a, "action").unwrap_or("list");
    if action == "add" {
        let nid = doc.scene.add_object(s(a, "name").unwrap_or("Stroke"), ObjectData::GreasePencil(GPencil::default()));
        let o = doc.scene.object_mut(nid).unwrap();
        if let Some(l) = v3(a, "location") {
            o.xf.loc = l;
        }
        let name = o.name.clone();
        doc.scene.active = Some(nid);
        doc.scene.selected = vec![nid];
        return Ok(json!({"created": name}));
    }
    let id = find(doc, s(a, "name").unwrap_or(""))?;
    let frame_now = doc.scene.frame.round() as i32;
    let frame_f = doc.scene.frame;
    let o = doc.scene.object_mut(id).unwrap();
    let oname = o.name.clone();
    let ObjectData::GreasePencil(g) = &mut o.data else { return Err(format!("'{oname}' is not a grease pencil object")) };
    let layer_ix = |g: &GPencil, a: &Value| -> Result<usize, String> {
        match s(a, "layer") {
            Some(n) => g.layer_index(n).ok_or_else(|| format!("no layer '{n}'")),
            None => Ok(g.active_layer.min(g.layers.len().saturating_sub(1))),
        }
    };
    match action {
        "layer_add" => {
            let k = g.add_layer(s(a, "layer").unwrap_or("Layer"));
            Ok(json!({"layer": g.layers[k].name, "index": k}))
        }
        "layer_set" => {
            let k = layer_ix(g, a)?;
            let l = &mut g.layers[k];
            if let Some(v) = b(a, "visible") {
                l.visible = v;
            }
            if let Some(v) = b(a, "locked") {
                l.locked = v;
            }
            if let Some(v) = f(a, "opacity") {
                l.opacity = v.clamp(0.0, 1.0);
            }
            if b(a, "active").unwrap_or(false) {
                g.active_layer = k;
            }
            Ok(json!({"layer": g.layers[k].name}))
        }
        "stroke" | "draw" => {
            let k = layer_ix(g, a)?;
            let pts: Vec<GpPoint> = a
                .get("points")
                .and_then(|x| x.as_array())
                .ok_or("points required")?
                .iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    let c = |i: usize| p.get(i).and_then(|x| x.as_f64()).map(|x| x as f32);
                    Some(GpPoint { co: Vec3::new(c(0)?, c(1)?, c(2).unwrap_or(0.0)), pressure: c(3).unwrap_or(1.0) })
                })
                .collect();
            if pts.is_empty() {
                return Err("points must be [[x,y,z], ...]".into());
            }
            let stroke = GpStroke { points: pts, color: color4(a, "color").unwrap_or([0.0, 0.0, 0.0, 1.0]), thickness: f(a, "thickness").unwrap_or(0.03).max(1e-4), cyclic: b(a, "cyclic").unwrap_or(false), fill: color4(a, "fill") };
            let fr = i(a, "frame").map(|x| x as i32).unwrap_or(frame_now);
            let n = g.add_stroke(k, fr, stroke)?;
            Ok(json!({"layer": g.layers[k].name, "frame": fr, "strokes_in_frame": n}))
        }
        "clear" => {
            let mut n = 0;
            let fr = i(a, "frame").map(|x| x as i32);
            let only = s(a, "layer").map(|x| x.to_string());
            for l in g.layers.iter_mut().filter(|l| only.as_deref().map(|x| x == l.name).unwrap_or(true)) {
                for f in l.frames.iter_mut().filter(|f| fr.map(|x| x == f.frame).unwrap_or(true)) {
                    n += f.strokes.len();
                    f.strokes.clear();
                }
            }
            Ok(json!({"cleared": n}))
        }
        "list" => Ok(json!({
            "layers": g.layers.iter().map(|l| json!({"name": l.name, "visible": l.visible, "locked": l.locked, "opacity": l.opacity, "frames": l.frames.iter().map(|f| json!({"frame": f.frame, "strokes": f.strokes.len()})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "active_layer": g.active_layer, "strokes": g.stroke_count(),
        })),
        "to_mesh" | "convert" => {
            let m = g.to_mesh(frame_f);
            let xf = doc.scene.object(id).unwrap().xf;
            let nid = doc.scene.add_object(&format!("{oname}_mesh"), ObjectData::Mesh(m));
            let o = doc.scene.object_mut(nid).unwrap();
            o.xf = xf;
            Ok(json!({"created": o.name}))
        }
        _ => Err(format!("unknown grease_pencil action '{action}'")),
    }
}

// ---------------------------------------------------------------- world + render settings

pub fn render_cmd(doc: &mut Doc, cmd: &str, a: &Value) -> Result<Value, String> {
    if cmd == "world" {
        if let Some(c) = v3(a, "color") {
            doc.scene.world_color = c.to_array();
        }
        if let Some(p) = s(a, "hdri") {
            let ix = match doc.scene.images.iter().position(|im| im.name == p) {
                Some(ix) => ix,
                None => {
                    let path = doc.resolve(p);
                    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    let stem = path.file_stem().and_then(|x| x.to_str()).unwrap_or("hdri");
                    doc.scene.images.push(ImageTex::from_bytes(stem, &bytes).map_err(|e| format!("can't read image: {e} (equirect panoramas: .hdr, .exr, PNG or JPG)"))?);
                    doc.scene.images.len() - 1
                }
            };
            doc.scene.world.hdri = Some(ix);
        }
        if b(a, "clear_hdri").unwrap_or(false) {
            doc.scene.world.hdri = None;
        }
        let w = &mut doc.scene.world;
        if let Some(x) = f(a, "strength") {
            w.strength = x.max(0.0);
        }
        if let Some(x) = f(a, "rotation_deg") {
            w.rotation_deg = x;
        }
        if let Some(x) = b(a, "show_background") {
            w.show_background = x;
        }
        let w = &doc.scene.world;
        return Ok(json!({"color": doc.scene.world_color, "hdri": w.hdri.and_then(|i| doc.scene.images.get(i)).map(|im| im.name.clone()), "strength": w.strength, "rotation_deg": w.rotation_deg, "show_background": w.show_background}));
    }
    let r = &mut doc.scene.render;
    match s(a, "engine") {
        Some("path") | Some("pathtrace") | Some("path_trace") | Some("cycles") => r.engine = crate::render::Engine::PathTrace,
        Some("raster") | Some("eevee") => r.engine = crate::render::Engine::Raster,
        Some(o) => return Err(format!("unknown engine '{o}' (raster or path)")),
        None => {}
    }
    if let Some(n) = i(a, "samples") {
        r.samples = n.clamp(1, 4096) as u32;
    }
    if let Some(n) = i(a, "bounces") {
        r.bounces = n.clamp(0, 32) as u32;
    }
    if let Some(x) = b(a, "shadows") {
        r.shadows = x;
    }
    if let Some(x) = b(a, "ao") {
        r.ao = x;
    }
    if let Some(x) = f(a, "ao_distance") {
        r.ao_distance = x.max(0.01);
    }
    if let Some(n) = i(a, "ao_samples") {
        r.ao_samples = n.clamp(1, 64) as u32;
    }
    if let Some(n) = i(a, "aa") {
        r.aa = n.clamp(1, 3) as u32;
    }
    serde_json::to_value(&*r).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- graph editor + drivers

pub fn parse_channel(doc: &Doc, id: u64, c: &str) -> Result<Channel, String> {
    let cl = c.to_ascii_lowercase();
    Ok(match cl.as_str() {
        "location" | "loc" => Channel::Location,
        "rotation" | "rot" | "rotation_euler" => Channel::Rotation,
        "scale" => Channel::Scale,
        _ => {
            let key = c.split_once(':').map(|x| x.1).or_else(|| cl.strip_prefix("shape_key").map(|_| "")).ok_or_else(|| format!("unknown channel '{c}' (location, rotation, scale, shape_key:<name>)"))?;
            let m = doc.scene.object(id).and_then(|o| o.mesh()).ok_or("shape keys need a mesh")?;
            let k = key.parse::<usize>().ok().filter(|&k| k < m.shape_keys.len()).or_else(|| m.shape_keys.iter().position(|s| s.name == key)).ok_or_else(|| format!("no shape key '{key}'"))?;
            Channel::ShapeKey(k as u16)
        }
    })
}

fn chan_name(c: &Channel) -> String {
    match c {
        Channel::Location => "location".into(),
        Channel::Rotation => "rotation".into(),
        Channel::Scale => "scale".into(),
        Channel::ShapeKey(k) => format!("shape_key:{k}"),
    }
}

fn handle_type(st: &str) -> Result<HandleType, String> {
    Ok(match st.to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
        "auto_clamped" | "autoclamped" => HandleType::AutoClamped,
        "auto" => HandleType::Auto,
        "vector" => HandleType::Vector,
        "aligned" | "align" => HandleType::Aligned,
        "free" => HandleType::Free,
        o => return Err(format!("unknown handle type '{o}'")),
    })
}

fn interp(st: &str) -> Result<Interp, String> {
    Ok(match st.to_ascii_lowercase().as_str() {
        "constant" => Interp::Constant,
        "linear" => Interp::Linear,
        "bezier" => Interp::Bezier,
        o => return Err(format!("unknown interpolation '{o}'")),
    })
}

pub fn anim_cmd(doc: &mut Doc, cmd: &str, a: &Value) -> Result<Value, String> {
    let id = find(doc, s(a, "name").unwrap_or(""))?;
    let action = s(a, "action").unwrap_or("list");
    if cmd == "driver" {
        match action {
            "add" => {
                let ch = parse_channel(doc, id, s(a, "channel").unwrap_or("location"))?;
                let mut vars = vec![];
                for v in a.get("variables").and_then(|x| x.as_array()).map(|x| x.as_slice()).unwrap_or(&[]) {
                    let name = s(v, "name").ok_or("variable name required")?.to_string();
                    if !name.chars().all(|c| c.is_alphanumeric() || c == '_') || name.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(true) {
                        return Err(format!("bad variable name '{name}'"));
                    }
                    let obj = find(doc, s(v, "object").ok_or("variable object required")?)?;
                    let kind = if s(v, "type") == Some("distance") {
                        crate::drivers::DriverVarKind::Distance { a: obj, b: find(doc, s(v, "object2").ok_or("distance variable needs object2")?)? }
                    } else {
                        crate::drivers::DriverVarKind::Transform { object: obj, channel: parse_channel(doc, obj, s(v, "channel").unwrap_or("location"))?, index: i(v, "index").unwrap_or(0).clamp(0, 2) as u8, world_space: b(v, "world_space").unwrap_or(false) }
                    };
                    vars.push(crate::drivers::DriverVar { name, kind });
                }
                let expr = s(a, "expression").ok_or("expression required")?.to_string();
                let index = i(a, "index").unwrap_or(0).clamp(0, 2) as u8;
                // validate now so mistakes show up immediately
                let mut test: Vec<(String, f64)> = vec![("frame".into(), doc.scene.frame as f64)];
                test.extend(vars.iter().map(|v| (v.name.clone(), 0.5)));
                crate::drivers::eval_expression(&expr, &test).map_err(|e| format!("expression error: {e}"))?;
                let o = doc.scene.object_mut(id).unwrap();
                o.drivers.retain(|d| !(d.channel == ch && d.index == index));
                o.drivers.push(crate::drivers::Driver { channel: ch, index, expression: expr, variables: vars, enabled: true, error: None });
                Ok(json!({"drivers": o.drivers.len()}))
            }
            "list" => {
                let names = |oid: u64| doc.scene.object(oid).map(|o| o.name.clone()).unwrap_or_default();
                let o = doc.scene.object(id).unwrap();
                Ok(json!(o.drivers.iter().map(|d| json!({
                    "channel": chan_name(&d.channel), "index": d.index, "expression": d.expression, "enabled": d.enabled,
                    "variables": d.variables.iter().map(|v| match &v.kind {
                        crate::drivers::DriverVarKind::Transform { object, channel, index, world_space } => json!({"name": v.name, "object": names(*object), "channel": chan_name(channel), "index": index, "world_space": world_space}),
                        crate::drivers::DriverVarKind::Distance { a, b } => json!({"name": v.name, "type": "distance", "object": names(*a), "object2": names(*b)}),
                    }).collect::<Vec<_>>(),
                })).collect::<Vec<_>>()))
            }
            "set" => {
                let k = i(a, "index").ok_or("index required")? as usize;
                let o = doc.scene.object_mut(id).unwrap();
                let d = o.drivers.get_mut(k).ok_or("no such driver")?;
                if let Some(e) = s(a, "expression") {
                    d.expression = e.into();
                }
                if let Some(e) = b(a, "enabled") {
                    d.enabled = e;
                }
                Ok(json!({"ok": true}))
            }
            "remove" => {
                let k = i(a, "index").ok_or("index required")? as usize;
                let o = doc.scene.object_mut(id).unwrap();
                if k >= o.drivers.len() {
                    return Err("no such driver".into());
                }
                o.drivers.remove(k);
                Ok(json!({"drivers": o.drivers.len()}))
            }
            _ => Err(format!("unknown driver action '{action}'")),
        }
    } else {
        let ai = doc.scene.object(id).unwrap().anim.action.ok_or("object has no animation (add keyframes first)")?;
        let act = doc.scene.actions.get_mut(ai).ok_or("missing action")?;
        let ci = i(a, "curve").map(|x| x as usize);
        let curve = |act: &mut crate::anim::Action, ci: Option<usize>| -> Result<usize, String> {
            let c = ci.ok_or("curve required")?;
            if c >= act.curves.len() {
                return Err(format!("no curve {c} (have {})", act.curves.len()));
            }
            Ok(c)
        };
        match action {
            "list" => Ok(json!(act.curves.iter().enumerate().map(|(k, c)| json!({
                "curve": k, "channel": chan_name(&c.channel), "index": c.index, "bone": c.bone, "extrapolation": format!("{:?}", c.extrapolation).to_lowercase(),
                "keys": c.keys.iter().enumerate().map(|(j, key)| { let (l, r) = c.handles(j); json!({"frame": key.frame, "value": key.value, "interpolation": format!("{:?}", key.interp).to_lowercase(), "handle_type": format!("{:?}", key.handle_type), "left": l, "right": r}) }).collect::<Vec<_>>(),
            })).collect::<Vec<_>>())),
            "insert" => {
                let c = curve(act, ci)?;
                act.curves[c].insert(f(a, "frame").ok_or("frame required")?, f(a, "value").ok_or("value required")?, s(a, "interpolation").map(interp).transpose()?.unwrap_or(Interp::Bezier));
                Ok(json!({"keys": act.curves[c].keys.len()}))
            }
            "set_key" => {
                let c = curve(act, ci)?;
                let fc = &mut act.curves[c];
                let mut k = i(a, "key").ok_or("key required")? as usize;
                if k >= fc.keys.len() {
                    return Err("no such key".into());
                }
                let (fr, val) = (f(a, "frame").unwrap_or(fc.keys[k].frame), f(a, "value").unwrap_or(fc.keys[k].value));
                k = fc.move_key(k, fr, val);
                if let Some(t) = s(a, "interpolation") {
                    fc.keys[k].interp = interp(t)?;
                }
                if let Some(h) = s(a, "handle_type") {
                    let ht = handle_type(h)?;
                    if matches!(ht, HandleType::Aligned | HandleType::Free) {
                        let (l, r) = fc.handles(k);
                        fc.keys[k].left = Some(l);
                        fc.keys[k].right = Some(r);
                    }
                    fc.keys[k].handle_type = ht;
                }
                Ok(json!({"key": k}))
            }
            "set_handle" => {
                let c = curve(act, ci)?;
                let fc = &mut act.curves[c];
                let k = i(a, "key").ok_or("key required")? as usize;
                if k >= fc.keys.len() {
                    return Err("no such key".into());
                }
                let p = a.get("position").and_then(|x| x.as_array()).ok_or("position [frame, value] required")?;
                let pos = [p.first().and_then(|x| x.as_f64()).ok_or("bad position")? as f32, p.get(1).and_then(|x| x.as_f64()).ok_or("bad position")? as f32];
                let side = if s(a, "side").unwrap_or("right").starts_with('l') { 0 } else { 1 };
                fc.set_handle(k, side, pos);
                let (l, r) = fc.handles(k);
                Ok(json!({"left": l, "right": r, "handle_type": format!("{:?}", fc.keys[k].handle_type)}))
            }
            "delete_key" => {
                let c = curve(act, ci)?;
                let k = i(a, "key").ok_or("key required")? as usize;
                if k >= act.curves[c].keys.len() {
                    return Err("no such key".into());
                }
                act.curves[c].keys.remove(k);
                Ok(json!({"keys": act.curves[c].keys.len()}))
            }
            "extrapolation" => {
                let mode = match s(a, "mode").unwrap_or("constant").to_ascii_lowercase().as_str() {
                    "constant" => Extrapolation::Constant,
                    "linear" => Extrapolation::Linear,
                    "cyclic" | "cycles" | "repeat" => Extrapolation::Cyclic,
                    o => return Err(format!("unknown extrapolation '{o}'")),
                };
                let n = act.curves.len();
                let range: Vec<usize> = match ci {
                    Some(c) if c < n => vec![c],
                    Some(c) => return Err(format!("no curve {c}")),
                    None => (0..n).collect(),
                };
                for c in &range {
                    act.curves[*c].extrapolation = mode;
                }
                Ok(json!({"curves": range.len()}))
            }
            _ => Err(format!("unknown fcurve action '{action}'")),
        }
    }
}

// ---------------------------------------------------------------- UV editor

fn v2(a: &Value, k: &str) -> Option<glam::Vec2> {
    let v = a.get(k)?.as_array()?;
    Some(glam::Vec2::new(v.first()?.as_f64()? as f32, v.get(1)?.as_f64()? as f32))
}

pub fn uv_cmd(doc: &mut Doc, a: &Value) -> Result<Value, String> {
    use crate::uv_edit as ue;
    let id = find(doc, s(a, "name").unwrap_or(""))?;
    let m = doc.scene.object_mut(id).and_then(|o| o.mesh_mut()).ok_or("uv_edit needs a mesh")?;
    m.fix_arrays();
    ue::sanitize(m);
    let ext = b(a, "extend").unwrap_or(false);
    let r = match s(a, "action").unwrap_or("info") {
        "select_all" => {
            ue::select_all(m, true);
            json!(m.uv_sel.len())
        }
        "select_none" | "deselect_all" => {
            ue::select_all(m, false);
            json!(0)
        }
        "select_faces" => {
            let idx: Vec<usize> = a.get("indices").and_then(|x| x.as_array()).ok_or("indices required")?.iter().filter_map(|x| x.as_u64()).map(|x| x as usize).collect();
            ue::select_faces(m, &idx, ext);
            json!(m.uv_sel.len())
        }
        "select_box" => json!(ue::select_box(m, v2(a, "min").ok_or("min required")?, v2(a, "max").ok_or("max required")?, ext)),
        "select_at" => json!(ue::select_at(m, v2(a, "uv").ok_or("uv required")?, f(a, "radius").unwrap_or(0.02), ext)),
        "select_linked" | "select_island" => json!(ue::select_linked(m)),
        "transform" => {
            let t = v2(a, "translate").unwrap_or(glam::Vec2::ZERO);
            let sc = v2(a, "scale").or_else(|| f(a, "scale").map(glam::Vec2::splat)).unwrap_or(glam::Vec2::ONE);
            let n = ue::transform(m, t, f(a, "rotate_deg").unwrap_or(0.0).to_radians(), sc, v2(a, "pivot"));
            if n == 0 {
                return Err("nothing selected in the UV editor".into());
            }
            json!(n)
        }
        "pin" => json!(ue::pin(m, true)),
        "unpin" => json!(ue::pin(m, false)),
        "stitch" => json!(ue::stitch(m)),
        "pack" => json!(ue::pack_islands(m, f(a, "margin").unwrap_or(0.02), b(a, "selected_only").unwrap_or(false))),
        "info" => json!({"islands": ue::islands(m).len(), "selected": m.uv_sel.len(), "pins": m.uv_pins.len()}),
        o => return Err(format!("unknown uv_edit action '{o}'")),
    };
    Ok(json!({"result": r, "selected": m.uv_sel.len(), "pins": m.uv_pins.len()}))
}
