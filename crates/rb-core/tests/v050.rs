//! 0.5.0 tests: interchange (.blend, USD), remesh, sculpt.
use glam::{Mat4, Vec3};
use rb_core::scene::{ObjectData, Scene};
use rb_core::v5;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn expected() -> serde_json::Value {
    serde_json::from_slice(&fixture("scene_b43.json")).unwrap()
}

/// Blender's matrix_world rows -> glam Mat4
fn mat_from_rows(v: &serde_json::Value) -> Mat4 {
    let r: Vec<Vec<f32>> = v.as_array().unwrap().iter().map(|r| r.as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect()).collect();
    Mat4::from_cols_array_2d(&[[r[0][0], r[1][0], r[2][0], r[3][0]], [r[0][1], r[1][1], r[2][1], r[3][1]], [r[0][2], r[1][2], r[2][2], r[3][2]], [r[0][3], r[1][3], r[2][3], r[3][3]]])
}

fn check_blend_import(bytes: &[u8]) {
    let mut s = Scene::default();
    let (ids, info) = v5::blend::import(&mut s, bytes).unwrap();
    assert_eq!(info.version, 403);
    let exp = expected();
    let exp = exp.as_object().unwrap();
    assert_eq!(ids.len(), exp.len(), "objects: {:?}", s.objects.iter().map(|o| &o.name).collect::<Vec<_>>());
    for (name, e) in exp {
        let o = s.by_name(name).unwrap_or_else(|| panic!("missing {name}"));
        let w = s.world_matrix(o.id);
        let ew = mat_from_rows(&e["world"]);
        // compare by transforming probe points (independent of decomposition)
        for p in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(1.0, -2.0, 0.5)] {
            let (a, b) = (w.transform_point3(p), ew.transform_point3(p));
            assert!(a.distance(b) < 1e-3, "{name}: {a} vs {b}");
        }
        if let Some(m) = o.mesh() {
            assert_eq!(m.verts.len() as u64, e["verts"].as_u64().unwrap(), "{name} verts");
            assert_eq!(m.faces.len() as u64, e["faces"].as_u64().unwrap(), "{name} faces");
        }
    }
    // materials from the Principled node
    let cube = s.by_name("RedCube").unwrap();
    let red = &s.materials[cube.materials[0]];
    assert!((red.base_color[0] - 0.9).abs() < 1e-4 && (red.base_color[1] - 0.1).abs() < 1e-4, "{:?}", red.base_color);
    assert!((red.metallic - 0.3).abs() < 1e-4 && (red.roughness - 0.25).abs() < 1e-4);
    assert!((red.ext.ior - 1.33).abs() < 1e-4);
    let blue = &s.materials[cube.materials[1]];
    assert!(blue.base_color[2] > 0.8);
    let m = cube.mesh().unwrap();
    assert_eq!(m.faces.iter().filter(|f| f.mat == 1).count(), 1);
    // UVs present on the cube (Blender's default cube unwrap)
    assert!(m.faces.iter().all(|f| f.uv.len() == 4) && m.faces.iter().any(|f| f.uv.iter().any(|u| u.x > 0.1)));
    // packed image on the plane
    let plane = s.by_name("TexPlane").unwrap();
    let tm = &s.materials[plane.materials[0]];
    let ti = tm.base_color_tex.expect("packed texture");
    assert_eq!((s.images[ti].width, s.images[ti].height), (8, 8));
    // smooth sphere, parented
    let sph = s.by_name("ChildSphere").unwrap();
    assert_eq!(sph.parent, Some(cube.id));
    assert!(sph.mesh().unwrap().faces.iter().all(|f| f.smooth));
    assert!(cube.mesh().unwrap().faces.iter().all(|f| !f.smooth));
    // camera & lights
    match &s.by_name("Cam").unwrap().data {
        ObjectData::Camera(c) => assert!((c.fov_deg - 54.43).abs() < 0.1, "{}", c.fov_deg),
        _ => panic!(),
    }
    match &s.by_name("Lamp").unwrap().data {
        ObjectData::Light(l) => assert!((l.energy - 500.0).abs() < 1e-3),
        _ => panic!(),
    }
    assert!(matches!(s.by_name("Marker").unwrap().data, ObjectData::Empty));
}

