//! USD interchange (0.5.0), text `.usda` only.
//!
//! Export: the object hierarchy as Xforms (matrix transform, sampled per frame as timeSamples
//! when objects move), meshes (points, face counts/indices, faceVarying `st` UVs, per-material
//! GeomSubsets), materials as `UsdPreviewSurface` (+ `UsdUVTexture` for the base color, emission
//! and normal images, written as PNGs next to the file), cameras and UsdLux lights. Deforming
//! meshes (armature, shape keys, cloth caches) are written as `points` timeSamples — a point
//! cache, not UsdSkel.
//! Import: a parser for the usda subset that covers what DCC tools write: prims (def/over/class),
//! typed attributes incl. arrays, `.connect`, `.timeSamples` (first sample used), relationships,
//! metadata (skipped), `xformOp`s (translate, rotateXYZ & the other orders, scale, orient,
//! transform, `!invert!`), upAxis/metersPerUnit, Mesh (incl. leftHanded, `st` with indices),
//! material:binding to UsdPreviewSurface, Camera, Sphere/Distant/Disk/Rect lights.
//! Not supported: binary `.usdc`/`.usdz`, references/payloads/sublayers/variants, UsdSkel import.
use crate::mesh::{Face, Mesh};
use crate::scene::{Camera, Light, LightKind, Material, ObjectData, Scene, Transform};
use anyhow::{anyhow, bail, Result};
use glam::{DMat4, EulerRot, Mat4, Quat, Vec2, Vec3};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

pub struct UsdOut {
    pub usda: String,
    /// side files (textures): name -> bytes
    pub files: Vec<(String, Vec<u8>)>,
}

fn ident(s: &str) -> String {
    let mut o: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if o.is_empty() || o.chars().next().unwrap().is_ascii_digit() {
        o.insert(0, '_');
    }
    o
}

fn fmt_f(x: f32) -> String {
    if x.is_finite() {
        let s = format!("{x}");
        s
    } else {
        "0".into()
    }
}

fn mat_str(m: Mat4) -> String {
    let c = m.to_cols_array_2d();
    // USD matrices are row-major with row vectors: the rows are our columns
    format!(
        "( ({}, {}, {}, {}), ({}, {}, {}, {}), ({}, {}, {}, {}), ({}, {}, {}, {}) )",
        fmt_f(c[0][0]), fmt_f(c[0][1]), fmt_f(c[0][2]), fmt_f(c[0][3]),
        fmt_f(c[1][0]), fmt_f(c[1][1]), fmt_f(c[1][2]), fmt_f(c[1][3]),
        fmt_f(c[2][0]), fmt_f(c[2][1]), fmt_f(c[2][2]), fmt_f(c[2][3]),
        fmt_f(c[3][0]), fmt_f(c[3][1]), fmt_f(c[3][2]), fmt_f(c[3][3])
    )
}

#[derive(Clone, Debug)]
pub struct UsdExportOpts {
    pub selected_only: bool,
    pub animation: bool,
    /// limit for point-cache samples (verts * frames)
    pub max_point_samples: usize,
}

impl Default for UsdExportOpts {
    fn default() -> Self {
        UsdExportOpts { selected_only: false, animation: true, max_point_samples: 3_000_000 }
    }
}

