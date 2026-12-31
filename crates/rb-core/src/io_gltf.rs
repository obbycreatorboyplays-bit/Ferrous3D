//! glTF 2.0 / GLB export (meshes, materials, textures, skins, animations, morph targets) and import.
use crate::anim::Channel;
use crate::eval::evaluate_ex;
use crate::mesh::{Face, Mesh};
use crate::modifiers::Modifier;
use crate::nodes::resolved;
use crate::scene::{ImageTex, Material, ObjectData, Scene, Transform};
use anyhow::{anyhow, Result};
use glam::{Mat4, Quat, Vec2, Vec3};
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct ExportOpts {
    pub selected_only: bool,
    pub apply_modifiers: bool,
    /// Uniform scale applied to the whole export (e.g. studs -> meters).
    pub scale: f32,
    pub animations: bool,
    pub y_up: bool,
    /// FBX only (0.4.0): GlobalSettings UnitScaleFactor, in centimetres per file unit.
    /// 100.0 (default since 0.4.0) = file units are metres, as the values are written; Roblox and
    /// Rustudio read a metre as one stud. (0.3.0 and older wrote 1.0 = centimetres by mistake.)
    pub unit_scale_factor: f32,
}

impl Default for ExportOpts {
    fn default() -> Self {
        ExportOpts { selected_only: false, apply_modifiers: true, scale: 1.0, animations: true, y_up: true, unit_scale_factor: 100.0 }
    }
}

/// Z-up -> Y-up basis (rotation -90 deg about X), combined with uniform scale.
pub fn basis(opts: &ExportOpts) -> Mat4 {
    let r = if opts.y_up { Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2) } else { Mat4::IDENTITY };
    r
}

/// Objects to export (selection + their armatures/parents).
pub fn export_set(scene: &Scene, selected_only: bool) -> Vec<u64> {
    if !selected_only || scene.selected.is_empty() {
        return scene.hierarchy_order();
    }
    let mut set: Vec<u64> = scene.selected.clone();
    for &id in &scene.selected {
        if let Some(o) = scene.object(id) {
            for m in &o.modifiers {
                if let Modifier::Armature { object } = m.kind {
                    if !set.contains(&object) {
                        set.push(object);
                    }
                }
            }
        }
    }
    scene.hierarchy_order().into_iter().filter(|i| set.contains(i)).collect()
}

struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Bin {
    fn align(&mut self) {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
    }
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        self.align();
        let off = self.data.len();
        self.data.extend_from_slice(bytes);
        let mut v = json!({"buffer": 0, "byteOffset": off, "byteLength": bytes.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.views.push(v);
        self.views.len() - 1
    }
    fn f32s(&mut self, vals: &[f32], comps: usize, ty: &str, target: Option<u32>, minmax: bool) -> usize {
        let bytes: Vec<u8> = vals.iter().flat_map(|f| f.to_le_bytes()).collect();
        let v = self.view(&bytes, target);
        let count = vals.len() / comps;
        let mut a = json!({"bufferView": v, "componentType": 5126, "count": count, "type": ty});
        if minmax && count > 0 {
            let mut lo = vec![f32::MAX; comps];
            let mut hi = vec![f32::MIN; comps];
            for c in vals.chunks(comps) {
                for k in 0..comps {
                    lo[k] = lo[k].min(c[k]);
                    hi[k] = hi[k].max(c[k]);
                }
            }
            a["min"] = json!(lo);
            a["max"] = json!(hi);
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }
    fn u32s(&mut self, vals: &[u32]) -> usize {
        let bytes: Vec<u8> = vals.iter().flat_map(|f| f.to_le_bytes()).collect();
        let v = self.view(&bytes, Some(34963));
        self.accessors.push(json!({"bufferView": v, "componentType": 5125, "count": vals.len(), "type": "SCALAR"}));
        self.accessors.len() - 1
    }
    fn u16x4(&mut self, vals: &[[u16; 4]]) -> usize {
        let bytes: Vec<u8> = vals.iter().flat_map(|q| q.iter().flat_map(|x| x.to_le_bytes())).collect();
        let v = self.view(&bytes, Some(34962));
        self.accessors.push(json!({"bufferView": v, "componentType": 5123, "count": vals.len(), "type": "VEC4"}));
        self.accessors.len() - 1
    }
    fn mat4s(&mut self, mats: &[Mat4]) -> usize {
        let vals: Vec<f32> = mats.iter().flat_map(|m| m.to_cols_array()).collect();
        self.f32s(&vals, 16, "MAT4", None, false)
    }
}

/// Decompose, tolerating zero scale (rotation falls back to identity instead of NaN).
pub fn decompose(m: Mat4) -> (Vec3, Quat, Vec3) {
    let (s, r, t) = m.to_scale_rotation_translation();
    let r = if r.is_finite() { r.normalize() } else { Quat::IDENTITY };
    let s = if s.is_finite() { s } else { Vec3::ZERO };
    let t = if t.is_finite() { t } else { Vec3::ZERO };
    (s, r, t)
}

fn trs_json(m: Mat4) -> Value {
    let (s, r, t) = decompose(m);
    json!({"translation": [t.x, t.y, t.z], "rotation": [r.x, r.y, r.z, r.w], "scale": [s.x, s.y, s.z]})
}

/// Build glTF JSON + binary buffer. `glb=true` keeps images in the buffer; otherwise data URIs.
pub fn build(scene: &Scene, opts: &ExportOpts, glb: bool) -> Result<(Value, Vec<u8>)> {
    let ev = evaluate_ex(scene, None, opts.apply_modifiers, false);
    let ids = export_set(scene, opts.selected_only);
    let c = basis(opts);
    let ci = c.inverse();
    let sc = Mat4::from_scale(Vec3::splat(opts.scale));
    let conv = |m: Mat4| c * m * ci; // basis change for transforms
    let mut bin = Bin { data: vec![], views: vec![], accessors: vec![] };
    let mut nodes: Vec<Value> = vec![];
    let mut node_of: HashMap<u64, usize> = HashMap::new();
    let mut joint_nodes: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut meshes_json: Vec<Value> = vec![];
    let mut skins: Vec<Value> = vec![];
    let mut mat_map: HashMap<usize, usize> = HashMap::new();
    let mut materials_json: Vec<Value> = vec![];
    let mut textures_json: Vec<Value> = vec![];
    let mut images_json: Vec<Value> = vec![];
    let mut img_map: HashMap<usize, usize> = HashMap::new();
    let mut extensions_used: Vec<&str> = vec![];

    let mut tex_index = |img: usize, bin: &mut Bin, textures_json: &mut Vec<Value>, images_json: &mut Vec<Value>| -> Option<usize> {
        let im = scene.images.get(img)?;
        if let Some(&t) = img_map.get(&img) {
            return Some(t);
        }
        let png = im.to_png();
        let ij = if glb {
            let v = bin.view(&png, None);
            json!({"bufferView": v, "mimeType": "image/png", "name": im.name})
        } else {
            use base64::Engine;
            json!({"uri": format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&png)), "name": im.name})
        };
        images_json.push(ij);
        textures_json.push(json!({"source": images_json.len() - 1, "sampler": 0}));
        img_map.insert(img, textures_json.len() - 1);
        Some(textures_json.len() - 1)
    };

    // pass 1: nodes
    for &id in &ids {
        let o = scene.object(id).unwrap();
        let eo = ev.get(id).unwrap();
        let parent_world = o.parent.filter(|p| ids.contains(p)).map(|p| ev.world[&p]).unwrap_or(Mat4::IDENTITY);
        let local = parent_world.inverse() * eo.world;
        let local = if o.parent.filter(|p| ids.contains(p)).is_none() { sc * local } else { local };
        let mut n = trs_json(conv(local));
        n["name"] = json!(o.name);
        nodes.push(n);
        node_of.insert(id, nodes.len() - 1);
        if let Some(arm) = o.armature() {
            let mut js = vec![];
            for (bi, b) in arm.bones.iter().enumerate() {
                let mut jn = trs_json(conv(arm.rest_local(bi)));
                jn["name"] = json!(b.name);
                nodes.push(jn);
                js.push(nodes.len() - 1);
            }
            joint_nodes.insert(id, js);
        }
    }
    // hierarchy
    let mut roots = vec![];
    for &id in &ids {
        let o = scene.object(id).unwrap();
        let ni = node_of[&id];
        match o.parent.filter(|p| ids.contains(p)) {
            Some(p) => {
                let pn = node_of[&p];
                let arr = nodes[pn]["children"].as_array().cloned().unwrap_or_default();
                let mut arr = arr;
                arr.push(json!(ni));
                nodes[pn]["children"] = json!(arr);
            }
            None => roots.push(ni),
        }
        if let (Some(arm), Some(js)) = (o.armature(), joint_nodes.get(&id)) {
            for (bi, b) in arm.bones.iter().enumerate() {
                let parent_node = match b.parent {
                    Some(p) => js[p],
                    None => ni,
                };
                let mut arr = nodes[parent_node]["children"].as_array().cloned().unwrap_or_default();
                arr.push(json!(js[bi]));
                nodes[parent_node]["children"] = json!(arr);
            }
        }
    }
    // pass 2: meshes, materials, skins
    let global = |id: u64| -> Mat4 { sc * ev.world[&id] };
    for &id in &ids {
        let o = scene.object(id).unwrap();
        let eo = ev.get(id).unwrap();
        let Some(mesh) = &eo.mesh else { continue };
        if mesh.faces.is_empty() {
            continue;
        }
        let rm = mesh.to_render();
        let skin_arm = o.modifiers.iter().find_map(|m| if let Modifier::Armature { object } = m.kind { Some(object) } else { None }).filter(|a| ids.contains(a));
        let pos: Vec<f32> = rm.positions.iter().flat_map(|p| { let q = c.transform_point3(*p); [q.x, q.y, q.z] }).collect();
        let nrm: Vec<f32> = rm.normals.iter().flat_map(|p| { let q = c.transform_vector3(*p).normalize_or(Vec3::Y); [q.x, q.y, q.z] }).collect();
        let uvs: Vec<f32> = rm.uvs.iter().flat_map(|u| [u.x, 1.0 - u.y]).collect();
        let pa = bin.f32s(&pos, 3, "VEC3", Some(34962), true);
        let na = bin.f32s(&nrm, 3, "VEC3", Some(34962), false);
        let ua = bin.f32s(&uvs, 2, "VEC2", Some(34962), false);
        let mut attrs = json!({"POSITION": pa, "NORMAL": na, "TEXCOORD_0": ua});
        if !mesh.colors.is_empty() {
            let cols: Vec<f32> = rm.colors.iter().flat_map(|c| *c).collect();
            attrs["COLOR_0"] = json!(bin.f32s(&cols, 4, "VEC4", Some(34962), false));
        }
        if let Some(aid) = skin_arm {
            if !mesh.weights.is_empty() {
                let mut j4 = Vec::with_capacity(rm.src_vert.len());
                let mut w4 = Vec::with_capacity(rm.src_vert.len() * 4);
                for &sv in &rm.src_vert {
                    let mut ws = mesh.weights.get(sv as usize).cloned().unwrap_or_default();
                    ws.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
                    ws.truncate(4);
                    let s: f32 = ws.iter().map(|x| x.1).sum();
                    let mut j = [0u16; 4];
                    let mut w = [0f32; 4];
                    if s > 0.0 {
                        for (k, x) in ws.iter().enumerate() {
                            j[k] = x.0;
                            w[k] = x.1 / s;
                        }
                    } else {
                        w[0] = 1.0;
                    }
                    j4.push(j);
                    w4.extend_from_slice(&w);
                }
                attrs["JOINTS_0"] = json!(bin.u16x4(&j4));
                attrs["WEIGHTS_0"] = json!(bin.f32s(&w4, 4, "VEC4", Some(34962), false));
                let arm_o = scene.object(aid).unwrap();
                let arm = arm_o.armature().unwrap();
                let mesh_g = global(id);
                let ibms: Vec<Mat4> = arm.bones.iter().map(|b| conv((global(aid) * b.rest_matrix()).inverse() * mesh_g)).collect();
                let ibm = bin.mat4s(&ibms);
                skins.push(json!({"joints": joint_nodes[&aid], "inverseBindMatrices": ibm, "skeleton": node_of[&aid], "name": format!("{}Skin", arm_o.name)}));
                nodes[node_of[&id]]["skin"] = json!(skins.len() - 1);
            }
        }
        // morph targets from shape keys
        let base_mesh = o.mesh();
        let mut targets = vec![];
        let mut weights = vec![];
        let mut target_names = vec![];
        if let Some(bm) = base_mesh {
            if !bm.shape_keys.is_empty() && bm.verts.len() == mesh.verts.len() {
                for k in &bm.shape_keys {
                    let d: Vec<f32> = rm.src_vert.iter().flat_map(|&sv| { let q = c.transform_vector3(k.verts[sv as usize] - bm.verts[sv as usize]); [q.x, q.y, q.z] }).collect();
                    let a = bin.f32s(&d, 3, "VEC3", Some(34962), true);
                    targets.push(json!({"POSITION": a}));
                    weights.push(k.value);
                    target_names.push(k.name.clone());
                }
            }
        }
        let mut prims = vec![];
        for (slot, idx) in &rm.groups {
            let ia = bin.u32s(idx);
            let mut p = json!({"attributes": attrs.clone(), "indices": ia, "mode": 4});
            if !targets.is_empty() {
                p["targets"] = json!(targets.clone());
            }
            if let Some(&mi) = o.materials.get(*slot as usize) {
                let gi = match mat_map.get(&mi) {
                    Some(&g) => g,
                    None => {
                        let m = resolved(&scene.materials[mi]);
                        let mut mj = json!({
                            "name": m.name,
                            "pbrMetallicRoughness": {"baseColorFactor": m.base_color, "metallicFactor": m.metallic, "roughnessFactor": m.roughness},
                            "doubleSided": m.double_sided,
                        });
                        if m.base_color[3] < 0.999 {
                            mj["alphaMode"] = json!("BLEND");
                        }
                        if let Some(t) = m.base_color_tex.and_then(|t| tex_index(t, &mut bin, &mut textures_json, &mut images_json)) {
                            mj["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": t});
                        }
                        if let Some(t) = m.metal_rough_tex.and_then(|t| tex_index(t, &mut bin, &mut textures_json, &mut images_json)) {
                            mj["pbrMetallicRoughness"]["metallicRoughnessTexture"] = json!({"index": t});
                        }
                        if let Some(t) = m.normal_tex.and_then(|t| tex_index(t, &mut bin, &mut textures_json, &mut images_json)) {
                            mj["normalTexture"] = json!({"index": t, "scale": m.normal_strength});
                        }
                        if let Some(t) = m.emission_tex.and_then(|t| tex_index(t, &mut bin, &mut textures_json, &mut images_json)) {
                            mj["emissiveTexture"] = json!({"index": t});
                        }
                        let e = Vec3::from(m.emission) * m.emission_strength;
                        if e.max_element() > 0.0 {
                            let mx = e.max_element();
                            if mx > 1.0 {
                                mj["emissiveFactor"] = json!([e.x / mx, e.y / mx, e.z / mx]);
                                mj["extensions"] = json!({"KHR_materials_emissive_strength": {"emissiveStrength": mx}});
                                if !extensions_used.contains(&"KHR_materials_emissive_strength") {
                                    extensions_used.push("KHR_materials_emissive_strength");
                                }
                            } else {
                                mj["emissiveFactor"] = json!([e.x, e.y, e.z]);
                            }
                        }
                        materials_json.push(mj);
                        mat_map.insert(mi, materials_json.len() - 1);
                        materials_json.len() - 1
                    }
                };
                p["material"] = json!(gi);
            }
            prims.push(p);
        }
        let mut mj = json!({"name": o.name, "primitives": prims});
        if !weights.is_empty() {
            mj["weights"] = json!(weights);
            mj["extras"] = json!({"targetNames": target_names});
        }
        meshes_json.push(mj);
        nodes[node_of[&id]]["mesh"] = json!(meshes_json.len() - 1);
    }
    // animations
    let mut animations = vec![];
    if opts.animations {
        for &id in &ids {
            let o = scene.object(id).unwrap();
            let Some(ai) = o.anim.action else { continue };
            let Some(act) = scene.actions.get(ai) else { continue };
            let (f0, f1) = act.range();
            if f1 <= f0 {
                continue;
            }
            let frames: Vec<f32> = (f0.floor() as i32..=f1.ceil() as i32).map(|f| f as f32).collect();
            let times: Vec<f32> = frames.iter().map(|f| (f - f0) / scene.fps).collect();
            let mut samplers = vec![];
            let mut channels = vec![];
            let input = bin.f32s(&times, 1, "SCALAR", None, true);
            let mut add_trs = |node: usize, mats: Vec<Mat4>, bin: &mut Bin, samplers: &mut Vec<Value>, channels: &mut Vec<Value>| {
                let mut t = vec![];
                let mut r = vec![];
                let mut s = vec![];
                let mut prev = Quat::IDENTITY;
                for m in mats {
                    let (ss, rr, tt) = decompose(m);
                    let rr = if prev.dot(rr) < 0.0 { -rr } else { rr };
                    prev = rr;
                    t.extend_from_slice(&[tt.x, tt.y, tt.z]);
                    r.extend_from_slice(&[rr.x, rr.y, rr.z, rr.w]);
                    s.extend_from_slice(&[ss.x, ss.y, ss.z]);
                }
                for (path, data, comps, ty) in [("translation", t, 3, "VEC3"), ("rotation", r, 4, "VEC4"), ("scale", s, 3, "VEC3")] {
                    let out = bin.f32s(&data, comps, ty, None, false);
                    samplers.push(json!({"input": input, "output": out, "interpolation": "LINEAR"}));
                    channels.push(json!({"sampler": samplers.len() - 1, "target": {"node": node, "path": path}}));
                }
            };
            let has_obj = act.curves.iter().any(|c| c.bone.is_none() && !matches!(c.channel, Channel::ShapeKey(_)));
            if has_obj {
                let is_root = o.parent.filter(|p| ids.contains(p)).is_none();
                let mats: Vec<Mat4> = frames
                    .iter()
                    .map(|&f| {
                        let mut xf = o.xf;
                        for cu in act.curves.iter().filter(|c| c.bone.is_none()) {
                            let v = cu.eval(f);
                            let i = cu.index as usize;
                            match cu.channel {
                                Channel::Location => xf.loc[i] = v,
                                Channel::Rotation => xf.rot[i] = v,
                                Channel::Scale => xf.scale[i] = v,
                                Channel::ShapeKey(_) => {}
                            }
                        }
                        let m = xf.matrix();
                        conv(if is_root { sc * m } else { m })
                    })
                    .collect();
                add_trs(node_of[&id], mats, &mut bin, &mut samplers, &mut channels);
            }
            if let (Some(arm), Some(js)) = (o.armature(), joint_nodes.get(&id)) {
                for (bi, b) in arm.bones.iter().enumerate() {
                    if !act.curves.iter().any(|c| c.bone.as_deref() == Some(&b.name)) {
                        continue;
                    }
                    let mats: Vec<Mat4> = frames
                        .iter()
                        .map(|&f| {
                            let mut xf = o.pose.get(bi).copied().unwrap_or_default();
                            for cu in act.curves.iter().filter(|c| c.bone.as_deref() == Some(&b.name)) {
                                let v = cu.eval(f);
                                let i = cu.index as usize;
                                match cu.channel {
                                    Channel::Location => xf.loc[i] = v,
                                    Channel::Rotation => xf.rot[i] = v,
                                    Channel::Scale => xf.scale[i] = v,
                                    Channel::ShapeKey(_) => {}
                                }
                            }
                            conv(arm.rest_local(bi) * xf.matrix())
                        })
                        .collect();
                    add_trs(js[bi], mats, &mut bin, &mut samplers, &mut channels);
                }
            }
            // shape key weights
            if let (Some(bm), Some(&ni)) = (o.mesh(), node_of.get(&id)) {
                if !bm.shape_keys.is_empty() && nodes[ni].get("mesh").is_some() && act.curves.iter().any(|c| matches!(c.channel, Channel::ShapeKey(_))) {
                    let mut w = vec![];
                    for &f in &frames {
                        for (k, sk) in bm.shape_keys.iter().enumerate() {
                            let v = act.curves.iter().find(|c| c.channel == Channel::ShapeKey(k as u16)).map(|c| c.eval(f)).unwrap_or(sk.value);
                            w.push(v);
                        }
                    }
                    let out = bin.f32s(&w, 1, "SCALAR", None, false);
                    samplers.push(json!({"input": input, "output": out, "interpolation": "LINEAR"}));
                    channels.push(json!({"sampler": samplers.len() - 1, "target": {"node": ni, "path": "weights"}}));
                }
            }
            if !channels.is_empty() {
                animations.push(json!({"name": act.name, "samplers": samplers, "channels": channels}));
            }
        }
    }
    bin.align();
    let mut root = json!({
        "asset": {"version": "2.0", "generator": "Rust Blender 0.1.0"},
        "scene": 0,
        "scenes": [{"name": "Scene", "nodes": roots}],
        "nodes": nodes,
    });
    if !meshes_json.is_empty() {
        root["meshes"] = json!(meshes_json);
    }
    if !materials_json.is_empty() {
        root["materials"] = json!(materials_json);
    }
    if !textures_json.is_empty() {
        root["textures"] = json!(textures_json);
        root["images"] = json!(images_json);
        root["samplers"] = json!([{"magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497}]);
    }
    if !skins.is_empty() {
        root["skins"] = json!(skins);
    }
    if !animations.is_empty() {
        root["animations"] = json!(animations);
    }
    if !extensions_used.is_empty() {
        root["extensionsUsed"] = json!(extensions_used);
    }
    if !bin.data.is_empty() {
        root["accessors"] = json!(bin.accessors);
        root["bufferViews"] = json!(bin.views);
        root["buffers"] = json!([{"byteLength": bin.data.len()}]);
    }
    Ok((root, bin.data))
}

pub fn export_glb(scene: &Scene, opts: &ExportOpts) -> Result<Vec<u8>> {
    let (json, bin) = build(scene, opts, true)?;
    let mut js = serde_json::to_vec(&json)?;
    while js.len() % 4 != 0 {
        js.push(b' ');
    }
    let total = 12 + 8 + js.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&js);
    if !bin.is_empty() {
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin);
    }
    Ok(out)
}