#[test]
fn blend_import_blender_43() {
    check_blend_import(&fixture("scene_b43.blend"));
}

#[test]
fn blend_import_zstd() {
    let z = fixture("scene_b43_zstd.blend");
    assert_eq!(&z[0..4], &[0x28, 0xb5, 0x2f, 0xfd]);
    check_blend_import(&z);
}

#[test]
fn blend_import_gzip() {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(&fixture("scene_b43.blend")).unwrap();
    check_blend_import(&e.finish().unwrap());
}

/// Re-pack the 4.3 file with Blender 5.x's large block headers ("BLENDER17-01v0500" + 32-byte BHead).
#[test]
fn blend_import_large_bhead_container() {
    let src = fixture("scene_b43.blend");
    let mut out = b"BLENDER17-01v0500".to_vec();
    let mut p = 12;
    loop {
        let code = &src[p..p + 4];
        let len = u32::from_le_bytes(src[p + 4..p + 8].try_into().unwrap()) as u64;
        let old = u64::from_le_bytes(src[p + 8..p + 16].try_into().unwrap());
        let sdna = u32::from_le_bytes(src[p + 16..p + 20].try_into().unwrap());
        let nr = u32::from_le_bytes(src[p + 20..p + 24].try_into().unwrap()) as u64;
        out.extend(code);
        out.extend(sdna.to_le_bytes());
        out.extend(old.to_le_bytes());
        out.extend(len.to_le_bytes());
        out.extend(nr.to_le_bytes());
        if code == b"ENDB" {
            break;
        }
        out.extend(&src[p + 24..p + 24 + len as usize]);
        p += 24 + len as usize;
    }
    let mut s = Scene::default();
    let (_, info) = v5::blend::import(&mut s, &out).unwrap();
    assert_eq!(info.version, 500);
    assert_eq!(s.by_name("RedCube").unwrap().mesh().unwrap().verts.len(), 8);
}

#[test]
fn blend_import_legacy_layout() {
    let cube = rb_core::primitives::cube(2.0);
    let sph = rb_core::primitives::uv_sphere(1.0, 12, 6);
    let bytes = v5::blend::write_minimal_legacy(&[("Box", &cube, Vec3::new(1.0, 0.0, 0.0)), ("Ball", &sph, Vec3::new(0.0, 0.0, 2.0))]);
    let mut s = Scene::default();
    let (ids, info) = v5::blend::import(&mut s, &bytes).unwrap();
    assert_eq!(ids.len(), 2);
    assert_eq!(info.version, 293);
    let b = s.by_name("Box").unwrap();
    assert_eq!(b.mesh().unwrap().verts, cube.verts);
    assert_eq!(b.mesh().unwrap().faces.len(), cube.faces.len());
    assert_eq!(b.xf.loc, Vec3::new(1.0, 0.0, 0.0));
    assert_eq!(s.by_name("Ball").unwrap().mesh().unwrap().faces.len(), sph.faces.len());
    assert!(v5::blend::import(&mut s, b"not a blend").is_err());
}

// ---------------------------------------------------------------- USD

fn usd_scene() -> Scene {
    let mut s = Scene::startup();
    let cube = s.id_of("Cube").unwrap();
    let sp = s.add_object("Ball", ObjectData::Mesh(rb_core::primitives::uv_sphere(0.5, 16, 8)));
    {
        let o = s.object_mut(sp).unwrap();
        o.parent = Some(cube);
        o.xf.loc = Vec3::new(0.0, 0.0, 2.0);
        o.xf.rot = Vec3::new(0.3, 0.0, 0.7);
    }
    let mi = s.add_material(rb_core::scene::Material { name: "Shiny".into(), base_color: [0.2, 0.6, 0.9, 1.0], metallic: 0.8, roughness: 0.2, ..Default::default() });
    s.object_mut(sp).unwrap().materials = vec![mi];
    s
}

