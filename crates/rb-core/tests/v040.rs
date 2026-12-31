//! 0.4.0 tests: FBX import (binary 7.4/7.5, ASCII), glTF skin/animation import, freehand knife,
//! snapping (vertex/edge/edge midpoint/face, rotate/scale), HDR/EXR images, Rustudio export.
use glam::{Mat4, Vec2, Vec3};
use rb_core::commands::{self, Doc};
use rb_core::mesh::Mesh;
use rb_core::scene::*;
use serde_json::json;
use std::collections::HashMap;

fn tmpdir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("rb040_{tag}_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Same scene as core.rs's rich_scene: textured cube with keys + a shape key, R15 rig with an animated arm.
fn rich_scene(tag: &str) -> Doc {
    let mut d = Doc::new(tmpdir(tag));
    commands::execute(&mut d, "set_material", &json!({"name": "Cube", "color": [1, 0, 0, 1]})).unwrap();
    d.scene.images.push(ImageTex::new_blank("checker", 8, 8, [255, 0, 255, 255]));
    d.scene.materials[1].base_color_tex = Some(0);
    commands::execute(&mut d, "add_r15_rig", &json!({})).unwrap();
    for (f, r) in [(1, 0), (10, 60)] {
        commands::execute(&mut d, "pose_bone", &json!({"armature": "R15Rig", "bone": "LeftUpperArm", "rotation_deg": [r, 0, 0]})).unwrap();
        commands::execute(&mut d, "add_keyframe", &json!({"name": "R15Rig", "bone": "LeftUpperArm", "frame": f, "channels": ["rotation"]})).unwrap();
    }
    commands::execute(&mut d, "add_keyframe", &json!({"name": "Cube", "frame": 1})).unwrap();
    commands::execute(&mut d, "transform", &json!({"name": "Cube", "location": [0, 0, 3], "rotation_deg": [0, 0, 90]})).unwrap();
    commands::execute(&mut d, "add_keyframe", &json!({"name": "Cube", "frame": 20})).unwrap();
    d
}

/// World-space vertices of every mesh, evaluated (modifiers + skinning) at `frame`.
fn world_points(sc: &Scene, frame: f32) -> Vec<Vec3> {
    let mut s = sc.clone();
    rb_core::anim::evaluate(&mut s, frame);
    let ev = rb_core::eval::evaluate(&s, None, true);
    let mut out = vec![];
    for eo in &ev.objects {
        if let Some(m) = &eo.mesh {
            if m.faces.is_empty() {
                continue;
            }
            out.extend(m.verts.iter().map(|v| eo.world.transform_point3(*v)));
        }
    }
    out
}

/// Largest distance from any point of `a` to its nearest point in `b` (and vice versa).
fn hausdorff(a: &[Vec3], b: &[Vec3]) -> f32 {
    let one = |x: &[Vec3], y: &[Vec3]| x.iter().map(|p| y.iter().map(|q| p.distance(*q)).fold(f32::MAX, f32::min)).fold(0.0f32, f32::max);
    one(a, b).max(one(b, a))
}

fn assert_same_motion(orig: &Scene, imported: &Scene, what: &str) {
    for f in [1.0, 5.0, 10.0, 20.0] {
        let (a, b) = (world_points(orig, f), world_points(imported, f));
        assert!(!b.is_empty(), "{what}: nothing imported");
        let h = hausdorff(&a, &b);
        assert!(h < 2e-3, "{what}: frame {f}: imported geometry is {h} away from the original");
    }
}

#[test]
fn fbx_binary_round_trip_mesh_skin_animation_materials() {
    let d = rich_scene("fbxrt");
    let out = rb_core::io_fbx::export_fbx(&d.scene, &Default::default()).unwrap();
    let dir = tmpdir("fbxrt_files");
    let p = dir.join("rich.fbx");
    std::fs::write(&p, &out.fbx).unwrap();
    let mut s2 = Scene::default();
    s2.objects.clear();
    let ids = commands::import_file(&mut s2, &p).unwrap();
    assert!(ids.len() >= 4, "imported {} objects", ids.len());
    // skeleton
    let arm = s2.objects.iter().find_map(|o| o.armature()).expect("an armature");
    assert_eq!(arm.bones.len(), 16);
    assert!(arm.find("LeftUpperArm").is_some() && arm.find("LowerTorso").is_some());
    // skinned body
    let body = s2.objects.iter().find(|o| o.modifiers.iter().any(|m| matches!(m.kind, rb_core::modifiers::Modifier::Armature { .. }))).expect("a skinned mesh");
    let bm = body.mesh().unwrap();
    assert!(bm.weights.iter().filter(|w| !w.is_empty()).count() > bm.verts.len() / 2);
    for w in bm.weights.iter().filter(|w| !w.is_empty()) {
        assert!((w.iter().map(|x| x.1).sum::<f32>() - 1.0).abs() < 1e-3);
    }
    // material + embedded texture
    assert!(s2.materials.iter().any(|m| (m.base_color[0] - 1.0).abs() < 1e-3 && m.base_color[1] < 1e-3 || m.base_color_tex.is_some()));
    assert!(s2.images.iter().any(|i| i.width == 8 && i.height == 8));
    // animation: the same motion at several frames (skinned arm + moving cube)
    assert!(s2.actions.len() >= 2);
    assert_same_motion(&d.scene, &s2, "FBX binary");
    // scale: units are metres again (UnitScaleFactor 100 since 0.4.0)
    let nodes = rb_core::io_fbx::parse(&out.fbx).unwrap();
    let gs = nodes.iter().find(|n| n.name == "GlobalSettings").unwrap();
    let p70 = gs.children.iter().find(|n| n.name == "Properties70").unwrap();
    assert!(p70.children.iter().any(|p| p.props.first().map(|x| x == "UnitScaleFactor").unwrap_or(false)));
}

// ---- a tiny FBX writer for 7.5 (64-bit records) with zlib-compressed arrays, from parsed nodes
fn write_wide(nodes: &[rb_core::io_fbx_import::FNode]) -> Vec<u8> {
    use rb_core::io_fbx_import::{FNode, FProp};
    use std::io::Write;
    fn props(out: &mut Vec<u8>, ps: &[FProp]) {
        for p in ps {
            match p {
                FProp::I(x) => {
                    out.push(b'L');
                    out.extend_from_slice(&x.to_le_bytes());
                }
                FProp::F(x) => {
                    out.push(b'D');
                    out.extend_from_slice(&x.to_le_bytes());
                }
                FProp::B(b) => {
                    out.push(b'C');
                    out.push(*b as u8);
                }
                FProp::S(s) => {
                    out.push(b'S');
                    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
                    out.extend_from_slice(s.as_bytes());
                }
                FProp::Raw(r) => {
                    out.push(b'R');
                    out.extend_from_slice(&(r.len() as u32).to_le_bytes());
                    out.extend_from_slice(r);
                }
                FProp::AI(v) => arr(out, b'l', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
                FProp::AF(v) => arr(out, b'd', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
            }
        }
    }
    fn arr(out: &mut Vec<u8>, t: u8, len: usize, raw: Vec<u8>) {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw).unwrap();
        let c = z.finish().unwrap();
        out.push(t);
        out.extend_from_slice(&(len as u32).to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(c.len() as u32).to_le_bytes());
        out.extend_from_slice(&c);
    }
    fn node(out: &mut Vec<u8>, n: &FNode) {
        let start = out.len();
        out.extend_from_slice(&[0u8; 24]);
        out.push(n.name.len() as u8);
        out.extend_from_slice(n.name.as_bytes());
        let ps = out.len();
        props(out, &n.props);
        let plen = out.len() - ps;
        for c in &n.children {
            node(out, c);
        }
        if !n.children.is_empty() {
            out.extend_from_slice(&[0u8; 25]);
        }
        let end = out.len() as u64;
        out[start..start + 8].copy_from_slice(&end.to_le_bytes());
        out[start + 8..start + 16].copy_from_slice(&(n.props.len() as u64).to_le_bytes());
        out[start + 16..start + 24].copy_from_slice(&(plen as u64).to_le_bytes());
    }
    let mut out = b"Kaydara FBX Binary  \x00\x1a\x00".to_vec();
    out.extend_from_slice(&7500u32.to_le_bytes());
    for n in nodes {
        node(&mut out, n);
    }
    out.extend_from_slice(&[0u8; 25]);
    out
}

#[test]
fn fbx_75_wide_records_and_zlib_arrays() {
    let d = rich_scene("fbx75");
    let out = rb_core::io_fbx::export_fbx(&d.scene, &Default::default()).unwrap();
    let (v, nodes) = rb_core::io_fbx_import::parse_binary(&out.fbx).unwrap();
    assert_eq!(v, 7400);
    let wide = write_wide(&nodes);
    let (v2, nodes2) = rb_core::io_fbx_import::parse_binary(&wide).unwrap();
    assert_eq!(v2, 7500);
    assert_eq!(nodes.len(), nodes2.len());
    let mut s2 = Scene::default();
    s2.objects.clear();
    rb_core::io_fbx_import::import(&mut s2, &wide, "wide", None).unwrap();
    assert_same_motion(&d.scene, &s2, "FBX 7.5 zlib");
}

const ASCII_FBX: &str = r#"; FBX 7.4.0 project file
; ----------------------------------------------------
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	FBXVersion: 7400
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",1
		P: "UpAxisSign", "int", "Integer", "",1
		P: "FrontAxis", "int", "Integer", "",2
		P: "FrontAxisSign", "int", "Integer", "",1
		P: "CoordAxis", "int", "Integer", "",0
		P: "CoordAxisSign", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",1
	}
}
Objects:  {
	Geometry: 100, "Geometry::Plane", "Mesh" {
		Vertices: *12 {
			a: -100,0,-100,100,0,-100,100,0,100,
			-100,0,100
		}
		PolygonVertexIndex: *4 {
			a: 0,3,2,-2
		}
		LayerElementUV: 0 {
			MappingInformationType: "ByPolygonVertex"
			ReferenceInformationType: "IndexToDirect"
			UV: *8 {
				a: 0,0,1,0,1,1,0,1
			}
			UVIndex: *4 {
				a: 0,3,2,1
			}
		}
		LayerElementMaterial: 0 {
			MappingInformationType: "AllSame"
			ReferenceInformationType: "IndexToDirect"
			Materials: *1 {
				a: 0
			}
		}
	}
	Model: 200, "Model::Plane", "Mesh" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",0,50,0
			P: "Lcl Rotation", "Lcl Rotation", "", "A",0,0,0
			P: "Lcl Scaling", "Lcl Scaling", "", "A",1,1,1
		}
	}
	Material: 300, "Material::Green", "" {
		ShadingModel: "phong"
		Properties70:  {
			P: "DiffuseColor", "Color", "", "A",0.1,0.8,0.2
		}
	}
	AnimationStack: 400, "AnimStack::Take 001", "" {
	}
	AnimationLayer: 401, "AnimLayer::BaseLayer", "" {
	}
	AnimationCurveNode: 402, "AnimCurveNode::T", "" {
		Properties70:  {
			P: "d|X", "Number", "", "A",0
			P: "d|Y", "Number", "", "A",50
			P: "d|Z", "Number", "", "A",0
		}
	}
	AnimationCurve: 403, "AnimCurve::", "" {
		Default: 0
		KeyVer: 4008
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,200
		}
	}
}
Connections:  {
	C: "OO",200,0
	C: "OO",100,200
	C: "OO",300,200
	C: "OO",401,400
	C: "OO",402,401
	C: "OP",402,200, "Lcl Translation"
	C: "OP",403,402, "d|X"
}
"#;

