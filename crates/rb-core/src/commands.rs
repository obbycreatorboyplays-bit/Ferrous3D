//! JSON command layer shared by the MCP server, the Python `rb` module and the AI chat.
use crate::anim::{Channel, Interp};
use crate::mesh::Mesh;
use crate::modifiers::{Modifier, ModifierEntry};
use crate::project::History;
use crate::scene::*;
use glam::{Mat4, Quat, Vec3};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct Doc {
    pub scene: Scene,
    pub history: History,
    pub docs_dir: PathBuf,
    pub dirty: bool,
    /// View matrix of the interactive viewport (for `screenshot`).
    pub viewport_view: Option<Mat4>,
    pub log: Vec<String>,
}

impl Doc {
    pub fn new(docs_dir: PathBuf) -> Self {
        Doc { scene: Scene::startup(), history: History::new(), docs_dir, dirty: false, viewport_view: None, log: vec![] }
    }
    pub fn resolve(&self, p: &str) -> PathBuf {
        let path = Path::new(p);
        if path.is_absolute() { path.to_path_buf() } else { self.docs_dir.join(path) }
    }
    pub fn checkpoint(&mut self, label: &str) {
        let s = self.scene.clone();
        self.history.push(label, &s);
        self.dirty = true;
    }
}

/// 0.4.0: set by the MCP layer so `connected_ais` can list the connected AI clients.
pub use crate::commands_v4::CLIENTS_HOOK;

pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

pub fn tool_specs() -> Vec<ToolSpec> {
    let mut v = tool_specs_v3();
    v.extend(crate::commands_v4::specs());
    v.extend(crate::commands_v5::specs());
    v
}