#[test]
fn usd_roundtrip() {
    let s = usd_scene();
    let out = v5::usd::export_usda(&s, &Default::default()).unwrap();
    assert!(out.usda.starts_with("#usda 1.0"));
    assert!(out.usda.contains("UsdPreviewSurface") && out.usda.contains("def Camera") && out.usda.contains("SphereLight"));
    let mut t = Scene::default();
    let ids = v5::usd::import_usda(&mut t, &out.usda, None).unwrap();
    assert!(ids.len() >= 4, "{}", ids.len());
    for name in ["Cube", "Ball", "Camera", "Light"] {
        let a = s.by_name(name).unwrap();
        let b = t.by_name(name).unwrap_or_else(|| panic!("{name} missing: {:?}", t.objects.iter().map(|o| &o.name).collect::<Vec<_>>()));
        let (wa, wb) = (s.world_matrix(a.id), t.world_matrix(b.id));
        for p in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z] {
            assert!(wa.transform_point3(p).distance(wb.transform_point3(p)) < 1e-3, "{name}");
        }
        if let (Some(ma), Some(mb)) = (a.mesh(), b.mesh()) {
            assert_eq!(ma.verts.len(), mb.verts.len());
            assert_eq!(ma.faces.len(), mb.faces.len());
            for (fa, fb) in ma.faces.iter().zip(&mb.faces) {
                assert_eq!(fa.v, fb.v);
                for (ua, ub) in fa.uv.iter().zip(&fb.uv) {
                    assert!(ua.distance(*ub) < 1e-5);
                }
            }
        }
    }
    let b = t.by_name("Ball").unwrap();
    assert_eq!(b.parent, t.id_of("Cube"));
    let m = &t.materials[b.materials[0]];
    assert!((m.metallic - 0.8).abs() < 1e-5 && (m.roughness - 0.2).abs() < 1e-5 && (m.base_color[2] - 0.9).abs() < 1e-5);
    match (&s.by_name("Camera").unwrap().data, &t.by_name("Camera").unwrap().data) {
        (ObjectData::Camera(a), ObjectData::Camera(b)) => assert!((a.fov_deg - b.fov_deg).abs() < 0.01),
        _ => panic!(),
    }
    match (&s.by_name("Light").unwrap().data, &t.by_name("Light").unwrap().data) {
        (ObjectData::Light(a), ObjectData::Light(b)) => assert!((a.energy - b.energy).abs() < 1e-2),
        _ => panic!(),
    }
}