pub fn export_usda(scene: &Scene, o: &UsdExportOpts) -> Result<UsdOut> {
    let ev = crate::eval::evaluate(scene, Some(scene.frame), true);
    let mut out = String::new();
    let (fs, fe) = (scene.frame_start, scene.frame_end.max(scene.frame_start));
    writeln!(out, "#usda 1.0\n(\n    defaultPrim = \"Root\"\n    metersPerUnit = {}\n    upAxis = \"Z\"\n    startTimeCode = {fs}\n    endTimeCode = {fe}\n    timeCodesPerSecond = {}\n    doc = \"Rust Blender {}\"\n)\n", scene.unit_scale(), scene.fps, crate::VERSION)?;
    let include = |id: u64| -> bool {
        let Some(ob) = scene.object(id) else { return false };
        ob.visible && (!o.selected_only || scene.selected.contains(&id))
    };
    // names unique among siblings
    let mut names: HashMap<u64, String> = HashMap::new();
    let mut used: HashMap<(Option<u64>, String), usize> = HashMap::new();
    for ob in &scene.objects {
        let base = ident(&ob.name);
        let k = used.entry((ob.parent, base.clone())).or_default();
        *k += 1;
        names.insert(ob.id, if *k == 1 { base } else { format!("{base}_{k}") });
    }
    // animation samples: local matrices per frame and deforming points
    let mut xf_samples: HashMap<u64, Vec<(i32, Mat4)>> = HashMap::new();
    let mut pt_samples: HashMap<u64, Vec<(i32, Vec<Vec3>)>> = HashMap::new();
    let animated = o.animation && fe > fs && scene_has_motion(scene);
    if animated {
        let frames: Vec<i32> = (fs..=fe).collect();
        let total_v: usize = ev.objects.iter().filter_map(|e| e.mesh.as_ref()).map(|m| m.verts.len()).sum();
        let pts_ok = total_v * frames.len() <= o.max_point_samples;
        for &fr in &frames {
            let e = crate::eval::evaluate(scene, Some(fr as f32), true);
            for eo in &e.objects {
                let ob = scene.object(eo.id).unwrap();
                let pw = ob.parent.and_then(|p| e.world.get(&p)).copied().unwrap_or(Mat4::IDENTITY);
                xf_samples.entry(eo.id).or_default().push((fr, pw.inverse() * eo.world));
                if pts_ok {
                    if let Some(m) = &eo.mesh {
                        pt_samples.entry(eo.id).or_default().push((fr, m.verts.clone()));
                    }
                }
            }
        }
        // keep only channels that change
        xf_samples.retain(|_, v| v.windows(2).any(|w| !w[0].1.abs_diff_eq(w[1].1, 1e-6)));
        pt_samples.retain(|id, v| {
            let topo_ok = ev.get(*id).and_then(|e| e.mesh.as_ref()).map(|m| v.iter().all(|s| s.1.len() == m.verts.len())).unwrap_or(false);
            topo_ok && v.windows(2).any(|w| w[0].1.iter().zip(&w[1].1).any(|(a, b)| a.distance_squared(*b) > 1e-12))
        });
    }
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    let mut tex_names: HashMap<usize, String> = HashMap::new();
    let mut used_mats: Vec<usize> = vec![];
    out.push_str("def Xform \"Root\"\n{\n");
    fn write_obj(
        out: &mut String, scene: &Scene, ev: &crate::eval::Evaluated, id: u64, depth: usize, names: &HashMap<u64, String>, include: &dyn Fn(u64) -> bool,
        xf_samples: &HashMap<u64, Vec<(i32, Mat4)>>, pt_samples: &HashMap<u64, Vec<(i32, Vec<Vec3>)>>, used_mats: &mut Vec<usize>,
    ) {
        let ob = scene.object(id).unwrap();
        let ind = "    ".repeat(depth);
        let name = &names[&id];
        let eo = ev.get(id);
        let pw = ob.parent.and_then(|p| ev.world.get(&p)).copied().unwrap_or(Mat4::IDENTITY);
        let local = eo.map(|e| pw.inverse() * e.world).unwrap_or(ob.xf.matrix());
        let _ = writeln!(out, "{ind}def Xform \"{name}\"\n{ind}{{");
        // the default (static) value is always written, so readers that query the default time
        // (pxr's Get() without a time, many importers) see the current pose; samples add motion
        let _ = writeln!(out, "{ind}    matrix4d xformOp:transform = {}", mat_str(local));
        match xf_samples.get(&id) {
            Some(s) => {
                let _ = writeln!(out, "{ind}    matrix4d xformOp:transform.timeSamples = {{");
                for (f, m) in s {
                    let _ = writeln!(out, "{ind}        {f}: {},", mat_str(*m));
                }
                let _ = writeln!(out, "{ind}    }}");
            }
            None => {}
        }
        let _ = writeln!(out, "{ind}    uniform token[] xformOpOrder = [\"xformOp:transform\"]");
        if include(id) {
            match &ob.data {
                ObjectData::Light(l) => {
                    let (ty, intensity) = match l.kind {
                        LightKind::Sun => ("DistantLight", l.energy),
                        _ => ("SphereLight", l.energy / (4.0 * std::f32::consts::PI * l.radius.max(0.01).powi(2)) / 100.0),
                    };
                    let api = if l.kind == LightKind::Spot { "\n        prepend apiSchemas = [\"ShapingAPI\"]" } else { "" };
                    let _ = writeln!(out, "{ind}    def {ty} \"light\" ({api}\n{ind}    )\n{ind}    {{");
                    let _ = writeln!(out, "{ind}        color3f inputs:color = ({}, {}, {})", l.color[0], l.color[1], l.color[2]);
                    let _ = writeln!(out, "{ind}        float inputs:intensity = {}", fmt_f(intensity));
                    let _ = writeln!(out, "{ind}        float rb:energy = {}", fmt_f(l.energy));
                    if l.kind != LightKind::Sun {
                        let _ = writeln!(out, "{ind}        float inputs:radius = {}", fmt_f(l.radius));
                    }
                    if l.kind == LightKind::Spot {
                        let _ = writeln!(out, "{ind}        float inputs:shaping:cone:angle = {}", fmt_f(l.spot_angle.to_degrees()));
                    }
                    let _ = writeln!(out, "{ind}    }}");
                }
                ObjectData::Camera(c) => {
                    let focal = 18.0 / (c.fov_deg.to_radians() * 0.5).tan();
                    let _ = writeln!(out, "{ind}    def Camera \"camera\"\n{ind}    {{");
                    let _ = writeln!(out, "{ind}        float focalLength = {}\n{ind}        float horizontalAperture = 36\n{ind}        float verticalAperture = 24\n{ind}        float2 clippingRange = ({}, {})", fmt_f(focal), fmt_f(c.near), fmt_f(c.far));
                    let _ = writeln!(out, "{ind}    }}");
                }
                _ => {
                    if let Some(m) = eo.and_then(|e| e.mesh.as_ref()) {
                        if !m.faces.is_empty() || !m.verts.is_empty() {
                            write_mesh(out, scene, ob, m, depth + 1, pt_samples.get(&id), used_mats);
                        }
                    }
                }
            }
        }
        for c in scene.children(id) {
            write_obj(out, scene, ev, c, depth + 1, names, include, xf_samples, pt_samples, used_mats);
        }
        let _ = writeln!(out, "{ind}}}");
    }
    for ob in &scene.objects {
        if ob.parent.map(|p| scene.object(p).is_none()).unwrap_or(true) {
            write_obj(&mut out, scene, &ev, ob.id, 1, &names, &include, &xf_samples, &pt_samples, &mut used_mats);
        }
    }
    // materials
    used_mats.sort();
    used_mats.dedup();
    if !used_mats.is_empty() {
        out.push_str("    def Scope \"Materials\"\n    {\n");
        for &mi in &used_mats {
            let m = crate::nodes::resolved(&scene.materials[mi]);
            let mn = format!("M{mi}_{}", ident(&m.name));
            let base = format!("/Root/Materials/{mn}");
            writeln!(out, "        def Material \"{mn}\"\n        {{\n            token outputs:surface.connect = <{base}/Principled.outputs:surface>")?;
            let mut tex_lines = String::new();
            let mut tex = |slot: &str, img: Option<usize>, out_ch: &str, files: &mut Vec<(String, Vec<u8>)>| -> Option<String> {
                let i = img?;
                let im = scene.images.get(i)?;
                let fname = tex_names.entry(i).or_insert_with(|| {
                    let n = format!("{}.png", ident(&im.name));
                    files.push((n.clone(), im.to_png()));
                    n
                }).clone();
                let _ = writeln!(tex_lines, "            def Shader \"{slot}Tex\"\n            {{\n                uniform token info:id = \"UsdUVTexture\"\n                asset inputs:file = @{fname}@\n                float2 inputs:st.connect = <{base}/stReader.outputs:result>\n                token inputs:wrapS = \"repeat\"\n                token inputs:wrapT = \"repeat\"\n                float3 outputs:rgb\n                float outputs:a\n            }}");
                Some(format!("{base}/{slot}Tex.outputs:{out_ch}"))
            };
            let dc = tex("diffuse", m.base_color_tex, "rgb", &mut files);
            let ec = tex("emissive", m.emission_tex, "rgb", &mut files);
            let nc = tex("normal", m.normal_tex, "rgb", &mut files);
            writeln!(out, "            def Shader \"Principled\"\n            {{\n                uniform token info:id = \"UsdPreviewSurface\"")?;
            match dc {
                Some(p) => writeln!(out, "                color3f inputs:diffuseColor.connect = <{p}>")?,
                None => writeln!(out, "                color3f inputs:diffuseColor = ({}, {}, {})", m.base_color[0], m.base_color[1], m.base_color[2])?,
            }
            let e = Vec3::from(m.emission) * m.emission_strength;
            match ec {
                Some(p) => writeln!(out, "                color3f inputs:emissiveColor.connect = <{p}>")?,
                None => writeln!(out, "                color3f inputs:emissiveColor = ({}, {}, {})", fmt_f(e.x), fmt_f(e.y), fmt_f(e.z))?,
            }
            if let Some(p) = nc {
                writeln!(out, "                normal3f inputs:normal.connect = <{p}>")?;
            }
            writeln!(out, "                float inputs:metallic = {}\n                float inputs:roughness = {}\n                float inputs:opacity = {}\n                float inputs:ior = {}\n                float inputs:clearcoat = {}\n                float inputs:clearcoatRoughness = {}\n                int inputs:useSpecularWorkflow = 0\n                token outputs:surface\n            }}",
                fmt_f(m.metallic), fmt_f(m.roughness), fmt_f(m.base_color[3]), fmt_f(m.ext.ior), fmt_f(m.ext.coat), fmt_f(m.ext.coat_roughness))?;
            if !tex_lines.is_empty() {
                writeln!(out, "            def Shader \"stReader\"\n            {{\n                uniform token info:id = \"UsdPrimvarReader_float2\"\n                string inputs:varname = \"st\"\n                float2 outputs:result\n            }}")?;
                out.push_str(&tex_lines);
            }
            writeln!(out, "        }}")?;
        }
        out.push_str("    }\n");
    }
    out.push_str("}\n");
    Ok(UsdOut { usda: out, files })
}