#[test]
fn fbx_ascii_import() {
    let mut s = Scene::default();
    s.objects.clear();
    s.fps = 24.0;
    let ids = rb_core::io_fbx_import::import(&mut s, ASCII_FBX.as_bytes(), "ascii", None).unwrap();
    assert_eq!(ids.len(), 1);
    let o = s.object(ids[0]).unwrap();
    assert_eq!(o.name, "Plane");
    let m = o.mesh().unwrap();
    assert_eq!((m.verts.len(), m.faces.len()), (4, 1));
    // 200 cm plane -> 2 m, lying flat (file Y-up -> Z-up), lifted 50 cm
    let (lo, hi) = m.bounds();
    assert!(((hi - lo) - Vec3::new(2.0, 2.0, 0.0)).abs().max_element() < 1e-4, "{lo} {hi}");
    assert!((o.xf.loc - Vec3::new(0.0, 0.0, 0.5)).abs().max_element() < 1e-4, "{:?}", o.xf.loc);
    // UVs and material
    let uvs: Vec<Vec2> = m.faces[0].uv.clone();
    assert!(uvs.contains(&Vec2::new(1.0, 1.0)) && uvs.contains(&Vec2::new(0.0, 0.0)));
    let mat = &s.materials[o.materials[0]];
    assert_eq!(mat.name, "Green");
    assert!((mat.base_color[1] - 0.8).abs() < 1e-4);
    // face normal points up (+Z) after the axis change
    let n = (m.verts[m.faces[0].v[1] as usize] - m.verts[m.faces[0].v[0] as usize]).cross(m.verts[m.faces[0].v[2] as usize] - m.verts[m.faces[0].v[0] as usize]);
    assert!(n.z > 0.0, "normal {n}");
    // animation: X goes 0 -> 2 m over one second (frames 1..25)
    let act = &s.actions[o.anim.action.unwrap()];
    let x = act.curves.iter().find(|c| c.channel == rb_core::anim::Channel::Location && c.index == 0).unwrap();
    assert!((x.eval(1.0)).abs() < 1e-4 && (x.eval(25.0) - 2.0).abs() < 1e-3 && (x.eval(13.0) - 1.0).abs() < 1e-2);
}