/// .gltf with embedded data-URI buffer.
pub fn export_gltf(scene: &Scene, opts: &ExportOpts) -> Result<String> {
    use base64::Engine;
    let (mut json, bin) = build(scene, opts, false)?;
    if !bin.is_empty() {
        json["buffers"] = json!([{"byteLength": bin.len(), "uri": format!("data:application/octet-stream;base64,{}", base64::engine::general_purpose::STANDARD.encode(&bin))}]);
    }
    Ok(serde_json::to_string_pretty(&json)?)
}

/// Import a .glb/.gltf (meshes, materials, textures, node hierarchy). Returns created object ids.
pub fn import(scene: &mut Scene, bytes: &[u8], name_hint: &str) -> Result<Vec<u64>> {
    let (doc, buffers, images) = gltf::import_slice(bytes).map_err(|e| anyhow!("glTF parse error: {e}"))?;
    let c = Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2); // Y-up -> Z-up
    let ci = c.inverse();
    // images
    let mut img_map = HashMap::new();
    for (i, im) in images.iter().enumerate() {
        let rgba: Vec<u8> = match im.format {
            gltf::image::Format::R8G8B8A8 => im.pixels.clone(),
            gltf::image::Format::R8G8B8 => im.pixels.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            gltf::image::Format::R8 => im.pixels.iter().flat_map(|&p| [p, p, p, 255]).collect(),
            _ => continue,
        };
        scene.images.push(ImageTex::from_rgba(&format!("{name_hint}_img{i}"), im.width, im.height, rgba));
        img_map.insert(i, scene.images.len() - 1);
    }
    let tex_img = |t: gltf::texture::Texture| img_map.get(&t.source().index()).copied();
    let mut mat_map = HashMap::new();
    for (i, m) in doc.materials().enumerate() {
        let pbr = m.pbr_metallic_roughness();
        let e = m.emissive_factor();
        let mat = Material {
            name: m.name().unwrap_or("Imported").to_string(),
            base_color: pbr.base_color_factor(),
            metallic: pbr.metallic_factor(),
            roughness: pbr.roughness_factor(),
            emission: e,
            emission_strength: m.emissive_strength().unwrap_or(1.0),
            base_color_tex: pbr.base_color_texture().and_then(|t| tex_img(t.texture())),
            normal_tex: m.normal_texture().and_then(|t| tex_img(t.texture())),
            metal_rough_tex: pbr.metallic_roughness_texture().and_then(|t| tex_img(t.texture())),
            emission_tex: m.emissive_texture().and_then(|t| tex_img(t.texture())),
            double_sided: m.double_sided(),
            ..Default::default()
        };
        mat_map.insert(i, scene.add_material(mat));
    }
    let gscene = doc.default_scene().or_else(|| doc.scenes().next()).ok_or(anyhow!("no scene"))?;
    import_nodes(scene, &doc, &buffers, &mat_map, gscene, c, name_hint)
}