fn tool_specs_v3() -> Vec<ToolSpec> {
    let v3 = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
    let name = json!({"type": "string", "description": "object name"});
    vec![
        ToolSpec { name: "list_objects", description: "List all objects with type, transform, triangle count and modifiers.", schema: obj(json!({}), &[]) },
        ToolSpec { name: "scene_info", description: "Scene summary: frame range, fps, units, totals, active/selected objects.", schema: obj(json!({}), &[]) },
        ToolSpec { name: "get_object", description: "Details of one object (mesh stats, materials, modifiers, bones, constraints).", schema: obj(json!({"name": name}), &["name"]) },
        ToolSpec { name: "create_primitive", description: "Add a primitive mesh: cube, sphere, ico_sphere, cylinder, plane, cone, torus, grid, monkey-free.", schema: obj(json!({"type": {"type": "string", "enum": ["cube","sphere","ico_sphere","cylinder","plane","cone","torus","grid"]}, "name": {"type": "string"}, "size": {"type": "number"}, "segments": {"type": "integer"}, "location": v3}), &["type"]) },
        ToolSpec { name: "create_mesh", description: "Create a mesh from vertices [[x,y,z],...] and faces [[i,j,k,...],...] (Z-up).", schema: obj(json!({"name": {"type":"string"}, "vertices": {"type":"array"}, "faces": {"type":"array"}}), &["vertices","faces"]) },
        ToolSpec { name: "delete_object", description: "Delete an object.", schema: obj(json!({"name": name}), &["name"]) },
        ToolSpec { name: "duplicate_object", description: "Duplicate an object.", schema: obj(json!({"name": name}), &["name"]) },
        ToolSpec { name: "select", description: "Select objects by name (first becomes active).", schema: obj(json!({"names": {"type":"array","items":{"type":"string"}}}), &["names"]) },
        ToolSpec { name: "transform", description: "Set (or add, with relative=true) location, rotation in degrees (XYZ euler) and scale.", schema: obj(json!({"name": name, "location": v3, "rotation_deg": v3, "scale": v3, "relative": {"type":"boolean"}}), &["name"]) },
        ToolSpec { name: "parent", description: "Parent child to parent (keeps world transform). Empty parent clears.", schema: obj(json!({"child": {"type":"string"}, "parent": {"type":"string"}}), &["child"]) },
        ToolSpec { name: "edit_mesh", description: "Edit-mode op on a mesh. op: select_all, deselect_all, select_verts{indices}, select_faces{indices}, select_linked, translate{offset}, rotate{axis,angle_deg}, scale{factor}, extrude{distance}, inset{thickness,depth,region (true = inset the selection as one region; thickness is then a distance)}, bevel{width,segments,profile (0.5 round),vertex_only}, loop_cut{edge:[a,b],cuts}, merge, remove_doubles{distance}, delete{mode:verts|edges|faces}, subdivide{cuts}, smooth{factor,iterations}, triangulate, fill, bridge, spin{angle_deg,steps,axis,center}, bisect{point,normal}, knife{point,normal} (straight cut through), knife_path{points:[[x,y,z]...] (object space, along the drawn path), eye:[x,y,z] (camera position, object space; omit for orthographic and give view_dir)}, flip_normals, shade_smooth, shade_flat, auto_smooth{angle}, duplicate, mark_seam, clear_seam; 0.5.0: edge_slide{factor -1..1}, vertex_slide{direction,factor}, dissolve{mode: verts|edges|faces}, grid_fill{span}, rip{direction}. Selection persists between calls.", schema: obj(json!({"name": name, "op": {"type":"string"}, "params": {"type":"object"}}), &["name","op"]) },
        ToolSpec { name: "add_modifier", description: "Add modifier: mirror, subsurf, array, solidify, boolean{object,operation}, decimate, bevel, armature{object}, triangulate, smooth, weld; 0.5.0: remesh{voxel_size,mode,smooth}, shrinkwrap{target,offset,mode:nearest|project}, displace{strength,midlevel,texture:noise|voronoi|...|none,scale,direction:normal|x|y|z}, lattice{object}, screw{angle,steps,axis,screw_offset}, wireframe{thickness}, data_transfer{object,colors,uvs}, ocean{size,resolution 4-9,wind_speed,wind_direction_deg,wave_scale,choppiness,seed,time_scale}. Params override defaults.", schema: obj(json!({"name": name, "type": {"type":"string"}, "params": {"type":"object"}}), &["name","type"]) },
        ToolSpec { name: "remove_modifier", description: "Remove modifier by index.", schema: obj(json!({"name": name, "index": {"type":"integer"}}), &["name","index"]) },
        ToolSpec { name: "apply_modifier", description: "Apply (bake) modifier by index into the mesh.", schema: obj(json!({"name": name, "index": {"type":"integer"}}), &["name","index"]) },
        ToolSpec { name: "set_material", description: "Create/update the object's material (PBR).", schema: obj(json!({"name": name, "material_name": {"type":"string"}, "color": {"type":"array"}, "metallic": {"type":"number"}, "roughness": {"type":"number"}, "emission": v3, "emission_strength": {"type":"number"}, "slot": {"type":"integer"}}), &["name"]) },
        ToolSpec { name: "assign_material_to_selection", description: "Assign material slot index to the selected faces of a mesh.", schema: obj(json!({"name": name, "slot": {"type":"integer"}}), &["name","slot"]) },
        ToolSpec { name: "load_texture", description: "Load an image file (png/jpg, path relative to Documents) as base_color/normal/emission texture of the object's material.", schema: obj(json!({"name": name, "path": {"type":"string"}, "channel": {"type":"string","enum":["base_color","normal","emission","metal_rough"]}}), &["name","path"]) },
        ToolSpec { name: "uv_unwrap", description: "UV map the mesh: method smart, cube, cylinder, sphere, lscm (uses seams).", schema: obj(json!({"name": name, "method": {"type":"string"}}), &["name","method"]) },
        ToolSpec { name: "add_armature", description: "Create an armature from bones [{name, head:[x,y,z], tail:[x,y,z], parent?}].", schema: obj(json!({"name": {"type":"string"}, "bones": {"type":"array"}}), &["bones"]) },
        ToolSpec { name: "add_r15_rig", description: "Add a Roblox R15-compatible armature + blocky body template.", schema: obj(json!({}), &[]) },
        ToolSpec { name: "parent_with_weights", description: "Parent mesh to armature with automatic weights.", schema: obj(json!({"mesh": {"type":"string"}, "armature": {"type":"string"}}), &["mesh","armature"]) },
        ToolSpec { name: "pose_bone", description: "Set a pose bone's local location/rotation_deg/scale.", schema: obj(json!({"armature": {"type":"string"}, "bone": {"type":"string"}, "location": v3, "rotation_deg": v3, "scale": v3}), &["armature","bone"]) },
        ToolSpec { name: "add_keyframe", description: "Insert keyframes for object (or bone) channels at frame.", schema: obj(json!({"name": name, "frame": {"type":"number"}, "channels": {"type":"array","items":{"type":"string","enum":["location","rotation","scale"]}}, "bone": {"type":"string"}, "interpolation": {"type":"string","enum":["linear","bezier","constant"]}}), &["name","frame"]) },
        ToolSpec { name: "set_frame", description: "Set the current frame (evaluates animation).", schema: obj(json!({"frame": {"type":"number"}}), &["frame"]) },
        ToolSpec { name: "set_scene", description: "Set frame_start, frame_end, fps, units (meters|studs), world_color.", schema: obj(json!({"frame_start": {"type":"integer"}, "frame_end": {"type":"integer"}, "fps": {"type":"number"}, "units": {"type":"string"}}), &[]) },
        ToolSpec { name: "add_particles", description: "Add/replace a particle emitter on an object (rate, lifetime, velocity, normal_velocity, gravity, size_start, size_end, frame_start, frame_end, random, seed).", schema: obj(json!({"name": name, "params": {"type":"object"}}), &["name"]) },
        ToolSpec { name: "bake_particles", description: "Bake particles to animated mesh instances (exportable).", schema: obj(json!({"name": name, "max": {"type":"integer"}}), &["name"]) },
        ToolSpec { name: "decimate", description: "Destructive quadric decimation to ratio or target_tris.", schema: obj(json!({"name": name, "ratio": {"type":"number"}, "target_tris": {"type":"integer"}}), &["name"]) },
        ToolSpec { name: "generate_lods", description: "Create LOD copies (default ratios 0.5, 0.25, 0.1).", schema: obj(json!({"name": name, "ratios": {"type":"array"}}), &["name"]) },
        ToolSpec { name: "add_light", description: "Add a light: point, sun, spot.", schema: obj(json!({"type": {"type":"string"}, "energy": {"type":"number"}, "color": v3, "location": v3, "rotation_deg": v3}), &[]) },
        ToolSpec { name: "add_camera", description: "Add a camera and make it active.", schema: obj(json!({"location": v3, "rotation_deg": v3, "fov": {"type":"number"}}), &[]) },
        ToolSpec { name: "add_curve", description: "Add a bezier curve through points with optional bevel_depth (tube) / extrude / fill.", schema: obj(json!({"name": {"type":"string"}, "points": {"type":"array"}, "closed": {"type":"boolean"}, "bevel_depth": {"type":"number"}, "extrude": {"type":"number"}, "fill": {"type":"boolean"}}), &["points"]) },
        ToolSpec { name: "add_text", description: "Add an extruded 3D text object.", schema: obj(json!({"text": {"type":"string"}, "size": {"type":"number"}, "extrude": {"type":"number"}}), &["text"]) },
        ToolSpec { name: "add_constraint", description: "Add constraint: copy_location, copy_rotation, copy_scale, track_to, limit_location{min,max}, ik{bone,chain_len}; 0.5.0: child_of, damped_track, stretch_to{rest_length,volume}, copy_transforms, limit_rotation{min,max in degrees}, limit_scale{min,max}, floor{offset}, follow_path{start,duration,follow,offset} (target = a curve).", schema: obj(json!({"name": name, "type": {"type":"string"}, "target": {"type":"string"}, "params": {"type":"object"}}), &["name","type"]) },
        ToolSpec { name: "shape_key", description: "Shape keys: action add{key} (from current mesh), set{key,value}, list.", schema: obj(json!({"name": name, "action": {"type":"string"}, "key": {"type":"string"}, "value": {"type":"number"}}), &["name","action"]) },
        ToolSpec { name: "sculpt", description: "Apply sculpt dabs: brush draw|smooth|grab|inflate|crease|flatten at center (object space).", schema: obj(json!({"name": name, "brush": {"type":"string"}, "center": v3, "radius": {"type":"number"}, "strength": {"type":"number"}, "dabs": {"type":"integer"}, "dyntopo_detail": {"type":"number"}}), &["name","brush","center"]) },
        ToolSpec { name: "collection", description: "Collections: action add{collection}, move{name,collection}, list, hide{collection}, show{collection}.", schema: obj(json!({"action": {"type":"string"}, "collection": {"type":"string"}, "name": {"type":"string"}}), &["action"]) },
        ToolSpec { name: "nla", description: "NLA-lite: action push{name} (active action -> strip), list{name}, set_action{name,action_index}.", schema: obj(json!({"action": {"type":"string"}, "name": {"type":"string"}, "action_index": {"type":"integer"}, "start": {"type":"number"}}), &["action","name"]) },
        ToolSpec { name: "export", description: "Export to Documents: format glb, gltf, fbx, obj, rblend, usda (USD text: meshes, UsdPreviewSurface materials + textures, cameras, lights, hierarchy, animation as time samples).", schema: obj(json!({"format": {"type":"string"}, "path": {"type":"string"}, "selected_only": {"type":"boolean"}}), &["format","path"]) },
        ToolSpec { name: "import", description: "Import a file from Documents: .fbx (binary or ASCII: meshes, materials, UVs, skeleton, skin weights, animation), .glb/.gltf (incl. skins, animations, morph targets), .obj, .rblend, a Blender .blend (2.80–4.x, also zstd/gzip-compressed and the 5.x container: meshes, UVs, materials, packed textures, hierarchy, cameras, lights), a USD text file (.usda), or an image (.png/.jpg/.hdr/.exr).", schema: obj(json!({"path": {"type":"string"}}), &["path"]) },
        ToolSpec { name: "validate_roblox", description: "Check Roblox limits (20k tris/mesh, size, bones, textures).", schema: obj(json!({"selected_only": {"type":"boolean"}}), &[]) },
        ToolSpec { name: "export_for_roblox", description: "Validate and export FBX (default) or GLB in studs for Roblox Studio.", schema: obj(json!({"format": {"type":"string","enum":["fbx","glb"]}, "path": {"type":"string"}, "selected_only": {"type":"boolean"}}), &[]) },
        ToolSpec { name: "render", description: "Offscreen render from the active camera to PNG (returns base64 unless path given). engine raster (fast, shadows/AO) or path (path tracer, Cycles-lite); defaults come from render_settings.", schema: obj(json!({"width": {"type":"integer"}, "height": {"type":"integer"}, "path": {"type":"string"}, "engine": {"type":"string","enum":["raster","path"]}, "samples": {"type":"integer"}, "frame": {"type":"number"}}), &[]) },
        ToolSpec { name: "screenshot", description: "Screenshot of the viewport (same angle as the app's view) as base64 PNG.", schema: obj(json!({"width": {"type":"integer"}, "height": {"type":"integer"}}), &[]) },
        ToolSpec { name: "rigid_body", description: "Rigid body physics on an object. action add|set|remove; type active|passive; shape box|sphere|convex|mesh; mass, friction, restitution, linear_damping, angular_damping, kinematic (animated passive), velocity [x,y,z]. Then run physics{action:simulate}.", schema: obj(json!({"name": name, "action": {"type":"string","enum":["add","set","remove"]}, "type": {"type":"string","enum":["active","passive"]}, "shape": {"type":"string","enum":["box","sphere","convex","mesh"]}, "mass": {"type":"number"}, "friction": {"type":"number"}, "restitution": {"type":"number"}, "linear_damping": {"type":"number"}, "angular_damping": {"type":"number"}, "kinematic": {"type":"boolean"}, "velocity": v3}), &["name"]) },
        ToolSpec { name: "cloth", description: "Cloth simulation on a mesh (mass-spring/PBD). action add|set|remove; params mass, stiffness, shear, bending, damping, iterations, collision_distance, friction; pin: \"selected\" | \"top\" | [vertex indices] | \"none\". Collides with objects that have collision. Then physics{action:simulate}.", schema: obj(json!({"name": name, "action": {"type":"string","enum":["add","set","remove"]}, "pin": {}, "mass": {"type":"number"}, "stiffness": {"type":"number"}, "shear": {"type":"number"}, "bending": {"type":"number"}, "damping": {"type":"number"}, "iterations": {"type":"integer"}, "collision_distance": {"type":"number"}, "friction": {"type":"number"}}), &["name"]) },
        ToolSpec { name: "soft_body", description: "Soft body (lite): springs + shape matching (goal) + pressure. action add|set|remove; params mass, stiffness, bending, damping, goal 0..1, pressure 0..1, iterations, pin. Then physics{action:simulate}.", schema: obj(json!({"name": name, "action": {"type":"string","enum":["add","set","remove"]}, "pin": {}, "goal": {"type":"number"}, "pressure": {"type":"number"}, "stiffness": {"type":"number"}, "bending": {"type":"number"}, "damping": {"type":"number"}, "mass": {"type":"number"}, "iterations": {"type":"integer"}}), &["name"]) },
        ToolSpec { name: "collision", description: "Make an object a collider for cloth/soft bodies. action add|set|remove; shape mesh|box|sphere|convex; thickness; friction.", schema: obj(json!({"name": name, "action": {"type":"string","enum":["add","set","remove"]}, "shape": {"type":"string"}, "thickness": {"type":"number"}, "friction": {"type":"number"}}), &["name"]) },
        ToolSpec { name: "physics", description: "Scene physics. action simulate{frame_start,frame_end} runs rigid bodies, cloth and soft bodies into caches (played back on the timeline); bake_keyframes{step} turns rigid-body caches into keyframes; free clears caches; apply_soft{name,frame} freezes a cloth/soft shape; settings{gravity,substeps,iterations}; info.", schema: obj(json!({"action": {"type":"string","enum":["simulate","bake_keyframes","free","apply_soft","settings","info"]}, "frame_start": {"type":"integer"}, "frame_end": {"type":"integer"}, "step": {"type":"integer"}, "name": {"type":"string"}, "frame": {"type":"number"}, "gravity": v3, "substeps": {"type":"integer"}, "iterations": {"type":"integer"}}), &["action"]) },
        ToolSpec { name: "geometry_nodes", description: "Geometry nodes modifier. action add{preset?} | get | add_node{type,operation?,data_type?,inputs?,pos?} | remove_node{node} | link{from,from_socket,to,to_socket} | unlink{to,to_socket} | set_input{node,socket,value} | set_graph{graph:{nodes:[{id,type,operation?,inputs?}],links:[{from,from_socket?,to,to_socket?}]}} | preset{preset: scatter|wave|array_line|passthrough}. Node types: GroupInput, GroupOutput, MeshCube, MeshUvSphere, MeshIcoSphere, MeshCylinder, MeshCone, MeshGrid, MeshLine, Transform, SetPosition, JoinGeometry, InstanceOnPoints, DistributePointsOnFaces, RealizeInstances, MeshToPoints, Subdivide, SubdivisionSurface, ExtrudeMesh, MergeByDistance, Math, VectorMath, RandomValue, Position, Normal, Index, Value, Vector, CombineXyz, SeparateXyz; 0.5.0: CurveLine, CurveCircle, ResampleCurve, CurveToMesh, MeshToCurve, FillCurve, MeshBoolean (operation union|intersect|difference), VoxelRemesh, MeshToVolume, PointsToVolume, VolumeToMesh, DeleteGeometry, SeparateGeometry, Switch (operation field for a vector switch), Compare (operation lt|le|gt|ge|eq|ne), BooleanMath (and|or|not|nand|nor|xor|xnor), MapRange, NoiseTexture, VoronoiTexture, Raycast, GeometryProximity, SampleIndex, CaptureAttribute, StoreNamedAttribute (operation = attribute name; \"color\" becomes vertex colors), NamedAttribute (operation = name), SceneTime, Repeat (zone; body via set_zone_body{node, graph}, input Iterations), Simulation (zone cached per frame; body via set_zone_body), Group (operation = group name; groups via set_group{group, graph} / remove_group{group}). Returns the result's vertex/face counts.", schema: obj(json!({"name": name, "action": {"type":"string"}, "modifier": {"type":"integer"}, "preset": {"type":"string"}, "type": {"type":"string"}, "operation": {"type":"string"}, "data_type": {"type":"string"}, "inputs": {"type":"object"}, "pos": {"type":"array"}, "node": {"type":"integer"}, "from": {"type":"integer"}, "from_socket": {"type":"string"}, "to": {"type":"integer"}, "to_socket": {"type":"string"}, "socket": {"type":"string"}, "value": {}, "graph": {"type":"object"}}), &["name","action"]) },
        ToolSpec { name: "grease_pencil", description: "Grease pencil drawings. action add{name,location} | layer_add{layer} | layer_set{layer,visible,locked,opacity,active} | stroke{points:[[x,y,z(,pressure)]...],color:[r,g,b,a],thickness,layer?,frame?,cyclic?,fill?:[r,g,b,a]} | clear{layer?,frame?} | list | to_mesh.", schema: obj(json!({"name": {"type":"string"}, "action": {"type":"string"}, "layer": {"type":"string"}, "frame": {"type":"integer"}, "points": {"type":"array"}, "color": {"type":"array"}, "thickness": {"type":"number"}, "cyclic": {"type":"boolean"}, "fill": {"type":"array"}, "visible": {"type":"boolean"}, "locked": {"type":"boolean"}, "opacity": {"type":"number"}, "active": {"type":"boolean"}, "location": v3}), &["action"]) },
        ToolSpec { name: "world", description: "World lighting: color [r,g,b] (linear), hdri (equirect .hdr/.exr/PNG/JPG in Documents, or an image name), strength, rotation_deg, show_background, clear_hdri.", schema: obj(json!({"color": v3, "hdri": {"type":"string"}, "strength": {"type":"number"}, "rotation_deg": {"type":"number"}, "show_background": {"type":"boolean"}, "clear_hdri": {"type":"boolean"}}), &[]) },
        ToolSpec { name: "render_settings", description: "Render settings: engine raster|path, samples, bounces, shadows, ao, ao_distance, ao_samples, aa (1-3 supersampling). Returns the current settings.", schema: obj(json!({"engine": {"type":"string","enum":["raster","path"]}, "samples": {"type":"integer"}, "bounces": {"type":"integer"}, "shadows": {"type":"boolean"}, "ao": {"type":"boolean"}, "ao_distance": {"type":"number"}, "ao_samples": {"type":"integer"}, "aa": {"type":"integer"}}), &[]) },
        ToolSpec { name: "fcurve", description: "Graph editor: F-curves of an object's action. action list | insert{curve,frame,value} | set_key{curve,key,frame?,value?,interpolation?,handle_type? (auto_clamped|auto|vector|aligned|free)} | set_handle{curve,key,side:left|right,position:[frame,value]} | delete_key{curve,key} | extrapolation{curve? (all if omitted),mode:constant|linear|cyclic}.", schema: obj(json!({"name": name, "action": {"type":"string"}, "curve": {"type":"integer"}, "key": {"type":"integer"}, "frame": {"type":"number"}, "value": {"type":"number"}, "interpolation": {"type":"string"}, "handle_type": {"type":"string"}, "side": {"type":"string"}, "position": {"type":"array"}, "mode": {"type":"string"}}), &["name","action"]) },
        ToolSpec { name: "driver", description: "Drivers: channels computed from a Python expression each frame. action add{channel: location|rotation|scale|shape_key:<name>, index 0-2, expression, variables:[{name, object, channel: location|rotation|scale, index, world_space?} | {name, type:\"distance\", object, object2}]} | list | set{index,expression?,enabled?} | remove{index}. `frame` is always available; rotation is in radians; math functions work.", schema: obj(json!({"name": name, "action": {"type":"string"}, "channel": {"type":"string"}, "index": {"type":"integer"}, "expression": {"type":"string"}, "variables": {"type":"array"}, "enabled": {"type":"boolean"}}), &["name","action"]) },
        ToolSpec { name: "uv_edit", description: "UV editor. action select_all | select_none | select_faces{indices,extend?} | select_box{min:[u,v],max:[u,v],extend?} | select_at{uv:[u,v],radius?,extend?} | select_linked (whole islands) | transform{translate:[du,dv],rotate_deg,scale:[su,sv] or number,pivot?} | pin | unpin (pinned UVs stay put in LSCM unwrap) | stitch (merge split UVs of the same vertex) | pack{margin?,selected_only?} | info.", schema: obj(json!({"name": name, "action": {"type":"string"}, "indices": {"type":"array"}, "min": {"type":"array"}, "max": {"type":"array"}, "uv": {"type":"array"}, "radius": {"type":"number"}, "extend": {"type":"boolean"}, "translate": {"type":"array"}, "rotate_deg": {"type":"number"}, "scale": {}, "pivot": {"type":"array"}, "margin": {"type":"number"}, "selected_only": {"type":"boolean"}}), &["name","action"]) },
        ToolSpec { name: "undo", description: "Undo last change.", schema: obj(json!({}), &[]) },
        ToolSpec { name: "redo", description: "Redo.", schema: obj(json!({}), &[]) },
    ]
}

