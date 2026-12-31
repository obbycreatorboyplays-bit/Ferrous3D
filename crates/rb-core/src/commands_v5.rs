//! 0.5.0 commands (MCP tools, Python `rb.call`, AI chat): remesh, sculpting extras, fluids,
//! hair, force fields, dynamic paint, rigid-body constraints, render passes, baking, procedural
//! textures, Principled extras, compositor, F-curve modifiers, pose library, NLA blend modes,
//! motion paths, dope sheet, metaballs, NURBS, point clouds, lattices, separate, UV packing.
use crate::commands::{b, f, find, i, s, v3, Doc, ToolSpec};
use crate::modifiers::{Modifier, ModifierEntry};
use crate::scene::{Material, ObjectData};
use crate::v5;
use glam::Vec3;
use serde_json::{json, Value};

pub const TOOLS: [&str; 24] = [
    "remesh", "sculpt_stroke", "sculpt_tools", "fluid", "hair", "force_field", "dynamic_paint", "rigid_constraint", "render_passes", "bake_texture", "procedural_texture", "principled", "compositor", "fcurve_modifier", "pose_library", "nla_blend", "motion_path", "dope_sheet", "metaball", "nurbs", "point_cloud", "lattice", "separate", "uv_pack",
];

pub fn handles(cmd: &str) -> bool {
    TOOLS.contains(&cmd)
}

pub fn is_read_only(cmd: &str) -> bool {
    matches!(cmd, "render_passes" | "motion_path")
}