#[test]
fn gltf_skin_and_animation_import_round_trip() {
    let d = rich_scene("gltfrt");
    let glb = rb_core::io_gltf::export_glb(&d.scene, &Default::default()).unwrap();
    let mut s2 = Scene::default();
    s2.objects.clear();
    rb_core::io_gltf::import(&mut s2, &glb, "rt").unwrap();
    let arm = s2.objects.iter().find_map(|o| o.armature()).expect("glTF skin becomes an armature");
    assert_eq!(arm.bones.len(), 16);
    let body = s2.objects.iter().find(|o| o.modifiers.iter().any(|m| matches!(m.kind, rb_core::modifiers::Modifier::Armature { .. }))).expect("skinned mesh");
    assert!(body.mesh().unwrap().weights.iter().any(|w| !w.is_empty()));
    assert!(s2.actions.len() >= 2);
    assert_same_motion(&d.scene, &s2, "glTF");
    // morph targets come back as shape keys
    let mut d2 = Doc::new(tmpdir("gltfmorph"));
    commands::execute(&mut d2, "shape_key", &json!({"name": "Cube", "action": "add", "key": "Basis"})).unwrap();
    commands::execute(&mut d2, "shape_key", &json!({"name": "Cube", "action": "add", "key": "Squash"})).unwrap();
    let glb2 = rb_core::io_gltf::export_glb(&d2.scene, &Default::default()).unwrap();
    let mut s3 = Scene::default();
    s3.objects.clear();
    rb_core::io_gltf::import(&mut s3, &glb2, "m").unwrap();
    let cube = s3.objects.iter().find(|o| o.mesh().is_some()).unwrap();
    assert!(!cube.mesh().unwrap().shape_keys.is_empty(), "morph targets -> shape keys");
}