pub(crate) fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(|v| v.as_str())
}
pub(crate) fn f(a: &Value, k: &str) -> Option<f32> {
    a.get(k).and_then(|v| v.as_f64()).map(|x| x as f32)
}
pub(crate) fn i(a: &Value, k: &str) -> Option<i64> {
    a.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|x| x as i64)))
}
pub(crate) fn b(a: &Value, k: &str) -> Option<bool> {
    a.get(k).and_then(|v| v.as_bool())
}
pub(crate) fn v3(a: &Value, k: &str) -> Option<Vec3> {
    let arr = a.get(k)?.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some(Vec3::new(arr[0].as_f64()? as f32, arr[1].as_f64()? as f32, arr[2].as_f64()? as f32))
}
fn vf(a: &Value, k: &str) -> Option<Vec<f32>> {
    a.get(k)?.as_array().map(|arr| arr.iter().filter_map(|x| x.as_f64().map(|y| y as f32)).collect())
}

pub(crate) fn find(doc: &Doc, name: &str) -> Result<u64, String> {
    doc.scene.id_of(name).ok_or_else(|| format!("no object named '{name}'"))
}

pub fn object_summary(scene: &Scene, o: &Object) -> Value {
    let mut v = json!({
        "name": o.name,
        "type": o.data.kind(),
        "location": o.xf.loc.to_array(),
        "rotation_deg": (o.xf.rot * (180.0 / std::f32::consts::PI)).to_array(),
        "scale": o.xf.scale.to_array(),
        "parent": o.parent.and_then(|p| scene.object(p)).map(|p| p.name.clone()),
        "modifiers": o.modifiers.iter().map(|m| m.kind.name()).collect::<Vec<_>>(),
        "collection": scene.collections.get(o.collection).map(|c| c.name.clone()),
        "visible": o.visible,
    });
    if let Some(m) = o.mesh() {
        v["verts"] = json!(m.verts.len());
        v["faces"] = json!(m.faces.len());
        v["tris"] = json!(m.tri_count());
    }
    if let Some(a) = o.armature() {
        v["bones"] = json!(a.bones.iter().map(|b| b.name.clone()).collect::<Vec<_>>());
    }
    v
}

pub fn is_mutating(cmd: &str) -> bool {
    !matches!(cmd, "list_objects" | "scene_info" | "get_object" | "validate_roblox" | "render" | "screenshot" | "export" | "export_for_roblox" | "export_rustudio" | "connected_ais" | "undo" | "redo") && !crate::commands_v5::is_read_only(cmd)
}

pub fn execute(doc: &mut Doc, cmd: &str, a: &Value) -> Result<Value, String> {
    if is_mutating(cmd) && cmd != "set_frame" {
        doc.checkpoint(cmd);
    }
    let r = execute_inner(doc, cmd, a);
    if r.is_err() && is_mutating(cmd) && cmd != "set_frame" {
        // roll back the checkpoint so failed commands don't leave undo noise
        doc.history.undo(&mut doc.scene);
    }
    r
}