fn scene_has_motion(scene: &Scene) -> bool {
    scene.objects.iter().any(|o| o.anim.action.is_some() || !o.anim.nla.is_empty() || o.xf_cache.is_some() || o.sim_cache.is_some() || !o.drivers.is_empty() || o.modifiers.iter().any(|m| matches!(m.kind, crate::modifiers::Modifier::Armature { .. })))
}

fn write_mesh(out: &mut String, scene: &Scene, ob: &crate::scene::Object, m: &Mesh, depth: usize, pts: Option<&Vec<(i32, Vec<Vec3>)>>, used_mats: &mut Vec<usize>) {
    let ind = "    ".repeat(depth);
    let slots: Vec<usize> = ob.materials.iter().copied().filter(|&i| i < scene.materials.len()).collect();
    let mut mats_in_use: Vec<u16> = m.faces.iter().map(|f| f.mat).collect();
    mats_in_use.sort();
    mats_in_use.dedup();
    let bind_one = slots.len() <= 1 || mats_in_use.len() <= 1;
    let _ = writeln!(out, "{ind}def Mesh \"mesh\" (\n{ind}    prepend apiSchemas = [\"MaterialBindingAPI\"]\n{ind})\n{ind}{{");
    let counts: Vec<String> = m.faces.iter().map(|f| f.v.len().to_string()).collect();
    let idx: Vec<String> = m.faces.iter().flat_map(|f| f.v.iter().map(|v| v.to_string())).collect();
    let _ = writeln!(out, "{ind}    int[] faceVertexCounts = [{}]", counts.join(", "));
    let _ = writeln!(out, "{ind}    int[] faceVertexIndices = [{}]", idx.join(", "));
    let p3 = |v: &[Vec3]| v.iter().map(|p| format!("({}, {}, {})", fmt_f(p.x), fmt_f(p.y), fmt_f(p.z))).collect::<Vec<_>>().join(", ");
    // default value always (see the transform above), time samples for deforming meshes
    let _ = writeln!(out, "{ind}    point3f[] points = [{}]", p3(&m.verts));
    if let Some(s) = pts {
        let _ = writeln!(out, "{ind}    point3f[] points.timeSamples = {{");
        for (f, v) in s {
            let _ = writeln!(out, "{ind}        {f}: [{}],", p3(v));
        }
        let _ = writeln!(out, "{ind}    }}");
    }
    let (lo, hi) = m.bounds();
    let _ = writeln!(out, "{ind}    float3[] extent = [({}, {}, {}), ({}, {}, {})]", fmt_f(lo.x), fmt_f(lo.y), fmt_f(lo.z), fmt_f(hi.x), fmt_f(hi.y), fmt_f(hi.z));
    let has_uv = m.faces.iter().any(|f| f.uv.iter().any(|u| *u != Vec2::ZERO));
    if has_uv {
        let st: Vec<String> = m.faces.iter().flat_map(|f| (0..f.v.len()).map(move |k| {
            let u = f.uv.get(k).copied().unwrap_or_default();
            format!("({}, {})", fmt_f(u.x), fmt_f(u.y))
        })).collect();
        let _ = writeln!(out, "{ind}    texCoord2f[] primvars:st = [{}] (\n{ind}        interpolation = \"faceVarying\"\n{ind}    )", st.join(", "));
    }
    if !m.colors.is_empty() && m.colors.len() == m.verts.len() {
        let c: Vec<String> = m.colors.iter().map(|c| format!("({}, {}, {})", fmt_f(c[0]), fmt_f(c[1]), fmt_f(c[2]))).collect();
        let _ = writeln!(out, "{ind}    color3f[] primvars:displayColor = [{}] (\n{ind}        interpolation = \"vertex\"\n{ind}    )", c.join(", "));
    }
    let smooth = m.faces.iter().any(|f| f.smooth);
    let _ = writeln!(out, "{ind}    uniform token subdivisionScheme = \"none\"");
    if smooth {
        let _ = writeln!(out, "{ind}    bool rb:smooth = 1");
    }
    let mat_path = |mi: usize| format!("/Root/Materials/M{mi}_{}", ident(&scene.materials[mi].name));
    if bind_one {
        let slot = mats_in_use.first().copied().unwrap_or(0) as usize;
        if let Some(&mi) = slots.get(slot).or(slots.first()) {
            used_mats.push(mi);
            let _ = writeln!(out, "{ind}    rel material:binding = <{}>", mat_path(mi));
        }
    } else {
        for &s in &mats_in_use {
            let Some(&mi) = slots.get(s as usize) else { continue };
            used_mats.push(mi);
            let faces: Vec<String> = m.faces.iter().enumerate().filter(|(_, f)| f.mat == s).map(|(i, _)| i.to_string()).collect();
            let _ = writeln!(out, "{ind}    def GeomSubset \"mat{s}\" (\n{ind}        prepend apiSchemas = [\"MaterialBindingAPI\"]\n{ind}    )\n{ind}    {{\n{ind}        uniform token elementType = \"face\"\n{ind}        uniform token familyName = \"materialBind\"\n{ind}        int[] indices = [{}]\n{ind}        rel material:binding = <{}>\n{ind}    }}", faces.join(", "), mat_path(mi));
        }
    }
    let _ = writeln!(out, "{ind}}}");
}