fn cube_mesh() -> Mesh {
    rb_core::primitives::cube(2.0)
}

fn assert_closed(m: &Mesh, what: &str) {
    let mut directed: HashMap<(u32, u32), usize> = HashMap::new();
    for f in &m.faces {
        for i in 0..f.v.len() {
            *directed.entry((f.v[i], f.v[(i + 1) % f.v.len()])).or_default() += 1;
        }
    }
    for (&(a, b), &c) in &directed {
        assert_eq!(c, 1, "{what}: directed edge {a}->{b} used {c} times");
        assert_eq!(directed.get(&(b, a)), Some(&1), "{what}: edge {a}->{b} has no opposite");
    }
}

#[test]
fn freehand_knife_follows_the_path() {
    // looking straight down at a 2 m cube; an L-shaped path over its top face
    let eye = Vec3::new(0.0, 0.0, 10.0);
    let mut m = cube_mesh();
    let pts = [Vec3::new(-2.0, 0.0, 2.0), Vec3::new(0.0, 0.0, 2.0), Vec3::new(0.0, -2.0, 2.0)];
    let before = m.faces.len();
    let cut = rb_core::ops::knife_path(&mut m, &pts, Some(eye), Vec3::NEG_Z);
    assert!(cut >= 3, "cut {cut} faces");
    assert!(m.faces.len() > before);
    assert_closed(&m, "knife path");
    // the +X side face lies outside both segments' wedges, so it must stay whole
    let plus_x = m.faces.iter().filter(|f| f.v.iter().all(|&v| (m.verts[v as usize].x - 1.0).abs() < 1e-5)).count();
    assert_eq!(plus_x, 1, "+X face was cut although the path never crossed it");
    // the +Y side face too (second segment goes toward -Y)
    let plus_y = m.faces.iter().filter(|f| f.v.iter().all(|&v| (m.verts[v as usize].y - 1.0).abs() < 1e-5)).count();
    assert_eq!(plus_y, 1);
    // new vertices are selected and lie on one of the two cut planes (x = 0 or y = 0)
    let sel: Vec<Vec3> = m.sel.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| m.verts[i]).collect();
    assert!(!sel.is_empty());
    assert!(sel.iter().all(|p| p.x.abs() < 1e-4 || p.y.abs() < 1e-4));
    // a straight cut through the MCP layer still works too (orthographic path)
    let mut doc = Doc::new(tmpdir("knife"));
    let before = doc.scene.by_name("Cube").unwrap().mesh().unwrap().faces.len();
    commands::execute(&mut doc, "edit_mesh", &json!({"name": "Cube", "op": "knife_path", "params": {"points": [[-3, 0.3, 0], [3, 0.3, 0]], "view_dir": [0, 0, -1]}})).unwrap();
    assert_eq!(doc.scene.by_name("Cube").unwrap().mesh().unwrap().faces.len(), before + 4, "a straight path across the whole cube splits the 4 faces it crosses");
    assert_closed(doc.scene.by_name("Cube").unwrap().mesh().unwrap(), "knife_path via edit_mesh");
}