fn mesh_mut<'a>(doc: &'a mut Doc, name: &str) -> Result<&'a mut Mesh, String> {
    let id = find(doc, name)?;
    doc.scene.object_mut(id).unwrap().mesh_mut().ok_or_else(|| format!("'{name}' is not a mesh"))
}

fn execute_inner(doc: &mut Doc, cmd: &str, a: &Value) -> Result<Value, String> {
    let deg = std::f32::consts::PI / 180.0;
    match cmd {
        "list_objects" => Ok(json!(doc.scene.objects.iter().map(|o| object_summary(&doc.scene, o)).collect::<Vec<_>>())),
        "scene_info" => {
            let sc = &doc.scene;
            Ok(json!({
                "objects": sc.objects.len(), "total_tris": sc.total_tris(), "frame": sc.frame,
                "frame_start": sc.frame_start, "frame_end": sc.frame_end, "fps": sc.fps,
                "units": format!("{:?}", sc.units), "materials": sc.materials.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
                "images": sc.images.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
                "actions": sc.actions.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
                "collections": sc.collections.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
                "active": sc.active_object().map(|o| o.name.clone()),
                "selected": sc.selected.iter().filter_map(|&i| sc.object(i)).map(|o| o.name.clone()).collect::<Vec<_>>(),
            }))
        }
        "get_object" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let o = doc.scene.object(id).unwrap();
            let mut v = object_summary(&doc.scene, o);
            v["materials"] = json!(o.materials.iter().filter_map(|&m| doc.scene.materials.get(m)).map(|m| json!({"name": m.name, "color": m.base_color, "metallic": m.metallic, "roughness": m.roughness})).collect::<Vec<_>>());
            v["constraints"] = json!(o.constraints.len());
            if let Some(m) = o.mesh() {
                v["selected_verts"] = json!(m.selected_verts().len());
                v["shape_keys"] = json!(m.shape_keys.iter().map(|k| json!({"name": k.name, "value": k.value})).collect::<Vec<_>>());
                v["bounds"] = json!([m.bounds().0.to_array(), m.bounds().1.to_array()]);
            }
            Ok(v)
        }
        "create_primitive" => {
            let ty = s(a, "type").unwrap_or("cube").to_ascii_lowercase();
            let size = f(a, "size").unwrap_or(2.0);
            let seg = i(a, "segments").unwrap_or(32) as usize;
            let m = match ty.as_str() {
                "cube" => crate::primitives::cube(size),
                "sphere" | "uv_sphere" => crate::primitives::uv_sphere(size / 2.0, seg, (seg / 2).max(3)),
                "ico_sphere" | "icosphere" => crate::primitives::ico_sphere(size / 2.0, 2),
                "cylinder" => crate::primitives::cylinder(size / 2.0, size, seg),
                "cone" => crate::primitives::cone(size / 2.0, 0.0, size, seg),
                "plane" => crate::primitives::plane(size),
                "grid" => crate::primitives::grid(size, 10, 10),
                "torus" => crate::primitives::torus(size / 2.0, size / 8.0, seg, (seg / 2).max(3)),
                _ => return Err(format!("unknown primitive '{ty}'")),
            };
            let default_name = {
                let mut c = ty.chars();
                c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            };
            let id = doc.scene.add_object(s(a, "name").unwrap_or(&default_name), ObjectData::Mesh(m));
            let loc = v3(a, "location").unwrap_or(doc.scene.cursor);
            let o = doc.scene.object_mut(id).unwrap();
            o.xf.loc = loc;
            o.materials = vec![0];
            let name = o.name.clone();
            doc.scene.active = Some(id);
            doc.scene.selected = vec![id];
            Ok(json!({"created": name}))
        }
        "create_mesh" => {
            let verts: Vec<Vec3> = a.get("vertices").and_then(|v| v.as_array()).ok_or("vertices required")?.iter().filter_map(|p| {
                let p = p.as_array()?;
                Some(Vec3::new(p.first()?.as_f64()? as f32, p.get(1)?.as_f64()? as f32, p.get(2)?.as_f64()? as f32))
            }).collect();
            let faces: Vec<Vec<u32>> = a.get("faces").and_then(|v| v.as_array()).ok_or("faces required")?.iter().filter_map(|f| {
                Some(f.as_array()?.iter().filter_map(|x| x.as_u64().map(|y| y as u32)).collect::<Vec<u32>>())
            }).collect();
            if faces.iter().flatten().any(|&x| x as usize >= verts.len()) {
                return Err("face index out of range".into());
            }
            let mut m = Mesh::from_polys(verts, faces);
            crate::uv::smart_project(&mut m, 66.0, 0.02);
            let id = doc.scene.add_object(s(a, "name").unwrap_or("Mesh"), ObjectData::Mesh(m));
            doc.scene.object_mut(id).unwrap().materials = vec![0];
            doc.scene.active = Some(id);
            doc.scene.selected = vec![id];
            Ok(json!({"created": doc.scene.object(id).unwrap().name}))
        }
        "delete_object" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            doc.scene.remove_object(id);
            Ok(json!({"deleted": true}))
        }
        "duplicate_object" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let mut o = doc.scene.object(id).unwrap().clone();
            let nid = doc.scene.next_id;
            doc.scene.next_id += 1;
            o.id = nid;
            o.name = doc.scene.unique_name(&o.name);
            let name = o.name.clone();
            doc.scene.objects.push(o);
            doc.scene.active = Some(nid);
            doc.scene.selected = vec![nid];
            Ok(json!({"created": name}))
        }
        "select" => {
            let names: Vec<String> = a.get("names").and_then(|v| v.as_array()).map(|x| x.iter().filter_map(|y| y.as_str().map(String::from)).collect()).unwrap_or_default();
            let ids: Result<Vec<u64>, String> = names.iter().map(|n| find(doc, n)).collect();
            let ids = ids?;
            doc.scene.active = ids.first().copied();
            doc.scene.selected = ids;
            Ok(json!({"selected": names}))
        }
        "transform" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let rel = b(a, "relative").unwrap_or(false);
            let o = doc.scene.object_mut(id).unwrap();
            if let Some(l) = v3(a, "location") {
                o.xf.loc = if rel { o.xf.loc + l } else { l };
            }
            if let Some(r) = v3(a, "rotation_deg") {
                o.xf.rot = if rel { o.xf.rot + r * deg } else { r * deg };
            }
            if let Some(sc) = v3(a, "scale") {
                o.xf.scale = if rel { o.xf.scale * sc } else { sc };
            }
            Ok(object_summary(&doc.scene, doc.scene.object(id).unwrap()))
        }
        "parent" => {
            let c = find(doc, s(a, "child").unwrap_or(""))?;
            let w = doc.scene.world_matrix(c);
            match s(a, "parent").filter(|p| !p.is_empty()) {
                Some(p) => {
                    let p = find(doc, p)?;
                    if p == c {
                        return Err("cannot parent to itself".into());
                    }
                    let pw = doc.scene.world_matrix(p);
                    let o = doc.scene.object_mut(c).unwrap();
                    o.parent = Some(p);
                    o.xf = Transform::from_matrix(pw.inverse() * w);
                }
                None => {
                    let o = doc.scene.object_mut(c).unwrap();
                    o.parent = None;
                    o.parent_bone = None;
                    o.xf = Transform::from_matrix(w);
                }
            }
            Ok(json!({"ok": true}))
        }
        "edit_mesh" => edit_mesh(doc, s(a, "name").unwrap_or(""), s(a, "op").unwrap_or(""), a.get("params").unwrap_or(&json!({}))),
        "add_modifier" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let ty = s(a, "type").unwrap_or("").to_ascii_lowercase();
            let p = a.get("params").cloned().unwrap_or(json!({}));
            let m = match ty.as_str() {
                "boolean" => {
                    let t = find(doc, s(&p, "object").ok_or("boolean needs params.object")?)?;
                    let op = match s(&p, "operation").unwrap_or("difference") {
                        "union" => crate::csg::BoolOp::Union,
                        "intersect" => crate::csg::BoolOp::Intersect,
                        _ => crate::csg::BoolOp::Difference,
                    };
                    Modifier::Boolean { object: t, op }
                }
                "armature" => Modifier::Armature { object: find(doc, s(&p, "object").ok_or("armature needs params.object")?)? },
                "shrinkwrap" | "lattice" | "data_transfer" | "datatransfer" | "remesh" | "displace" | "screw" | "wireframe" | "ocean" => crate::commands_v5::modifier5(doc, &ty, &p)?.ok_or("bad modifier")?,
                _ => {
                    let mut m = Modifier::default_for(&ty).ok_or(format!("unknown modifier '{ty}'"))?;
                    match &mut m {
                        Modifier::Mirror { axis, merge, merge_dist } => {
                            if let Some(ax) = s(&p, "axis") {
                                *axis = [ax.contains('x') || ax.contains('X'), ax.contains('y') || ax.contains('Y'), ax.contains('z') || ax.contains('Z')];
                            }
                            *merge = b(&p, "merge").unwrap_or(*merge);
                            *merge_dist = f(&p, "merge_distance").unwrap_or(*merge_dist);
                        }
                        Modifier::Subsurf { levels } => *levels = i(&p, "levels").unwrap_or(*levels as i64).clamp(0, 4) as usize,
                        Modifier::Array { count, relative, constant, merge } => {
                            *count = i(&p, "count").unwrap_or(*count as i64).clamp(1, 1000) as usize;
                            *relative = v3(&p, "relative_offset").unwrap_or(*relative);
                            *constant = v3(&p, "constant_offset").unwrap_or(*constant);
                            *merge = b(&p, "merge").unwrap_or(*merge);
                        }
                        Modifier::Solidify { thickness, offset } => {
                            *thickness = f(&p, "thickness").unwrap_or(*thickness);
                            *offset = f(&p, "offset").unwrap_or(*offset);
                        }
                        Modifier::Decimate { ratio } => *ratio = f(&p, "ratio").unwrap_or(*ratio),
                        Modifier::Bevel { width, angle_deg, segments, profile } => {
                            *width = f(&p, "width").unwrap_or(*width);
                            *angle_deg = f(&p, "angle").unwrap_or(*angle_deg);
                            *segments = i(&p, "segments").unwrap_or(*segments as i64).clamp(1, 64) as usize;
                            *profile = f(&p, "profile").unwrap_or(*profile).clamp(0.0, 1.0);
                        }
                        Modifier::Smooth { factor, iterations } => {
                            *factor = f(&p, "factor").unwrap_or(*factor);
                            *iterations = i(&p, "iterations").unwrap_or(*iterations as i64).max(1) as usize;
                        }
                        Modifier::Weld { distance } => *distance = f(&p, "distance").unwrap_or(*distance),
                        _ => {}
                    }
                    m
                }
            };
            let o = doc.scene.object_mut(id).unwrap();
            if o.mesh().is_none() && !matches!(o.data, ObjectData::Curve(_) | ObjectData::Text(_)) {
                return Err("modifiers need a mesh, curve or text object".into());
            }
            o.modifiers.push(ModifierEntry::new(m));
            Ok(json!({"modifiers": o.modifiers.iter().map(|m| m.kind.name()).collect::<Vec<_>>()}))
        }
        "remove_modifier" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let ix = i(a, "index").unwrap_or(-1);
            let o = doc.scene.object_mut(id).unwrap();
            if ix < 0 || ix as usize >= o.modifiers.len() {
                return Err("bad modifier index".into());
            }
            o.modifiers.remove(ix as usize);
            Ok(json!({"ok": true}))
        }
        "apply_modifier" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let ix = i(a, "index").unwrap_or(0) as usize;
            apply_modifier(&mut doc.scene, id, ix)?;
            Ok(json!({"ok": true}))
        }
        "set_material" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let slot = i(a, "slot").unwrap_or(0).max(0) as usize;
            let existing = doc.scene.object(id).unwrap().materials.get(slot).copied().filter(|&m| m != 0 || doc.scene.materials.len() > 1 && false);
            let mi = match (existing, s(a, "material_name").and_then(|n| doc.scene.materials.iter().position(|m| m.name == n))) {
                (_, Some(found)) => found,
                (Some(e), None) => e,
                (None, None) => {
                    let oname = doc.scene.object(id).unwrap().name.clone();
                    doc.scene.add_material(Material { name: s(a, "material_name").map(String::from).unwrap_or(format!("{oname}Mat")), ..Default::default() })
                }
            };
            {
                let m = &mut doc.scene.materials[mi];
                if let Some(c) = vf(a, "color") {
                    for k in 0..c.len().min(4) {
                        m.base_color[k] = c[k];
                    }
                }
                if let Some(x) = f(a, "metallic") {
                    m.metallic = x.clamp(0.0, 1.0);
                }
                if let Some(x) = f(a, "roughness") {
                    m.roughness = x.clamp(0.0, 1.0);
                }
                if let Some(e) = v3(a, "emission") {
                    m.emission = e.to_array();
                }
                if let Some(x) = f(a, "emission_strength") {
                    m.emission_strength = x;
                }
                m.nodes = None;
            }
            let o = doc.scene.object_mut(id).unwrap();
            if o.materials.len() <= slot {
                o.materials.resize(slot + 1, 0);
            }
            o.materials[slot] = mi;
            Ok(json!({"material": doc.scene.materials[mi].name}))
        }
        "assign_material_to_selection" => {
            let slot = i(a, "slot").unwrap_or(0) as u16;
            let m = mesh_mut(doc, s(a, "name").unwrap_or(""))?;
            let faces = m.selected_faces();
            for fi in &faces {
                m.faces[*fi].mat = slot;
            }
            Ok(json!({"faces": faces.len()}))
        }
        "load_texture" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let path = doc.resolve(s(a, "path").ok_or("path required")?);
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let nm = path.file_stem().and_then(|x| x.to_str()).unwrap_or("image").to_string();
            let img = ImageTex::from_bytes(&nm, &bytes).map_err(|e| e.to_string())?;
            doc.scene.images.push(img);
            let ti = doc.scene.images.len() - 1;
            let mi = {
                let o = doc.scene.object(id).unwrap();
                match o.materials.first().copied() {
                    Some(m) if m != 0 => m,
                    _ => {
                        let name = format!("{}Mat", o.name);
                        let base = doc.scene.materials[0].clone();
                        let mi = doc.scene.add_material(Material { name, ..base });
                        let o = doc.scene.object_mut(id).unwrap();
                        if o.materials.is_empty() {
                            o.materials.push(mi);
                        } else {
                            o.materials[0] = mi;
                        }
                        mi
                    }
                }
            };
            let m = &mut doc.scene.materials[mi];
            match s(a, "channel").unwrap_or("base_color") {
                "normal" => m.normal_tex = Some(ti),
                "emission" => m.emission_tex = Some(ti),
                "metal_rough" => m.metal_rough_tex = Some(ti),
                _ => {
                    m.base_color_tex = Some(ti);
                    m.base_color = [1.0, 1.0, 1.0, 1.0];
                }
            }
            m.nodes = None;
            Ok(json!({"image": nm, "material": m.name}))
        }
        "uv_unwrap" => {
            let method = s(a, "method").unwrap_or("smart").to_string();
            let m = mesh_mut(doc, s(a, "name").unwrap_or(""))?;
            let charts = match method.as_str() {
                "cube" => {
                    crate::uv::cube_project(m, 2.0);
                    6
                }
                "cylinder" => {
                    crate::uv::cylinder_project(m);
                    1
                }
                "sphere" => {
                    crate::uv::sphere_project(m, true);
                    1
                }
                "lscm" | "unwrap" | "angle" => crate::uv::unwrap_lscm(m, 0.02),
                _ => crate::uv::smart_project(m, 66.0, 0.02),
            };
            Ok(json!({"charts": charts, "distortion": crate::uv::area_distortion(m)}))
        }
        "add_armature" => {
            let mut arm = Armature::default();
            for bv in a.get("bones").and_then(|v| v.as_array()).ok_or("bones required")? {
                let name = s(bv, "name").unwrap_or("Bone").to_string();
                let parent = s(bv, "parent").and_then(|p| arm.find(p));
                arm.bones.push(Bone { name, parent, head: v3(bv, "head").unwrap_or(Vec3::ZERO), tail: v3(bv, "tail").unwrap_or(Vec3::Z), roll: 0.0 });
            }
            let n = arm.bones.len();
            let id = doc.scene.add_object(s(a, "name").unwrap_or("Armature"), ObjectData::Armature(arm));
            doc.scene.object_mut(id).unwrap().pose = vec![Transform::default(); n];
            Ok(json!({"created": doc.scene.object(id).unwrap().name}))
        }
        "add_r15_rig" => {
            let (aid, bid) = crate::rig::add_r15(&mut doc.scene);
            Ok(json!({"armature": doc.scene.object(aid).unwrap().name, "body": doc.scene.object(bid).unwrap().name}))
        }
        "parent_with_weights" => {
            let m = find(doc, s(a, "mesh").unwrap_or(""))?;
            let ar = find(doc, s(a, "armature").unwrap_or(""))?;
            crate::rig::parent_with_auto_weights(&mut doc.scene, m, ar)?;
            Ok(json!({"ok": true}))
        }
        "pose_bone" => {
            let id = find(doc, s(a, "armature").unwrap_or(""))?;
            let o = doc.scene.object_mut(id).unwrap();
            let bi = o.armature().ok_or("not an armature")?.find(s(a, "bone").unwrap_or("")).ok_or("no such bone")?;
            let n = o.armature().unwrap().bones.len();
            o.pose.resize(n, Transform::default());
            if let Some(l) = v3(a, "location") {
                o.pose[bi].loc = l;
            }
            if let Some(r) = v3(a, "rotation_deg") {
                o.pose[bi].rot = r * deg;
            }
            if let Some(sc) = v3(a, "scale") {
                o.pose[bi].scale = sc;
            }
            Ok(json!({"ok": true}))
        }
        "add_keyframe" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let frame = f(a, "frame").unwrap_or(doc.scene.frame);
            let chans: Vec<Channel> = match a.get("channels").and_then(|v| v.as_array()) {
                Some(arr) => arr.iter().filter_map(|c| match c.as_str()? {
                    "location" => Some(Channel::Location),
                    "rotation" => Some(Channel::Rotation),
                    "scale" => Some(Channel::Scale),
                    _ => None,
                }).collect(),
                None => vec![Channel::Location, Channel::Rotation, Channel::Scale],
            };
            let interp = match s(a, "interpolation").unwrap_or("bezier") {
                "linear" => Interp::Linear,
                "constant" => Interp::Constant,
                _ => Interp::Bezier,
            };
            let n = crate::anim::insert_keyframe(&mut doc.scene, id, s(a, "bone"), &chans, frame, interp)?;
            Ok(json!({"keys": n}))
        }
        "set_frame" => {
            let fr = f(a, "frame").ok_or("frame required")?;
            doc.scene.frame = fr;
            crate::anim::evaluate(&mut doc.scene, fr);
            Ok(json!({"frame": fr}))
        }
        "set_scene" => {
            let sc = &mut doc.scene;
            if let Some(x) = i(a, "frame_start") {
                sc.frame_start = x as i32;
            }
            if let Some(x) = i(a, "frame_end") {
                sc.frame_end = x as i32;
            }
            if let Some(x) = f(a, "fps") {
                sc.fps = x.max(1.0);
            }
            if let Some(u) = s(a, "units") {
                sc.units = if u.starts_with("stud") { Units::Studs } else { Units::Meters };
            }
            if let Some(c) = v3(a, "world_color") {
                sc.world_color = c.to_array();
            }
            Ok(json!({"ok": true}))
        }
        "add_particles" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let p = a.get("params").cloned().unwrap_or(json!({}));
            let mut ps = crate::particles::ParticleSystem::default();
            if let Some(x) = f(&p, "rate") { ps.rate = x; }
            if let Some(x) = f(&p, "lifetime") { ps.lifetime = x; }
            if let Some(x) = v3(&p, "velocity") { ps.velocity = x; }
            if let Some(x) = f(&p, "normal_velocity") { ps.normal_velocity = x; }
            if let Some(x) = f(&p, "gravity") { ps.gravity = x; }
            if let Some(x) = f(&p, "size_start") { ps.size_start = x; }
            if let Some(x) = f(&p, "size_end") { ps.size_end = x; }
            if let Some(x) = f(&p, "frame_start") { ps.frame_start = x; }
            if let Some(x) = f(&p, "frame_end") { ps.frame_end = x; }
            if let Some(x) = f(&p, "random") { ps.random = x; }
            if let Some(x) = i(&p, "seed") { ps.seed = x as u32; }
            let total = ps.total(doc.scene.fps);
            doc.scene.object_mut(id).unwrap().particles = Some(ps);
            Ok(json!({"particles": total}))
        }
        "bake_particles" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let ids = crate::particles::bake_to_instances(&mut doc.scene, id, i(a, "max").unwrap_or(200) as usize)?;
            Ok(json!({"instances": ids.len()}))
        }
        "decimate" => {
            let m = mesh_mut(doc, s(a, "name").unwrap_or(""))?;
            let before = m.tri_count();
            *m = crate::decimate::decimate(m, f(a, "ratio").unwrap_or(0.5), i(a, "target_tris").map(|x| x as usize));
            Ok(json!({"before": before, "after": m.tri_count()}))
        }
        "generate_lods" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let ratios = vf(a, "ratios").unwrap_or(vec![0.5, 0.25, 0.1]);
            let o = doc.scene.object(id).unwrap().clone();
            let m = o.mesh().ok_or("not a mesh")?;
            let mut out = vec![];
            for (k, mm) in crate::decimate::lods(m, &ratios).into_iter().enumerate() {
                let tris = mm.tri_count();
                let nid = doc.scene.add_object(&format!("{}_LOD{}", o.name, k + 1), ObjectData::Mesh(mm));
                let no = doc.scene.object_mut(nid).unwrap();
                no.xf = o.xf;
                no.parent = o.parent;
                no.materials = o.materials.clone();
                no.visible = false;
                out.push(json!({"name": no.name, "tris": tris}));
            }
            Ok(json!(out))
        }
        "add_light" => {
            let kind = match s(a, "type").unwrap_or("point") {
                "sun" => LightKind::Sun,
                "spot" => LightKind::Spot,
                _ => LightKind::Point,
            };
            let mut l = Light { kind, ..Default::default() };
            if kind == LightKind::Sun {
                l.energy = 3.0;
            }
            if let Some(e) = f(a, "energy") { l.energy = e; }
            if let Some(c) = v3(a, "color") { l.color = c.to_array(); }
            let id = doc.scene.add_object("Light", ObjectData::Light(l));
            let o = doc.scene.object_mut(id).unwrap();
            o.xf.loc = v3(a, "location").unwrap_or(Vec3::new(0.0, 0.0, 5.0));
            o.xf.rot = v3(a, "rotation_deg").map(|r| r * deg).unwrap_or(Vec3::ZERO);
            Ok(json!({"created": o.name}))
        }
        "add_camera" => {
            let mut c = Camera::default();
            if let Some(x) = f(a, "fov") { c.fov_deg = x; }
            let id = doc.scene.add_object("Camera", ObjectData::Camera(c));
            let o = doc.scene.object_mut(id).unwrap();
            o.xf.loc = v3(a, "location").unwrap_or(Vec3::new(7.0, -7.0, 5.0));
            o.xf.rot = v3(a, "rotation_deg").map(|r| r * deg).unwrap_or(Vec3::new(63.0 * deg, 0.0, 45.0 * deg));
            let name = o.name.clone();
            doc.scene.active_camera = Some(id);
            Ok(json!({"created": name}))
        }
        "add_curve" => {
            let pts: Vec<Vec3> = a.get("points").and_then(|v| v.as_array()).ok_or("points required")?.iter().filter_map(|p| {
                let p = p.as_array()?;
                Some(Vec3::new(p.first()?.as_f64()? as f32, p.get(1)?.as_f64()? as f32, p.get(2).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32))
            }).collect();
            if pts.len() < 2 {
                return Err("need at least 2 points".into());
            }
            let mut c = crate::curve::new_curve(&pts, b(a, "closed").unwrap_or(false));
            c.bevel_depth = f(a, "bevel_depth").unwrap_or(0.0);
            c.extrude = f(a, "extrude").unwrap_or(0.0);
            c.fill = b(a, "fill").unwrap_or(false);
            let id = doc.scene.add_object(s(a, "name").unwrap_or("Curve"), ObjectData::Curve(c));
            doc.scene.object_mut(id).unwrap().materials = vec![0];
            Ok(json!({"created": doc.scene.object(id).unwrap().name}))
        }
        "add_text" => {
            let t = TextObj { body: s(a, "text").unwrap_or("Text").into(), size: f(a, "size").unwrap_or(1.0), extrude: f(a, "extrude").unwrap_or(0.1), spacing: 1.0 };
            let id = doc.scene.add_object("Text", ObjectData::Text(t));
            doc.scene.object_mut(id).unwrap().materials = vec![0];
            Ok(json!({"created": doc.scene.object(id).unwrap().name}))
        }
        "add_constraint" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let p = a.get("params").cloned().unwrap_or(json!({}));
            let tgt = s(a, "target").map(|t| find(doc, t)).transpose()?;
            let infl = f(&p, "influence").unwrap_or(1.0);
            let need = || tgt.ok_or_else(|| "target required".to_string());
            let c = match s(a, "type").unwrap_or("") {
                "copy_location" => Constraint::CopyLocation { target: need()?, axes: [true; 3], offset: b(&p, "offset").unwrap_or(false), influence: infl },
                "copy_rotation" => Constraint::CopyRotation { target: need()?, influence: infl },
                "copy_scale" => Constraint::CopyScale { target: need()?, influence: infl },
                "track_to" => Constraint::TrackTo { target: need()?, influence: infl },
                "limit_location" => Constraint::LimitLocation { min: v3(&p, "min").unwrap_or(Vec3::splat(-1e9)), max: v3(&p, "max").unwrap_or(Vec3::splat(1e9)) },
                "ik" => Constraint::Ik { bone: s(&p, "bone").ok_or("ik needs params.bone")?.into(), target: need()?, chain_len: i(&p, "chain_len").unwrap_or(2) as usize, iterations: i(&p, "iterations").unwrap_or(12) as usize },
                t => return crate::commands_v5::add_constraint5(doc, id, t, tgt, &p),
            };
            doc.scene.object_mut(id).unwrap().constraints.push(c);
            Ok(json!({"ok": true}))
        }
        "shape_key" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let act = s(a, "action").unwrap_or("list").to_string();
            let key = s(a, "key").unwrap_or("Key").to_string();
            let val = f(a, "value");
            let m = doc.scene.object_mut(id).unwrap().mesh_mut().ok_or("not a mesh")?;
            match act.as_str() {
                "add" => {
                    if m.shape_keys.is_empty() {
                        m.shape_keys.push(crate::mesh::ShapeKey { name: "Basis".into(), verts: m.verts.clone(), value: 0.0 });
                    }
                    m.shape_keys.push(crate::mesh::ShapeKey { name: key, verts: m.verts.clone(), value: 0.0 });
                }
                "set" => {
                    let k = m.shape_keys.iter_mut().find(|k| k.name == key).ok_or("no such shape key")?;
                    k.value = val.unwrap_or(1.0).clamp(0.0, 1.0);
                }
                _ => {}
            }
            Ok(json!(m.shape_keys.iter().map(|k| json!({"name": k.name, "value": k.value})).collect::<Vec<_>>()))
        }
        "sculpt" => {
            let brush = match s(a, "brush").unwrap_or("draw") {
                "smooth" => crate::sculpt::Brush::Smooth,
                "grab" => crate::sculpt::Brush::Grab,
                "inflate" => crate::sculpt::Brush::Inflate,
                "crease" => crate::sculpt::Brush::Crease,
                "flatten" => crate::sculpt::Brush::Flatten,
                _ => crate::sculpt::Brush::Draw,
            };
            let center = v3(a, "center").ok_or("center required")?;
            let radius = f(a, "radius").unwrap_or(0.5);
            let strength = f(a, "strength").unwrap_or(0.5);
            let dabs = i(a, "dabs").unwrap_or(1).clamp(1, 100);
            let detail = f(a, "dyntopo_detail");
            let delta = v3(a, "delta").unwrap_or(Vec3::ZERO);
            let m = mesh_mut(doc, s(a, "name").unwrap_or(""))?;
            let mut moved = 0;
            for _ in 0..dabs {
                if let Some(d) = detail {
                    crate::sculpt::dyntopo(m, center, radius, d, 2000);
                }
                moved += crate::sculpt::sculpt_dab(m, &crate::sculpt::Stroke { brush, center, radius, strength, delta, invert: b(a, "invert").unwrap_or(false), view_dir: Vec3::NEG_Z });
            }
            Ok(json!({"affected": moved, "verts": m.verts.len()}))
        }
        "collection" => {
            let act = s(a, "action").unwrap_or("list");
            let cname = s(a, "collection").unwrap_or("Collection");
            match act {
                "add" => {
                    doc.scene.collections.push(Collection { name: cname.into(), visible: true });
                }
                "move" => {
                    let id = find(doc, s(a, "name").unwrap_or(""))?;
                    let ci = doc.scene.collections.iter().position(|c| c.name == cname).ok_or("no such collection")?;
                    doc.scene.object_mut(id).unwrap().collection = ci;
                }
                "hide" | "show" => {
                    let c = doc.scene.collections.iter_mut().find(|c| c.name == cname).ok_or("no such collection")?;
                    c.visible = act == "show";
                }
                _ => {}
            }
            let sc = &doc.scene;
            Ok(json!(sc.collections.iter().enumerate().map(|(ci, c)| json!({"name": c.name, "visible": c.visible, "objects": sc.objects.iter().filter(|o| o.collection == ci).map(|o| o.name.clone()).collect::<Vec<_>>()})).collect::<Vec<_>>()))
        }
        "nla" => {
            let id = find(doc, s(a, "name").unwrap_or(""))?;
            let act = s(a, "action").unwrap_or("list").to_string();
            let start = f(a, "start");
            let ai = i(a, "action_index");
            let nact = doc.scene.actions.len();
            let o = doc.scene.object_mut(id).unwrap();
            match act.as_str() {
                "push" => {
                    let a0 = o.anim.action.take().ok_or("object has no active action")?;
                    o.anim.nla.push(crate::anim::NlaStrip { action: a0, start: start.unwrap_or(1.0), repeat: 1.0, influence: 1.0, mute: false });
                }
                "set_action" => {
                    let x = ai.ok_or("action_index required")? as usize;
                    if x >= nact {
                        return Err("bad action index".into());
                    }
                    o.anim.action = Some(x);
                }
                _ => {}
            }
            Ok(json!({"active": o.anim.action, "strips": o.anim.nla.iter().map(|s| json!({"action": s.action, "start": s.start, "repeat": s.repeat})).collect::<Vec<_>>()}))
        }
        "export" => {
            let fmt = s(a, "format").unwrap_or("glb").to_ascii_lowercase();
            let path = doc.resolve(s(a, "path").ok_or("path required")?);
            let opts = crate::io_gltf::ExportOpts { selected_only: b(a, "selected_only").unwrap_or(false), ..Default::default() };
            let bytes = export_bytes(doc, &fmt, &opts, &path)?;
            Ok(json!({"path": path.display().to_string(), "bytes": bytes}))
        }
        "import" => {
            let path = doc.resolve(s(a, "path").ok_or("path required")?);
            let ids = import_file(&mut doc.scene, &path)?;
            Ok(json!({"imported": ids.iter().filter_map(|&i| doc.scene.object(i)).map(|o| o.name.clone()).collect::<Vec<_>>()}))
        }
        "validate_roblox" => Ok(serde_json::to_value(crate::roblox::validate(&doc.scene, b(a, "selected_only").unwrap_or(false))).unwrap()),
        "export_for_roblox" => {
            let fmt = if s(a, "format") == Some("glb") { crate::roblox::RobloxFormat::Glb } else { crate::roblox::RobloxFormat::Fbx };
            let path = doc.resolve(s(a, "path").unwrap_or("RobloxExport"));
            let base = path.file_stem().and_then(|x| x.to_str()).unwrap_or("RobloxExport").to_string();
            let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or(doc.docs_dir.clone());
            let (rep, files) = crate::roblox::export_for_roblox(&doc.scene, b(a, "selected_only").unwrap_or(false), fmt, &base).map_err(|e| e.to_string())?;
            let mut written = vec![];
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            for (n, data) in files {
                let p = dir.join(&n);
                std::fs::write(&p, data).map_err(|e| e.to_string())?;
                written.push(p.display().to_string());
            }
            Ok(json!({"report": rep, "files": written}))
        }
        "render" | "screenshot" => {
            let w = i(a, "width").unwrap_or(640).clamp(16, 4096) as u32;
            let h = i(a, "height").unwrap_or(480).clamp(16, 4096) as u32;
            let view = if cmd == "screenshot" { doc.viewport_view.or(Some(crate::render::default_view(&doc.scene))) } else { None };
            let mut cfg = doc.scene.render.clone();
            if cmd == "screenshot" {
                // screenshots stay fast
                cfg.engine = crate::render::Engine::Raster;
                cfg.ao = false;
            }
            match s(a, "engine") {
                Some("path") | Some("pathtrace") | Some("cycles") => cfg.engine = crate::render::Engine::PathTrace,
                Some("raster") | Some("eevee") => cfg.engine = crate::render::Engine::Raster,
                _ => {}
            }
            if let Some(n) = i(a, "samples") {
                cfg.samples = n.clamp(1, 4096) as u32;
            }
            let frame = f(a, "frame");
            let img = crate::render::render(&doc.scene, &crate::render::RenderSettings { width: w, height: h, view, config: Some(cfg), frame, ..Default::default() });
            let png = img.to_png();
            match s(a, "path") {
                Some(p) => {
                    let path = doc.resolve(p);
                    std::fs::write(&path, &png).map_err(|e| e.to_string())?;
                    Ok(json!({"path": path.display().to_string(), "width": w, "height": h}))
                }
                None => {
                    use base64::Engine;
                    Ok(json!({"png_base64": base64::engine::general_purpose::STANDARD.encode(&png), "width": w, "height": h}))
                }
            }
        }
        "rigid_body" | "cloth" | "soft_body" | "collision" | "physics" => crate::commands_v3::physics_cmd(doc, cmd, a),
        "geometry_nodes" => crate::commands_v3::geonodes_cmd(doc, a),
        "grease_pencil" => crate::commands_v3::gpencil_cmd(doc, a),
        "world" | "render_settings" => crate::commands_v3::render_cmd(doc, cmd, a),
        "fcurve" | "driver" => crate::commands_v3::anim_cmd(doc, cmd, a),
        "uv_edit" => crate::commands_v3::uv_cmd(doc, a),
        "export_rustudio" | "connected_ais" => crate::commands_v4::cmd(doc, cmd, a),
        c if crate::commands_v5::handles(c) => crate::commands_v5::cmd(doc, c, a),
        "undo" => Ok(json!({"undone": doc.history.undo(&mut doc.scene)})),
        "redo" => Ok(json!({"redone": doc.history.redo(&mut doc.scene)})),
        _ => Err(format!("unknown command '{cmd}'")),
    }
}