// ================================================================ import

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Id(String),
    Str(String),
    Asset(String),
    Path(String),
    Num(f64),
    P(char),
}

fn lex(src: &str) -> Result<Vec<Tok>> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    // skip the #usda header line
    while i < b.len() {
        let c = b[i] as char;
        if c.is_whitespace() {
            i += 1;
        } else if c == '#' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == '"' || c == '\'' {
            let q = c;
            let triple = i + 2 < b.len() && b[i + 1] as char == q && b[i + 2] as char == q;
            if triple {
                let start = i + 3;
                let end = src[start..].find(&format!("{q}{q}{q}")).map(|e| e + start).ok_or_else(|| anyhow!("unterminated string"))?;
                out.push(Tok::Str(src[start..end].to_string()));
                i = end + 3;
            } else {
                let mut s = String::new();
                i += 1;
                while i < b.len() && b[i] as char != q {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        i += 1;
                    }
                    s.push(b[i] as char);
                    i += 1;
                }
                i += 1;
                out.push(Tok::Str(s));
            }
        } else if c == '@' {
            let triple = src[i..].starts_with("@@@");
            let (start, endpat) = if triple { (i + 3, "@@@") } else { (i + 1, "@") };
            let end = src[start..].find(endpat).map(|e| e + start).ok_or_else(|| anyhow!("unterminated asset path"))?;
            out.push(Tok::Asset(src[start..end].to_string()));
            i = end + endpat.len();
        } else if c == '<' {
            let end = src[i..].find('>').map(|e| e + i).ok_or_else(|| anyhow!("unterminated path"))?;
            out.push(Tok::Path(src[i + 1..end].to_string()));
            i = end + 1;
        } else if c.is_ascii_digit() || ((c == '-' || c == '+' || c == '.') && i + 1 < b.len() && ((b[i + 1] as char).is_ascii_digit() || b[i + 1] == b'.')) {
            let start = i;
            i += 1;
            while i < b.len() && ((b[i] as char).is_ascii_alphanumeric() || b[i] == b'.' || ((b[i] == b'-' || b[i] == b'+') && (b[i - 1] == b'e' || b[i - 1] == b'E'))) {
                i += 1;
            }
            let t = &src[start..i];
            out.push(Tok::Num(t.parse::<f64>().map_err(|_| anyhow!("bad number '{t}'"))?));
        } else if c.is_ascii_alphabetic() || c == '_' || c == '!' {
            let start = i;
            while i < b.len() && ((b[i] as char).is_ascii_alphanumeric() || matches!(b[i], b'_' | b':' | b'.' | b'!')) {
                i += 1;
            }
            let t = &src[start..i];
            match t {
                "inf" => out.push(Tok::Num(f64::INFINITY)),
                "nan" => out.push(Tok::Num(f64::NAN)),
                _ => out.push(Tok::Id(t.to_string())),
            }
        } else if "()[]{}=,;-".contains(c) {
            out.push(Tok::P(c));
            i += 1;
        } else {
            i += 1;
        }
    }
    Ok(out)
}

#[derive(Clone, Debug)]
pub enum Val {
    N(f64),
    S(String),
    A(Vec<Val>),
    T(Vec<Val>),
    Path(String),
    None,
}