#[test]
fn snapping_vertex_edge_midpoint_face_rotate_scale() {
    use rb_core::snapping::*;
    let m = cube_mesh();
    let w = Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0));
    // simple orthographic "screen": x right, y = -z (looking along +Y), 100 px per metre
    let project = |p: Vec3| Some(Vec2::new(p.x * 100.0, -p.z * 100.0));
    let ray_at = |s: Vec2| (Vec3::new(s.x / 100.0, -50.0, -s.y / 100.0), Vec3::Y);
    let meshes = [(w, &m)];
    // vertex: near the (6, -1, 1) corner on screen
    let s = Vec2::new(597.0, -103.0);
    let v = find(&meshes, SnapTarget::Vertex, s, ray_at(s), &project, 20.0).unwrap();
    assert!((v.x - 6.0).abs() < 1e-5 && (v.z - 1.0).abs() < 1e-5, "{v}");
    // edge: a point along the top front edge, between the corners
    let s = Vec2::new(530.0, -102.0);
    let e = find(&meshes, SnapTarget::Edge, s, ray_at(s), &project, 20.0).unwrap();
    assert!((e.z - 1.0).abs() < 1e-4 && (e.x - 5.3).abs() < 1e-3, "edge snap {e}");
    // edge midpoint: the same finger position snaps to the edge's middle (5, *, 1)
    let mid = find(&meshes, SnapTarget::EdgeMidpoint, s, ray_at(s), &project, 50.0).unwrap();
    assert!((mid.x - 5.0).abs() < 1e-5 && (mid.z - 1.0).abs() < 1e-5, "midpoint {mid}");
    // face: the ray hits the front face y = -1
    let s = Vec2::new(520.0, -20.0);
    let f = find(&meshes, SnapTarget::Face, s, ray_at(s), &project, 20.0).unwrap();
    assert!((f.y + 1.0).abs() < 1e-4, "face hit {f}");
    // too far away: nothing
    assert!(find(&meshes, SnapTarget::Vertex, Vec2::new(0.0, 0.0), ray_at(Vec2::ZERO), &project, 20.0).is_none());
    // rotate: turn (1,0,0) about Z onto (0,1,0) = +90 degrees
    let a = rotation_to(Vec3::ZERO, Vec3::Z, Vec3::X, Vec3::new(0.0, 3.0, 0.7));
    assert!((a - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    // scale: uniform ratio, or one axis
    assert!((scale_to(Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 2.5, 0.0), None) - Vec3::splat(2.5)).abs().max_element() < 1e-5);
    assert_eq!(scale_to(Vec3::ZERO, Vec3::new(2.0, 1.0, 0.0), Vec3::new(3.0, 7.0, 0.0), Some(0)), Vec3::new(1.5, 1.0, 1.0));
    // closest point on a segment to a skew ray
    let q = closest_on_segment_to_ray(Vec3::new(-1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.25, -5.0, 3.0), Vec3::new(0.0, 0.0, -1.0));
    assert!((q - Vec3::new(0.25, 0.0, 0.0)).length() < 1e-5);
}