pub fn specs() -> Vec<ToolSpec> {
    let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    let name = json!({"type": "string", "description": "object name"});
    let v3s = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
    vec![
        ToolSpec { name: "remesh", description: "Voxel remesh a mesh (parallel signed-distance grid + Surface Nets, vertices projected back onto the surface). mode voxel|blocks; voxel_size in object units; smooth = relax iterations; modifier:true adds a non-destructive Remesh modifier instead of applying.", schema: obj(json!({"name": name, "voxel_size": {"type": "number"}, "mode": {"type": "string", "enum": ["voxel", "blocks"]}, "smooth": {"type": "integer"}, "modifier": {"type": "boolean"}}), &["name"]) },
        ToolSpec { name: "sculpt_stroke", description: "Sculpt a stroke through points (object space). brush: draw, smooth, grab, inflate, crease, flatten, clay, clay_strips, layer, pinch, snake_hook, scrape, mask, elastic_deform. symmetry [x,y,z] mirrors the stroke; automask {topology, face_set, boundary}; use_mask (default true) protects masked vertices; invert; layer_height for the Layer brush.", schema: obj(json!({"name": name, "brush": {"type": "string"}, "points": {"type": "array"}, "radius": {"type": "number"}, "strength": {"type": "number"}, "invert": {"type": "boolean"}, "symmetry": {"type": "array"}, "automask": {"type": "object"}, "use_mask": {"type": "boolean"}, "layer_height": {"type": "number"}}), &["name", "brush", "points"]) },
        ToolSpec { name: "sculpt_tools", description: "Sculpt masks, face sets, filters and multires. action mask{op: clear|fill|invert|grow|shrink|smooth|from_selection|cavity, value} | face_set{op: clear|from_mask|from_selection|loose_parts|normals|mask_from_set, angle} | filter{op: smooth|inflate|randomize|sphere|scale, strength, iterations, seed} | multires{op: add|level|apply, levels, level}.", schema: obj(json!({"name": name, "action": {"type": "string", "enum": ["mask", "face_set", "filter", "multires"]}, "op": {"type": "string"}, "value": {"type": "number"}, "angle": {"type": "number"}, "strength": {"type": "number"}, "iterations": {"type": "integer"}, "seed": {"type": "integer"}, "levels": {"type": "integer"}, "level": {"type": "integer"}}), &["name", "action"]) },
        ToolSpec { name: "fluid", description: "Grid fluids. action domain{kind: smoke|liquid, resolution} on a box mesh | flow{flow_type: smoke|fire|both|liquid, mode: inflow|geometry, density, temperature, fuel, velocity} | effector (obstacle) | remove | bake{frame_start, frame_end} (smoke: stable fluids with buoyancy, vorticity, fire; liquid: FLIP, meshed per frame; results replace the domain's geometry / render as a volume) | export_sequence{path_prefix} writes the baked liquid as OBJ files | info.", schema: obj(json!({"name": name, "action": {"type": "string"}, "kind": {"type": "string"}, "resolution": {"type": "integer"}, "flow_type": {"type": "string"}, "mode": {"type": "string"}, "density": {"type": "number"}, "temperature": {"type": "number"}, "fuel": {"type": "number"}, "velocity": v3s, "frame_start": {"type": "integer"}, "frame_end": {"type": "integer"}, "path_prefix": {"type": "string"}, "vorticity": {"type": "number"}, "dissolve": {"type": "number"}}), &["name", "action"]) },
        ToolSpec { name: "hair", description: "Hair/fur on a mesh. action add{count, length, segments, children, child_radius, clump, roughness, thickness_root, thickness_tip, dynamics, stiffness, damping, material_slot, seed} (grows guides) | generate | comb{center, radius, direction, strength} | bake{frame_start, frame_end} (strand dynamics with gravity, force fields, collisions) | free | to_mesh (new object with the strands as tubes) | remove | info. Strands render and export as thin tubes.", schema: obj(json!({"name": name, "action": {"type": "string"}, "count": {"type": "integer"}, "length": {"type": "number"}, "segments": {"type": "integer"}, "children": {"type": "integer"}, "child_radius": {"type": "number"}, "clump": {"type": "number"}, "roughness": {"type": "number"}, "thickness_root": {"type": "number"}, "thickness_tip": {"type": "number"}, "dynamics": {"type": "boolean"}, "stiffness": {"type": "number"}, "damping": {"type": "number"}, "material_slot": {"type": "integer"}, "seed": {"type": "integer"}, "center": v3s, "radius": {"type": "number"}, "direction": v3s, "strength": {"type": "number"}, "frame_start": {"type": "integer"}, "frame_end": {"type": "integer"}}), &["name", "action"]) },
        ToolSpec { name: "force_field", description: "Force fields acting on particles, hair, smoke and liquid. action add{type: wind|vortex|turbulence|force|drag, strength, falloff, max_distance, size, seed, location} (on `name`, or a new empty when `name` doesn't exist) | remove. Wind blows along the object's local +Z; vortex swirls around it.", schema: obj(json!({"name": {"type": "string"}, "action": {"type": "string", "enum": ["add", "remove"]}, "type": {"type": "string"}, "strength": {"type": "number"}, "falloff": {"type": "number"}, "max_distance": {"type": "number"}, "size": {"type": "number"}, "seed": {"type": "integer"}, "location": v3s, "rotation_deg": v3s}), &["action"]) },
        ToolSpec { name: "dynamic_paint", description: "Dynamic paint (lite). action canvas{dry_speed, base_color, spread} | brush{radius, color, strength} | remove | bake{frame_start, frame_end} (canvas vertex colors per frame; the wet map is kept in alpha) | apply (freeze the current frame's colors into the mesh).", schema: obj(json!({"name": name, "action": {"type": "string"}, "dry_speed": {"type": "number"}, "base_color": {"type": "array"}, "spread": {"type": "number"}, "radius": {"type": "number"}, "color": {"type": "array"}, "strength": {"type": "number"}, "frame_start": {"type": "integer"}, "frame_end": {"type": "integer"}}), &["name", "action"]) },
        ToolSpec { name: "rigid_constraint", description: "Rigid-body constraint between two rigid bodies (or one body and the world). type fixed|point|hinge; object1, object2; location (pivot) and rotation_deg (hinge axis = local Z); breaking_threshold. Creates an empty named `name` holding the constraint. Then physics{action:simulate}.", schema: obj(json!({"name": {"type": "string"}, "type": {"type": "string", "enum": ["fixed", "point", "hinge"]}, "object1": {"type": "string"}, "object2": {"type": "string"}, "location": v3s, "rotation_deg": v3s, "breaking_threshold": {"type": "number"}}), &["type"]) },
        ToolSpec { name: "render_passes", description: "Path-trace the scene into render passes / AOVs and save them as PNGs (path_prefix + _<pass>.png; combined is also saved as linear EXR). passes: combined, denoised, albedo, normal, depth, ao, emission, alpha, object (cryptomatte-lite IDs), matte (needs matte_objects). Options width, height, samples, bounces, denoise.", schema: obj(json!({"path_prefix": {"type": "string"}, "passes": {"type": "array", "items": {"type": "string"}}, "width": {"type": "integer"}, "height": {"type": "integer"}, "samples": {"type": "integer"}, "bounces": {"type": "integer"}, "denoise": {"type": "boolean"}, "matte_objects": {"type": "array", "items": {"type": "string"}}, "frame": {"type": "number"}}), &["path_prefix"]) },
        ToolSpec { name: "bake_texture", description: "Bake to an image over the object's UVs: type ao | normal (tangent space; from high_poly onto this low-poly mesh when given) | curvature | combined (lighting) | diffuse (base color incl. procedural textures). size, samples, max_distance; assign:true plugs it into the material (normal -> normal map, diffuse/combined -> base color); path saves a PNG.", schema: obj(json!({"name": name, "type": {"type": "string"}, "high_poly": {"type": "string"}, "size": {"type": "integer"}, "samples": {"type": "integer"}, "max_distance": {"type": "number"}, "assign": {"type": "boolean"}, "path": {"type": "string"}}), &["name", "type"]) },
        ToolSpec { name: "procedural_texture", description: "Procedural texture on the object's material, evaluated by the path tracer: type noise|voronoi|voronoi_color|gradient|spherical|radial|checker|wave|rings, scale, detail, roughness, distortion, coord object|generated|uv, ramp [[pos, [r,g,b,a]], ...], channel base_color|roughness. bake_size > 0 also bakes it to an image so the viewport and exports show it. clear:true removes it.", schema: obj(json!({"name": name, "type": {"type": "string"}, "scale": {"type": "number"}, "detail": {"type": "number"}, "roughness": {"type": "number"}, "distortion": {"type": "number"}, "coord": {"type": "string"}, "ramp": {"type": "array"}, "channel": {"type": "string"}, "slot": {"type": "integer"}, "bake_size": {"type": "integer"}, "clear": {"type": "boolean"}}), &["name"]) },
        ToolSpec { name: "principled", description: "Principled BSDF extras on the object's material (path tracer): subsurface, subsurface_color, sheen, sheen_tint, coat, coat_roughness, anisotropy (-1..1), transmission, ior, volume_density, volume_color, volume_absorption (a medium inside the mesh; with transmission 1 and ior 1 it is pure fog). Approximations are noted in FEATURES.md.", schema: obj(json!({"name": name, "slot": {"type": "integer"}, "subsurface": {"type": "number"}, "subsurface_color": v3s, "sheen": {"type": "number"}, "sheen_tint": v3s, "coat": {"type": "number"}, "coat_roughness": {"type": "number"}, "anisotropy": {"type": "number"}, "transmission": {"type": "number"}, "ior": {"type": "number"}, "volume_density": {"type": "number"}, "volume_color": v3s, "volume_absorption": {"type": "number"}}), &["name"]) },
        ToolSpec { name: "compositor", description: "Compositor node graph that runs after every render. action enable|disable|get|reset | add_node{type: render_layers|image|blur|glare|color_balance|curves|exposure|mix|alpha_over|denoise|cryptomatte|viewer|composite, settings} | remove_node{node} | link{from, from_socket, to, to_socket} | set{node, settings} | preset{preset: bloom|denoise|grade} | render{path, width, height} (renders and composites to a PNG).", schema: obj(json!({"action": {"type": "string"}, "type": {"type": "string"}, "settings": {"type": "object"}, "node": {"type": "integer"}, "from": {"type": "integer"}, "from_socket": {"type": "string"}, "to": {"type": "integer"}, "to_socket": {"type": "string"}, "preset": {"type": "string"}, "path": {"type": "string"}, "width": {"type": "integer"}, "height": {"type": "integer"}}), &["action"]) },
        ToolSpec { name: "fcurve_modifier", description: "F-curve modifiers on an object's action. action add{curve, type: noise{strength, scale, phase, depth} | cycles | generator{coefficients, additive} | stepped{step, offset}} | remove{index} | list.", schema: obj(json!({"name": name, "action": {"type": "string"}, "curve": {"type": "integer"}, "type": {"type": "string"}, "strength": {"type": "number"}, "scale": {"type": "number"}, "phase": {"type": "number"}, "depth": {"type": "integer"}, "coefficients": {"type": "array"}, "additive": {"type": "boolean"}, "step": {"type": "number"}, "offset": {"type": "number"}, "index": {"type": "integer"}}), &["name", "action"]) },
        ToolSpec { name: "pose_library", description: "Pose library for an armature. action save{pose, bones?} | apply{pose, factor 0..1, key_frame?} | list | remove{pose}.", schema: obj(json!({"name": name, "action": {"type": "string"}, "pose": {"type": "string"}, "bones": {"type": "array"}, "factor": {"type": "number"}, "key_frame": {"type": "number"}}), &["name", "action"]) },
        ToolSpec { name: "nla_blend", description: "Blend mode of an NLA strip: replace | add | multiply (strip index as listed by nla{action:list}).", schema: obj(json!({"name": name, "strip": {"type": "integer"}, "mode": {"type": "string", "enum": ["replace", "add", "multiply"]}}), &["name", "strip", "mode"]) },
        ToolSpec { name: "motion_path", description: "Motion path: world positions of an object (or a bone's head) over a frame range.", schema: obj(json!({"name": name, "bone": {"type": "string"}, "frame_start": {"type": "integer"}, "frame_end": {"type": "integer"}, "step": {"type": "integer"}}), &["name"]) },
        ToolSpec { name: "dope_sheet", description: "Dope sheet: action get (every animated object's channels and key frames) | move{name, from, to} (moves all keys of an object at one frame).", schema: obj(json!({"action": {"type": "string"}, "name": {"type": "string"}, "from": {"type": "number"}, "to": {"type": "number"}}), &["action"]) },
        ToolSpec { name: "metaball", description: "Metaballs. action add{name, location, radius, threshold, resolution} | add_element{name, kind: ball|capsule|cube|ellipsoid, co, radius, size, stiffness, negative} | set{name, threshold, resolution} | to_mesh{name}.", schema: obj(json!({"name": {"type": "string"}, "action": {"type": "string"}, "location": v3s, "co": v3s, "radius": {"type": "number"}, "size": v3s, "stiffness": {"type": "number"}, "negative": {"type": "boolean"}, "kind": {"type": "string"}, "threshold": {"type": "number"}, "resolution": {"type": "number"}}), &["action"]) },
        ToolSpec { name: "nurbs", description: "NURBS. action add_curve{name, points, order, resolution, bevel, cyclic} | add_surface{name, u, v, size, order} | set_point{name, index, position, weight} | info.", schema: obj(json!({"name": {"type": "string"}, "action": {"type": "string"}, "points": {"type": "array"}, "order": {"type": "integer"}, "resolution": {"type": "integer"}, "bevel": {"type": "number"}, "cyclic": {"type": "boolean"}, "u": {"type": "integer"}, "v": {"type": "integer"}, "size": {"type": "number"}, "index": {"type": "integer"}, "position": v3s, "weight": {"type": "number"}}), &["action"]) },
        ToolSpec { name: "point_cloud", description: "Point clouds. action add{name, points, radius} | from_mesh{name, source} (one point per vertex) | info.", schema: obj(json!({"name": {"type": "string"}, "action": {"type": "string"}, "points": {"type": "array"}, "radius": {"type": "number"}, "source": {"type": "string"}}), &["action"]) },
        ToolSpec { name: "lattice", description: "Lattices. action add{name, resolution [u,v,w], location, scale} | set_point{name, index | ijk, position} | bind{name, target} (adds a Lattice modifier to target).", schema: obj(json!({"name": {"type": "string"}, "action": {"type": "string"}, "resolution": {"type": "array"}, "location": v3s, "scale": v3s, "index": {"type": "integer"}, "ijk": {"type": "array"}, "position": v3s, "target": {"type": "string"}}), &["action"]) },
        ToolSpec { name: "separate", description: "Separate a mesh into new objects: mode selected (the selected faces) | loose (each loose part) | material (one per material).", schema: obj(json!({"name": name, "mode": {"type": "string", "enum": ["selected", "loose", "material"]}}), &["name", "mode"]) },
        ToolSpec { name: "uv_pack", description: "Pack UV islands with rotation (minimum-area bounding boxes) and optionally across UDIM tiles (tiles > 1 lays out 1001, 1002, …). Returns the packing efficiency and the tiles used.", schema: obj(json!({"name": name, "rotate": {"type": "boolean"}, "margin": {"type": "number"}, "tiles": {"type": "integer"}}), &["name"]) },
    ]
}

fn vec3_of(v: &Value) -> Option<Vec3> {
    let a = v.as_array()?;
    Some(Vec3::new(a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32, a.get(2)?.as_f64()? as f32))
}
fn col4(a: &Value, k: &str) -> Option<[f32; 4]> {
    let v = a.get(k)?.as_array()?;
    let g = |i: usize| v.get(i).and_then(|x| x.as_f64()).map(|x| x as f32);
    Some([g(0)?, g(1)?, g(2)?, g(3).unwrap_or(1.0)])
}

fn mesh_mut<'a>(doc: &'a mut Doc, id: u64) -> Result<&'a mut crate::mesh::Mesh, String> {
    doc.scene.object_mut(id).and_then(|o| o.mesh_mut()).ok_or_else(|| "not a mesh object".to_string())
}

/// The material of an object's slot, made unique to the object if it's shared or the default.
fn own_material(doc: &mut Doc, id: u64, slot: usize) -> Result<usize, String> {
    let o = doc.scene.object(id).ok_or("no object")?;
    let cur = o.materials.get(slot).copied();
    let shared = cur.map(|m| m == 0 || doc.scene.objects.iter().filter(|x| x.materials.contains(&m)).count() > 1).unwrap_or(true);
    let mi = match (cur, shared) {
        (Some(m), false) => m,
        _ => {
            let base = cur.and_then(|m| doc.scene.materials.get(m).cloned()).unwrap_or_default();
            let name = format!("{}Material", o.name);
            doc.scene.add_material(Material { name, ..base })
        }
    };
    let o = doc.scene.object_mut(id).unwrap();
    if o.materials.len() <= slot {
        o.materials.resize(slot + 1, 0);
    }
    o.materials[slot] = mi;
    Ok(mi)
}