#[test]
fn usd_import_third_party_style() {
    // Y-up, centimetres, rotateXYZ/translate/scale ops, indexed st, GeomSubset materials, left-handed
    let src = r#"#usda 1.0
(
    upAxis = "Y"
    metersPerUnit = 0.01
)
def Xform "World"
{
    double3 xformOp:translate = (100, 0, 0)
    float3 xformOp:rotateXYZ = (0, 90, 0)
    float3 xformOp:scale = (2, 2, 2)
    uniform token[] xformOpOrder = ["xformOp:translate", "xformOp:rotateXYZ", "xformOp:scale"]
    def Mesh "Quad" (
        prepend apiSchemas = ["MaterialBindingAPI"]
    )
    {
        point3f[] points = [(0,0,0), (1,0,0), (1,1,0), (0,1,0), (2,0,0), (2,1,0)]
        int[] faceVertexCounts = [4, 4]
        int[] faceVertexIndices = [0, 1, 2, 3, 1, 4, 5, 2]
        uniform token orientation = "leftHanded"
        texCoord2f[] primvars:st = [(0,0), (1,0), (1,1), (0,1)] (
            interpolation = "faceVarying"
        )
        int[] primvars:st:indices = [0, 1, 2, 3, 0, 1, 2, 3]
        def GeomSubset "red" (
            prepend apiSchemas = ["MaterialBindingAPI"]
        )
        {
            uniform token elementType = "face"
            uniform token familyName = "materialBind"
            int[] indices = [1]
            rel material:binding = </World/Looks/Red>
        }
    }
    def Scope "Looks"
    {
        def Material "Red"
        {
            token outputs:surface.connect = </World/Looks/Red/PBR.outputs:surface>
            def Shader "PBR"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor = (1, 0, 0)
                float inputs:roughness = 0.7
                token outputs:surface
            }
        }
    }
}
"#;
    let mut s = Scene::default();
    v5::usd::import_usda(&mut s, src, None).unwrap();
    let q = s.by_name("Quad").unwrap();
    let m = q.mesh().unwrap();
    assert_eq!(m.faces.len(), 2);
    // left-handed winding reversed
    assert_eq!(m.faces[0].v, vec![3, 2, 1, 0]);
    assert_eq!(m.faces[1].mat, 1);
    let red = &s.materials[q.materials[1]];
    assert_eq!(red.base_color[0], 1.0);
    assert!((red.roughness - 0.7).abs() < 1e-6);
    // world position of point (1,0,0): scale 2 -> (2,0,0), rotY 90 -> (0,0,-2), +100 x -> (100,0,-2) cm, Y-up -> Z-up, cm -> m
    let w = s.world_matrix(q.id);
    let p = w.transform_point3(Vec3::X);
    assert!(p.distance(Vec3::new(1.0, 0.02, 0.0)) < 1e-4, "{p}");
}

// ---------------------------------------------------------------- remesh

#[test]
fn voxel_remesh_sphere() {
    let src = rb_core::primitives::uv_sphere(1.0, 24, 12);
    let t = std::time::Instant::now();
    let m = v5::remesh::voxel_remesh(&src, 0.08, Default::default(), 0, true);
    let ms = t.elapsed().as_millis();
    assert!(m.faces.len() > 1000, "{}", m.faces.len());
    assert!(m.faces.iter().all(|f| f.v.len() == 4));
    // all vertices near the unit sphere, volume close to the source's
    for v in &m.verts {
        assert!((v.length() - 1.0).abs() < 0.05, "{v}");
    }
    let (va, vb) = (v5::geom::mesh_volume(&src), v5::geom::mesh_volume(&m));
    assert!((va - vb).abs() / va < 0.03, "{va} vs {vb}");
    // watertight: every edge used twice
    let ef = m.edge_faces();
    assert!(ef.values().all(|v| v.len() == 2), "open edges");
    eprintln!("remesh {} faces in {ms} ms", m.faces.len());
    let blocks = v5::remesh::voxel_remesh(&rb_core::primitives::cube(2.0), 0.25, v5::remesh::RemeshMode::Blocks, 0, false);
    assert!(blocks.edge_faces().values().all(|v| v.len() == 2));
    let bv = v5::geom::mesh_volume(&blocks);
    assert!((bv - 8.0).abs() < 4.0, "{bv}");
}

#[test]
fn metaball_union() {
    let mut mb = v5::remesh::Metaball::default();
    mb.elements.push(v5::remesh::MetaElem { kind: v5::remesh::MetaKind::Ball, co: Vec3::new(1.2, 0.0, 0.0), radius: 1.0, size: Vec3::ONE, stiffness: 2.0, negative: false });
    let m = mb.to_mesh();
    assert!(m.faces.len() > 200);
    assert!(m.edge_faces().values().all(|v| v.len() == 2));
    let (lo, hi) = m.bounds();
    assert!(hi.x > 2.0 && lo.x < -0.8, "{lo} {hi}");
    assert!(v5::geom::mesh_volume(&m) > 0.0);
}

// ---------------------------------------------------------------- sculpt