#[test]
fn hdr_and_exr_panoramas_keep_radiance() {
    use image::ImageEncoder;
    let (w, h) = (16u32, 8u32);
    let px: Vec<f32> = (0..w * h).flat_map(|i| if i < w * 2 { [8.0f32, 7.0, 6.0] } else { [0.2, 0.3, 0.4] }).collect();
    // Radiance .hdr
    let mut hdr = vec![];
    image::codecs::hdr::HdrEncoder::new(&mut hdr).encode(&px.chunks(3).map(|c| image::Rgb([c[0], c[1], c[2]])).collect::<Vec<_>>(), w as usize, h as usize).unwrap();
    // OpenEXR
    let mut exr = std::io::Cursor::new(Vec::new());
    image::codecs::openexr::OpenExrEncoder::new(&mut exr).write_image(bytemuck_f32(&px), w, h, image::ExtendedColorType::Rgb32F).unwrap();
    for (name, bytes) in [("sky.hdr", hdr), ("sky.exr", exr.into_inner())] {
        let im = ImageTex::from_bytes(name, &bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(im.is_hdr(), "{name} keeps float radiance");
        let top = im.sample_linear(0.5, 0.99);
        assert!(top[0] > 6.0 && top[0] < 10.0, "{name}: top row radiance {top:?}");
        let low = im.sample_linear(0.5, 0.3);
        assert!((low[2] - 0.4).abs() < 0.02, "{name}: {low:?}");
        // the 8-bit preview is tone-mapped, not clipped garbage
        assert!(im.rgba[0] > 200 && im.rgba[3] == 255);
        // through the world command, and the renderer sees the bright sky
        let dir = tmpdir("hdri");
        std::fs::write(dir.join(name), &bytes).unwrap();
        let mut d = Doc::new(dir);
        commands::execute(&mut d, "world", &json!({"hdri": name, "strength": 1.0})).unwrap();
        let env = rb_core::render::Env::new(&d.scene);
        assert!(env.sample(Vec3::Z).x > 5.0, "{name}: env up = {}", env.sample(Vec3::Z));
        // project save/load keeps the float data
        let bytes2 = rb_core::project::save(&d.scene).unwrap();
        let s2 = rb_core::project::load(&bytes2).unwrap();
        assert!(s2.images.last().unwrap().is_hdr());
    }
}

fn bytemuck_f32(v: &[f32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 4) }
}