/// 0.4.0: nodes, meshes (with joints/weights and morph targets), skins -> armatures, and animations
/// (node TRS -> object keys, joints -> pose keys, morph weights -> shape key values).
fn import_nodes(scene: &mut Scene, doc: &gltf::Document, buffers: &[gltf::buffer::Data], mat_map: &HashMap<usize, usize>, gscene: gltf::Scene, c: Mat4, name_hint: &str) -> Result<Vec<u64>> {
    use crate::anim::{Action, Channel as Ch, Interp};
    use crate::import_rig::{make_armature, normalize_weights, pose_from_globals, ImportBone, KeyWriter};
    use crate::modifiers::ModifierEntry;
    use std::collections::HashSet;
    let ci = c.inverse();
    let conv = |m: Mat4| c * m * ci;
    let nodes: Vec<gltf::Node> = doc.nodes().collect();
    let n = nodes.len();
    let mut parent: Vec<Option<usize>> = vec![None; n];
    for nd in &nodes {
        for ch in nd.children() {
            parent[ch.index()] = Some(nd.index());
        }
    }
    // which nodes belong to the chosen scene
    let mut in_scene = vec![false; n];
    let mut stack: Vec<usize> = gscene.nodes().map(|x| x.index()).collect();
    let mut roots_order = stack.clone();
    roots_order.reverse();
    while let Some(i) = stack.pop() {
        if in_scene[i] {
            continue;
        }
        in_scene[i] = true;
        stack.extend(nodes[i].children().map(|x| x.index()));
    }
    // static local TRS
    let rest_trs: Vec<(Vec3, Quat, Vec3)> = nodes.iter().map(|nd| {
        let (t, r, s) = nd.transform().decomposed();
        (Vec3::from(t), Quat::from_array(r).normalize(), Vec3::from(s))
    }).collect();
    // ---- animations: per node TRS samplers and morph weights
    struct Samp {
        times: Vec<f32>,
        vals: Vec<Vec<f32>>, // one value vector per key
        step: bool,
    }
    impl Samp {
        fn eval(&self, t: f32, quat: bool) -> Vec<f32> {
            let k = self.times.len();
            if k == 0 {
                return vec![];
            }
            if t <= self.times[0] || k == 1 {
                return self.vals[0].clone();
            }
            if t >= self.times[k - 1] {
                return self.vals[k - 1].clone();
            }
            let i = self.times.partition_point(|&x| x <= t).max(1) - 1;
            if self.step {
                return self.vals[i].clone();
            }
            let (t0, t1) = (self.times[i], self.times[i + 1]);
            let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
            if quat && self.vals[i].len() == 4 {
                let a = Quat::from_slice(&self.vals[i]);
                let b = Quat::from_slice(&self.vals[i + 1]);
                return a.slerp(b, f).to_array().to_vec();
            }
            self.vals[i].iter().zip(&self.vals[i + 1]).map(|(a, b)| a + (b - a) * f).collect()
        }
    }
    struct Anim {
        name: String,
        trs: HashMap<usize, [Option<Samp>; 3]>,
        morph: HashMap<usize, Samp>,
        times: Vec<f32>,
    }
    let mut anims: Vec<Anim> = vec![];
    for (ai, an) in doc.animations().enumerate() {
        let mut a = Anim { name: an.name().map(|s| s.to_string()).unwrap_or(format!("{name_hint}Action{ai}")), trs: HashMap::new(), morph: HashMap::new(), times: vec![] };
        for chn in an.channels() {
            let r = chn.reader(|b| Some(&buffers[b.index()]));
            let Some(inputs) = r.read_inputs() else { continue };
            let times: Vec<f32> = inputs.collect();
            let interp = chn.sampler().interpolation();
            let cubic = interp == gltf::animation::Interpolation::CubicSpline;
            let step = interp == gltf::animation::Interpolation::Step;
            let Some(outs) = r.read_outputs() else { continue };
            let flat: Vec<Vec<f32>> = match outs {
                gltf::animation::util::ReadOutputs::Translations(it) => it.map(|v| v.to_vec()).collect(),
                gltf::animation::util::ReadOutputs::Scales(it) => it.map(|v| v.to_vec()).collect(),
                gltf::animation::util::ReadOutputs::Rotations(it) => it.into_f32().map(|v| v.to_vec()).collect(),
                gltf::animation::util::ReadOutputs::MorphTargetWeights(it) => {
                    let all: Vec<f32> = it.into_f32().collect();
                    let per = if times.is_empty() { 0 } else { all.len() / times.len() / if cubic { 3 } else { 1 } };
                    if per == 0 {
                        continue;
                    }
                    all.chunks(per).map(|c| c.to_vec()).collect()
                }
            };
            // cubic spline: (in-tangent, value, out-tangent) per key; keep the values
            let vals: Vec<Vec<f32>> = if cubic { flat.chunks(3).filter_map(|c| c.get(1).cloned()).collect() } else { flat };
            if vals.len() != times.len() || times.is_empty() {
                continue;
            }
            a.times.extend(times.iter().copied());
            let node = chn.target().node().index();
            let samp = Samp { times, vals, step };
            match chn.target().property() {
                gltf::animation::Property::Translation => a.trs.entry(node).or_insert([None, None, None])[0] = Some(samp),
                gltf::animation::Property::Rotation => a.trs.entry(node).or_insert([None, None, None])[1] = Some(samp),
                gltf::animation::Property::Scale => a.trs.entry(node).or_insert([None, None, None])[2] = Some(samp),
                gltf::animation::Property::MorphTargetWeights => {
                    a.morph.insert(node, samp);
                }
            }
        }
        a.times.sort_by(|x, y| x.partial_cmp(y).unwrap());
        a.times.dedup_by(|x, y| (*x - *y).abs() < 1e-5);
        if !a.trs.is_empty() || !a.morph.is_empty() {
            anims.push(a);
        }
    }
    let local_at = |i: usize, an: Option<&Anim>, t: f32| -> Mat4 {
        let (mut tr, mut ro, mut sc) = rest_trs[i];
        if let Some(s3) = an.and_then(|a| a.trs.get(&i)) {
            if let Some(s) = &s3[0] {
                tr = Vec3::from_slice(&s.eval(t, false));
            }
            if let Some(s) = &s3[1] {
                ro = Quat::from_slice(&s.eval(t, true)).normalize();
            }
            if let Some(s) = &s3[2] {
                sc = Vec3::from_slice(&s.eval(t, false));
            }
        }
        Mat4::from_scale_rotation_translation(sc, ro, tr)
    };
    let global_at = |i: usize, an: Option<&Anim>, t: f32| -> Mat4 {
        let mut m = local_at(i, an, t);
        let mut cur = i;
        let mut guard = 0;
        while let Some(p) = parent[cur] {
            m = local_at(p, an, t) * m;
            cur = p;
            guard += 1;
            if guard > 1024 {
                break;
            }
        }
        m
    };
    // ---- skins
    let skins: Vec<gltf::Skin> = doc.skins().collect();
    let mut joint_set: HashSet<usize> = HashSet::new();
    for sk in &skins {
        joint_set.extend(sk.joints().map(|j| j.index()));
    }
    let mut created = vec![];
    let mut obj_of: HashMap<usize, u64> = HashMap::new();
    let mut world_of: HashMap<usize, Mat4> = HashMap::new();
    let mut mesh_skin: Vec<(u64, usize)> = vec![]; // (mesh object, skin index)
    // create non-joint nodes, parents first (scene order)
    let mut order: Vec<usize> = vec![];
    {
        let mut st: Vec<usize> = gscene.nodes().map(|x| x.index()).collect();
        st.reverse();
        let mut seen = vec![false; n];
        while let Some(i) = st.pop() {
            if seen[i] {
                continue;
            }
            seen[i] = true;
            order.push(i);
            let mut ch: Vec<usize> = nodes[i].children().map(|x| x.index()).collect();
            ch.reverse();
            st.extend(ch);
        }
    }
    let _ = &roots_order;
    for &i in &order {
        if joint_set.contains(&i) && nodes[i].mesh().is_none() {
            continue;
        }
        let nd = &nodes[i];
        let name = nd.name().unwrap_or("Node").to_string();
        let skinned = nd.skin().is_some() && nd.mesh().is_some();
        let id = if let Some(mesh) = nd.mesh() {
            let mut m = Mesh::new();
            let mut slots: Vec<usize> = vec![];
            let mut weights: Vec<Vec<(u16, f32)>> = vec![];
            let mut morph: Vec<Vec<Vec3>> = vec![];
            let mut any_weights = false;
            for p in mesh.primitives() {
                let r = p.reader(|b| Some(&buffers[b.index()]));
                let Some(pos) = r.read_positions() else { continue };
                let base = m.verts.len() as u32;
                m.verts.extend(pos.map(|p| c.transform_point3(Vec3::from(p))));
                let count = m.verts.len() - base as usize;
                let uvs: Vec<Vec2> = r.read_tex_coords(0).map(|t| t.into_f32().map(|u| Vec2::new(u[0], 1.0 - u[1])).collect()).unwrap_or_default();
                // skin weights
                let js: Vec<[u16; 4]> = r.read_joints(0).map(|j| j.into_u16().collect()).unwrap_or_default();
                let ws: Vec<[f32; 4]> = r.read_weights(0).map(|w| w.into_f32().collect()).unwrap_or_default();
                for k in 0..count {
                    let mut vw = vec![];
                    if let (Some(j), Some(w)) = (js.get(k), ws.get(k)) {
                        for q in 0..4 {
                            if w[q] > 1e-5 {
                                vw.push((j[q], w[q]));
                            }
                        }
                        any_weights = true;
                    }
                    weights.push(vw);
                }
                // morph targets (position deltas)
                for (ti, (dpos, _, _)) in r.read_morph_targets().enumerate() {
                    if morph.len() <= ti {
                        morph.push(vec![Vec3::ZERO; base as usize]);
                    }
                    let d: Vec<Vec3> = dpos.map(|it| it.map(|v| c.transform_vector3(Vec3::from(v))).collect()).unwrap_or_default();
                    for k in 0..count {
                        morph[ti].push(d.get(k).copied().unwrap_or(Vec3::ZERO));
                    }
                }
                for t in morph.iter_mut() {
                    t.resize(m.verts.len(), Vec3::ZERO);
                }
                let idx: Vec<u32> = match r.read_indices() {
                    Some(i) => i.into_u32().collect(),
                    None => (0..count as u32).collect(),
                };
                let slot = match p.material().index().and_then(|i| mat_map.get(&i)) {
                    Some(&mi) => match slots.iter().position(|&s| s == mi) {
                        Some(s) => s,
                        None => {
                            slots.push(mi);
                            slots.len() - 1
                        }
                    },
                    None => 0,
                };
                for t in idx.chunks(3) {
                    if t.len() < 3 || t.iter().any(|&k| k as usize >= count) {
                        continue;
                    }
                    let uv = t.iter().map(|&k| uvs.get(k as usize).copied().unwrap_or_default()).collect();
                    let mut f = Face::with_uv(t.iter().map(|&k| base + k).collect(), uv);
                    f.mat = slot as u16;
                    f.smooth = true;
                    m.faces.push(f);
                }
            }
            if any_weights && skinned {
                m.weights = weights.into_iter().map(|mut w| {
                    normalize_weights(&mut w);
                    w
                }).collect();
            }
            let defaults = mesh.weights().map(|w| w.to_vec()).unwrap_or_default();
            for (ti, d) in morph.iter().enumerate() {
                let tname = format!("Key {}", ti + 1);
                m.shape_keys.push(crate::mesh::ShapeKey { name: tname, verts: m.verts.iter().zip(d).map(|(v, dd)| *v + *dd).collect(), value: defaults.get(ti).copied().unwrap_or(0.0) });
            }
            m.fix_arrays();
            m.auto_smooth = 40.0;
            crate::ops::remove_doubles(&mut m, 1e-6);
            m.select_all(false);
            let id = scene.add_object(&name, ObjectData::Mesh(m));
            scene.object_mut(id).unwrap().materials = if slots.is_empty() { vec![0] } else { slots };
            if skinned && any_weights {
                mesh_skin.push((id, nd.skin().unwrap().index()));
            }
            id
        } else {
            scene.add_object(&name, ObjectData::Empty)
        };
        // nearest created ancestor
        let mut p = parent[i];
        while let Some(pp) = p {
            if obj_of.contains_key(&pp) {
                break;
            }
            p = parent[pp];
        }
        // glTF ignores a skinned mesh node's own transform: its vertices are in bind space
        let w = if skinned { Mat4::IDENTITY } else { conv(global_at(i, None, 0.0)) };
        let (pid, local) = match p.filter(|_| !skinned) {
            Some(pp) => (Some(obj_of[&pp]), world_of[&pp].inverse() * w),
            None => (None, w),
        };
        let o = scene.object_mut(id).unwrap();
        o.xf = Transform::from_matrix(local);
        o.parent = pid;
        obj_of.insert(i, id);
        world_of.insert(i, w);
        created.push(id);
    }
    // ---- armatures, one per skin
    let mut skin_arm: HashMap<usize, (u64, Vec<usize>)> = HashMap::new();
    for sk in &skins {
        let joints: Vec<usize> = sk.joints().map(|j| j.index()).collect();
        if joints.is_empty() {
            continue;
        }
        let ibm: Vec<Mat4> = sk.reader(|b| Some(&buffers[b.index()])).read_inverse_bind_matrices().map(|it| it.map(|m| Mat4::from_cols_array_2d(&m)).collect()).unwrap_or_default();
        let jset: HashMap<usize, usize> = joints.iter().enumerate().map(|(k, &j)| (j, k)).collect();
        let bones: Vec<ImportBone> = joints.iter().enumerate().map(|(k, &j)| {
            let bind = ibm.get(k).map(|m| m.inverse()).filter(|_| !ibm.is_empty()).unwrap_or_else(|| global_at(j, None, 0.0));
            let mut p = parent[j];
            while let Some(pp) = p {
                if jset.contains_key(&pp) {
                    break;
                }
                p = parent[pp];
            }
            ImportBone { name: nodes[j].name().map(|s| s.to_string()).unwrap_or(format!("Bone{k}")), parent: p.and_then(|pp| jset.get(&pp).copied()), rest: conv(bind) }
        }).collect();
        let arm = make_armature(&bones);
        let cur: Vec<Mat4> = joints.iter().map(|&j| conv(global_at(j, None, 0.0))).collect();
        let pose = pose_from_globals(&arm, &cur);
        let nm = scene.unique_name(sk.name().unwrap_or("Armature"));
        let aid = scene.add_object(&nm, ObjectData::Armature(arm));
        scene.object_mut(aid).unwrap().pose = pose;
        created.push(aid);
        skin_arm.insert(sk.index(), (aid, joints));
    }
    for (mid, si) in &mesh_skin {
        if let Some((aid, _)) = skin_arm.get(si) {
            scene.object_mut(*mid).unwrap().modifiers.push(ModifierEntry::new(Modifier::Armature { object: *aid }));
        }
    }
    // ---- animations
    let fps = scene.fps;
    let mut first_assigned: HashSet<u64> = HashSet::new();
    let mut last_frame = 1.0f32;
    for an in &anims {
        let t0 = an.times.first().copied().unwrap_or(0.0);
        let t1 = an.times.last().copied().unwrap_or(0.0);
        let nframes = (((t1 - t0) * fps).round() as usize).min(5000);
        let mut samples: Vec<f32> = (0..=nframes).map(|k| t0 + k as f32 / fps).collect();
        if an.times.len() < 5000 {
            samples.extend(an.times.iter().copied());
        }
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        samples.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        let frame_of = |t: f32| 1.0 + (t - t0) * fps;
        let animated_chain = |i: usize| -> bool {
            let mut cur = Some(i);
            while let Some(c2) = cur {
                if an.trs.contains_key(&c2) {
                    return true;
                }
                cur = parent[c2];
            }
            false
        };
        let mut per_obj: Vec<(u64, Action)> = vec![];
        // objects
        for &i in &order {
            let Some(&id) = obj_of.get(&i) else { continue };
            let skinned = nodes[i].skin().is_some() && nodes[i].mesh().is_some();
            let moves = !skinned && an.trs.contains_key(&i);
            let morphs = an.morph.get(&i);
            if !moves && morphs.is_none() {
                continue;
            }
            let mut act = Action { name: an.name.clone(), curves: vec![] };
            let mut kw = KeyWriter::default();
            let par = scene.object(id).and_then(|o| o.parent);
            let par_node = par.and_then(|pid| obj_of.iter().find(|(_, v)| **v == pid).map(|(k, _)| *k));
            for &t in &samples {
                if moves {
                    let w = conv(global_at(i, Some(an), t));
                    let local = match par_node {
                        Some(pn) => conv(global_at(pn, Some(an), t)).inverse() * w,
                        None => w,
                    };
                    kw.key(&mut act, None, frame_of(t), Transform::from_matrix(local), [true, true, true]);
                }
                if let Some(ms) = morphs {
                    for (k, v) in ms.eval(t, false).iter().enumerate() {
                        act.curve_mut(None, Ch::ShapeKey(k as u16), 0).insert(frame_of(t), *v, Interp::Linear);
                    }
                }
            }
            per_obj.push((id, act));
        }
        // armatures
        for (aid, joints) in skin_arm.values() {
            if !joints.iter().any(|&j| animated_chain(j)) {
                continue;
            }
            let Some(arm) = scene.object(*aid).and_then(|o| o.armature()).cloned() else { continue };
            let mut act = Action { name: an.name.clone(), curves: vec![] };
            let mut kw = KeyWriter::default();
            for &t in &samples {
                let g: Vec<Mat4> = joints.iter().map(|&j| conv(global_at(j, Some(an), t))).collect();
                let pose = pose_from_globals(&arm, &g);
                for (k, b) in arm.bones.iter().enumerate() {
                    if animated_chain(joints[k]) {
                        kw.key(&mut act, Some(&b.name), frame_of(t), pose[k], [true, true, true]);
                    }
                }
            }
            per_obj.push((*aid, act));
        }
        for (id, act) in per_obj {
            last_frame = last_frame.max(act.range().1);
            scene.actions.push(act);
            let ai = scene.actions.len() - 1;
            if first_assigned.insert(id) {
                if let Some(o) = scene.object_mut(id) {
                    o.anim.action = Some(ai);
                }
            }
        }
    }
    if !anims.is_empty() {
        if last_frame.ceil() as i32 > scene.frame_end {
            scene.frame_end = last_frame.ceil() as i32;
        }
        crate::anim::evaluate(scene, scene.frame);
    }
    let _ = &in_scene;
    Ok(created)
}