fn frames(doc: &Doc, a: &Value) -> (i32, i32) {
    (i(a, "frame_start").map(|x| x as i32).unwrap_or(doc.scene.frame_start), i(a, "frame_end").map(|x| x as i32).unwrap_or(doc.scene.frame_end))
}

pub fn cmd(doc: &mut Doc, cmd: &str, a: &Value) -> Result<Value, String> {
    match cmd {
        "remesh" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let voxel = f(a, "voxel_size").unwrap_or(0.1).max(0.002);
            let blocks = s(a, "mode") == Some("blocks");
            let smooth = i(a, "smooth").unwrap_or(0).clamp(0, 50) as usize;
            if b(a, "modifier").unwrap_or(false) {
                let o = doc.scene.object_mut(id).unwrap();
                o.modifiers.push(ModifierEntry::new(Modifier::Remesh { voxel, blocks, smooth }));
                return Ok(json!({"modifiers": o.modifiers.iter().map(|m| m.kind.name()).collect::<Vec<_>>()}));
            }
            let m = mesh_mut(doc, id)?;
            let t = std::time::Instant::now();
            let before = m.faces.len();
            let out = v5::remesh::voxel_remesh(m, voxel, if blocks { v5::remesh::RemeshMode::Blocks } else { v5::remesh::RemeshMode::Voxel }, smooth, true);
            *m = out;
            Ok(json!({"faces_before": before, "faces": m.faces.len(), "verts": m.verts.len(), "ms": t.elapsed().as_millis() as u64}))
        }
        "sculpt_stroke" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let brush = v5::sculpt5::Brush5::parse(s(a, "brush").unwrap_or("draw")).ok_or_else(|| format!("unknown brush (one of {})", v5::sculpt5::Brush5::NAMES.join(", ")))?;
            let pts: Vec<Vec3> = a.get("points").and_then(|p| p.as_array()).ok_or("points required")?.iter().filter_map(vec3_of).collect();
            if pts.is_empty() {
                return Err("points: give at least one [x,y,z]".into());
            }
            let sym = a.get("symmetry").and_then(|v| v.as_array()).map(|v| [v.first().and_then(|x| x.as_bool()).unwrap_or(false), v.get(1).and_then(|x| x.as_bool()).unwrap_or(false), v.get(2).and_then(|x| x.as_bool()).unwrap_or(false)]).unwrap_or([false; 3]);
            let am = a.get("automask").cloned().unwrap_or(json!({}));
            let o = v5::sculpt5::SculptOpts {
                brush,
                radius: f(a, "radius").unwrap_or(0.5).max(1e-4),
                strength: f(a, "strength").unwrap_or(0.5),
                invert: b(a, "invert").unwrap_or(false),
                symmetry: sym,
                automask: v5::sculpt5::Automask { topology: b(&am, "topology").unwrap_or(false), face_set: b(&am, "face_set").unwrap_or(false), boundary: b(&am, "boundary").unwrap_or(false) },
                use_mask: b(a, "use_mask").unwrap_or(true),
                layer_height: f(a, "layer_height").unwrap_or(0.3),
                view_dir: Vec3::NEG_Z,
            };
            let m = mesh_mut(doc, id)?;
            let n = v5::sculpt5::stroke(m, &pts, &o);
            if m.multires.is_some() {
                v5::sculpt5::multires_store(m);
            }
            Ok(json!({"affected": n, "verts": m.verts.len()}))
        }
        "sculpt_tools" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let op = s(a, "op").unwrap_or("").to_string();
            let m = mesh_mut(doc, id)?;
            match s(a, "action").unwrap_or("") {
                "mask" => Ok(json!({"masked": v5::sculpt5::mask_op(m, &op, f(a, "value").unwrap_or(1.0))?})),
                "face_set" => Ok(json!({"face_sets": v5::sculpt5::face_set_op(m, &op, f(a, "angle").unwrap_or(30.0))?})),
                "filter" => Ok(json!({"verts": v5::sculpt5::mesh_filter(m, &op, f(a, "strength").unwrap_or(0.5), i(a, "iterations").unwrap_or(1).clamp(1, 100) as usize, i(a, "seed").unwrap_or(0) as u32)?})),
                "multires" => match op.as_str() {
                    "add" => Ok(json!({"verts": v5::sculpt5::multires_add(m, i(a, "levels").unwrap_or(2) as usize)?})),
                    "level" => Ok(json!({"verts": v5::sculpt5::multires_set_level(m, i(a, "level").unwrap_or(0) as usize)?})),
                    "apply" => Ok(json!({"verts": v5::sculpt5::multires_apply(m)?})),
                    _ => Err("multires op: add | level | apply".into()),
                },
                x => Err(format!("unknown action '{x}'")),
            }
        }
        "fluid" => fluid_cmd(doc, a),
        "hair" => hair_cmd(doc, a),
        "force_field" => {
            let nm = s(a, "name").unwrap_or("Field").to_string();
            if s(a, "action") == Some("remove") {
                let id = find(doc, &nm)?;
                if let Some(e) = doc.scene.object_mut(id).unwrap().ext5.as_mut() {
                    e.force_field = None;
                }
                return Ok(json!({"removed": true}));
            }
            let kind = v5::forces::FieldKind::parse(s(a, "type").unwrap_or("wind")).ok_or("type: wind|vortex|turbulence|force|drag")?;
            let id = match doc.scene.id_of(&nm) {
                Some(id) => id,
                None => {
                    let id = doc.scene.add_object(&nm, ObjectData::Empty);
                    let o = doc.scene.object_mut(id).unwrap();
                    if let Some(l) = v3(a, "location") {
                        o.xf.loc = l;
                    }
                    if let Some(r) = v3(a, "rotation_deg") {
                        o.xf.rot = r * (std::f32::consts::PI / 180.0);
                    }
                    id
                }
            };
            let mut ff = v5::forces::ForceField::new(kind, f(a, "strength").unwrap_or(5.0));
            ff.falloff = f(a, "falloff").unwrap_or(0.0);
            ff.max_distance = f(a, "max_distance").unwrap_or(0.0);
            ff.size = f(a, "size").unwrap_or(1.0);
            ff.seed = i(a, "seed").unwrap_or(0) as u32;
            v5::forces::ext_mut(doc.scene.object_mut(id).unwrap()).force_field = Some(ff);
            Ok(json!({"object": doc.scene.object(id).unwrap().name, "field": format!("{kind:?}")}))
        }
        "dynamic_paint" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            match s(a, "action").unwrap_or("") {
                "canvas" => {
                    v5::forces::ext_mut(doc.scene.object_mut(id).unwrap()).dynpaint = Some(v5::forces::DynPaint::Canvas { dry_speed: f(a, "dry_speed").unwrap_or(0.5), base_color: col4(a, "base_color").unwrap_or([1.0; 4]), spread: f(a, "spread").unwrap_or(0.0) });
                    Ok(json!({"ok": true}))
                }
                "brush" => {
                    v5::forces::ext_mut(doc.scene.object_mut(id).unwrap()).dynpaint = Some(v5::forces::DynPaint::Brush { radius: f(a, "radius").unwrap_or(0.3), color: col4(a, "color").unwrap_or([1.0, 0.1, 0.1, 1.0]), strength: f(a, "strength").unwrap_or(1.0) });
                    Ok(json!({"ok": true}))
                }
                "remove" => {
                    if let Some(e) = doc.scene.object_mut(id).unwrap().ext5.as_mut() {
                        e.dynpaint = None;
                        e.caches.paint = None;
                    }
                    Ok(json!({"ok": true}))
                }
                "bake" => {
                    let (fs, fe) = frames(doc, a);
                    Ok(json!({"frames": v5::forces::bake_dynamic_paint(&mut doc.scene, fs, fe)?}))
                }
                "apply" => {
                    let fr = doc.scene.frame;
                    let o = doc.scene.object(id).unwrap().clone();
                    let m = mesh_mut(doc, id)?;
                    v5::forces::apply_paint(&o, fr, m);
                    Ok(json!({"colors": m.colors.len()}))
                }
                x => Err(format!("unknown action '{x}'")),
            }
        }
        "rigid_constraint" => {
            let kind = match s(a, "type").unwrap_or("") {
                "fixed" => v5::forces::RbJointKind::Fixed,
                "point" => v5::forces::RbJointKind::Point,
                "hinge" => v5::forces::RbJointKind::Hinge,
                _ => return Err("type: fixed | point | hinge".into()),
            };
            let o1 = s(a, "object1").map(|n| find(doc, n)).transpose()?;
            let o2 = s(a, "object2").map(|n| find(doc, n)).transpose()?;
            if o1.is_none() && o2.is_none() {
                return Err("give object1 and/or object2".into());
            }
            for o in [o1, o2].into_iter().flatten() {
                if doc.scene.object(o).and_then(|x| x.rigid_body.as_ref()).is_none() {
                    return Err(format!("'{}' has no rigid body (rigid_body{{action:add}})", doc.scene.object(o).unwrap().name));
                }
            }
            let id = doc.scene.add_object(s(a, "name").unwrap_or("Constraint"), ObjectData::Empty);
            let o = doc.scene.object_mut(id).unwrap();
            if let Some(l) = v3(a, "location") {
                o.xf.loc = l;
            }
            if let Some(r) = v3(a, "rotation_deg") {
                o.xf.rot = r * (std::f32::consts::PI / 180.0);
            }
            v5::forces::ext_mut(o).rb_constraint = Some(v5::forces::RbConstraint { kind, object1: o1, object2: o2, breaking_threshold: f(a, "breaking_threshold").unwrap_or(0.0) });
            Ok(json!({"created": o.name}))
        }
        "render_passes" => {
            let w = i(a, "width").unwrap_or(320).clamp(8, 4096) as u32;
            let h = i(a, "height").unwrap_or(240).clamp(8, 4096) as u32;
            let ev = crate::eval::evaluate(&doc.scene, f(a, "frame"), true);
            let rs = crate::render::RenderSettings { width: w, height: h, frame: f(a, "frame"), ..Default::default() };
            let o = v5::render5::PtOpts { samples: i(a, "samples").unwrap_or(16).clamp(1, 4096) as u32, bounces: i(a, "bounces").unwrap_or(4).clamp(0, 32) as u32, denoise: b(a, "denoise").unwrap_or(false), ao_distance: doc.scene.render.ao_distance, transparent: false };
            let t = std::time::Instant::now();
            let p = v5::render5::render_passes(&ev, &rs, &o);
            let ms = t.elapsed().as_millis() as u64;
            let prefix = doc.resolve(s(a, "path_prefix").ok_or("path_prefix required")?);
            if let Some(d) = prefix.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let passes: Vec<String> = a.get("passes").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_else(|| vec!["combined".into(), "denoised".into(), "albedo".into(), "normal".into(), "depth".into(), "ao".into(), "object".into()]);
            let matte: Vec<String> = a.get("matte_objects").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            let mut files = vec![];
            for pn in &passes {
                let img = v5::render5::pass_image(&p, pn, &matte)?;
                let path = format!("{}_{}.png", prefix.display(), pn);
                std::fs::write(&path, img.to_png()).map_err(|e| e.to_string())?;
                files.push(path);
            }
            let exr = format!("{}_combined.exr", prefix.display());
            std::fs::write(&exr, v5::render5::combined_exr(&p)?).map_err(|e| e.to_string())?;
            files.push(exr);
            Ok(json!({"files": files, "ms": ms, "objects": p.object_names}))
        }
        "bake_texture" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let high = s(a, "high_poly").map(|n| find(doc, n)).transpose()?;
            let mut kind = v5::render5::BakeKind::parse(s(a, "type").unwrap_or("ao"), high).ok_or("type: ao | normal | curvature | combined | diffuse")?;
            if let v5::render5::BakeKind::Normal { max_distance, .. } = &mut kind {
                *max_distance = f(a, "max_distance").unwrap_or(0.0);
            }
            let size = i(a, "size").unwrap_or(512) as u32;
            let t = std::time::Instant::now();
            let img = v5::render5::bake(&doc.scene, id, &kind, size, i(a, "samples").unwrap_or(32) as u32)?;
            let iname = img.name.clone();
            if let Some(p) = s(a, "path") {
                let path = doc.resolve(p);
                std::fs::write(&path, img.to_png()).map_err(|e| e.to_string())?;
            }
            doc.scene.images.push(img);
            let ix = doc.scene.images.len() - 1;
            if b(a, "assign").unwrap_or(false) {
                let mi = own_material(doc, id, 0)?;
                let m = &mut doc.scene.materials[mi];
                match kind {
                    v5::render5::BakeKind::Normal { .. } => m.normal_tex = Some(ix),
                    _ => {
                        m.base_color_tex = Some(ix);
                        m.base_color = [1.0, 1.0, 1.0, m.base_color[3]];
                        if matches!(kind, v5::render5::BakeKind::Combined) {
                            m.ext.proc_base = None;
                        }
                    }
                }
            }
            Ok(json!({"image": iname, "index": ix, "size": size, "ms": t.elapsed().as_millis() as u64}))
        }
        "procedural_texture" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let slot = i(a, "slot").unwrap_or(0).max(0) as usize;
            let mi = own_material(doc, id, slot)?;
            let channel = s(a, "channel").unwrap_or("base_color").to_string();
            if b(a, "clear").unwrap_or(false) {
                let m = &mut doc.scene.materials[mi];
                if channel == "roughness" { m.ext.proc_roughness = None } else { m.ext.proc_base = None }
                return Ok(json!({"cleared": channel}));
            }
            let scale = f(a, "scale").unwrap_or(5.0);
            let mut t = v5::shade::ProcTex::parse(s(a, "type").unwrap_or("noise"), scale).ok_or("type: noise|voronoi|voronoi_color|gradient|spherical|radial|checker|wave|rings")?;
            if let v5::shade::TexKind::Noise { detail, roughness, distortion, .. } = &mut t.kind {
                *detail = f(a, "detail").unwrap_or(*detail);
                *roughness = f(a, "roughness").unwrap_or(*roughness);
                *distortion = f(a, "distortion").unwrap_or(*distortion);
            }
            if let v5::shade::TexKind::Wave { distortion, .. } = &mut t.kind {
                *distortion = f(a, "distortion").unwrap_or(*distortion);
            }
            t.coord = match s(a, "coord").unwrap_or("object") {
                "uv" => v5::shade::TexCoord::Uv,
                "generated" => v5::shade::TexCoord::Generated,
                _ => v5::shade::TexCoord::Object,
            };
            if let Some(r) = a.get("ramp").and_then(|x| x.as_array()) {
                for st in r {
                    let pos = st.get(0).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                    let c = st.get(1).and_then(|x| x.as_array()).map(|c| [c.first().and_then(|x| x.as_f64()).unwrap_or(0.0) as f32, c.get(1).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32, c.get(2).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32, c.get(3).and_then(|x| x.as_f64()).unwrap_or(1.0) as f32]).unwrap_or([0.0, 0.0, 0.0, 1.0]);
                    t.ramp.push(v5::shade::RampStop { pos, color: c });
                }
            }
            {
                let m = &mut doc.scene.materials[mi];
                if channel == "roughness" { m.ext.proc_roughness = Some(t.clone()) } else { m.ext.proc_base = Some(t.clone()) }
            }
            let mut out = json!({"material": doc.scene.materials[mi].name, "channel": channel});
            let bs = i(a, "bake_size").unwrap_or(0);
            if bs > 0 && channel != "roughness" {
                let ev = crate::eval::evaluate(&doc.scene, None, true);
                let mesh = ev.get(id).and_then(|e| e.mesh.clone()).ok_or("no geometry")?;
                let img = v5::shade::bake_proc_to_image(&mesh, &t, bs as u32, &format!("{}_proc", doc.scene.object(id).unwrap().name));
                doc.scene.images.push(img);
                let ix = doc.scene.images.len() - 1;
                let m = &mut doc.scene.materials[mi];
                m.base_color_tex = Some(ix);
                m.base_color = [1.0, 1.0, 1.0, m.base_color[3]];
                out["baked_image"] = json!(ix);
            }
            Ok(out)
        }
        "principled" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let mi = own_material(doc, id, i(a, "slot").unwrap_or(0).max(0) as usize)?;
            let e = &mut doc.scene.materials[mi].ext;
            macro_rules! set { ($k:literal, $f:expr) => { if let Some(x) = f(a, $k) { $f = x; } }; }
            set!("subsurface", e.subsurface);
            set!("sheen", e.sheen);
            set!("coat", e.coat);
            set!("coat_roughness", e.coat_roughness);
            set!("anisotropy", e.anisotropy);
            set!("transmission", e.transmission);
            set!("ior", e.ior);
            set!("volume_density", e.volume_density);
            set!("volume_absorption", e.volume_absorption);
            if let Some(c) = v3(a, "subsurface_color") {
                e.subsurface_color = c.to_array();
            }
            if let Some(c) = v3(a, "sheen_tint") {
                e.sheen_tint = c.to_array();
            }
            if let Some(c) = v3(a, "volume_color") {
                e.volume_color = c.to_array();
            }
            Ok(json!({"material": doc.scene.materials[mi].name, "ext": serde_json::to_value(&doc.scene.materials[mi].ext).unwrap_or_default()}))
        }
        "compositor" => compositor_cmd(doc, a),
        "fcurve_modifier" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let ai = doc.scene.object(id).and_then(|o| o.anim.action).ok_or("the object has no action (add keyframes first)")?;
            match s(a, "action").unwrap_or("list") {
                "add" => {
                    let curve = i(a, "curve").unwrap_or(0).max(0) as usize;
                    if curve >= doc.scene.actions[ai].curves.len() {
                        return Err(format!("curve {curve} doesn't exist (the action has {} curves)", doc.scene.actions[ai].curves.len()));
                    }
                    let m = match s(a, "type").unwrap_or("") {
                        "noise" => v5::anim5::FModifier::Noise { strength: f(a, "strength").unwrap_or(1.0), scale: f(a, "scale").unwrap_or(5.0), phase: f(a, "phase").unwrap_or(1.0), depth: i(a, "depth").unwrap_or(0) as u32 },
                        "cycles" => v5::anim5::FModifier::Cycles,
                        "generator" => v5::anim5::FModifier::Generator { coefficients: a.get("coefficients").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(|x| x.as_f64().map(|y| y as f32)).collect()).unwrap_or(vec![0.0, 1.0]), additive: b(a, "additive").unwrap_or(false) },
                        "stepped" => v5::anim5::FModifier::Stepped { step: f(a, "step").unwrap_or(2.0), offset: f(a, "offset").unwrap_or(0.0) },
                        _ => return Err("type: noise | cycles | generator | stepped".into()),
                    };
                    doc.scene.anim5.fmods.push(v5::anim5::FModEntry { action: ai, curve, modifier: m, enabled: true });
                }
                "remove" => {
                    let k = i(a, "index").ok_or("index required")? as usize;
                    let ids: Vec<usize> = doc.scene.anim5.fmods.iter().enumerate().filter(|(_, m)| m.action == ai).map(|(i, _)| i).collect();
                    let g = *ids.get(k).ok_or("bad index")?;
                    doc.scene.anim5.fmods.remove(g);
                }
                _ => {}
            }
            Ok(json!(doc.scene.anim5.fmods.iter().filter(|m| m.action == ai).map(|m| json!({"curve": m.curve, "modifier": serde_json::to_value(&m.modifier).unwrap_or_default()})).collect::<Vec<_>>()))
        }
        "pose_library" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            match s(a, "action").unwrap_or("list") {
                "save" => {
                    let bones: Option<Vec<String>> = a.get("bones").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect());
                    let n = v5::anim5::save_pose(&mut doc.scene, id, s(a, "pose").ok_or("pose required")?, bones.as_deref())?;
                    Ok(json!({"saved_bones": n}))
                }
                "apply" => {
                    let n = v5::anim5::apply_pose(&mut doc.scene, id, s(a, "pose").ok_or("pose required")?, f(a, "factor").unwrap_or(1.0), f(a, "key_frame"))?;
                    Ok(json!({"posed_bones": n}))
                }
                "remove" => {
                    let p = s(a, "pose").ok_or("pose required")?.to_string();
                    doc.scene.anim5.pose_library.retain(|x| x.name != p);
                    Ok(json!({"poses": doc.scene.anim5.pose_library.iter().map(|p| p.name.clone()).collect::<Vec<_>>()}))
                }
                _ => Ok(json!({"poses": doc.scene.anim5.pose_library.iter().map(|p| json!({"name": p.name, "bones": p.bones.len()})).collect::<Vec<_>>()})),
            }
        }
        "nla_blend" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let strip = i(a, "strip").ok_or("strip required")? as usize;
            if strip >= doc.scene.object(id).unwrap().anim.nla.len() {
                return Err("no such strip".into());
            }
            let mode = match s(a, "mode").unwrap_or("replace") {
                "add" => v5::anim5::BlendMode::Add,
                "multiply" => v5::anim5::BlendMode::Multiply,
                _ => v5::anim5::BlendMode::Replace,
            };
            doc.scene.anim5.nla_blend.retain(|x| !(x.0 == id && x.1 == strip));
            doc.scene.anim5.nla_blend.push((id, strip, mode));
            Ok(json!({"strip": strip, "mode": format!("{mode:?}")}))
        }
        "motion_path" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let (fs, fe) = frames(doc, a);
            let p = v5::anim5::motion_path(&doc.scene, id, s(a, "bone"), fs, fe.min(fs + 2000), i(a, "step").unwrap_or(1) as i32);
            Ok(json!(p.iter().map(|(f, v)| json!({"frame": f, "position": v.to_array()})).collect::<Vec<_>>()))
        }
        "dope_sheet" => match s(a, "action").unwrap_or("get") {
            "move" => {
                let id = find(doc, s(a, "name").unwrap_or(""))?;
                Ok(json!({"moved": v5::anim5::move_keys(&mut doc.scene, id, f(a, "from").ok_or("from required")?, f(a, "to").ok_or("to required")?)?}))
            }
            _ => Ok(v5::anim5::dope_sheet(&doc.scene)),
        },
        "metaball" => {
            let nm = s(a, "name").unwrap_or("Metaball").to_string();
            match s(a, "action").unwrap_or("") {
                "add" => {
                    let mut mb = v5::remesh::Metaball::default();
                    mb.elements[0].radius = f(a, "radius").unwrap_or(1.0);
                    mb.threshold = f(a, "threshold").unwrap_or(0.6);
                    mb.resolution = f(a, "resolution").unwrap_or(0.1).max(0.01);
                    let id = doc.scene.add_object(&nm, ObjectData::Metaball(mb));
                    let o = doc.scene.object_mut(id).unwrap();
                    o.materials = vec![0];
                    if let Some(l) = v3(a, "location") {
                        o.xf.loc = l;
                    }
                    Ok(json!({"created": o.name}))
                }
                act => {
                    let id = find(doc, &nm)?;
                    let o = doc.scene.object_mut(id).unwrap();
                    let ObjectData::Metaball(mb) = &mut o.data else { return Err("not a metaball".into()) };
                    match act {
                        "add_element" => mb.elements.push(v5::remesh::MetaElem {
                            kind: match s(a, "kind").unwrap_or("ball") {
                                "capsule" => v5::remesh::MetaKind::Capsule,
                                "cube" => v5::remesh::MetaKind::Cube,
                                "ellipsoid" => v5::remesh::MetaKind::Ellipsoid,
                                _ => v5::remesh::MetaKind::Ball,
                            },
                            co: v3(a, "co").unwrap_or(Vec3::ZERO),
                            radius: f(a, "radius").unwrap_or(1.0),
                            size: v3(a, "size").unwrap_or(Vec3::ONE),
                            stiffness: f(a, "stiffness").unwrap_or(2.0),
                            negative: b(a, "negative").unwrap_or(false),
                        }),
                        "set" => {
                            mb.threshold = f(a, "threshold").unwrap_or(mb.threshold);
                            mb.resolution = f(a, "resolution").unwrap_or(mb.resolution).max(0.01);
                        }
                        "to_mesh" => {
                            let m = mb.to_mesh();
                            o.data = ObjectData::Mesh(m);
                            return Ok(json!({"converted": true}));
                        }
                        x => return Err(format!("unknown action '{x}'")),
                    }
                    let m = mb.to_mesh();
                    Ok(json!({"elements": mb.elements.len(), "faces": m.faces.len()}))
                }
            }
        }
        "nurbs" => {
            let nm = s(a, "name").unwrap_or("Nurbs").to_string();
            match s(a, "action").unwrap_or("") {
                "add_curve" => {
                    let pts: Vec<Vec3> = a.get("points").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(vec3_of).collect()).unwrap_or_else(|| vec![Vec3::new(-2.0, 0.0, 0.0), Vec3::new(-1.0, 1.0, 0.0), Vec3::new(1.0, -1.0, 0.0), Vec3::new(2.0, 0.0, 0.0)]);
                    if pts.len() < 2 {
                        return Err("a NURBS curve needs at least 2 points".into());
                    }
                    let mut n = v5::modeling::Nurbs::curve(pts, i(a, "order").unwrap_or(4) as usize, i(a, "resolution").unwrap_or(12) as usize);
                    n.bevel = f(a, "bevel").unwrap_or(0.0);
                    n.cyclic_u = b(a, "cyclic").unwrap_or(false);
                    let id = doc.scene.add_object(&nm, ObjectData::Nurbs(n));
                    doc.scene.object_mut(id).unwrap().materials = vec![0];
                    Ok(json!({"created": doc.scene.object(id).unwrap().name}))
                }
                "add_surface" => {
                    let n = v5::modeling::Nurbs::surface(i(a, "u").unwrap_or(4).clamp(2, 64) as usize, i(a, "v").unwrap_or(4).clamp(2, 64) as usize, f(a, "size").unwrap_or(2.0), i(a, "order").unwrap_or(4) as usize);
                    let id = doc.scene.add_object(&nm, ObjectData::Nurbs(n));
                    doc.scene.object_mut(id).unwrap().materials = vec![0];
                    Ok(json!({"created": doc.scene.object(id).unwrap().name}))
                }
                "set_point" => {
                    let id = find(doc, &nm)?;
                    let o = doc.scene.object_mut(id).unwrap();
                    let ObjectData::Nurbs(n) = &mut o.data else { return Err("not a NURBS object".into()) };
                    let k = i(a, "index").ok_or("index required")? as usize;
                    if k >= n.points.len() {
                        return Err("bad index".into());
                    }
                    if let Some(p) = v3(a, "position") {
                        n.points[k] = p;
                    }
                    if let Some(w) = f(a, "weight") {
                        n.weights.resize(n.points.len(), 1.0);
                        n.weights[k] = w.max(1e-4);
                    }
                    Ok(json!({"faces": n.to_mesh().faces.len()}))
                }
                _ => {
                    let id = find(doc, &nm)?;
                    match &doc.scene.object(id).unwrap().data {
                        ObjectData::Nurbs(n) => Ok(json!({"points": n.points.len(), "u": n.u_count, "v": n.v_count, "order": [n.order_u, n.order_v]})),
                        _ => Err("not a NURBS object".into()),
                    }
                }
            }
        }
        "point_cloud" => {
            let nm = s(a, "name").unwrap_or("PointCloud").to_string();
            match s(a, "action").unwrap_or("") {
                "add" => {
                    let pts: Vec<Vec3> = a.get("points").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(vec3_of).collect()).unwrap_or_default();
                    let r = f(a, "radius").unwrap_or(0.05);
                    let n = pts.len();
                    let id = doc.scene.add_object(&nm, ObjectData::PointCloud(v5::modeling::PointCloud { points: pts, radius: vec![r; n], colors: vec![] }));
                    doc.scene.object_mut(id).unwrap().materials = vec![0];
                    Ok(json!({"created": doc.scene.object(id).unwrap().name, "points": n}))
                }
                "from_mesh" => {
                    let src = find(doc, s(a, "source").ok_or("source required")?)?;
                    let m = doc.scene.object(src).and_then(|o| o.mesh()).ok_or("source is not a mesh")?.clone();
                    let r = f(a, "radius").unwrap_or(0.03);
                    let n = m.verts.len();
                    let xf = doc.scene.object(src).unwrap().xf;
                    let id = doc.scene.add_object(&nm, ObjectData::PointCloud(v5::modeling::PointCloud { points: m.verts.clone(), radius: vec![r; n], colors: m.colors.clone() }));
                    let o = doc.scene.object_mut(id).unwrap();
                    o.xf = xf;
                    o.materials = vec![0];
                    Ok(json!({"created": o.name, "points": n}))
                }
                _ => {
                    let id = find(doc, &nm)?;
                    match &doc.scene.object(id).unwrap().data {
                        ObjectData::PointCloud(p) => Ok(json!({"points": p.points.len()})),
                        _ => Err("not a point cloud".into()),
                    }
                }
            }
        }
        "lattice" => {
            let nm = s(a, "name").unwrap_or("Lattice").to_string();
            match s(a, "action").unwrap_or("") {
                "add" => {
                    let r = a.get("resolution").and_then(|x| x.as_array()).map(|v| [v.first().and_then(|x| x.as_u64()).unwrap_or(2) as usize, v.get(1).and_then(|x| x.as_u64()).unwrap_or(2) as usize, v.get(2).and_then(|x| x.as_u64()).unwrap_or(2) as usize]).unwrap_or([3, 3, 3]);
                    let id = doc.scene.add_object(&nm, ObjectData::Lattice(v5::modeling::Lattice::new(r)));
                    let o = doc.scene.object_mut(id).unwrap();
                    if let Some(l) = v3(a, "location") {
                        o.xf.loc = l;
                    }
                    if let Some(sc) = v3(a, "scale") {
                        o.xf.scale = sc;
                    }
                    Ok(json!({"created": o.name}))
                }
                "set_point" => {
                    let id = find(doc, &nm)?;
                    let o = doc.scene.object_mut(id).unwrap();
                    let ObjectData::Lattice(l) = &mut o.data else { return Err("not a lattice".into()) };
                    let k = match a.get("ijk").and_then(|x| x.as_array()) {
                        Some(v) => l.idx(v.first().and_then(|x| x.as_u64()).unwrap_or(0) as usize, v.get(1).and_then(|x| x.as_u64()).unwrap_or(0) as usize, v.get(2).and_then(|x| x.as_u64()).unwrap_or(0) as usize),
                        None => i(a, "index").ok_or("index or ijk required")? as usize,
                    };
                    if k >= l.points.len() {
                        return Err("bad point".into());
                    }
                    l.points[k] = v3(a, "position").ok_or("position required")?;
                    Ok(json!({"point": k}))
                }
                "bind" => {
                    let lid = find(doc, &nm)?;
                    let t = find(doc, s(a, "target").ok_or("target required")?)?;
                    let o = doc.scene.object_mut(t).unwrap();
                    o.modifiers.push(ModifierEntry::new(Modifier::Lattice { object: lid }));
                    Ok(json!({"modifiers": o.modifiers.iter().map(|m| m.kind.name()).collect::<Vec<_>>()}))
                }
                x => Err(format!("unknown action '{x}'")),
            }
        }
        "separate" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let ids = v5::modeling::separate(&mut doc.scene, id, s(a, "mode").unwrap_or("selected"))?;
            Ok(json!({"created": ids.iter().filter_map(|&i| doc.scene.object(i)).map(|o| o.name.clone()).collect::<Vec<_>>()}))
        }
        "uv_pack" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let m = mesh_mut(doc, id)?;
            let eff = v5::modeling::pack_islands_rotated(m, f(a, "margin").unwrap_or(0.01), b(a, "rotate").unwrap_or(true), i(a, "tiles").unwrap_or(1).clamp(1, 10) as u32);
            Ok(json!({"efficiency": eff, "tiles": v5::modeling::udim_tiles_used(m)}))
        }
        _ => Err(format!("unknown command {cmd}")),
    }
}