#[test]
fn rustudio_export_fixes_limits_and_writes_studs() {
    let mut d = Doc::new(tmpdir("rustudio"));
    commands::execute(&mut d, "delete_object", &json!({"name": "Cube"})).unwrap();
    commands::execute(&mut d, "create_primitive", &json!({"type": "sphere", "name": "Big Ball", "size": 2.8, "segments": 128})).unwrap();
    commands::execute(&mut d, "add_modifier", &json!({"name": "Big Ball", "type": "subsurf", "params": {"levels": 1}})).unwrap();
    let tris = rb_core::eval::evaluate(&d.scene, None, true).objects.iter().filter_map(|e| e.mesh.as_ref()).map(|m| m.tri_count()).max().unwrap();
    assert!(tris > 20_000, "test mesh has {tris} tris");
    d.scene.images.push(ImageTex::new_blank("huge", 2048, 1024, [10, 200, 30, 255]));
    let mi = d.scene.materials.len();
    d.scene.materials.push(Material { base_color_tex: Some(d.scene.images.len() - 1), ..Default::default() });
    d.scene.by_name("Big Ball").map(|o| o.id).map(|id| d.scene.object_mut(id).unwrap().materials = vec![mi]);
    let before = d.scene.clone();
    let r = commands::execute(&mut d, "export_rustudio", &json!({"name": "Ball", "include_data": true})).unwrap();
    assert_eq!(d.scene, before, "export works on a copy");
    assert_eq!(r["file"], "Ball.fbx");
    assert!(r["fixes"].as_array().unwrap().iter().any(|f| f.as_str().unwrap().contains("decimated")));
    assert!(r["fixes"].as_array().unwrap().iter().any(|f| f.as_str().unwrap().contains("2048x1024 → 1024x512")));
    assert!(r["fixes"].as_array().unwrap().iter().any(|f| f.as_str().unwrap().contains("renamed")));
    // 2.8 m ball = 10 studs
    let sz = r["size_studs"].as_array().unwrap();
    assert!((sz[0].as_f64().unwrap() - 10.0).abs() < 0.2, "{sz:?}");
    use base64::Engine;
    let fbx = base64::engine::general_purpose::STANDARD.decode(r["data"].as_str().unwrap()).unwrap();
    assert!(fbx.len() < rb_core::roblox::RUSTUDIO_MAX_BYTES);
    // what Rustudio reads: 1 m (100 cm x UnitScaleFactor) per stud -> our importer gives metres == studs here
    let mut s2 = Scene::default();
    s2.objects.clear();
    rb_core::io_fbx_import::import(&mut s2, &fbx, "Ball", None).unwrap();
    let m = s2.objects.iter().find_map(|o| o.mesh()).unwrap();
    assert!(m.tri_count() <= 20_000, "{} tris", m.tri_count());
    let pts = world_points(&s2, 1.0);
    let (lo, hi) = (pts.iter().fold(Vec3::MAX, |a, b| a.min(*b)), pts.iter().fold(Vec3::MIN, |a, b| a.max(*b)));
    assert!(((hi - lo).max_element() - 10.0).abs() < 0.3, "size in file units {}", (hi - lo));
    assert_eq!(s2.images.iter().map(|i| (i.width, i.height)).max(), Some((1024, 512)));
    // GLB variant is written in metres (Rustudio converts with 1 stud = 0.28 m)
    let r = commands::execute(&mut d, "export_rustudio", &json!({"name": "Ball", "format": "glb"})).unwrap();
    let glb = std::fs::read(r["path"].as_str().unwrap()).unwrap();
    let (doc, bufs, _) = gltf::import_slice(&glb).unwrap();
    let mut hi = f32::MIN;
    for mesh in doc.meshes() {
        for p in mesh.primitives() {
            for v in p.reader(|b| Some(&bufs[b.index()])).read_positions().unwrap() {
                hi = hi.max(v[1]);
            }
        }
    }
    assert!((hi - 1.4).abs() < 0.05, "GLB half-height {hi} m");
    // skinned meshes over the limit are reported, not decimated
    let mut d3 = Doc::new(tmpdir("rustudio_rig"));
    commands::execute(&mut d3, "add_r15_rig", &json!({})).unwrap();
    let r = commands::execute(&mut d3, "export_rustudio", &json!({"max_tris": 100})).unwrap();
    assert!(r["fixes"].as_array().unwrap().iter().any(|f| f.as_str().unwrap().contains("skinned")));
    assert_eq!(r["rigged"], true);
}

