//! Binary FBX 7.4 exporter (meshes, materials, embedded textures, skeleton + skin clusters, bind pose, animation).
use crate::anim::Channel;
use crate::eval::evaluate_ex;
use crate::io_gltf::{export_set, ExportOpts};
use crate::modifiers::Modifier;
use crate::nodes::resolved;
use crate::scene::{quat_to_euler, Scene};
use anyhow::Result;
use glam::{Mat4, Vec3};
use std::collections::HashMap;

pub enum P {
    I16(i16),
    Bool(bool),
    I32(i32),
    F32(f32),
    F64(f64),
    I64(i64),
    Str(String),
    Raw(Vec<u8>),
    AF64(Vec<f64>),
    AF32(Vec<f32>),
    AI32(Vec<i32>),
    AI64(Vec<i64>),
}

pub struct Node {
    pub name: String,
    pub props: Vec<P>,
    pub children: Vec<Node>,
}

pub fn n(name: &str, props: Vec<P>) -> Node {
    Node { name: name.into(), props, children: vec![] }
}
fn s(x: &str) -> P {
    P::Str(x.into())
}
impl Node {
    pub fn with(mut self, c: Vec<Node>) -> Node {
        self.children.extend(c);
        self
    }
    pub fn push(&mut self, c: Node) {
        self.children.push(c);
    }
}