fn fluid_cmd(doc: &mut Doc, a: &Value) -> Result<Value, String> {
    use v5::fluid::*;
    let id = find(doc, s(a, "name").unwrap_or(""))?;
    let action = s(a, "action").unwrap_or("info");
    match action {
        "domain" => {
            let kind = if s(a, "kind") == Some("liquid") { DomainKind::Liquid } else { DomainKind::Smoke };
            let mut fs = FluidSettings::domain(kind, i(a, "resolution").unwrap_or(32) as usize);
            if let FluidSettings::Domain { vorticity, dissolve, .. } = &mut fs {
                *vorticity = f(a, "vorticity").unwrap_or(*vorticity);
                *dissolve = f(a, "dissolve").unwrap_or(*dissolve);
            }
            v5::forces::ext_mut(doc.scene.object_mut(id).unwrap()).fluid = Some(fs);
            Ok(json!({"domain": format!("{kind:?}")}))
        }
        "flow" => {
            let kind = match s(a, "flow_type").unwrap_or("smoke") {
                "fire" => FlowKind::Fire,
                "both" => FlowKind::Both,
                "liquid" => FlowKind::Liquid,
                _ => FlowKind::Smoke,
            };
            let mode = if s(a, "mode") == Some("geometry") { FlowMode::Geometry } else { FlowMode::Inflow };
            v5::forces::ext_mut(doc.scene.object_mut(id).unwrap()).fluid = Some(FluidSettings::Flow { kind, mode, density: f(a, "density").unwrap_or(1.0), temperature: f(a, "temperature").unwrap_or(1.0), fuel: f(a, "fuel").unwrap_or(1.0), velocity: v3(a, "velocity").unwrap_or(Vec3::ZERO) });
            Ok(json!({"flow": format!("{kind:?}"), "mode": format!("{mode:?}")}))
        }
        "effector" => {
            v5::forces::ext_mut(doc.scene.object_mut(id).unwrap()).fluid = Some(FluidSettings::Effector);
            Ok(json!({"effector": true}))
        }
        "remove" => {
            if let Some(e) = doc.scene.object_mut(id).unwrap().ext5.as_mut() {
                e.fluid = None;
                e.caches.smoke = None;
                e.caches.liquid = None;
            }
            Ok(json!({"removed": true}))
        }
        "bake" => {
            let (fs, fe) = frames(doc, a);
            if fe - fs > 1000 {
                return Err("bake at most 1000 frames at once".into());
            }
            v5::fluid::bake_domain(&mut doc.scene, id, fs, fe)
        }
        "export_sequence" => {
            let o = doc.scene.object(id).unwrap();
            let liq = o.ext5.as_ref().and_then(|e| e.caches.liquid.clone()).ok_or("nothing baked: fluid{action:bake} first")?;
            let prefix = s(a, "path_prefix").unwrap_or("liquid").to_string();
            let mut files = vec![];
            for (fr, m) in liq.iter() {
                let mut sc = crate::scene::Scene::default();
                sc.objects.clear();
                let oid = sc.add_object("Liquid", ObjectData::Mesh(m.clone()));
                sc.object_mut(oid).unwrap().materials = vec![0];
                let (obj, _) = crate::io_obj::export_obj(&sc, &Default::default(), "liquid.mtl").map_err(|e| e.to_string())?;
                let path = doc.resolve(&format!("{prefix}_{fr:04}.obj"));
                if let Some(d) = path.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                std::fs::write(&path, obj).map_err(|e| e.to_string())?;
                files.push(path.display().to_string());
            }
            Ok(json!({"files": files.len(), "first": files.first(), "last": files.last()}))
        }
        _ => {
            let o = doc.scene.object(id).unwrap();
            let e = o.ext5.as_ref();
            Ok(json!({
                "settings": e.and_then(|e| e.fluid.as_ref()).map(|f| serde_json::to_value(f).unwrap_or_default()),
                "smoke_frames": e.and_then(|e| e.caches.smoke.as_ref()).map(|c| c.frames.len()),
                "liquid_frames": e.and_then(|e| e.caches.liquid.as_ref()).map(|c| c.len()),
            }))
        }
    }
}