#[test]
fn connected_ais_without_server_is_empty() {
    let mut d = Doc::new(tmpdir("ais"));
    let r = commands::execute(&mut d, "connected_ais", &json!({})).unwrap();
    assert!(r["clients"].as_array().unwrap().is_empty());
    let names: Vec<&str> = commands::tool_specs().iter().map(|t| t.name).collect();
    assert_eq!(names.len(), 84); // 0.5.0: 60 + 24 new; + run_python from rb-script = 85 MCP tools
    assert!(names.contains(&"export_rustudio") && names.contains(&"connected_ais"));
}


/// Assimp's FBX exporter looks bones up by name, so when a mesh and a bone share a name (the smoke
/// scene's "Head" mesh and the R15 "Head" bone) it links the skin cluster to the mesh model. The
/// importer used to turn that mesh into a bone and drop its geometry (12 meshes / 1,326 triangles
/// instead of 13 / 2,286 in tests/validate_exports.sh); it now resolves the link to the same-named bone.
#[test]
fn fbx_import_cluster_linked_to_same_named_mesh_keeps_the_mesh() {
    let skinned = ASCII_FBX
        .replace(
            "\tMaterial: 300,",
            "\tModel: 600, \"Model::Plane\", \"Null\" {\n\t\tVersion: 232\n\t}\n\tDeformer: 500, \"Deformer::Skin\", \"Skin\" {\n\t}\n\tDeformer: 501, \"SubDeformer::Plane\", \"Cluster\" {\n\t\tIndexes: *4 {\n\t\t\ta: 0,1,2,3\n\t\t}\n\t\tWeights: *4 {\n\t\t\ta: 1,1,1,1\n\t\t}\n\t\tTransform: *16 {\n\t\t\ta: 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1\n\t\t}\n\t\tTransformLink: *16 {\n\t\t\ta: 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1\n\t\t}\n\t}\n\tMaterial: 300,",
        )
        .replace("\tC: \"OO\",200,0\n", "\tC: \"OO\",200,0\n\tC: \"OO\",600,0\n\tC: \"OO\",500,100\n\tC: \"OO\",501,500\n\tC: \"OO\",200,501\n");
    assert!(skinned.contains("Model: 600") && skinned.contains("\"OO\",200,501"));
    let mut s = Scene::default();
    s.objects.clear();
    rb_core::io_fbx_import::import(&mut s, skinned.as_bytes(), "clash", None).unwrap();
    let plane = s.objects.iter().find(|o| o.mesh().is_some()).expect("the mesh named like the bone is still imported");
    assert_eq!(plane.name, "Plane");
    assert_eq!(plane.mesh().unwrap().faces.len(), 1);
    let arm = s.objects.iter().find_map(|o| o.armature()).expect("the same-named Null becomes the bone");
    assert_eq!(arm.bones.len(), 1);
}