fn write_props(out: &mut Vec<u8>, props: &[P]) {
    for p in props {
        match p {
            P::I16(v) => {
                out.push(b'Y');
                out.extend_from_slice(&v.to_le_bytes());
            }
            P::Bool(v) => {
                out.push(b'C');
                out.push(*v as u8);
            }
            P::I32(v) => {
                out.push(b'I');
                out.extend_from_slice(&v.to_le_bytes());
            }
            P::F32(v) => {
                out.push(b'F');
                out.extend_from_slice(&v.to_le_bytes());
            }
            P::F64(v) => {
                out.push(b'D');
                out.extend_from_slice(&v.to_le_bytes());
            }
            P::I64(v) => {
                out.push(b'L');
                out.extend_from_slice(&v.to_le_bytes());
            }
            P::Str(v) => {
                out.push(b'S');
                out.extend_from_slice(&(v.len() as u32).to_le_bytes());
                out.extend_from_slice(v.as_bytes());
            }
            P::Raw(v) => {
                out.push(b'R');
                out.extend_from_slice(&(v.len() as u32).to_le_bytes());
                out.extend_from_slice(v);
            }
            P::AF64(v) => arr(out, b'd', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
            P::AF32(v) => arr(out, b'f', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
            P::AI32(v) => arr(out, b'i', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
            P::AI64(v) => arr(out, b'l', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
        }
    }
}

fn arr(out: &mut Vec<u8>, t: u8, len: usize, data: Vec<u8>) {
    out.push(t);
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
}

fn write_node(out: &mut Vec<u8>, node: &Node) {
    let start = out.len();
    out.extend_from_slice(&[0u8; 12]);
    out.push(node.name.len() as u8);
    out.extend_from_slice(node.name.as_bytes());
    let ps = out.len();
    write_props(out, &node.props);
    let plen = out.len() - ps;
    for c in &node.children {
        write_node(out, c);
    }
    if !node.children.is_empty() || node.props.is_empty() {
        out.extend_from_slice(&[0u8; 13]);
    }
    let end = out.len() as u32;
    out[start..start + 4].copy_from_slice(&end.to_le_bytes());
    out[start + 4..start + 8].copy_from_slice(&(node.props.len() as u32).to_le_bytes());
    out[start + 8..start + 12].copy_from_slice(&(plen as u32).to_le_bytes());
}

const FILE_ID: [u8; 16] = [0x28, 0xb3, 0x2a, 0xeb, 0xb6, 0x24, 0xcc, 0xc2, 0xbf, 0xc8, 0xb0, 0x2a, 0xa9, 0x2b, 0xfc, 0xf1];
const FOOT_ID: [u8; 16] = [0xfa, 0xbc, 0xab, 0x09, 0xd0, 0xc8, 0xd4, 0x66, 0xb1, 0x76, 0xfb, 0x83, 0x1c, 0xf7, 0x26, 0x7e];
const FOOT_MAGIC: [u8; 16] = [0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29, 0x0b];

pub fn encode(top: &[Node]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"Kaydara FBX Binary  \x00\x1a\x00");
    out.extend_from_slice(&7400u32.to_le_bytes());
    for t in top {
        write_node(&mut out, t);
    }
    out.extend_from_slice(&[0u8; 13]);
    out.extend_from_slice(&FOOT_ID);
    out.extend_from_slice(&[0u8; 4]);
    let ofs = out.len() & 0x0f;
    let mut pad = ((ofs + 15) & !15) - ofs;
    if pad == 0 {
        pad = 16;
    }
    out.extend(std::iter::repeat(0u8).take(pad));
    out.extend_from_slice(&7400u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 120]);
    out.extend_from_slice(&FOOT_MAGIC);
    out
}

// Properties70 helpers
fn p70(name: &str, ty: &str, label: &str, flags: &str, vals: Vec<P>) -> Node {
    let mut props = vec![s(name), s(ty), s(label), s(flags)];
    props.extend(vals);
    n("P", props)
}
fn p_vec(name: &str, ty: &str, v: Vec3, flags: &str) -> Node {
    p70(name, ty, "", flags, vec![P::F64(v.x as f64), P::F64(v.y as f64), P::F64(v.z as f64)])
}
fn p_f(name: &str, v: f64) -> Node {
    p70(name, "double", "Number", "", vec![P::F64(v)])
}
fn p_i(name: &str, v: i32) -> Node {
    p70(name, "int", "Integer", "", vec![P::I32(v)])
}
fn props70(c: Vec<Node>) -> Node {
    n("Properties70", vec![]).with(c)
}
fn name_class(name: &str, class: &str) -> P {
    P::Str(format!("{name}\x00\x01{class}"))
}
fn m64(m: Mat4) -> P {
    P::AF64(m.to_cols_array().iter().map(|&x| x as f64).collect())
}

const KTIME: f64 = 46_186_158_000.0;

pub struct FbxOut {
    pub fbx: Vec<u8>,
    /// Texture files referenced by the FBX (also embedded), to write beside it.
    pub textures: Vec<(String, Vec<u8>)>,
}

pub fn export_fbx(scene: &Scene, opts: &ExportOpts) -> Result<FbxOut> {
    let ev = evaluate_ex(scene, None, opts.apply_modifiers, false);
    let ids = export_set(scene, opts.selected_only);
    let c = crate::io_gltf::basis(opts);
    let ci = c.inverse();
    let sc = Mat4::from_scale(Vec3::splat(opts.scale));
    let conv = |m: Mat4| c * m * ci;
    let mut next = 1_000_000i64;
    let mut uid = || {
        next += 1;
        next
    };
    let mut objects = n("Objects", vec![]);
    let mut conns = n("Connections", vec![]);
    let mut oo = |a: i64, b: i64, conns: &mut Node| conns.push(n("C", vec![s("OO"), P::I64(a), P::I64(b)]));
    let op = |a: i64, b: i64, prop: &str, conns: &mut Node| conns.push(n("C", vec![s("OP"), P::I64(a), P::I64(b), s(prop)]));
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut model_of: HashMap<u64, i64> = HashMap::new();
    let mut bone_models: HashMap<u64, Vec<i64>> = HashMap::new();
    let mut textures_out = vec![];
    let mut bind_pose_nodes: Vec<(i64, Mat4)> = vec![];

    let model_node = |id: i64, name: &str, kind: &str, local: Mat4| -> Node {
        let (sc_, q, t) = crate::io_gltf::decompose(local);
        let e = quat_to_euler(q) * (180.0 / std::f32::consts::PI);
        n("Model", vec![P::I64(id), name_class(name, "Model"), s(kind)]).with(vec![
            n("Version", vec![P::I32(232)]),
            props70(vec![
                p_vec("Lcl Translation", "Lcl Translation", t, "A"),
                p_vec("Lcl Rotation", "Lcl Rotation", e, "A"),
                p_vec("Lcl Scaling", "Lcl Scaling", sc_, "A"),
                p_i("DefaultAttributeIndex", 0),
                p70("InheritType", "enum", "", "", vec![P::I32(1)]),
            ]),
            n("Shading", vec![P::Bool(true)]),
            n("Culling", vec![s("CullingOff")]),
        ])
    };

    // models
    for &id in &ids {
        let o = scene.object(id).unwrap();
        let parent = o.parent.filter(|p| ids.contains(p));
        let pw = parent.map(|p| ev.world[&p]).unwrap_or(Mat4::IDENTITY);
        let local = pw.inverse() * ev.world[&id];
        let local = if parent.is_none() { sc * local } else { local };
        let mid = uid();
        let has_geo = ev.get(id).and_then(|e| e.mesh.as_ref()).map(|m| !m.faces.is_empty()).unwrap_or(false);
        let kind = if has_geo { "Mesh" } else { "Null" };
        objects.push(model_node(mid, &o.name, kind, conv(local)));
        *counts.entry("Model").or_default() += 1;
        model_of.insert(id, mid);
        if !has_geo {
            let na = uid();
            objects.push(n("NodeAttribute", vec![P::I64(na), name_class(&o.name, "NodeAttribute"), s("Null")]).with(vec![n("TypeFlags", vec![s("Null")])]));
            *counts.entry("NodeAttribute").or_default() += 1;
            oo(na, mid, &mut conns);
        }
        if let Some(arm) = o.armature() {
            let aw = sc * ev.world[&id];
            let globals: Vec<Mat4> = arm.bones.iter().map(|b| aw * b.rest_matrix()).collect();
            let mut bm = vec![];
            for (bi, b) in arm.bones.iter().enumerate() {
                let bid = uid();
                objects.push(model_node(bid, &b.name, "LimbNode", conv(arm.rest_local(bi))));
                *counts.entry("Model").or_default() += 1;
                let na = uid();
                objects.push(n("NodeAttribute", vec![P::I64(na), name_class(&b.name, "NodeAttribute"), s("LimbNode")]).with(vec![
                    props70(vec![p_f("Size", (b.length() * opts.scale * 100.0) as f64)]),
                    n("TypeFlags", vec![s("Skeleton")]),
                ]));
                *counts.entry("NodeAttribute").or_default() += 1;
                oo(na, bid, &mut conns);
                bind_pose_nodes.push((bid, conv(globals[bi])));
                bm.push(bid);
            }
            for (bi, b) in arm.bones.iter().enumerate() {
                let parent_id = b.parent.map(|p| bm[p]).unwrap_or(mid);
                oo(bm[bi], parent_id, &mut conns);
            }
            bone_models.insert(id, bm);
        }
    }
    for &id in &ids {
        let o = scene.object(id).unwrap();
        let parent = o.parent.filter(|p| ids.contains(p)).map(|p| model_of[&p]).unwrap_or(0);
        oo(model_of[&id], parent, &mut conns);
    }
    // materials
    let mut mat_ids: HashMap<usize, i64> = HashMap::new();
    let mut tex_ids: HashMap<usize, i64> = HashMap::new();
    // geometry
    for &id in &ids {
        let o = scene.object(id).unwrap();
        let Some(mesh) = ev.get(id).and_then(|e| e.mesh.as_ref()) else { continue };
        if mesh.faces.is_empty() {
            continue;
        }
        let rm = mesh.to_render();
        let gid = uid();
        let verts: Vec<f64> = rm.positions.iter().flat_map(|p| { let q = c.transform_point3(*p); [q.x as f64, q.y as f64, q.z as f64] }).collect();
        let mut pvi = vec![];
        let mut normals = vec![];
        let mut uv_index = vec![];
        let mut mats = vec![];
        for (slot, idx) in &rm.groups {
            for t in idx.chunks(3) {
                pvi.push(t[0] as i32);
                pvi.push(t[1] as i32);
                pvi.push(-(t[2] as i32) - 1);
                for &k in t {
                    let nn = c.transform_vector3(rm.normals[k as usize]).normalize_or(Vec3::Y);
                    normals.extend_from_slice(&[nn.x as f64, nn.y as f64, nn.z as f64]);
                    uv_index.push(k as i32);
                }
                mats.push(*slot as i32);
            }
        }
        let uvs: Vec<f64> = rm.uvs.iter().flat_map(|u| [u.x as f64, u.y as f64]).collect();
        let mut geo = n("Geometry", vec![P::I64(gid), name_class(&o.name, "Geometry"), s("Mesh")]).with(vec![
            props70(vec![]),
            n("GeometryVersion", vec![P::I32(124)]),
            n("Vertices", vec![P::AF64(verts)]),
            n("PolygonVertexIndex", vec![P::AI32(pvi)]),
            n("LayerElementNormal", vec![P::I32(0)]).with(vec![
                n("Version", vec![P::I32(101)]),
                n("Name", vec![s("")]),
                n("MappingInformationType", vec![s("ByPolygonVertex")]),
                n("ReferenceInformationType", vec![s("Direct")]),
                n("Normals", vec![P::AF64(normals)]),
            ]),
            n("LayerElementUV", vec![P::I32(0)]).with(vec![
                n("Version", vec![P::I32(101)]),
                n("Name", vec![s("UVMap")]),
                n("MappingInformationType", vec![s("ByPolygonVertex")]),
                n("ReferenceInformationType", vec![s("IndexToDirect")]),
                n("UV", vec![P::AF64(uvs)]),
                n("UVIndex", vec![P::AI32(uv_index.clone())]),
            ]),
            n("LayerElementMaterial", vec![P::I32(0)]).with(vec![
                n("Version", vec![P::I32(101)]),
                n("Name", vec![s("")]),
                n("MappingInformationType", vec![s("ByPolygon")]),
                n("ReferenceInformationType", vec![s("IndexToDirect")]),
                n("Materials", vec![P::AI32(mats)]),
            ]),
        ]);
        let mut layer = n("Layer", vec![P::I32(0)]).with(vec![
            n("Version", vec![P::I32(100)]),
            n("LayerElement", vec![]).with(vec![n("Type", vec![s("LayerElementNormal")]), n("TypedIndex", vec![P::I32(0)])]),
            n("LayerElement", vec![]).with(vec![n("Type", vec![s("LayerElementUV")]), n("TypedIndex", vec![P::I32(0)])]),
            n("LayerElement", vec![]).with(vec![n("Type", vec![s("LayerElementMaterial")]), n("TypedIndex", vec![P::I32(0)])]),
        ]);
        if !mesh.colors.is_empty() {
            let cols: Vec<f64> = rm.colors.iter().flat_map(|c| c.map(|x| x as f64)).collect();
            geo.push(n("LayerElementColor", vec![P::I32(0)]).with(vec![
                n("Version", vec![P::I32(101)]),
                n("Name", vec![s("Col")]),
                n("MappingInformationType", vec![s("ByPolygonVertex")]),
                n("ReferenceInformationType", vec![s("IndexToDirect")]),
                n("Colors", vec![P::AF64(cols)]),
                n("ColorIndex", vec![P::AI32(uv_index.clone())]),
            ]));
            layer.push(n("LayerElement", vec![]).with(vec![n("Type", vec![s("LayerElementColor")]), n("TypedIndex", vec![P::I32(0)])]));
        }
        geo.push(layer);
        objects.push(geo);
        *counts.entry("Geometry").or_default() += 1;
        let mid = model_of[&id];
        oo(gid, mid, &mut conns);
        let mesh_global = sc * ev.world[&id];
        bind_pose_nodes.push((mid, conv(mesh_global)));
        // materials (connect in slot order)
        let slots = if o.materials.is_empty() { vec![0usize] } else { o.materials.clone() };
        for mi in slots {
            let Some(mat) = scene.materials.get(mi) else { continue };
            let matid = match mat_ids.get(&mi) {
                Some(&x) => x,
                None => {
                    let m = resolved(mat);
                    let x = uid();
                    let bc = Vec3::new(m.base_color[0], m.base_color[1], m.base_color[2]);
                    let em = Vec3::from(m.emission);
                    objects.push(n("Material", vec![P::I64(x), name_class(&m.name, "Material"), s("")]).with(vec![
                        n("Version", vec![P::I32(102)]),
                        n("ShadingModel", vec![s("Phong")]),
                        n("MultiLayer", vec![P::I32(0)]),
                        props70(vec![
                            p_vec("DiffuseColor", "Color", bc, "A"),
                            p_f("DiffuseFactor", 1.0),
                            p_vec("EmissiveColor", "Color", em, "A"),
                            p_f("EmissiveFactor", m.emission_strength as f64),
                            p_vec("SpecularColor", "Color", Vec3::splat(1.0), "A"),
                            p_f("SpecularFactor", (1.0 - m.roughness as f64) * 0.5),
                            p_f("Shininess", ((1.0 - m.roughness) * 100.0) as f64),
                            p_f("ReflectionFactor", m.metallic as f64),
                            p_f("Opacity", m.base_color[3] as f64),
                            p_vec("Diffuse", "Vector3D", bc, ""),
                            p_vec("Emissive", "Vector3D", em, ""),
                        ]),
                    ]));
                    *counts.entry("Material").or_default() += 1;
                    for (img, prop) in [(m.base_color_tex, "DiffuseColor"), (m.normal_tex, "NormalMap"), (m.emission_tex, "EmissiveColor")] {
                        let Some(img) = img else { continue };
                        let Some(im) = scene.images.get(img) else { continue };
                        let tid = match tex_ids.get(&img) {
                            Some(&t) => t,
                            None => {
                                let fname = format!("{}.png", sanitize(&im.name));
                                let png = im.to_png();
                                let vid = uid();
                                objects.push(n("Video", vec![P::I64(vid), name_class(&im.name, "Video"), s("Clip")]).with(vec![
                                    n("Type", vec![s("Clip")]),
                                    props70(vec![p70("Path", "KString", "XRefUrl", "", vec![s(&fname)])]),
                                    n("UseMipMap", vec![P::I32(0)]),
                                    n("Filename", vec![s(&fname)]),
                                    n("RelativeFilename", vec![s(&fname)]),
                                    n("Content", vec![P::Raw(png.clone())]),
                                ]));
                                *counts.entry("Video").or_default() += 1;
                                let t = uid();
                                objects.push(n("Texture", vec![P::I64(t), name_class(&im.name, "Texture"), s("")]).with(vec![
                                    n("Type", vec![s("TextureVideoClip")]),
                                    n("Version", vec![P::I32(202)]),
                                    n("TextureName", vec![name_class(&im.name, "Texture")]),
                                    props70(vec![p70("UseMaterial", "bool", "", "", vec![P::I32(1)])]),
                                    n("Media", vec![name_class(&im.name, "Video")]),
                                    n("FileName", vec![s(&fname)]),
                                    n("RelativeFilename", vec![s(&fname)]),
                                    n("ModelUVTranslation", vec![P::F64(0.0), P::F64(0.0)]),
                                    n("ModelUVScaling", vec![P::F64(1.0), P::F64(1.0)]),
                                    n("Texture_Alpha_Source", vec![s("None")]),
                                    n("Cropping", vec![P::I32(0), P::I32(0), P::I32(0), P::I32(0)]),
                                ]));
                                *counts.entry("Texture").or_default() += 1;
                                oo(vid, t, &mut conns);
                                textures_out.push((fname, png));
                                tex_ids.insert(img, t);
                                t
                            }
                        };
                        op(tid, x, prop, &mut conns);
                    }
                    mat_ids.insert(mi, x);
                    x
                }
            };
            oo(matid, mid, &mut conns);
        }
        // skin
        let skin_arm = o.modifiers.iter().find_map(|m| if let Modifier::Armature { object } = m.kind { Some(object) } else { None }).filter(|a| ids.contains(a));
        if let (Some(aid), false) = (skin_arm, mesh.weights.is_empty()) {
            let arm = scene.object(aid).unwrap().armature().unwrap();
            let aw = sc * ev.world[&aid];
            let skid = uid();
            objects.push(n("Deformer", vec![P::I64(skid), name_class(&format!("{}Skin", o.name), "Deformer"), s("Skin")]).with(vec![
                n("Version", vec![P::I32(101)]),
                n("Link_DeformAcuracy", vec![P::F64(50.0)]),
            ]));
            *counts.entry("Deformer").or_default() += 1;
            oo(skid, gid, &mut conns);
            for (bi, b) in arm.bones.iter().enumerate() {
                let mut idx = vec![];
                let mut wts = vec![];
                for (rv, &sv) in rm.src_vert.iter().enumerate() {
                    let ws = &mesh.weights[sv as usize];
                    let tot: f32 = ws.iter().map(|x| x.1).sum();
                    if let Some(w) = ws.iter().find(|x| x.0 as usize == bi) {
                        if w.1 > 1e-4 && tot > 0.0 {
                            idx.push(rv as i32);
                            wts.push((w.1 / tot) as f64);
                        }
                    }
                }
                let link = conv(aw * b.rest_matrix());
                let cl = uid();
                objects.push(n("Deformer", vec![P::I64(cl), name_class(&b.name, "SubDeformer"), s("Cluster")]).with(vec![
                    n("Version", vec![P::I32(100)]),
                    n("UserData", vec![s(""), s("")]),
                    n("Indexes", vec![P::AI32(idx)]),
                    n("Weights", vec![P::AF64(wts)]),
                    // FBX SDK convention (Roblox, Rustudio, Assimp): Transform = the mesh's global matrix at bind time
                    n("Transform", vec![m64(conv(mesh_global))]),
                    n("TransformLink", vec![m64(link)]),
                ]));
                *counts.entry("Deformer").or_default() += 1;
                oo(cl, skid, &mut conns);
                oo(bone_models[&aid][bi], cl, &mut conns);
            }
        }
    }
    // bind pose
    if !bone_models.is_empty() {
        let pid = uid();
        let mut pose = n("Pose", vec![P::I64(pid), name_class("BindPose", "Pose"), s("BindPose")]).with(vec![
            n("Type", vec![s("BindPose")]),
            n("Version", vec![P::I32(100)]),
            n("NbPoseNodes", vec![P::I32(bind_pose_nodes.len() as i32)]),
        ]);
        for (nid, m) in &bind_pose_nodes {
            pose.push(n("PoseNode", vec![]).with(vec![n("Node", vec![P::I64(*nid)]), n("Matrix", vec![m64(*m)])]));
        }
        objects.push(pose);
        *counts.entry("Pose").or_default() += 1;
    }
    // animation
    let mut take_range = (0.0f32, 0.0f32);
    if opts.animations {
        let mut have = false;
        let stack = uid();
        let layer = uid();
        for &id in &ids {
            let o = scene.object(id).unwrap();
            let Some(act) = o.anim.action.and_then(|a| scene.actions.get(a)) else { continue };
            let (f0, f1) = act.range();
            if f1 <= f0 {
                continue;
            }
            if !have {
                take_range = (f0, f1);
            } else {
                take_range = (take_range.0.min(f0), take_range.1.max(f1));
            }
            have = true;
            let frames: Vec<f32> = (f0.floor() as i32..=f1.ceil() as i32).map(|f| f as f32).collect();
            let mut targets: Vec<(i64, Vec<Mat4>)> = vec![];
            if act.curves.iter().any(|c| c.bone.is_none() && !matches!(c.channel, Channel::ShapeKey(_))) {
                let is_root = o.parent.filter(|p| ids.contains(p)).is_none();
                let mats = frames.iter().map(|&f| {
                    let mut xf = o.xf;
                    for cu in act.curves.iter().filter(|c| c.bone.is_none()) {
                        let v = cu.eval(f);
                        let i = cu.index as usize;
                        match cu.channel {
                            Channel::Location => xf.loc[i] = v,
                            Channel::Rotation => xf.rot[i] = v,
                            Channel::Scale => xf.scale[i] = v,
                            _ => {}
                        }
                    }
                    conv(if is_root { sc * xf.matrix() } else { xf.matrix() })
                }).collect();
                targets.push((model_of[&id], mats));
            }
            if let (Some(arm), Some(bm)) = (o.armature(), bone_models.get(&id)) {
                for (bi, b) in arm.bones.iter().enumerate() {
                    if !act.curves.iter().any(|c| c.bone.as_deref() == Some(&b.name)) {
                        continue;
                    }
                    let mats = frames.iter().map(|&f| {
                        let mut xf = o.pose.get(bi).copied().unwrap_or_default();
                        for cu in act.curves.iter().filter(|c| c.bone.as_deref() == Some(&b.name)) {
                            let v = cu.eval(f);
                            let i = cu.index as usize;
                            match cu.channel {
                                Channel::Location => xf.loc[i] = v,
                                Channel::Rotation => xf.rot[i] = v,
                                Channel::Scale => xf.scale[i] = v,
                                _ => {}
                            }
                        }
                        conv(arm.rest_local(bi) * xf.matrix())
                    }).collect();
                    targets.push((bm[bi], mats));
                }
            }
            let times: Vec<i64> = frames.iter().map(|f| (((f - f0) / scene.fps) as f64 * KTIME) as i64).collect();
            for (model, mats) in targets {
                let mut tr = vec![];
                let mut ro = vec![];
                let mut scl = vec![];
                let mut prev = Vec3::ZERO;
                for m in &mats {
                    let (s_, q, t) = crate::io_gltf::decompose(*m);
                    let mut e = quat_to_euler(q) * (180.0 / std::f32::consts::PI);
                    // unwrap euler discontinuities
                    for k in 0..3 {
                        while e[k] - prev[k] > 180.0 {
                            e[k] -= 360.0;
                        }
                        while e[k] - prev[k] < -180.0 {
                            e[k] += 360.0;
                        }
                    }
                    prev = e;
                    tr.push(t);
                    ro.push(e);
                    scl.push(s_);
                }
                for (label, prop, vals) in [("T", "Lcl Translation", tr), ("R", "Lcl Rotation", ro), ("S", "Lcl Scaling", scl)] {
                    let cn = uid();
                    let v0 = vals[0];
                    objects.push(n("AnimationCurveNode", vec![P::I64(cn), name_class(label, "AnimCurveNode"), s("")]).with(vec![props70(vec![
                        p70("d|X", "Number", "", "A", vec![P::F64(v0.x as f64)]),
                        p70("d|Y", "Number", "", "A", vec![P::F64(v0.y as f64)]),
                        p70("d|Z", "Number", "", "A", vec![P::F64(v0.z as f64)]),
                    ])]));
                    *counts.entry("AnimationCurveNode").or_default() += 1;
                    oo(cn, layer, &mut conns);
                    op(cn, model, prop, &mut conns);
                    for (k, axis) in ["d|X", "d|Y", "d|Z"].iter().enumerate() {
                        let cv = uid();
                        let kv: Vec<f32> = vals.iter().map(|v| v[k]).collect();
                        objects.push(n("AnimationCurve", vec![P::I64(cv), name_class("", "AnimCurve"), s("")]).with(vec![
                            n("Default", vec![P::F64(kv[0] as f64)]),
                            n("KeyVer", vec![P::I32(4008)]),
                            n("KeyTime", vec![P::AI64(times.clone())]),
                            n("KeyValueFloat", vec![P::AF32(kv)]),
                            n("KeyAttrFlags", vec![P::AI32(vec![0x4])]),
                            n("KeyAttrDataFloat", vec![P::AF32(vec![0.0, 0.0, 0.0, 0.0])]),
                            n("KeyAttrRefCount", vec![P::AI32(vec![times.len() as i32])]),
                        ]));
                        *counts.entry("AnimationCurve").or_default() += 1;
                        op(cv, cn, axis, &mut conns);
                    }
                }
            }
        }
        if have {
            let t1 = (((take_range.1 - take_range.0) / scene.fps) as f64 * KTIME) as i64;
            objects.push(n("AnimationStack", vec![P::I64(stack), name_class("Take", "AnimStack"), s("")]).with(vec![props70(vec![
                p70("LocalStart", "KTime", "Time", "", vec![P::I64(0)]),
                p70("LocalStop", "KTime", "Time", "", vec![P::I64(t1)]),
                p70("ReferenceStart", "KTime", "Time", "", vec![P::I64(0)]),
                p70("ReferenceStop", "KTime", "Time", "", vec![P::I64(t1)]),
            ])]));
            objects.push(n("AnimationLayer", vec![P::I64(layer), name_class("BaseLayer", "AnimLayer"), s("")]).with(vec![props70(vec![])]));
            *counts.entry("AnimationStack").or_default() += 1;
            *counts.entry("AnimationLayer").or_default() += 1;
            oo(layer, stack, &mut conns);
        }
    }
    // header / settings
    let header = n("FBXHeaderExtension", vec![]).with(vec![
        n("FBXHeaderVersion", vec![P::I32(1003)]),
        n("FBXVersion", vec![P::I32(7400)]),
        n("EncryptionType", vec![P::I32(0)]),
        n("CreationTimeStamp", vec![]).with(vec![
            n("Version", vec![P::I32(1000)]),
            n("Year", vec![P::I32(2026)]),
            n("Month", vec![P::I32(1)]),
            n("Day", vec![P::I32(1)]),
            n("Hour", vec![P::I32(0)]),
            n("Minute", vec![P::I32(0)]),
            n("Second", vec![P::I32(0)]),
            n("Millisecond", vec![P::I32(0)]),
        ]),
        n("Creator", vec![s(concat!("Rust Blender ", env!("CARGO_PKG_VERSION"), " FBX exporter"))]),
    ]);
    let fps = scene.fps as f64;
    let global = n("GlobalSettings", vec![]).with(vec![
        n("Version", vec![P::I32(1000)]),
        props70(vec![
            p_i("UpAxis", 1),
            p_i("UpAxisSign", 1),
            p_i("FrontAxis", 2),
            p_i("FrontAxisSign", 1),
            p_i("CoordAxis", 0),
            p_i("CoordAxisSign", 1),
            p_i("OriginalUpAxis", 2),
            p_i("OriginalUpAxisSign", 1),
            p_f("UnitScaleFactor", opts.unit_scale_factor as f64),
            p_f("OriginalUnitScaleFactor", opts.unit_scale_factor as f64),
            p70("AmbientColor", "ColorRGB", "Color", "", vec![P::F64(0.0), P::F64(0.0), P::F64(0.0)]),
            p70("DefaultCamera", "KString", "", "", vec![s("Producer Perspective")]),
            p70("TimeMode", "enum", "", "", vec![P::I32(14)]),
            p70("TimeSpanStart", "KTime", "Time", "", vec![P::I64(0)]),
            p70("TimeSpanStop", "KTime", "Time", "", vec![P::I64((((take_range.1 - take_range.0) as f64) / fps * KTIME) as i64)]),
            p70("CustomFrameRate", "double", "Number", "", vec![P::F64(fps)]),
        ]),
    ]);
    let docs = n("Documents", vec![]).with(vec![
        n("Count", vec![P::I32(1)]),
        n("Document", vec![P::I64(1), s("Scene"), s("Scene")]).with(vec![
            props70(vec![p70("SourceObject", "object", "", "", vec![]), p70("ActiveAnimStackName", "KString", "", "", vec![s("Take")])]),
            n("RootNode", vec![P::I64(0)]),
        ]),
    ]);
    let total: usize = counts.values().sum::<usize>() + 1;
    let mut defs = n("Definitions", vec![]).with(vec![n("Version", vec![P::I32(100)]), n("Count", vec![P::I32(total as i32)])]);
    defs.push(n("ObjectType", vec![s("GlobalSettings")]).with(vec![n("Count", vec![P::I32(1)])]));
    let mut keys: Vec<_> = counts.iter().collect();
    keys.sort();
    for (k, v) in keys {
        defs.push(n("ObjectType", vec![s(k)]).with(vec![n("Count", vec![P::I32(*v as i32)])]));
    }
    let takes = n("Takes", vec![]).with(vec![
        n("Current", vec![s("Take")]),
        n("Take", vec![s("Take")]).with(vec![
            n("FileName", vec![s("Take.tak")]),
            n("LocalTime", vec![P::I64(0), P::I64((((take_range.1 - take_range.0) as f64) / fps * KTIME) as i64)]),
            n("ReferenceTime", vec![P::I64(0), P::I64((((take_range.1 - take_range.0) as f64) / fps * KTIME) as i64)]),
        ]),
    ]);
    let top = vec![
        header,
        n("FileId", vec![P::Raw(FILE_ID.to_vec())]),
        n("CreationTime", vec![s("1970-01-01 10:00:00:000")]),
        n("Creator", vec![s(concat!("Rust Blender ", env!("CARGO_PKG_VERSION"), " FBX exporter"))]),
        global,
        docs,
        n("References", vec![]),
        defs,
        objects,
        conns,
        takes,
    ];
    let _ = (P::I16(0), P::F32(0.0));
    Ok(FbxOut { fbx: encode(&top), textures: textures_out })
}

pub fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

// ------------- minimal binary FBX reader (used by tests and import sanity checks) -------------
pub struct RNode {
    pub name: String,
    pub props: Vec<String>,
    pub children: Vec<RNode>,
}

pub fn parse(data: &[u8]) -> Result<Vec<RNode>> {
    anyhow::ensure!(data.len() > 27 && &data[..20] == b"Kaydara FBX Binary  ", "not a binary FBX");
    let mut pos = 27;
    let mut out = vec![];
    while pos + 13 <= data.len() {
        let (node, np) = read_node(data, pos)?;
        pos = np;
        match node {
            Some(n) => out.push(n),
            None => break,
        }
    }
    Ok(out)
}

fn rd_u32(d: &[u8], p: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(d.get(p..p + 4).ok_or(anyhow::anyhow!("eof"))?.try_into()?))
}

fn read_node(d: &[u8], pos: usize) -> Result<(Option<RNode>, usize)> {
    let end = rd_u32(d, pos)? as usize;
    let nprops = rd_u32(d, pos + 4)? as usize;
    let plen = rd_u32(d, pos + 8)? as usize;
    let nlen = d[pos + 12] as usize;
    if end == 0 {
        return Ok((None, pos + 13));
    }
    anyhow::ensure!(end <= d.len() && end > pos, "bad end offset");
    let name = String::from_utf8_lossy(&d[pos + 13..pos + 13 + nlen]).to_string();
    let mut p = pos + 13 + nlen;
    let pend = p + plen;
    let mut props = vec![];
    for _ in 0..nprops {
        let t = d[p];
        p += 1;
        let sz = match t {
            b'Y' => 2,
            b'C' => 1,
            b'I' | b'F' => 4,
            b'D' | b'L' => 8,
            b'S' | b'R' => {
                let l = rd_u32(d, p)? as usize;
                if t == b'S' {
                    props.push(String::from_utf8_lossy(&d[p + 4..p + 4 + l]).to_string());
                } else {
                    props.push(format!("<raw {l}>"));
                }
                p += 4 + l;
                continue;
            }
            b'f' | b'd' | b'l' | b'i' | b'b' => {
                let len = rd_u32(d, p)?;
                let clen = rd_u32(d, p + 8)? as usize;
                props.push(format!("<arr {} x{}>", t as char, len));
                p += 12 + clen;
                continue;
            }
            _ => anyhow::bail!("bad prop type {t}"),
        };
        props.push(format!("<{} {:?}>", t as char, &d[p..p + sz]));
        p += sz;
    }
    anyhow::ensure!(p == pend, "property length mismatch in {name}");
    let mut children = vec![];
    while p < end {
        let (c, np) = read_node(d, p)?;
        p = np;
        match c {
            Some(c) => children.push(c),
            None => break,
        }
    }
    anyhow::ensure!(p == end, "node {name} size mismatch");
    Ok((Some(RNode { name, props, children }), end))
}