fn hair_cmd(doc: &mut Doc, a: &Value) -> Result<Value, String> {
    let id = find(doc, s(a, "name").unwrap_or(""))?;
    let action = s(a, "action").unwrap_or("info");
    let mesh = doc.scene.object(id).and_then(|o| o.mesh()).cloned().ok_or("hair needs a mesh object")?;
    match action {
        "add" | "set" => {
            let o = doc.scene.object_mut(id).unwrap();
            let e = v5::forces::ext_mut(o);
            let mut h = if action == "set" { e.hair.clone().unwrap_or_default() } else { v5::hair::HairSystem::default() };
            macro_rules! uz { ($k:literal, $f:expr) => { if let Some(x) = i(a, $k) { $f = x.max(0) as _; } }; }
            macro_rules! fl { ($k:literal, $f:expr) => { if let Some(x) = f(a, $k) { $f = x; } }; }
            uz!("count", h.count);
            uz!("segments", h.segments);
            uz!("children", h.children);
            uz!("material_slot", h.material_slot);
            uz!("seed", h.seed);
            fl!("length", h.length);
            fl!("child_radius", h.child_radius);
            fl!("clump", h.clump);
            fl!("roughness", h.roughness);
            fl!("thickness_root", h.thickness_root);
            fl!("thickness_tip", h.thickness_tip);
            fl!("stiffness", h.stiffness);
            fl!("damping", h.damping);
            if let Some(d) = b(a, "dynamics") {
                h.dynamics = d;
            }
            h.count = h.count.min(100_000);
            h.children = h.children.min(64);
            let n = h.generate(&mesh);
            e.hair = Some(h);
            e.caches.hair = None;
            Ok(json!({"guides": n}))
        }
        "generate" => {
            let e = v5::forces::ext_mut(doc.scene.object_mut(id).unwrap());
            let h = e.hair.as_mut().ok_or("no hair system: hair{action:add}")?;
            Ok(json!({"guides": h.generate(&mesh)}))
        }
        "comb" => {
            let e = v5::forces::ext_mut(doc.scene.object_mut(id).unwrap());
            let h = e.hair.as_mut().ok_or("no hair system")?;
            let n = h.comb(&mesh, v3(a, "center").unwrap_or(Vec3::ZERO), f(a, "radius").unwrap_or(1.0), v3(a, "direction").unwrap_or(Vec3::X), f(a, "strength").unwrap_or(0.7));
            e.caches.hair = None;
            Ok(json!({"combed": n}))
        }
        "bake" => {
            let (fs, fe) = frames(doc, a);
            let t = std::time::Instant::now();
            let c = v5::hair::bake_hair(&doc.scene, id, fs, fe.min(fs + 1000))?;
            let n = c.len();
            v5::forces::ext_mut(doc.scene.object_mut(id).unwrap()).caches.hair = Some(std::sync::Arc::new(c));
            Ok(json!({"frames": n, "ms": t.elapsed().as_millis() as u64}))
        }
        "free" => {
            if let Some(e) = doc.scene.object_mut(id).unwrap().ext5.as_mut() {
                e.caches.hair = None;
            }
            Ok(json!({"freed": true}))
        }
        "remove" => {
            if let Some(e) = doc.scene.object_mut(id).unwrap().ext5.as_mut() {
                e.hair = None;
                e.caches.hair = None;
            }
            Ok(json!({"removed": true}))
        }
        "to_mesh" => {
            let o = doc.scene.object(id).unwrap().clone();
            let hm = v5::hair::hair_mesh_for(&o, &mesh, doc.scene.frame).ok_or("no hair")?;
            let n = hm.faces.len();
            let nid = doc.scene.add_object(&format!("{}_Hair", o.name), ObjectData::Mesh(hm));
            let no = doc.scene.object_mut(nid).unwrap();
            no.xf = o.xf;
            no.parent = o.parent;
            no.materials = o.materials.clone();
            Ok(json!({"created": no.name, "faces": n}))
        }
        _ => {
            let o = doc.scene.object(id).unwrap();
            let h = o.ext5.as_ref().and_then(|e| e.hair.as_ref()).ok_or("no hair system")?;
            Ok(json!({"guides": h.guides.len(), "children": h.children, "strands": h.guides.len() * (h.children + 1), "baked_frames": o.ext5.as_ref().and_then(|e| e.caches.hair.as_ref()).map(|c| c.len())}))
        }
    }
}