#[test]
fn sculpt_brushes_symmetry_mask() {
    use v5::sculpt5::*;
    let base = rb_core::primitives::uv_sphere(1.0, 32, 16);
    for name in Brush5::NAMES {
        let mut m = base.clone();
        let b = Brush5::parse(name).unwrap();
        let o = SculptOpts { brush: b, radius: 0.5, strength: 0.6, symmetry: [true, false, false], ..Default::default() };
        let n = stroke(&mut m, &[Vec3::new(0.5, 0.0, 0.86), Vec3::new(0.6, 0.2, 0.77)], &o);
        assert!(n > 0, "{name}");
        if b == Brush5::Mask {
            assert!(m.mask.iter().any(|&x| x > 0.1));
            continue;
        }
        let moved: Vec<usize> = (0..m.verts.len()).filter(|&i| m.verts[i].distance(base.verts[i]) > 1e-5).collect();
        assert!(!moved.is_empty(), "{name} moved nothing");
        // X symmetry: a vertex on +x moved, so its mirror on -x moved too
        let any_neg = moved.iter().any(|&i| base.verts[i].x < -0.2);
        assert!(any_neg || b == Brush5::ElasticDeform, "{name} not mirrored");
    }
    // mask stops the draw brush
    let mut m = base.clone();
    mask_op(&mut m, "fill", 1.0).unwrap();
    let o = SculptOpts { brush: Brush5::Draw, radius: 0.5, strength: 1.0, ..Default::default() };
    stroke(&mut m, &[Vec3::new(0.0, 0.0, 1.0)], &o);
    assert!(m.verts.iter().zip(&base.verts).all(|(a, b)| a.distance(*b) < 1e-6));
    mask_op(&mut m, "invert", 0.0).unwrap();
    stroke(&mut m, &[Vec3::new(0.0, 0.0, 1.0)], &o);
    assert!(m.verts.iter().zip(&base.verts).any(|(a, b)| a.distance(*b) > 1e-4));
}

#[test]
fn face_sets_filters_multires() {
    use v5::sculpt5::*;
    let mut m = rb_core::primitives::cube(2.0);
    let n = face_set_op(&mut m, "normals", 30.0).unwrap();
    assert_eq!(n, 6);
    let mut two = rb_core::primitives::cube(1.0);
    two.append(&{
        let mut c = rb_core::primitives::cube(1.0);
        c.transform(Mat4::from_translation(Vec3::X * 3.0));
        c
    });
    assert_eq!(face_set_op(&mut two, "loose_parts", 0.0).unwrap(), 2);
    let mut s = rb_core::primitives::uv_sphere(1.0, 16, 8);
    let before = s.verts.clone();
    mesh_filter(&mut s, "randomize", 0.5, 1, 7).unwrap();
    assert!(s.verts.iter().zip(&before).any(|(a, b)| a.distance(*b) > 1e-4));
    mesh_filter(&mut s, "smooth", 0.5, 3, 0).unwrap();
    assert!(mesh_filter(&mut s, "nope", 0.5, 1, 0).is_err());
    // multires: sculpt at the top level, go down and back up keeps the detail
    let mut c = rb_core::primitives::cube(2.0);
    let nv = multires_add(&mut c, 2).unwrap();
    assert_eq!(nv, c.verts.len());
    let o = SculptOpts { brush: Brush5::Draw, radius: 0.6, strength: 1.0, ..Default::default() };
    stroke(&mut c, &[Vec3::new(0.0, 0.0, 1.0)], &o);
    let sculpted = c.verts.clone();
    multires_set_level(&mut c, 0).unwrap();
    assert_eq!(c.verts.len(), 8);
    multires_set_level(&mut c, 2).unwrap();
    assert_eq!(c.verts.len(), sculpted.len());
    assert!(c.verts.iter().zip(&sculpted).all(|(a, b)| a.distance(*b) < 1e-4));
    multires_apply(&mut c).unwrap();
    assert!(c.multires.is_none());
}