pub fn export_bytes(doc: &Doc, fmt: &str, opts: &crate::io_gltf::ExportOpts, path: &Path) -> Result<usize, String> {
    let e = |x: anyhow::Error| x.to_string();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let w = |p: &Path, d: &[u8]| std::fs::write(p, d).map_err(|e| format!("{}: {e}", p.display()));
    let n = match fmt {
        "glb" => {
            let d = crate::io_gltf::export_glb(&doc.scene, opts).map_err(e)?;
            w(path, &d)?;
            d.len()
        }
        "gltf" => {
            let d = crate::io_gltf::export_gltf(&doc.scene, opts).map_err(e)?;
            w(path, d.as_bytes())?;
            d.len()
        }
        "fbx" => {
            let out = crate::io_fbx::export_fbx(&doc.scene, opts).map_err(e)?;
            w(path, &out.fbx)?;
            for (n, d) in &out.textures {
                w(&path.with_file_name(n), d)?;
            }
            out.fbx.len()
        }
        "obj" => {
            let mtl_path = path.with_extension("mtl");
            let (o, m) = crate::io_obj::export_obj(&doc.scene, opts, mtl_path.file_name().and_then(|x| x.to_str()).unwrap_or("scene.mtl")).map_err(e)?;
            w(path, o.as_bytes())?;
            w(&mtl_path, m.as_bytes())?;
            for im in &doc.scene.images {
                w(&path.with_file_name(format!("{}.png", crate::io_fbx::sanitize(&im.name))), &im.to_png())?;
            }
            o.len()
        }
        "rblend" => {
            let d = crate::project::save(&doc.scene).map_err(e)?;
            w(path, &d)?;
            d.len()
        }
        "usda" | "usd" => {
            let out = crate::v5::usd::export_usda(&doc.scene, &crate::v5::usd::UsdExportOpts { selected_only: opts.selected_only, ..Default::default() }).map_err(e)?;
            let path = if fmt == "usd" && path.extension().map(|x| x != "usda").unwrap_or(true) { path.with_extension("usda") } else { path.to_path_buf() };
            w(&path, out.usda.as_bytes())?;
            for (n, d) in &out.files {
                w(&path.with_file_name(n), d)?;
            }
            out.usda.len()
        }
        _ => return Err(format!("unknown format '{fmt}'")),
    };
    Ok(n)
}