fn compositor_cmd(doc: &mut Doc, a: &Value) -> Result<Value, String> {
    use v5::compositor::*;
    let action = s(a, "action").unwrap_or("get");
    let tree = doc.scene.compositor.get_or_insert_with(CompTree::default);
    match action {
        "enable" => tree.enabled = true,
        "disable" => tree.enabled = false,
        "reset" => *tree = CompTree::default(),
        "add_node" => {
            let mut k = CompKind::parse(s(a, "type").unwrap_or("")).ok_or("unknown compositor node type")?;
            if let Some(st) = a.get("settings") {
                k = apply_settings(k, st)?;
            }
            let n = tree.add(k, [200.0 + 40.0 * tree.nodes.len() as f32, 80.0]);
            let mut out = tree.to_json();
            out["node"] = json!(n);
            return Ok(out);
        }
        "remove_node" => tree.remove(i(a, "node").ok_or("node required")? as u32),
        "link" => tree.link(i(a, "from").ok_or("from required")? as u32, s(a, "from_socket").unwrap_or("Image"), i(a, "to").ok_or("to required")? as u32, s(a, "to_socket").unwrap_or("Image"))?,
        "set" => {
            let id = i(a, "node").ok_or("node required")? as u32;
            let st = a.get("settings").ok_or("settings required")?;
            let n = tree.nodes.iter_mut().find(|n| n.id == id).ok_or("no such node")?;
            n.kind = apply_settings(n.kind.clone(), st)?;
        }
        "preset" => {
            let mut t = CompTree { enabled: true, nodes: vec![], links: vec![], next_id: 0 };
            let rl = t.add(CompKind::RenderLayers, [0.0, 0.0]);
            let c = t.add(CompKind::Composite, [800.0, 0.0]);
            match s(a, "preset").unwrap_or("bloom") {
                "bloom" => {
                    let g = t.add(CompKind::Glare { threshold: 0.8, size: 6.0, strength: 0.8 }, [300.0, 0.0]);
                    t.link(rl, "Image", g, "Image")?;
                    t.link(g, "Image", c, "Image")?;
                }
                "denoise" => {
                    let d = t.add(CompKind::Denoise, [300.0, 0.0]);
                    t.link(rl, "Image", d, "Image")?;
                    t.link(d, "Image", c, "Image")?;
                }
                "grade" => {
                    let e = t.add(CompKind::Exposure { stops: 0.3 }, [250.0, 0.0]);
                    let cb = t.add(CompKind::ColorBalance { lift: [0.02, 0.0, 0.04], gamma: [1.0, 1.0, 1.05], gain: [1.08, 1.02, 0.95] }, [500.0, 0.0]);
                    t.link(rl, "Image", e, "Image")?;
                    t.link(e, "Image", cb, "Image")?;
                    t.link(cb, "Image", c, "Image")?;
                }
                p => return Err(format!("unknown preset '{p}' (bloom, denoise, grade)")),
            }
            *tree = t;
        }
        "render" => {
            let t = tree.clone();
            let w = i(a, "width").unwrap_or(320).clamp(8, 4096) as u32;
            let h = i(a, "height").unwrap_or(240).clamp(8, 4096) as u32;
            let ev = crate::eval::evaluate(&doc.scene, None, true);
            let img = v5::render5::render_composited(&ev, &crate::render::RenderSettings { width: w, height: h, ..Default::default() }, &t)?;
            let path = doc.resolve(s(a, "path").unwrap_or("composite.png"));
            std::fs::write(&path, img.to_png()).map_err(|e| e.to_string())?;
            return Ok(json!({"path": path.display().to_string(), "width": w, "height": h}));
        }
        _ => {}
    }
    Ok(doc.scene.compositor.as_ref().unwrap().to_json())
}