impl Val {
    fn nums(&self) -> Vec<f64> {
        match self {
            Val::N(x) => vec![*x],
            Val::A(v) | Val::T(v) => v.iter().flat_map(|x| x.nums()).collect(),
            _ => vec![],
        }
    }
    fn items(&self) -> &[Val] {
        match self {
            Val::A(v) => v,
            _ => &[],
        }
    }
    fn s(&self) -> Option<&str> {
        match self {
            Val::S(s) | Val::Path(s) => Some(s),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Prim {
    pub spec: String,
    pub ty: String,
    pub name: String,
    pub path: String,
    pub attrs: BTreeMap<String, Val>,
    /// attribute -> connection target path
    pub conns: BTreeMap<String, String>,
    pub rels: BTreeMap<String, Vec<String>>,
    /// interpolation metadata of attributes
    pub interp: BTreeMap<String, String>,
    pub children: Vec<Prim>,
}

struct P {
    t: Vec<Tok>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.t.get(self.i).cloned();
        self.i += 1;
        t
    }
    fn is(&self, c: char) -> bool {
        self.peek() == Some(&Tok::P(c))
    }
    fn eat(&mut self, c: char) -> bool {
        if self.is(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, c: char) -> Result<()> {
        if self.eat(c) { Ok(()) } else { bail!("usda: expected '{c}' at token {} ({:?})", self.i, self.peek()) }
    }
    /// Skip a balanced (...), [...] or {...} group starting at the current token.
    fn skip_group(&mut self) {
        let mut depth = 0i32;
        loop {
            match self.next() {
                Some(Tok::P('(' | '[' | '{')) => depth += 1,
                Some(Tok::P(')' | ']' | '}')) => {
                    depth -= 1;
                    if depth <= 0 {
                        return;
                    }
                }
                None => return,
                _ => {}
            }
        }
    }
    fn value(&mut self) -> Result<Val> {
        match self.next() {
            Some(Tok::Num(x)) => Ok(Val::N(x)),
            Some(Tok::P('-')) => match self.next() {
                Some(Tok::Num(x)) => Ok(Val::N(-x)),
                t => bail!("usda: bad value after '-': {t:?}"),
            },
            Some(Tok::Str(s)) | Some(Tok::Asset(s)) => Ok(Val::S(s)),
            Some(Tok::Path(s)) => Ok(Val::Path(s)),
            Some(Tok::Id(s)) => Ok(match s.as_str() {
                "None" => Val::None,
                "true" => Val::N(1.0),
                "false" => Val::N(0.0),
                _ => Val::S(s),
            }),
            Some(Tok::P('[')) => {
                let mut v = vec![];
                while !self.is(']') {
                    v.push(self.value()?);
                    if !self.eat(',') {
                        break;
                    }
                }
                self.expect(']')?;
                Ok(Val::A(v))
            }
            Some(Tok::P('(')) => {
                let mut v = vec![];
                while !self.is(')') {
                    v.push(self.value()?);
                    if !self.eat(',') {
                        break;
                    }
                }
                self.expect(')')?;
                Ok(Val::T(v))
            }
            Some(Tok::P('{')) => {
                // dictionary / timeSamples: keep the first sample value
                let mut first = Val::None;
                while !self.is('}') {
                    let _k = self.next();
                    if self.eat(':') {}
                    // "1: value" lexes as Num(1) then ':' is part of nothing; handle  Id with colon
                    let v = self.value()?;
                    if matches!(first, Val::None) {
                        first = v;
                    }
                    self.eat(',');
                }
                self.expect('}')?;
                Ok(first)
            }
            t => bail!("usda: unexpected token in value: {t:?}"),
        }
    }

    fn prim(&mut self, spec: String, parent_path: &str) -> Result<Prim> {
        let mut p = Prim { spec, ..Default::default() };
        if let Some(Tok::Id(t)) = self.peek().cloned() {
            p.ty = t;
            self.i += 1;
        }
        match self.next() {
            Some(Tok::Str(n)) => p.name = n,
            t => bail!("usda: expected prim name, got {t:?}"),
        }
        p.path = format!("{parent_path}/{}", p.name);
        if self.is('(') {
            self.skip_group();
        }
        self.expect('{')?;
        self.body(&mut p)?;
        self.expect('}')?;
        Ok(p)
    }

    fn body(&mut self, p: &mut Prim) -> Result<()> {
        loop {
            match self.peek().cloned() {
                None | Some(Tok::P('}')) => return Ok(()),
                Some(Tok::Id(k)) if k == "def" || k == "over" || k == "class" => {
                    self.i += 1;
                    let path = p.path.clone();
                    let c = self.prim(k, &path)?;
                    p.children.push(c);
                }
                Some(Tok::Id(k)) if k == "variantSet" => {
                    self.i += 1;
                    let _ = self.next();
                    self.eat('=');
                    self.skip_group();
                }
                Some(Tok::Id(k)) if k == "rel" => {
                    self.i += 1;
                    let name = match self.next() {
                        Some(Tok::Id(n)) => n,
                        t => bail!("usda: bad rel name {t:?}"),
                    };
                    let mut targets = vec![];
                    if self.eat('=') {
                        match self.value()? {
                            Val::Path(s) => targets.push(s),
                            Val::A(v) => targets.extend(v.iter().filter_map(|x| x.s().map(|s| s.to_string()))),
                            _ => {}
                        }
                    }
                    if self.is('(') {
                        self.skip_group();
                    }
                    p.rels.insert(name.trim_end_matches(".connect").to_string(), targets);
                }
                Some(Tok::Id(_)) => {
                    // [custom] [uniform|varying] type[[]] name [= value] [(meta)]
                    while let Some(Tok::Id(w)) = self.peek().cloned() {
                        if matches!(w.as_str(), "custom" | "uniform" | "varying" | "prepend" | "append" | "delete" | "add" | "reorder") {
                            self.i += 1;
                        } else {
                            break;
                        }
                    }
                    let mut words = vec![];
                    if let Some(Tok::Id(w)) = self.peek().cloned() {
                        self.i += 1;
                        let mut w = w;
                        if self.is('[') && self.t.get(self.i + 1) == Some(&Tok::P(']')) {
                            self.i += 2;
                            w.push_str("[]");
                        }
                        words.push(w);
                    }
                    if words.first().map(|w| w == "rel").unwrap_or(false) {
                        self.i -= 1;
                        self.t[self.i] = Tok::Id("rel".into());
                        continue;
                    }
                    if let Some(Tok::Id(w)) = self.peek().cloned() {
                        self.i += 1;
                        words.push(w);
                    }
                    let Some(name) = words.last().cloned() else { continue };
                    if words.len() == 1 && self.is('=') {
                        // prim-level metadata like `kind = "component"` inside a body (rare)
                    }
                    if self.eat('=') {
                        let v = self.value()?;
                        if let Some(base) = name.strip_suffix(".connect") {
                            if let Some(s) = v.s() {
                                p.conns.insert(base.to_string(), s.to_string());
                            } else if let Val::A(a) = &v {
                                if let Some(s) = a.first().and_then(|x| x.s()) {
                                    p.conns.insert(base.to_string(), s.to_string());
                                }
                            }
                        } else {
                            let base = name.strip_suffix(".timeSamples").unwrap_or(&name).to_string();
                            p.attrs.insert(base, v);
                        }
                    }
                    if self.is('(') {
                        // attribute metadata: read interpolation
                        let start = self.i;
                        self.skip_group();
                        let toks = &self.t[start..self.i];
                        for w in toks.windows(3) {
                            if let (Tok::Id(k), Tok::P('='), Tok::Str(v)) = (&w[0], &w[1], &w[2]) {
                                if k == "interpolation" {
                                    p.interp.insert(name.clone(), v.clone());
                                }
                            }
                        }
                    }
                }
                Some(_) => {
                    self.i += 1;
                }
            }
        }
    }
}

pub struct Stage {
    pub up_z: bool,
    pub meters_per_unit: f32,
    pub roots: Vec<Prim>,
}

pub fn parse_usda(src: &str) -> Result<Stage> {
    if !src.trim_start().starts_with("#usda") {
        bail!("not a text USD file (.usda); binary .usdc/.usdz are not supported");
    }
    let toks = lex(src)?;
    let mut p = P { t: toks, i: 0 };
    let mut up_z = false;
    let mut mpu = 0.01f32;
    // layer metadata
    if p.is('(') {
        let start = p.i;
        p.skip_group();
        let toks = &p.t[start..p.i];
        for w in toks.windows(3) {
            match (&w[0], &w[1], &w[2]) {
                (Tok::Id(k), Tok::P('='), Tok::Str(v)) if k == "upAxis" => up_z = v == "Z",
                (Tok::Id(k), Tok::P('='), Tok::Num(v)) if k == "metersPerUnit" => mpu = *v as f32,
                _ => {}
            }
        }
    }
    let mut roots = vec![];
    while let Some(t) = p.peek().cloned() {
        match t {
            Tok::Id(k) if k == "def" || k == "over" || k == "class" => {
                p.i += 1;
                roots.push(p.prim(k, "")?);
            }
            _ => p.i += 1,
        }
    }
    Ok(Stage { up_z, meters_per_unit: mpu, roots })
}

fn xform_of(p: &Prim) -> Mat4 {
    let order: Vec<String> = p.attrs.get("xformOpOrder").map(|v| v.items().iter().filter_map(|x| x.s().map(|s| s.to_string())).collect()).unwrap_or_default();
    let mut m = DMat4::IDENTITY;
    for op in order {
        let (inv, name) = match op.strip_prefix("!invert!") {
            Some(n) => (true, n.to_string()),
            None => (false, op.clone()),
        };
        let Some(v) = p.attrs.get(&name) else { continue };
        let n = v.nums();
        let kind = name.trim_start_matches("xformOp:").split(':').next().unwrap_or("").to_string();
        let d = |k: usize| n.get(k).copied().unwrap_or(0.0);
        let rad = |k: usize| d(k).to_radians();
        let om = match kind.as_str() {
            "translate" => DMat4::from_translation(glam::DVec3::new(d(0), d(1), d(2))),
            "scale" => {
                if n.len() == 1 { DMat4::from_scale(glam::DVec3::splat(d(0))) } else { DMat4::from_scale(glam::DVec3::new(d(0), d(1), d(2))) }
            }
            "rotateX" => DMat4::from_rotation_x(rad(0)),
            "rotateY" => DMat4::from_rotation_y(rad(0)),
            "rotateZ" => DMat4::from_rotation_z(rad(0)),
            "orient" => DMat4::from_quat(glam::DQuat::from_xyzw(d(1), d(2), d(3), d(0)).normalize()),
            "transform" if n.len() == 16 => DMat4::from_cols_slice(&n),
            k if k.starts_with("rotate") && k.len() == 9 => {
                // rotateXYZ: X first, then Y, then Z (in column-vector terms R = Rz*Ry*Rx)
                let axes: Vec<char> = k[6..].chars().collect();
                let mut r = DMat4::IDENTITY;
                for (i, a) in axes.iter().enumerate() {
                    let ang = rad(i);
                    let ri = match a {
                        'X' => DMat4::from_rotation_x(ang),
                        'Y' => DMat4::from_rotation_y(ang),
                        _ => DMat4::from_rotation_z(ang),
                    };
                    r = ri * r;
                }
                r
            }
            _ => DMat4::IDENTITY,
        };
        let om = if inv { om.inverse() } else { om };
        m *= om;
    }
    m.as_mat4()
}

fn find_prim<'a>(roots: &'a [Prim], path: &str) -> Option<&'a Prim> {
    for r in roots {
        if r.path == path {
            return Some(r);
        }
        if path.starts_with(&format!("{}/", r.path)) {
            if let Some(p) = find_prim(&r.children, path) {
                return Some(p);
            }
        }
    }
    None
}

fn read_material(stage: &Stage, mpath: &str, scene: &mut Scene, base_dir: Option<&std::path::Path>, cache: &mut HashMap<String, usize>) -> Option<usize> {
    if let Some(&i) = cache.get(mpath) {
        return Some(i);
    }
    let mp = find_prim(&stage.roots, mpath)?;
    let mut mat = Material { name: mp.name.clone(), ..Default::default() };
    let surf = mp.conns.get("outputs:surface").map(|s| s.split('.').next().unwrap_or("").to_string());
    let shader = surf.as_deref().and_then(|s| find_prim(&stage.roots, s)).or_else(|| mp.children.iter().find(|c| c.attrs.get("info:id").and_then(|v| v.s()) == Some("UsdPreviewSurface")));
    if let Some(sh) = shader {
        let f = |k: &str| sh.attrs.get(k).map(|v| v.nums());
        if let Some(c) = f("inputs:diffuseColor").filter(|c| c.len() >= 3) {
            mat.base_color = [c[0] as f32, c[1] as f32, c[2] as f32, 1.0];
        }
        if let Some(x) = f("inputs:metallic").and_then(|v| v.first().copied()) {
            mat.metallic = x as f32;
        }
        if let Some(x) = f("inputs:roughness").and_then(|v| v.first().copied()) {
            mat.roughness = x as f32;
        }
        if let Some(x) = f("inputs:opacity").and_then(|v| v.first().copied()) {
            mat.base_color[3] = x as f32;
        }
        if let Some(x) = f("inputs:ior").and_then(|v| v.first().copied()) {
            mat.ext.ior = x as f32;
        }
        if let Some(x) = f("inputs:clearcoat").and_then(|v| v.first().copied()) {
            mat.ext.coat = x as f32;
        }
        if let Some(c) = f("inputs:emissiveColor").filter(|c| c.len() >= 3) {
            mat.emission = [c[0] as f32, c[1] as f32, c[2] as f32];
        }
        // textures
        let mut load_tex = |input: &str| -> Option<usize> {
            let tp = sh.conns.get(input)?.split('.').next()?.to_string();
            let tprim = find_prim(&stage.roots, &tp)?;
            let file = tprim.attrs.get("inputs:file")?.s()?.to_string();
            let path = base_dir.map(|d| d.join(&file)).unwrap_or_else(|| std::path::PathBuf::from(&file));
            let bytes = std::fs::read(&path).ok()?;
            let im = crate::scene::ImageTex::from_bytes(std::path::Path::new(&file).file_stem()?.to_str()?, &bytes).ok()?;
            scene.images.push(im);
            Some(scene.images.len() - 1)
        };
        if let Some(t) = load_tex("inputs:diffuseColor") {
            mat.base_color_tex = Some(t);
            mat.base_color = [1.0, 1.0, 1.0, mat.base_color[3]];
        }
        if let Some(t) = load_tex("inputs:emissiveColor") {
            mat.emission_tex = Some(t);
            mat.emission = [1.0; 3];
        }
        if let Some(t) = load_tex("inputs:normal") {
            mat.normal_tex = Some(t);
        }
    }
    let i = scene.add_material(mat);
    cache.insert(mpath.to_string(), i);
    Some(i)
}

fn read_mesh(p: &Prim) -> Result<Mesh> {
    let pts = p.attrs.get("points").map(|v| v.nums()).unwrap_or_default();
    let counts: Vec<usize> = p.attrs.get("faceVertexCounts").map(|v| v.nums().iter().map(|x| *x as usize).collect()).unwrap_or_default();
    let idx: Vec<u32> = p.attrs.get("faceVertexIndices").map(|v| v.nums().iter().map(|x| *x as u32).collect()).unwrap_or_default();
    let nv = pts.len() / 3;
    let mut m = Mesh::new();
    m.verts = (0..nv).map(|i| Vec3::new(pts[i * 3] as f32, pts[i * 3 + 1] as f32, pts[i * 3 + 2] as f32)).collect();
    let left = p.attrs.get("orientation").and_then(|v| v.s()) == Some("leftHanded");
    // st primvar (also "primvars:UVMap" etc.)
    let st_name = ["primvars:st", "primvars:UVMap", "primvars:uv", "primvars:st0"].into_iter().find(|n| p.attrs.contains_key(*n));
    let st: Option<(Vec<Vec2>, String, Option<Vec<usize>>)> = st_name.map(|n| {
        let v = p.attrs[n].nums();
        let uv: Vec<Vec2> = v.chunks(2).map(|c| Vec2::new(c[0] as f32, c.get(1).copied().unwrap_or(0.0) as f32)).collect();
        let interp = p.interp.get(n).cloned().unwrap_or_else(|| "faceVarying".into());
        let ind = p.attrs.get(&format!("{n}:indices")).map(|v| v.nums().iter().map(|x| *x as usize).collect());
        (uv, interp, ind)
    });
    let mut k = 0usize;
    for (fi, &c) in counts.iter().enumerate() {
        if k + c > idx.len() {
            bail!("mesh '{}': faceVertexIndices too short", p.name);
        }
        let mut v: Vec<u32> = idx[k..k + c].to_vec();
        let mut uv: Vec<Vec2> = (0..c).map(|j| {
            let Some((uvs, interp, ind)) = &st else { return Vec2::ZERO };
            let raw = match interp.as_str() {
                "vertex" | "varying" => v[j] as usize,
                "uniform" => fi,
                "constant" => 0,
                _ => k + j,
            };
            let ii = ind.as_ref().and_then(|x| x.get(raw).copied()).unwrap_or(raw);
            uvs.get(ii).copied().unwrap_or_default()
        }).collect();
        if v.iter().any(|&x| x as usize >= nv) {
            bail!("mesh '{}': index out of range", p.name);
        }
        if left {
            v.reverse();
            uv.reverse();
        }
        if c >= 3 {
            let mut f = Face::with_uv(v, uv);
            f.smooth = p.attrs.get("rb:smooth").map(|x| x.nums().first().copied().unwrap_or(0.0) != 0.0).unwrap_or(false);
            m.faces.push(f);
        }
        k += c;
    }
    m.fix_arrays();
    Ok(m)
}

/// Import a .usda file into the scene. `base_dir` resolves texture paths.
pub fn import_usda(scene: &mut Scene, src: &str, base_dir: Option<&std::path::Path>) -> Result<Vec<u64>> {
    let stage = parse_usda(src)?;
    let mut ids = vec![];
    let mut mcache: HashMap<String, usize> = HashMap::new();
    // Y-up stages get rotated to Z-up; units scaled to the scene's metres
    let root_fix = if stage.up_z { Mat4::IDENTITY } else { Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2) };
    let unit = Mat4::from_scale(Vec3::splat(stage.meters_per_unit / scene.unit_scale()));
    fn is_geom(t: &str) -> bool {
        matches!(t, "Mesh" | "Camera" | "SphereLight" | "DistantLight" | "DiskLight" | "RectLight" | "Cube" | "Sphere")
    }
    #[allow(clippy::too_many_arguments)]
    fn walk(stage: &Stage, p: &Prim, parent: Option<u64>, extra: Mat4, scene: &mut Scene, ids: &mut Vec<u64>, mc: &mut HashMap<String, usize>, base_dir: Option<&std::path::Path>) -> Result<()> {
        if p.spec == "class" {
            return Ok(());
        }
        let t = p.ty.as_str();
        if matches!(t, "Material" | "Shader" | "GeomSubset" | "Scope" | "NodeGraph" | "Skeleton" | "SkelAnimation" | "BlendShape") {
            if t == "Scope" {
                for c in &p.children {
                    walk(stage, c, parent, extra, scene, ids, mc, base_dir)?;
                }
            }
            return Ok(());
        }
        let mut local = extra * xform_of(p);
        // merge an Xform with a single geometry child (how Rust Blender, Blender and most DCCs write)
        let mut geom: Option<&Prim> = if is_geom(t) { Some(p) } else { None };
        let mut skip_child: Option<&str> = None;
        if geom.is_none() && t != "" {
            let gs: Vec<&Prim> = p.children.iter().filter(|c| is_geom(&c.ty)).collect();
            let named_part = matches!(gs.first().map(|g| g.name.as_str()), Some("mesh" | "camera" | "light")) || gs.first().map(|g| g.name == p.name).unwrap_or(false) || p.children.len() == 1;
            if gs.len() == 1 && named_part && gs[0].children.iter().all(|c| c.ty == "GeomSubset") {
                geom = Some(gs[0]);
                local *= xform_of(gs[0]);
                skip_child = Some(&gs[0].name);
            }
        }
        let name = p.name.clone();
        let data = match geom.map(|g| g.ty.as_str()) {
            Some("Mesh") => ObjectData::Mesh(read_mesh(geom.unwrap())?),
            Some("Cube") => {
                let s = geom.unwrap().attrs.get("size").map(|v| v.nums()[0] as f32).unwrap_or(2.0);
                ObjectData::Mesh(crate::primitives::cube(s))
            }
            Some("Sphere") => {
                let r = geom.unwrap().attrs.get("radius").map(|v| v.nums()[0] as f32).unwrap_or(1.0);
                ObjectData::Mesh(crate::primitives::uv_sphere(r, 32, 16))
            }
            Some("Camera") => {
                let g = geom.unwrap();
                let focal = g.attrs.get("focalLength").map(|v| v.nums()[0] as f32).unwrap_or(50.0);
                let ha = g.attrs.get("horizontalAperture").map(|v| v.nums()[0] as f32).unwrap_or(20.955);
                let cr = g.attrs.get("clippingRange").map(|v| v.nums()).unwrap_or(vec![0.1, 1000.0]);
                ObjectData::Camera(Camera { fov_deg: (2.0 * (ha * 0.5 / focal.max(0.01)).atan()).to_degrees(), near: cr[0] as f32, far: cr.get(1).copied().unwrap_or(1000.0) as f32 })
            }
            Some(lt) => {
                let g = geom.unwrap();
                let col = g.attrs.get("inputs:color").map(|v| v.nums()).unwrap_or(vec![1.0, 1.0, 1.0]);
                let inten = g.attrs.get("inputs:intensity").map(|v| v.nums()[0] as f32).unwrap_or(1.0);
                let radius = g.attrs.get("inputs:radius").map(|v| v.nums()[0] as f32).unwrap_or(0.1);
                let cone = g.attrs.get("inputs:shaping:cone:angle").map(|v| v.nums()[0] as f32);
                let kind = if lt == "DistantLight" { LightKind::Sun } else if cone.is_some() { LightKind::Spot } else { LightKind::Point };
                let energy = g.attrs.get("rb:energy").map(|v| v.nums()[0] as f32).unwrap_or(match kind {
                    LightKind::Sun => inten,
                    _ => inten * 4.0 * std::f32::consts::PI * radius.max(0.01).powi(2) * 100.0,
                });
                ObjectData::Light(Light { kind, color: [col[0] as f32, col[1] as f32, col[2] as f32], energy, spot_angle: cone.map(|c| c.to_radians()).unwrap_or(0.785), radius })
            }
            None => ObjectData::Empty,
        };
        let is_mesh = matches!(data, ObjectData::Mesh(_));
        let id = scene.add_object(&name, data);
        {
            let o = scene.object_mut(id).unwrap();
            o.xf = Transform::from_matrix(local);
            o.parent = parent;
        }
        // materials: per-GeomSubset or the prim's binding
        if is_mesh {
            let g = geom.unwrap();
            let subsets: Vec<&Prim> = g.children.iter().filter(|c| c.ty == "GeomSubset").collect();
            let mut slots: Vec<usize> = vec![];
            if let Some(mp) = g.rels.get("material:binding").and_then(|v| v.first()).or_else(|| p.rels.get("material:binding").and_then(|v| v.first())) {
                if let Some(i) = read_material(stage, mp, scene, base_dir, mc) {
                    slots.push(i);
                }
            }
            if slots.is_empty() && !subsets.is_empty() {
                slots.push(0);
            }
            for (si, s) in subsets.iter().enumerate() {
                if let Some(mp) = s.rels.get("material:binding").and_then(|v| v.first()) {
                    if let Some(i) = read_material(stage, mp, scene, base_dir, mc) {
                        let slot = slots.len();
                        slots.push(i);
                        let faces: Vec<usize> = s.attrs.get("indices").map(|v| v.nums().iter().map(|x| *x as usize).collect()).unwrap_or_default();
                        if let Some(m) = scene.object_mut(id).unwrap().mesh_mut() {
                            for f in faces {
                                if let Some(fc) = m.faces.get_mut(f) {
                                    fc.mat = slot as u16;
                                }
                            }
                        }
                    }
                }
                let _ = si;
            }
            if slots.is_empty() {
                slots.push(0);
            }
            scene.object_mut(id).unwrap().materials = slots;
        }
        ids.push(id);
        for c in &p.children {
            if Some(c.name.as_str()) == skip_child || (geom.map(|g| std::ptr::eq(g, p)).unwrap_or(false) && c.ty == "GeomSubset") {
                continue;
            }
            walk(stage, c, Some(id), Mat4::IDENTITY, scene, ids, mc, base_dir)?;
        }
        Ok(())
    }
    for r in &stage.roots {
        walk(&stage, r, None, root_fix * unit, scene, &mut ids, &mut mcache, base_dir)?;
    }
    let _ = (Quat::IDENTITY, EulerRot::XYZ);
    if ids.is_empty() {
        bail!("no prims found in the USD file");
    }
    Ok(ids)
}