pub fn import_file(scene: &mut Scene, path: &Path) -> Result<Vec<u64>, String> {
    if path.extension().and_then(|x| x.to_str()).map(|e| e.eq_ignore_ascii_case("fbx")).unwrap_or(false) {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let stem = path.file_stem().and_then(|x| x.to_str()).unwrap_or("Imported").to_string();
        return crate::io_fbx_import::import(scene, &bytes, &stem, path.parent()).map_err(|e| e.to_string());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let stem = path.file_stem().and_then(|x| x.to_str()).unwrap_or("Imported").to_string();
    let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "blend" => crate::v5::blend::import(scene, &bytes).map(|r| r.0).map_err(|e| e.to_string()),
        "usda" | "usd" => {
            let src = String::from_utf8(bytes).map_err(|_| "this .usd file is binary (usdc); only text .usda is supported".to_string())?;
            crate::v5::usd::import_usda(scene, &src, path.parent()).map_err(|e| e.to_string())
        }
        "glb" | "gltf" => crate::io_gltf::import(scene, &bytes, &stem).map_err(|e| e.to_string()),
        "obj" => {
            let mtl = std::fs::read_to_string(path.with_extension("mtl")).ok();
            crate::io_obj::import_obj(scene, &String::from_utf8_lossy(&bytes), mtl.as_deref(), &stem).map_err(|e| e.to_string())
        }
        "rblend" => {
            *scene = crate::project::load(&bytes).map_err(|e| e.to_string())?;
            Ok(scene.objects.iter().map(|o| o.id).collect())
        }
        "png" | "jpg" | "jpeg" | "hdr" | "exr" => {
            scene.images.push(ImageTex::from_bytes(&stem, &bytes).map_err(|e| e.to_string())?);
            Ok(vec![])
        }
        _ => Err(format!("unsupported file type .{ext}")),
    }
}