fn apply_settings(k: v5::compositor::CompKind, st: &Value) -> Result<v5::compositor::CompKind, String> {
    use v5::compositor::*;
    let g = |name: &str| st.get(name).and_then(|x| x.as_f64()).map(|x| x as f32);
    let c3 = |name: &str| st.get(name).and_then(vec3_of).map(|v| v.to_array());
    Ok(match k {
        CompKind::Image { image } => CompKind::Image { image: st.get("image").and_then(|x| x.as_u64()).map(|x| x as usize).unwrap_or(image) },
        CompKind::Blur { size } => CompKind::Blur { size: g("size").unwrap_or(size) },
        CompKind::Glare { threshold, size, strength } => CompKind::Glare { threshold: g("threshold").unwrap_or(threshold), size: g("size").unwrap_or(size), strength: g("strength").unwrap_or(strength) },
        CompKind::ColorBalance { lift, gamma, gain } => CompKind::ColorBalance { lift: c3("lift").unwrap_or(lift), gamma: c3("gamma").unwrap_or(gamma), gain: c3("gain").unwrap_or(gain) },
        CompKind::Curves { black, white, gamma } => CompKind::Curves { black: c3("black").unwrap_or(black), white: c3("white").unwrap_or(white), gamma: g("gamma").unwrap_or(gamma) },
        CompKind::Exposure { stops } => CompKind::Exposure { stops: g("stops").or(g("exposure")).unwrap_or(stops) },
        CompKind::Mix { mode, fac } => CompKind::Mix {
            mode: match st.get("mode").and_then(|x| x.as_str()) {
                Some("add") => MixKind::Add,
                Some("multiply") => MixKind::Multiply,
                Some("screen") => MixKind::Screen,
                Some("subtract") => MixKind::Subtract,
                Some("mix") => MixKind::Mix,
                _ => mode,
            },
            fac: g("fac").unwrap_or(fac),
        },
        CompKind::AlphaOver { fac } => CompKind::AlphaOver { fac: g("fac").unwrap_or(fac) },
        CompKind::Cryptomatte { objects } => CompKind::Cryptomatte { objects: st.get("objects").and_then(|x| x.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or(objects) },
        other => other,
    })
}

// ---------------------------------------------------------------- hooks used by the 0.1–0.4 commands

/// Parameters for the 0.5.0 modifiers in `add_modifier` (targets resolved by name).
pub fn modifier5(doc: &Doc, ty: &str, p: &Value) -> Result<Option<Modifier>, String> {
    Ok(Some(match ty {
        "shrinkwrap" => Modifier::Shrinkwrap { target: find(doc, s(p, "target").or(s(p, "object")).ok_or("shrinkwrap needs params.target")?)?, offset: f(p, "offset").unwrap_or(0.0), project: s(p, "mode") == Some("project") || b(p, "project").unwrap_or(false) },
        "lattice" => Modifier::Lattice { object: find(doc, s(p, "object").ok_or("lattice needs params.object")?)? },
        "data_transfer" | "datatransfer" => Modifier::DataTransfer { object: find(doc, s(p, "object").ok_or("data_transfer needs params.object")?)?, colors: b(p, "colors").unwrap_or(true), uvs: b(p, "uvs").unwrap_or(false) },
        "remesh" => Modifier::Remesh { voxel: f(p, "voxel_size").unwrap_or(0.1).max(0.002), blocks: s(p, "mode") == Some("blocks"), smooth: i(p, "smooth").unwrap_or(0) as usize },
        "displace" => {
            let tex = match s(p, "texture") {
                Some("none") => None,
                Some(t) => v5::shade::ProcTex::parse(t, f(p, "scale").unwrap_or(2.0)),
                None => v5::shade::ProcTex::parse("noise", f(p, "scale").unwrap_or(2.0)),
            };
            Modifier::Displace { strength: f(p, "strength").unwrap_or(0.2), mid: f(p, "midlevel").unwrap_or(0.5), tex, axis: match s(p, "direction") { Some("x") => 1, Some("y") => 2, Some("z") => 3, _ => 0 } }
        }
        "screw" => Modifier::Screw { angle_deg: f(p, "angle").unwrap_or(360.0), steps: i(p, "steps").unwrap_or(16).clamp(1, 512) as usize, axis: match s(p, "axis") { Some("x") => 0, Some("y") => 1, _ => 2 }, offset: f(p, "screw_offset").unwrap_or(0.0) },
        "wireframe" => Modifier::Wireframe { thickness: f(p, "thickness").unwrap_or(0.02) },
        "ocean" => {
            let mut o = v5::ocean::OceanSettings::default();
            o.size = f(p, "size").unwrap_or(o.size);
            o.resolution = i(p, "resolution").map(|x| x as u32).unwrap_or(o.resolution).clamp(4, 9);
            o.wind_speed = f(p, "wind_speed").unwrap_or(o.wind_speed);
            o.wind_dir = f(p, "wind_direction_deg").map(|d| d.to_radians()).unwrap_or(o.wind_dir);
            o.wave_scale = f(p, "wave_scale").unwrap_or(o.wave_scale);
            o.choppiness = f(p, "choppiness").unwrap_or(o.choppiness);
            o.seed = i(p, "seed").map(|x| x as u32).unwrap_or(o.seed);
            o.time_scale = f(p, "time_scale").unwrap_or(o.time_scale);
            Modifier::Ocean { settings: o }
        }
        _ => return Ok(None),
    }))
}

/// 0.5.0 constraint types for `add_constraint`.
pub fn add_constraint5(doc: &mut Doc, id: u64, ty: &str, tgt: Option<u64>, p: &Value) -> Result<Value, String> {
    use v5::anim5::Constraint5 as C;
    let infl = f(p, "influence").unwrap_or(1.0);
    let need = || tgt.ok_or_else(|| "target required".to_string());
    let deg = std::f32::consts::PI / 180.0;
    let c = match ty {
        "child_of" => {
            let t = need()?;
            let tw = doc.scene.world_matrix(t);
            C::ChildOf { target: t, inverse: tw.inverse(), influence: infl }
        }
        "damped_track" => C::DampedTrack { target: need()?, influence: infl },
        "stretch_to" => {
            let t = need()?;
            let d = doc.scene.world_matrix(t).transform_point3(Vec3::ZERO).distance(doc.scene.world_matrix(id).transform_point3(Vec3::ZERO));
            C::StretchTo { target: t, rest_length: f(p, "rest_length").unwrap_or(d), volume: b(p, "volume").unwrap_or(true), influence: infl }
        }
        "copy_transforms" => C::CopyTransforms { target: need()?, influence: infl },
        "limit_rotation" => C::LimitRotation { min: v3(p, "min").map(|v| v * deg).unwrap_or(Vec3::splat(-1e9)), max: v3(p, "max").map(|v| v * deg).unwrap_or(Vec3::splat(1e9)), use_axis: [true; 3] },
        "limit_scale" => C::LimitScale { min: v3(p, "min").unwrap_or(Vec3::splat(0.0)), max: v3(p, "max").unwrap_or(Vec3::splat(1e9)) },
        "floor" => C::Floor { target: need()?, offset: f(p, "offset").unwrap_or(0.0) },
        "follow_path" => C::FollowPath { target: need()?, start: f(p, "start").unwrap_or(doc.scene.frame_start as f32), duration: f(p, "duration").unwrap_or((doc.scene.frame_end - doc.scene.frame_start).max(1) as f32), follow: b(p, "follow").unwrap_or(true), offset: f(p, "offset").unwrap_or(0.0) },
        t => return Err(format!("unknown constraint '{t}' (copy_location, copy_rotation, copy_scale, track_to, limit_location, ik, child_of, damped_track, stretch_to, copy_transforms, limit_rotation, limit_scale, floor, follow_path)")),
    };
    doc.scene.object_mut(id).unwrap().constraints5.push(c);
    Ok(json!({"ok": true}))
}

/// 0.5.0 edit-mode ops for `edit_mesh`.
pub fn edit_op5(m: &mut crate::mesh::Mesh, op: &str, p: &Value) -> Result<Value, String> {
    Ok(match op {
        "edge_slide" => json!(v5::modeling::edge_slide(m, f(p, "factor").unwrap_or(0.5))),
        "vertex_slide" => json!(v5::modeling::vertex_slide(m, v3(p, "direction").unwrap_or(Vec3::X), f(p, "factor").unwrap_or(0.5))),
        "dissolve" | "dissolve_verts" | "dissolve_edges" | "dissolve_faces" => {
            let mode = match op {
                "dissolve_verts" => "verts",
                "dissolve_edges" => "edges",
                "dissolve_faces" => "faces",
                _ => s(p, "mode").unwrap_or("edges"),
            };
            json!(v5::modeling::dissolve(m, mode)?)
        }
        "grid_fill" => json!(v5::modeling::grid_fill(m, i(p, "span").map(|x| x as usize))?),
        "rip" => json!(v5::modeling::rip(m, v3(p, "direction").unwrap_or(Vec3::X))),
        _ => return Err(format!("unknown edit op '{op}'")),
    })
}

/// Extra geometry-nodes actions: node groups and zone bodies.
pub fn geonodes_extra(tree: &mut crate::geonodes::GeoTree, action: &str, a: &Value, build: &dyn Fn(&Value) -> Result<crate::geonodes::GeoTree, String>) -> Result<(), String> {
    use crate::geonodes::GeoNodeKind;
    match action {
        "set_group" => {
            let name = s(a, "group").ok_or("group (name) required")?.to_string();
            let g = build(a.get("graph").ok_or("graph required")?)?;
            tree.groups.insert(name, g);
            crate::geonodes::clear_sim_cache();
            Ok(())
        }
        "remove_group" => {
            tree.groups.remove(s(a, "group").ok_or("group required")?);
            Ok(())
        }
        "set_zone_body" => {
            let n = i(a, "node").ok_or("node required")? as u32;
            let g = build(a.get("graph").ok_or("graph required")?)?;
            let node = tree.node_mut(n).ok_or("no such node")?;
            match &mut node.kind {
                GeoNodeKind::Repeat { body } | GeoNodeKind::Simulation { body } => **body = g,
                _ => return Err("set_zone_body needs a Repeat or Simulation node".into()),
            }
            crate::geonodes::clear_sim_cache();
            Ok(())
        }
        _ => Err(format!("unknown geometry_nodes action '{action}'")),
    }
}