pub fn apply_modifier(scene: &mut Scene, id: u64, ix: usize) -> Result<(), String> {
    let o = scene.object(id).ok_or("no object")?;
    if ix >= o.modifiers.len() {
        return Err("bad modifier index".into());
    }
    // evaluate stack up to and including ix
    let mut tmp = scene.clone();
    {
        let t = tmp.object_mut(id).unwrap();
        t.modifiers.truncate(ix + 1);
    }
    let ev = crate::eval::evaluate(&tmp, None, true);
    let m = ev.get(id).and_then(|e| e.mesh.clone()).ok_or("object has no geometry")?;
    let o = scene.object_mut(id).unwrap();
    o.modifiers.drain(0..=ix);
    o.data = ObjectData::Mesh(m);
    Ok(())
}

fn edit_mesh(doc: &mut Doc, name: &str, op: &str, p: &Value) -> Result<Value, String> {
    use crate::ops;
    let m = mesh_mut(doc, name)?;
    m.fix_arrays();
    let center = ops::selection_center(m);
    let r: Value = match op {
        "select_all" => {
            m.select_all(true);
            json!(m.verts.len())
        }
        "deselect_all" => {
            m.select_all(false);
            json!(0)
        }
        "select_verts" => {
            if !b(p, "extend").unwrap_or(false) {
                m.select_all(false);
            }
            for x in p.get("indices").and_then(|v| v.as_array()).ok_or("indices required")? {
                if let Some(k) = x.as_u64() {
                    if (k as usize) < m.verts.len() {
                        m.sel[k as usize] = true;
                    }
                }
            }
            json!(m.selected_verts().len())
        }
        "select_faces" => {
            if !b(p, "extend").unwrap_or(false) {
                m.select_all(false);
            }
            for x in p.get("indices").and_then(|v| v.as_array()).ok_or("indices required")? {
                if let Some(k) = x.as_u64() {
                    if (k as usize) < m.faces.len() {
                        m.select_face(k as usize, true);
                    }
                }
            }
            json!(m.selected_faces().len())
        }
        "select_linked" => {
            m.select_linked();
            json!(m.selected_verts().len())
        }
        "translate" => {
            ops::translate(m, v3(p, "offset").ok_or("offset required")?);
            json!(true)
        }
        "rotate" => {
            let axis = v3(p, "axis").unwrap_or(Vec3::Z);
            ops::rotate_about(m, Quat::from_axis_angle(axis.normalize_or(Vec3::Z), f(p, "angle_deg").unwrap_or(90.0).to_radians()), center);
            json!(true)
        }
        "scale" => {
            let fac = v3(p, "factor").or_else(|| f(p, "factor").map(Vec3::splat)).unwrap_or(Vec3::ONE);
            ops::scale_about(m, fac, center);
            json!(true)
        }
        "extrude" => json!(ops::extrude(m, f(p, "distance").unwrap_or(0.5))),
        "inset" => {
            if b(p, "region").unwrap_or(false) {
                json!(ops::inset_region(m, f(p, "thickness").unwrap_or(0.1), f(p, "depth").unwrap_or(0.0)))
            } else {
                json!(ops::inset(m, f(p, "thickness").unwrap_or(0.2), f(p, "depth").unwrap_or(0.0)))
            }
        }
        "bevel" => json!(crate::bevel::bevel_ex(m, f(p, "width").unwrap_or(0.1), i(p, "segments").unwrap_or(1).clamp(1, 64) as usize, f(p, "profile").unwrap_or(0.5), b(p, "vertex_only").unwrap_or(false))),
        "loop_cut" => {
            let e = p.get("edge").and_then(|v| v.as_array()).map(|x| x.iter().filter_map(|y| y.as_u64()).collect::<Vec<_>>());
            let (ea, eb) = match e {
                Some(v) if v.len() == 2 => (v[0] as u32, v[1] as u32),
                _ => *m.selected_edges().first().ok_or("give params.edge [a,b] or select an edge")?,
            };
            json!(ops::loop_cut(m, ea, eb, i(p, "cuts").unwrap_or(1) as usize))
        }
        "merge" => json!(ops::merge_center(m)),
        "remove_doubles" => json!(ops::remove_doubles(m, f(p, "distance").unwrap_or(0.0001))),
        "delete" => match s(p, "mode").unwrap_or("verts") {
            "faces" => json!(ops::delete(m, ops::DeleteMode::Faces)),
            "edges" => json!(ops::delete(m, ops::DeleteMode::Edges)),
            "only_faces" => json!(ops::delete(m, ops::DeleteMode::OnlyFaces)),
            _ => json!(ops::delete_verts(m)),
        },
        "subdivide" => json!(ops::subdivide(m, i(p, "cuts").unwrap_or(1) as usize)),
        "smooth" => {
            ops::smooth_verts(m, f(p, "factor").unwrap_or(0.5), i(p, "iterations").unwrap_or(1) as usize);
            json!(true)
        }
        "triangulate" => json!(ops::triangulate_faces(m)),
        "fill" => json!(ops::fill(m)?),
        "bridge" => json!(ops::bridge_loops(m)?),
        "spin" => json!(ops::spin(m, v3(p, "center").unwrap_or(Vec3::ZERO), v3(p, "axis").unwrap_or(Vec3::Z), f(p, "angle_deg").unwrap_or(360.0), i(p, "steps").unwrap_or(12) as usize)),
        "bisect" | "knife" => json!(ops::bisect(m, v3(p, "point").unwrap_or(Vec3::ZERO), v3(p, "normal").unwrap_or(Vec3::Z), true)),
        "knife_path" => {
            let pts: Vec<Vec3> = p.get("points").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|q| {
                let q = q.as_array()?;
                Some(Vec3::new(q.first()?.as_f64()? as f32, q.get(1)?.as_f64()? as f32, q.get(2)?.as_f64()? as f32))
            }).collect()).unwrap_or_default();
            if pts.len() < 2 {
                return Err("knife_path needs params.points [[x,y,z], ...] (2 or more, object space)".into());
            }
            json!(ops::knife_path(m, &pts, v3(p, "eye"), v3(p, "view_dir").unwrap_or(Vec3::NEG_Z)))
        }
        "flip_normals" => {
            m.flip_normals(true);
            json!(true)
        }
        "shade_smooth" => {
            m.set_smooth(true);
            json!(true)
        }
        "shade_flat" => {
            m.set_smooth(false);
            json!(true)
        }
        "auto_smooth" => {
            m.auto_smooth = f(p, "angle").unwrap_or(30.0);
            json!(true)
        }
        "duplicate" => json!(ops::duplicate(m)),
        "mark_seam" => {
            crate::uv::mark_seams(m, true);
            json!(m.seams.len())
        }
        "clear_seam" => {
            crate::uv::mark_seams(m, false);
            json!(m.seams.len())
        }
        _ => crate::commands_v5::edit_op5(m, op, p)?,
    };
    Ok(json!({"result": r, "verts": m.verts.len(), "faces": m.faces.len(), "selected_verts": m.selected_verts().len()}))
}
