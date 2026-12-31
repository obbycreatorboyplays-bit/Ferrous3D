//! FBX import (0.4.0): binary FBX 7.x (32- and 64-bit records, zlib-compressed arrays) and ASCII
//! FBX 7.x. Reads meshes (polygons, UVs, vertex colors, material slots), Phong/PBR-ish materials
//! with embedded or side-by-side textures, the node hierarchy with the full FBX transform
//! (pre/post rotation, pivots, rotation order, geometric transforms), skeletons, skin clusters
//! (weights + bind pose) and the first animation stack (translation/rotation/scale curves),
//! converting the file's axes and units (UnitScaleFactor) to Rust Blender's Z-up metres.
use crate::anim::Action;
use crate::import_rig::{make_armature, normalize_weights, pose_from_globals, ImportBone, KeyWriter};
use crate::mesh::{Face, Mesh};
use crate::modifiers::{Modifier, ModifierEntry};
use crate::scene::{ImageTex, Material, ObjectData, Scene, Transform};
use anyhow::{anyhow, bail, Result};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec2, Vec3};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

pub const KTIME_PER_SECOND: f64 = 46_186_158_000.0;

// ------------------------------------------------------------------ generic node tree

#[derive(Clone, Debug)]
pub enum FProp {
    I(i64),
    F(f64),
    B(bool),
    S(String),
    Raw(Vec<u8>),
    AI(Vec<i64>),
    AF(Vec<f64>),
}

impl FProp {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            FProp::I(x) => Some(*x),
            FProp::F(x) => Some(*x as i64),
            FProp::B(b) => Some(*b as i64),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            FProp::I(x) => Some(*x as f64),
            FProp::F(x) => Some(*x),
            FProp::B(b) => Some(*b as i64 as f64),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let FProp::S(s) = self { Some(s) } else { None }
    }
    pub fn f64s(&self) -> Vec<f64> {
        match self {
            FProp::AF(v) => v.clone(),
            FProp::AI(v) => v.iter().map(|x| *x as f64).collect(),
            FProp::F(x) => vec![*x],
            FProp::I(x) => vec![*x as f64],
            _ => vec![],
        }
    }
    pub fn i64s(&self) -> Vec<i64> {
        match self {
            FProp::AI(v) => v.clone(),
            FProp::AF(v) => v.iter().map(|x| *x as i64).collect(),
            FProp::I(x) => vec![*x],
            FProp::F(x) => vec![*x as i64],
            _ => vec![],
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FNode {
    pub name: String,
    pub props: Vec<FProp>,
    pub children: Vec<FNode>,
}

impl FNode {
    pub fn child(&self, name: &str) -> Option<&FNode> {
        self.children.iter().find(|c| c.name == name)
    }
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a FNode> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }
    pub fn id(&self) -> Option<i64> {
        self.props.first().and_then(|p| p.as_i64())
    }
    /// The object's name without its class ("Cube\x00\x01Model" or "Model::Cube" -> "Cube").
    pub fn obj_name(&self) -> String {
        let raw = self.props.get(1).and_then(|p| p.as_str()).unwrap_or("");
        clean_name(raw)
    }
    pub fn subclass(&self) -> &str {
        self.props.get(2).and_then(|p| p.as_str()).unwrap_or("")
    }
    pub fn arr_f64(&self, child: &str) -> Vec<f64> {
        self.child(child).and_then(|c| c.props.first()).map(|p| p.f64s()).unwrap_or_default()
    }
    pub fn arr_i64(&self, child: &str) -> Vec<i64> {
        self.child(child).and_then(|c| c.props.first()).map(|p| p.i64s()).unwrap_or_default()
    }
    pub fn str_child(&self, child: &str) -> Option<String> {
        self.child(child).and_then(|c| c.props.first()).and_then(|p| p.as_str()).map(|s| s.to_string())
    }
    /// Properties70 "P" entries by name -> their values (after the 4 header strings).
    pub fn props70(&self) -> HashMap<String, Vec<FProp>> {
        let mut out = HashMap::new();
        if let Some(p70) = self.child("Properties70") {
            for p in p70.children_named("P") {
                if let Some(n) = p.props.first().and_then(|x| x.as_str()) {
                    out.insert(n.to_string(), p.props.iter().skip(4).cloned().collect());
                }
            }
        }
        out
    }
}

pub fn clean_name(raw: &str) -> String {
    let s = raw.split("\u{0}\u{1}").next().unwrap_or("");
    let s = match s.split_once("::") {
        Some((_, b)) => b,
        None => s,
    };
    s.to_string()
}

fn p3(m: &HashMap<String, Vec<FProp>>, k: &str, d: Vec3) -> Vec3 {
    match m.get(k) {
        Some(v) if v.len() >= 3 => Vec3::new(v[0].as_f64().unwrap_or(0.0) as f32, v[1].as_f64().unwrap_or(0.0) as f32, v[2].as_f64().unwrap_or(0.0) as f32),
        _ => d,
    }
}
fn p1(m: &HashMap<String, Vec<FProp>>, k: &str) -> Option<f64> {
    m.get(k).and_then(|v| v.first()).and_then(|x| x.as_f64())
}

// ------------------------------------------------------------------ binary parser

pub fn is_binary(data: &[u8]) -> bool {
    data.len() > 27 && &data[..20] == b"Kaydara FBX Binary  "
}

pub fn parse_binary(data: &[u8]) -> Result<(u32, Vec<FNode>)> {
    anyhow::ensure!(is_binary(data), "not a binary FBX");
    let version = u32::from_le_bytes(data[23..27].try_into()?);
    let wide = version >= 7500;
    let mut pos = 27;
    let mut out = vec![];
    loop {
        if pos + if wide { 25 } else { 13 } > data.len() {
            break;
        }
        let (node, np) = read_bnode(data, pos, wide, 0)?;
        pos = np;
        match node {
            Some(n) => out.push(n),
            None => break,
        }
    }
    Ok((version, out))
}

fn rd<const N: usize>(d: &[u8], p: usize) -> Result<[u8; N]> {
    d.get(p..p + N).ok_or_else(|| anyhow!("unexpected end of FBX data"))?.try_into().map_err(|_| anyhow!("eof"))
}

fn read_bnode(d: &[u8], pos: usize, wide: bool, depth: usize) -> Result<(Option<FNode>, usize)> {
    anyhow::ensure!(depth < 64, "FBX nesting too deep");
    let (end, nprops, plen, hdr) = if wide {
        (u64::from_le_bytes(rd::<8>(d, pos)?) as usize, u64::from_le_bytes(rd::<8>(d, pos + 8)?) as usize, u64::from_le_bytes(rd::<8>(d, pos + 16)?) as usize, 24)
    } else {
        (u32::from_le_bytes(rd::<4>(d, pos)?) as usize, u32::from_le_bytes(rd::<4>(d, pos + 4)?) as usize, u32::from_le_bytes(rd::<4>(d, pos + 8)?) as usize, 12)
    };
    let nlen = *d.get(pos + hdr).ok_or_else(|| anyhow!("eof"))? as usize;
    if end == 0 {
        return Ok((None, pos + hdr + 1));
    }
    anyhow::ensure!(end <= d.len() && end > pos, "bad FBX record offset");
    let name = String::from_utf8_lossy(d.get(pos + hdr + 1..pos + hdr + 1 + nlen).ok_or_else(|| anyhow!("eof"))?).to_string();
    let mut p = pos + hdr + 1 + nlen;
    let pend = p + plen;
    let mut props = Vec::with_capacity(nprops.min(64));
    for _ in 0..nprops {
        let t = *d.get(p).ok_or_else(|| anyhow!("eof"))?;
        p += 1;
        let prop = match t {
            b'Y' => {
                p += 2;
                FProp::I(i16::from_le_bytes(rd::<2>(d, p - 2)?) as i64)
            }
            b'C' => {
                p += 1;
                FProp::B(d[p - 1] != 0)
            }
            b'I' => {
                p += 4;
                FProp::I(i32::from_le_bytes(rd::<4>(d, p - 4)?) as i64)
            }
            b'F' => {
                p += 4;
                FProp::F(f32::from_le_bytes(rd::<4>(d, p - 4)?) as f64)
            }
            b'D' => {
                p += 8;
                FProp::F(f64::from_le_bytes(rd::<8>(d, p - 8)?))
            }
            b'L' => {
                p += 8;
                FProp::I(i64::from_le_bytes(rd::<8>(d, p - 8)?))
            }
            b'S' | b'R' => {
                let l = u32::from_le_bytes(rd::<4>(d, p)?) as usize;
                let bytes = d.get(p + 4..p + 4 + l).ok_or_else(|| anyhow!("eof"))?;
                p += 4 + l;
                if t == b'S' {
                    FProp::S(String::from_utf8_lossy(bytes).to_string())
                } else {
                    FProp::Raw(bytes.to_vec())
                }
            }
            b'f' | b'd' | b'l' | b'i' | b'b' => {
                let len = u32::from_le_bytes(rd::<4>(d, p)?) as usize;
                let enc = u32::from_le_bytes(rd::<4>(d, p + 4)?);
                let clen = u32::from_le_bytes(rd::<4>(d, p + 8)?) as usize;
                let raw = d.get(p + 12..p + 12 + clen).ok_or_else(|| anyhow!("eof"))?;
                p += 12 + clen;
                let esz = match t {
                    b'f' | b'i' => 4,
                    b'd' | b'l' => 8,
                    _ => 1,
                };
                anyhow::ensure!(len <= 1 << 28, "FBX array too large");
                let bytes: Vec<u8> = if enc == 1 {
                    let mut out = Vec::with_capacity(len * esz);
                    flate2::read::ZlibDecoder::new(raw).read_to_end(&mut out)?;
                    out
                } else {
                    raw.to_vec()
                };
                anyhow::ensure!(bytes.len() >= len * esz, "FBX array is short");
                match t {
                    b'f' => FProp::AF(bytes.chunks_exact(4).take(len).map(|c| f32::from_le_bytes(c.try_into().unwrap()) as f64).collect()),
                    b'd' => FProp::AF(bytes.chunks_exact(8).take(len).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect()),
                    b'l' => FProp::AI(bytes.chunks_exact(8).take(len).map(|c| i64::from_le_bytes(c.try_into().unwrap())).collect()),
                    b'i' => FProp::AI(bytes.chunks_exact(4).take(len).map(|c| i32::from_le_bytes(c.try_into().unwrap()) as i64).collect()),
                    _ => FProp::AI(bytes.iter().take(len).map(|&b| b as i64).collect()),
                }
            }
            _ => bail!("unknown FBX property type {:?} in {name}", t as char),
        };
        props.push(prop);
    }
    anyhow::ensure!(p == pend, "FBX property length mismatch in {name}");
    let mut children = vec![];
    while p < end {
        let (c, np) = read_bnode(d, p, wide, depth + 1)?;
        p = np;
        match c {
            Some(c) => children.push(c),
            None => break,
        }
    }
    Ok((Some(FNode { name, props, children }), end))
}

// ------------------------------------------------------------------ ASCII parser

struct Ascii<'a> {
    s: &'a [u8],
    p: usize,
}

impl<'a> Ascii<'a> {
    fn skip_ws(&mut self) {
        while self.p < self.s.len() {
            let c = self.s[self.p];
            if c == b';' {
                while self.p < self.s.len() && self.s[self.p] != b'\n' {
                    self.p += 1;
                }
            } else if c.is_ascii_whitespace() {
                self.p += 1;
            } else {
                break;
            }
        }
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.p).copied()
    }
    fn ident(&mut self) -> Option<String> {
        let st = self.p;
        while self.p < self.s.len() && (self.s[self.p].is_ascii_alphanumeric() || self.s[self.p] == b'_' || self.s[self.p] == b'|' || self.s[self.p] == b'-') {
            self.p += 1;
        }
        (self.p > st).then(|| String::from_utf8_lossy(&self.s[st..self.p]).to_string())
    }
    fn value(&mut self) -> Result<Option<FProp>> {
        self.skip_ws();
        let Some(c) = self.peek() else { return Ok(None) };
        if c == b'"' {
            self.p += 1;
            let st = self.p;
            while self.p < self.s.len() && self.s[self.p] != b'"' {
                self.p += 1;
            }
            let v = String::from_utf8_lossy(&self.s[st..self.p.min(self.s.len())]).to_string();
            self.p += 1;
            // ASCII FBX writes "Model::Name" and escapes quotes as &quot;
            return Ok(Some(FProp::S(v.replace("&quot;", "\""))));
        }
        if c == b'*' {
            self.p += 1;
            let st = self.p;
            while self.p < self.s.len() && self.s[self.p].is_ascii_digit() {
                self.p += 1;
            }
            let n = String::from_utf8_lossy(&self.s[st..self.p]).to_string();
            return Ok(Some(FProp::S(format!("*{n}"))));
        }
        if c == b'-' || c == b'+' || c == b'.' || c.is_ascii_digit() {
            let st = self.p;
            while self.p < self.s.len() && (self.s[self.p].is_ascii_digit() || b"+-.eE".contains(&self.s[self.p])) {
                self.p += 1;
            }
            let t = std::str::from_utf8(&self.s[st..self.p]).unwrap_or("0");
            if t.contains(['.', 'e', 'E']) {
                return Ok(Some(FProp::F(t.parse().map_err(|_| anyhow!("bad number {t:?}"))?)));
            }
            return Ok(Some(match t.parse::<i64>() {
                Ok(v) => FProp::I(v),
                Err(_) => FProp::F(t.parse().map_err(|_| anyhow!("bad number {t:?}"))?),
            }));
        }
        if c.is_ascii_alphabetic() {
            // bare words such as T, Y, W, or a value like "Mesh"
            let save = self.p;
            let id = self.ident().unwrap_or_default();
            self.skip_ws();
            if self.peek() == Some(b':') {
                // it was the next node's name
                self.p = save;
                return Ok(None);
            }
            return Ok(Some(FProp::S(id)));
        }
        Ok(None)
    }
    fn nodes(&mut self, depth: usize) -> Result<Vec<FNode>> {
        anyhow::ensure!(depth < 64, "FBX nesting too deep");
        let mut out = vec![];
        loop {
            self.skip_ws();
            match self.peek() {
                None => return Ok(out),
                Some(b'}') => {
                    self.p += 1;
                    return Ok(out);
                }
                _ => {}
            }
            let Some(name) = self.ident() else { bail!("ASCII FBX: unexpected character at byte {}", self.p) };
            self.skip_ws();
            if self.peek() != Some(b':') {
                bail!("ASCII FBX: expected ':' after {name}");
            }
            self.p += 1;
            let mut props = vec![];
            // values on the same logical line, separated by commas
            loop {
                // stop at a newline that is not followed by a continuation comma
                let line_start = self.p;
                let mut q = self.p;
                while q < self.s.len() && (self.s[q] == b' ' || self.s[q] == b'\t' || self.s[q] == b'\r') {
                    q += 1;
                }
                if q < self.s.len() && (self.s[q] == b'\n' || self.s[q] == b'{' || self.s[q] == b'}') && props.is_empty() {
                    self.p = q;
                    break;
                }
                let _ = line_start;
                match self.value()? {
                    Some(v) => props.push(v),
                    None => break,
                }
                self.skip_ws();
                if self.peek() == Some(b',') {
                    self.p += 1;
                    continue;
                }
                break;
            }
            self.skip_ws();
            let mut children = vec![];
            if self.peek() == Some(b'{') {
                self.p += 1;
                children = self.nodes(depth + 1)?;
            }
            // "*N { a: ... }" arrays become one array property
            if let (Some(FProp::S(st)), Some(a)) = (props.first(), children.iter().find(|c| c.name == "a")) {
                if st.starts_with('*') {
                    let float = a.props.iter().any(|x| matches!(x, FProp::F(_)));
                    let arr = if float { FProp::AF(a.props.iter().filter_map(|x| x.as_f64()).collect()) } else { FProp::AI(a.props.iter().filter_map(|x| x.as_i64()).collect()) };
                    props = vec![arr];
                    children.clear();
                }
            }
            out.push(FNode { name, props, children });
        }
    }
}

pub fn parse_ascii(text: &[u8]) -> Result<(u32, Vec<FNode>)> {
    let mut a = Ascii { s: text, p: 0 };
    let nodes = a.nodes(0)?;
    let version = nodes
        .iter()
        .find(|n| n.name == "FBXHeaderExtension")
        .and_then(|h| h.child("FBXVersion"))
        .and_then(|v| v.props.first())
        .and_then(|p| p.as_i64())
        .unwrap_or(0) as u32;
    Ok((version, nodes))
}

pub fn parse_any(data: &[u8]) -> Result<(u32, Vec<FNode>)> {
    if is_binary(data) {
        return parse_binary(data);
    }
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    if head.contains("FBXHeaderExtension") || head.trim_start().starts_with(';') {
        let (v, n) = parse_ascii(data)?;
        if v != 0 && v < 7000 {
            bail!("ASCII FBX {v} (FBX 6 and older) is not supported; re-export as FBX 7 (binary or ASCII)");
        }
        return Ok((v, n));
    }
    bail!("not an FBX file")
}

// ------------------------------------------------------------------ scene building

fn euler_matrix(deg: Vec3, order: i64) -> Mat4 {
    let r = deg * (std::f32::consts::PI / 180.0);
    let (x, y, z) = (Mat4::from_rotation_x(r.x), Mat4::from_rotation_y(r.y), Mat4::from_rotation_z(r.z));
    // FBX eEulerXYZ means X is applied first: R = Rz * Ry * Rx
    match order {
        1 => y * z * x, // XZY
        2 => x * z * y, // YZX
        3 => z * x * y, // YXZ
        4 => y * x * z, // ZXY
        5 => x * y * z, // ZYX
        _ => z * y * x, // XYZ
    }
}

#[derive(Clone)]
struct ModelXf {
    t: Vec3,
    r: Vec3,
    s: Vec3,
    pre: Vec3,
    post: Vec3,
    roff: Vec3,
    rpiv: Vec3,
    soff: Vec3,
    spiv: Vec3,
    order: i64,
    geo: Mat4,
}

impl ModelXf {
    fn from(n: &FNode) -> Self {
        let p = n.props70();
        let rot_active = p1(&p, "RotationActive").map(|x| x != 0.0).unwrap_or(true);
        let gt = p3(&p, "GeometricTranslation", Vec3::ZERO);
        let gr = p3(&p, "GeometricRotation", Vec3::ZERO);
        let gs = p3(&p, "GeometricScaling", Vec3::ONE);
        ModelXf {
            t: p3(&p, "Lcl Translation", Vec3::ZERO),
            r: p3(&p, "Lcl Rotation", Vec3::ZERO),
            s: p3(&p, "Lcl Scaling", Vec3::ONE),
            pre: if rot_active { p3(&p, "PreRotation", Vec3::ZERO) } else { Vec3::ZERO },
            post: if rot_active { p3(&p, "PostRotation", Vec3::ZERO) } else { Vec3::ZERO },
            roff: p3(&p, "RotationOffset", Vec3::ZERO),
            rpiv: p3(&p, "RotationPivot", Vec3::ZERO),
            soff: p3(&p, "ScalingOffset", Vec3::ZERO),
            spiv: p3(&p, "ScalingPivot", Vec3::ZERO),
            order: if rot_active { p1(&p, "RotationOrder").unwrap_or(0.0) as i64 } else { 0 },
            geo: Mat4::from_translation(gt) * euler_matrix(gr, 0) * Mat4::from_scale(gs),
        }
    }
    /// FBX local transform: T * Roff * Rp * Rpre * R * Rpost^-1 * Rp^-1 * Soff * Sp * S * Sp^-1
    fn matrix(&self, t: Vec3, r: Vec3, s: Vec3) -> Mat4 {
        Mat4::from_translation(t)
            * Mat4::from_translation(self.roff)
            * Mat4::from_translation(self.rpiv)
            * euler_matrix(self.pre, 0)
            * euler_matrix(r, self.order)
            * euler_matrix(self.post, 0).inverse()
            * Mat4::from_translation(-self.rpiv)
            * Mat4::from_translation(self.soff)
            * Mat4::from_translation(self.spiv)
            * Mat4::from_scale(s)
            * Mat4::from_translation(-self.spiv)
    }
}

struct Curve {
    times: Vec<f64>, // seconds
    values: Vec<f32>,
    constant: Vec<bool>,
}

impl Curve {
    fn eval(&self, t: f64) -> f32 {
        let n = self.times.len();
        if n == 0 {
            return 0.0;
        }
        if t <= self.times[0] {
            return self.values[0];
        }
        if t >= self.times[n - 1] {
            return self.values[n - 1];
        }
        let k = self.times.partition_point(|&x| x <= t).max(1) - 1;
        if self.constant.get(k).copied().unwrap_or(false) {
            return self.values[k];
        }
        let (t0, t1) = (self.times[k], self.times[k + 1]);
        let f = if t1 > t0 { ((t - t0) / (t1 - t0)) as f32 } else { 0.0 };
        self.values[k] + (self.values[k + 1] - self.values[k]) * f
    }
}

/// Import an FBX file (binary or ASCII) into the scene. `dir` is where side-by-side textures are
/// looked for. Returns the ids of the new objects.
pub fn import(scene: &mut Scene, data: &[u8], name_hint: &str, dir: Option<&Path>) -> Result<Vec<u64>> {
    let (_version, top) = parse_any(data)?;
    let find = |n: &str| top.iter().find(|x| x.name == n);
    let objects = find("Objects").ok_or_else(|| anyhow!("FBX has no Objects section"))?;
    // ---- axes and units
    let gs = find("GlobalSettings").map(|g| g.props70()).unwrap_or_default();
    let axis = |k: &str, d: f64| p1(&gs, k).unwrap_or(d) as i64;
    let e = |i: i64| match i {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    };
    let up = e(axis("UpAxis", 1.0)) * axis("UpAxisSign", 1.0).signum() as f32;
    let fwd = -e(axis("FrontAxis", 2.0)) * axis("FrontAxisSign", 1.0).signum() as f32;
    let right = fwd.cross(up);
    let a3 = if right.length_squared() > 0.5 { Mat3::from_cols(right, fwd, up).transpose() } else { Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2) };
    let unit = (p1(&gs, "UnitScaleFactor").unwrap_or(1.0) / 100.0) as f32;
    let unit = if unit > 0.0 && unit.is_finite() { unit } else { 0.01 };
    let k = Mat4::from_mat3(a3) * Mat4::from_scale(Vec3::splat(unit));
    let ki = k.inverse();
    let conv = |m: Mat4| k * m * ki;
    let fps = {
        let custom = p1(&gs, "CustomFrameRate").unwrap_or(-1.0);
        if custom > 0.0 { custom as f32 } else { scene.fps }
    };

    // ---- objects and connections
    let mut by_id: HashMap<i64, &FNode> = HashMap::new();
    for o in &objects.children {
        if let Some(id) = o.id() {
            by_id.insert(id, o);
        }
    }
    let mut parent_of: HashMap<i64, i64> = HashMap::new(); // model -> parent model
    let mut oo_children: HashMap<i64, Vec<i64>> = HashMap::new(); // dst -> srcs (OO)
    let mut op_children: HashMap<i64, Vec<(i64, String)>> = HashMap::new(); // dst -> (src, prop)
    if let Some(c) = find("Connections") {
        for l in c.children_named("C") {
            let kind = l.props.first().and_then(|p| p.as_str()).unwrap_or("");
            let (Some(src), Some(dst)) = (l.props.get(1).and_then(|p| p.as_i64()), l.props.get(2).and_then(|p| p.as_i64())) else { continue };
            match kind {
                "OO" => {
                    oo_children.entry(dst).or_default().push(src);
                    if by_id.get(&src).map(|n| n.name == "Model").unwrap_or(false) && by_id.get(&dst).map(|n| n.name == "Model").unwrap_or(false) {
                        parent_of.insert(src, dst);
                    }
                }
                "OP" => {
                    let prop = l.props.get(3).and_then(|p| p.as_str()).unwrap_or("").to_string();
                    op_children.entry(dst).or_default().push((src, prop));
                }
                _ => {}
            }
        }
    }
    let kids = |dst: i64, class: &str| -> Vec<i64> { oo_children.get(&dst).map(|v| v.iter().copied().filter(|s| by_id.get(s).map(|n| n.name == class).unwrap_or(false)).collect()).unwrap_or_default() };
    let models: Vec<i64> = objects.children.iter().filter(|n| n.name == "Model").filter_map(|n| n.id()).collect();
    let xfs: HashMap<i64, ModelXf> = models.iter().map(|&id| (id, ModelXf::from(by_id[&id]))).collect();

    // ---- animation curves (first stack, all its layers)
    let mut anim: HashMap<i64, [Option<[Option<Curve>; 3]>; 3]> = HashMap::new(); // model -> [T,R,S] -> xyz
    let stack = objects.children.iter().find(|n| n.name == "AnimationStack").and_then(|n| n.id());
    if let Some(stack) = stack {
        for layer in kids(stack, "AnimationLayer") {
            for cn in kids(layer, "AnimationCurveNode") {
                // which model property does this curve node drive?
                let targets: Vec<(i64, String)> = op_children.iter().flat_map(|(dst, v)| v.iter().filter(|(s, _)| *s == cn).map(move |(_, p)| (*dst, p.clone()))).collect();
                for (model, prop) in targets {
                    let slot = match prop.as_str() {
                        "Lcl Translation" => 0,
                        "Lcl Rotation" => 1,
                        "Lcl Scaling" => 2,
                        _ => continue,
                    };
                    let mut xyz: [Option<Curve>; 3] = [None, None, None];
                    for (cv, axis) in op_children.get(&cn).cloned().unwrap_or_default() {
                        let Some(node) = by_id.get(&cv) else { continue };
                        if node.name != "AnimationCurve" {
                            continue;
                        }
                        let ax = match axis.as_str() {
                            "d|X" | "X" => 0,
                            "d|Y" | "Y" => 1,
                            "d|Z" | "Z" => 2,
                            _ => continue,
                        };
                        let times: Vec<f64> = node.arr_i64("KeyTime").iter().map(|&t| t as f64 / KTIME_PER_SECOND).collect();
                        let values: Vec<f32> = node.arr_f64("KeyValueFloat").iter().map(|&v| v as f32).collect();
                        if times.is_empty() || times.len() != values.len() {
                            continue;
                        }
                        // KeyAttrFlags: bit 0x2 = constant interpolation; applies per KeyAttrRefCount run
                        let flags = node.arr_i64("KeyAttrFlags");
                        let refs = node.arr_i64("KeyAttrRefCount");
                        let mut constant = vec![false; times.len()];
                        let mut kk = 0usize;
                        for (fi, &fl) in flags.iter().enumerate() {
                            let cnt = refs.get(fi).copied().unwrap_or(times.len() as i64).max(0) as usize;
                            for c in constant.iter_mut().skip(kk).take(cnt) {
                                *c = fl & 0x2 != 0;
                            }
                            kk += cnt;
                        }
                        xyz[ax] = Some(Curve { times, values, constant });
                    }
                    if xyz.iter().any(|c| c.is_some()) {
                        anim.entry(model).or_insert([None, None, None])[slot] = Some(xyz);
                    }
                }
            }
        }
    }
    let local_at = |id: i64, t: Option<f64>| -> Mat4 {
        let x = &xfs[&id];
        let (mut tr, mut ro, mut sc) = (x.t, x.r, x.s);
        if let (Some(t), Some(a)) = (t, anim.get(&id)) {
            for (slot, v) in [&mut tr, &mut ro, &mut sc].into_iter().enumerate() {
                if let Some(xyz) = &a[slot] {
                    for ax in 0..3 {
                        if let Some(c) = &xyz[ax] {
                            v[ax] = c.eval(t);
                        }
                    }
                }
            }
        }
        x.matrix(tr, ro, sc)
    };
    let global_at = |id: i64, t: Option<f64>| -> Mat4 {
        let mut m = local_at(id, t);
        let mut cur = id;
        let mut guard = 0;
        while let Some(&p) = parent_of.get(&cur) {
            if !xfs.contains_key(&p) || guard > 256 {
                break;
            }
            m = local_at(p, t) * m;
            cur = p;
            guard += 1;
        }
        m
    };

    // ---- images / textures / materials
    let mut tex_image: HashMap<i64, usize> = HashMap::new();
    let mut image_cache: HashMap<String, usize> = HashMap::new();
    for n in objects.children.iter().filter(|n| n.name == "Texture") {
        let Some(tid) = n.id() else { continue };
        let mut bytes: Option<Vec<u8>> = None;
        let mut fname = n.str_child("RelativeFilename").filter(|s| !s.is_empty()).or_else(|| n.str_child("FileName")).unwrap_or_default();
        for vid in kids(tid, "Video") {
            let v = by_id[&vid];
            if let Some(FProp::Raw(b)) = v.child("Content").and_then(|c| c.props.first()) {
                if !b.is_empty() {
                    bytes = Some(b.clone());
                }
            }
            if fname.is_empty() {
                fname = v.str_child("RelativeFilename").or_else(|| v.str_child("Filename")).unwrap_or_default();
            }
        }
        if bytes.is_none() && !fname.is_empty() {
            if let Some(d) = dir {
                let base = fname.replace('\\', "/");
                let leaf = base.rsplit('/').next().unwrap_or(&base).to_string();
                for cand in [d.join(&base), d.join(&leaf), d.join("textures").join(&leaf)] {
                    if let Ok(b) = std::fs::read(&cand) {
                        bytes = Some(b);
                        break;
                    }
                }
            }
        }
        let Some(b) = bytes else { continue };
        let key = format!("{}:{}", fname, b.len());
        let ix = match image_cache.get(&key) {
            Some(&i) => i,
            None => {
                let stem = Path::new(&fname.replace('\\', "/")).file_stem().and_then(|x| x.to_str()).map(|s| s.to_string()).unwrap_or_else(|| n.obj_name());
                match ImageTex::from_bytes(&stem, &b) {
                    Ok(im) => {
                        scene.images.push(im);
                        image_cache.insert(key, scene.images.len() - 1);
                        scene.images.len() - 1
                    }
                    Err(_) => continue,
                }
            }
        };
        tex_image.insert(tid, ix);
    }
    let mut mat_index: HashMap<i64, usize> = HashMap::new();
    for n in objects.children.iter().filter(|n| n.name == "Material") {
        let Some(mid) = n.id() else { continue };
        let p = n.props70();
        let diffuse = p3(&p, "DiffuseColor", p3(&p, "Diffuse", Vec3::splat(0.8)));
        let dfac = p1(&p, "DiffuseFactor").unwrap_or(1.0) as f32;
        let emis = p3(&p, "EmissiveColor", p3(&p, "Emissive", Vec3::ZERO));
        let efac = p1(&p, "EmissiveFactor").unwrap_or(1.0) as f32;
        let opacity = p1(&p, "Opacity").map(|x| x as f32).or_else(|| p1(&p, "TransparencyFactor").map(|t| 1.0 - t as f32)).unwrap_or(1.0).clamp(0.0, 1.0);
        let shin = p1(&p, "Shininess").or_else(|| p1(&p, "ShininessExponent")).unwrap_or(20.0) as f32;
        let mut m = Material {
            name: n.obj_name(),
            base_color: [diffuse.x * dfac.clamp(0.0, 1.0), diffuse.y * dfac.clamp(0.0, 1.0), diffuse.z * dfac.clamp(0.0, 1.0), opacity],
            metallic: p1(&p, "ReflectionFactor").map(|x| x as f32).unwrap_or(0.0).clamp(0.0, 1.0),
            roughness: (1.0 - shin / 100.0).clamp(0.05, 1.0),
            emission: [emis.x, emis.y, emis.z],
            emission_strength: efac,
            ..Default::default()
        };
        if m.name.is_empty() {
            m.name = "Material".into();
        }
        for (src, prop) in op_children.get(&mid).cloned().unwrap_or_default() {
            let Some(&img) = tex_image.get(&src) else { continue };
            let pl = prop.to_ascii_lowercase();
            if pl.contains("diffuse") || pl.contains("basecolor") || pl.contains("base_color") || pl == "maya|basecolor" {
                m.base_color_tex = Some(img);
                m.base_color[0..3].copy_from_slice(&[1.0, 1.0, 1.0][..]);
            } else if pl.contains("normal") || pl.contains("bump") {
                m.normal_tex = Some(img);
            } else if pl.contains("emissive") || pl.contains("emission") {
                m.emission_tex = Some(img);
            }
        }
        mat_index.insert(mid, scene.add_material(m));
    }

    // ---- skeleton: bones are LimbNode models and anything a skin cluster links to
    let attr_type = |id: i64| -> String {
        kids(id, "NodeAttribute").first().map(|a| by_id[a].subclass().to_string()).unwrap_or_default()
    };
    let mut is_bone: HashSet<i64> = models.iter().copied().filter(|&m| {
        let st = by_id[&m].subclass();
        st == "LimbNode" || st == "Limb" || attr_type(m) == "LimbNode"
    }).collect();
    // clusters: geometry -> skin -> clusters -> bone
    struct Cl {
        bone: i64,
        idx: Vec<i64>,
        w: Vec<f64>,
        link: Option<Mat4>,
        xform: Option<Mat4>,
    }
    let mat16 = |v: Vec<f64>| -> Option<Mat4> { (v.len() == 16).then(|| Mat4::from_cols_array(&std::array::from_fn(|i| v[i] as f32))) };
    let mut geo_clusters: HashMap<i64, Vec<Cl>> = HashMap::new();
    for g in objects.children.iter().filter(|n| n.name == "Geometry") {
        let Some(gid) = g.id() else { continue };
        for sk in kids(gid, "Deformer") {
            if by_id[&sk].subclass() != "Skin" {
                continue;
            }
            for cl in kids(sk, "Deformer") {
                let c = by_id[&cl];
                let Some(mut bone) = kids(cl, "Model").first().copied() else { continue };
                // A cluster linked to a model that carries mesh geometry: some writers (Assimp's FBX
                // exporter) look bones up by name, so when a mesh and a bone share a name ("Head")
                // the link lands on the mesh. Use the same-named model without geometry instead, and
                // never turn a mesh into a bone (that would drop its geometry).
                if !kids(bone, "Geometry").is_empty() {
                    let nm = by_id[&bone].obj_name();
                    match models.iter().copied().find(|&o| o != bone && kids(o, "Geometry").is_empty() && by_id[&o].obj_name() == nm) {
                        Some(o) => bone = o,
                        None => continue,
                    }
                }
                is_bone.insert(bone);
                geo_clusters.entry(gid).or_default().push(Cl { bone, idx: c.arr_i64("Indexes"), w: c.arr_f64("Weights"), link: mat16(c.arr_f64("TransformLink")), xform: mat16(c.arr_f64("Transform")) });
            }
        }
    }
    // bind pose matrices from Pose nodes
    let mut bind_pose: HashMap<i64, Mat4> = HashMap::new();
    for p in objects.children.iter().filter(|n| n.name == "Pose") {
        for pn in p.children_named("PoseNode") {
            if let (Some(node), Some(m)) = (pn.child("Node").and_then(|x| x.props.first()).and_then(|x| x.as_i64()), mat16(pn.arr_f64("Matrix"))) {
                bind_pose.entry(node).or_insert(m);
            }
        }
    }
    let bone_link: HashMap<i64, Mat4> = geo_clusters.values().flatten().filter_map(|c| c.link.map(|l| (c.bone, l))).collect();

    // group bones into skeletons by their top-most bone ancestor
    let bone_root = |mut b: i64| -> i64 {
        let mut guard = 0;
        while let Some(&p) = parent_of.get(&b) {
            if !is_bone.contains(&p) || guard > 512 {
                break;
            }
            b = p;
            guard += 1;
        }
        b
    };
    let mut skeletons: Vec<(i64, Vec<i64>)> = vec![]; // (root bone, bones in file order)
    for &m in &models {
        if !is_bone.contains(&m) {
            continue;
        }
        let r = bone_root(m);
        match skeletons.iter_mut().find(|s| s.0 == r) {
            Some(s) => s.1.push(m),
            None => skeletons.push((r, vec![m])),
        }
    }
    // order bones parent-first
    for s in skeletons.iter_mut() {
        let set: HashSet<i64> = s.1.iter().copied().collect();
        let mut ordered = vec![];
        let mut done = HashSet::new();
        while ordered.len() < s.1.len() {
            let before = ordered.len();
            for &b in &s.1 {
                if done.contains(&b) {
                    continue;
                }
                let p = parent_of.get(&b).copied().filter(|p| set.contains(p));
                if p.map(|p| done.contains(&p)).unwrap_or(true) {
                    ordered.push(b);
                    done.insert(b);
                }
            }
            if ordered.len() == before {
                for &b in &s.1 {
                    if done.insert(b) {
                        ordered.push(b);
                    }
                }
            }
        }
        s.1 = ordered;
    }

    // ---- create objects
    let mut created = vec![];
    let mut obj_of: HashMap<i64, u64> = HashMap::new();
    let mut world_of: HashMap<i64, Mat4> = HashMap::new(); // rust world (rest/bind) of created objects
    // armature host: the root bone's non-bone parent (e.g. Blender's "Armature" empty), if any
    let mut arm_host: HashMap<i64, i64> = HashMap::new(); // root bone -> host model
    for (root, _) in &skeletons {
        if let Some(&p) = parent_of.get(root) {
            let n = by_id[&p];
            if n.subclass() != "Mesh" && !is_bone.contains(&p) {
                arm_host.insert(*root, p);
            }
        }
    }
    let hosts: HashSet<i64> = arm_host.values().copied().collect();
    // which models to create, parent-first
    let mut order: Vec<i64> = vec![];
    {
        let mut done: HashSet<i64> = HashSet::new();
        let todo: Vec<i64> = models.iter().copied().filter(|m| !is_bone.contains(m)).collect();
        while order.len() < todo.len() {
            let before = order.len();
            for &m in &todo {
                if done.contains(&m) {
                    continue;
                }
                let p = parent_of.get(&m).copied().filter(|p| todo.contains(p));
                if p.map(|p| done.contains(&p)).unwrap_or(true) {
                    order.push(m);
                    done.insert(m);
                }
            }
            if order.len() == before {
                break;
            }
        }
    }
    // skinned mesh binding: use the cluster's Transform (mesh global at bind time) when present
    let mut geo_of_model: HashMap<i64, i64> = HashMap::new();
    for &m in &models {
        if let Some(g) = kids(m, "Geometry").first() {
            geo_of_model.insert(m, *g);
        }
    }
    // The mesh's global matrix at bind time: its BindPose entry if there is one; else the cluster's
    // Transform, read the FBX SDK way (mesh global) or the way Blender and Rust Blender <= 0.3 wrote
    // it (link^-1 * mesh global), whichever agrees with the node's own transform; else the node.
    let mesh_bind_global = |m: i64| -> Mat4 {
        if let Some(p) = bind_pose.get(&m) {
            return *p;
        }
        let lcl = global_at(m, None);
        let Some(c) = geo_of_model.get(&m).and_then(|g| geo_clusters.get(g)).and_then(|cls| cls.iter().find(|c| c.xform.is_some())) else { return lcl };
        let t = c.xform.unwrap();
        let cands = [Some(t), c.link.map(|l| l * t)];
        let diff = |a: Mat4| (a - lcl).to_cols_array().iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        cands.into_iter().flatten().min_by(|a, b| diff(*a).partial_cmp(&diff(*b)).unwrap()).filter(|x| diff(*x) < 1e-3 * (1.0 + lcl.w_axis.truncate().length())).unwrap_or(lcl)
    };
    // nearest created ancestor (skipping bones)
    let created_parent = |m: i64, obj_of: &HashMap<i64, u64>| -> Option<i64> {
        let mut cur = m;
        let mut guard = 0;
        while let Some(&p) = parent_of.get(&cur) {
            if obj_of.contains_key(&p) {
                return Some(p);
            }
            if guard > 512 {
                break;
            }
            cur = p;
            guard += 1;
        }
        None
    };
    let mut pending: Vec<(u64, Vec<Vec<(i64, f32)>>)> = vec![];
    for &m in &order {
        let n = by_id[&m];
        let name = {
            let nm = n.obj_name();
            if nm.is_empty() { name_hint.to_string() } else { nm }
        };
        let skinned = geo_of_model.get(&m).map(|g| geo_clusters.contains_key(g)).unwrap_or(false);
        let file_global = if skinned { mesh_bind_global(m) } else { global_at(m, None) };
        let data = match geo_of_model.get(&m) {
            Some(&g) => {
                let gn = by_id[&g];
                if gn.subclass() == "Mesh" || gn.child("Vertices").is_some() {
                    let geo_m = xfs[&m].geo;
                    let (mesh, slots) = build_mesh(gn, k * geo_m * ki, conv(Mat4::IDENTITY), k, &kids(m, "Material"), &mat_index, &geo_clusters.get(&g).map(|cls| cls.iter().map(|c| (c.bone, c.idx.clone(), c.w.clone())).collect::<Vec<_>>()).unwrap_or_default());
                    let id = scene.add_object(&name, ObjectData::Mesh(mesh.0));
                    scene.object_mut(id).unwrap().materials = slots;
                    obj_of.insert(m, id);
                    if !mesh.1.is_empty() {
                        pending.push((id, mesh.1));
                    }
                    None
                } else {
                    Some(ObjectData::Empty)
                }
            }
            None => Some(if hosts.contains(&m) { ObjectData::Armature(Default::default()) } else { ObjectData::Empty }),
        };
        if let Some(d) = data {
            let id = scene.add_object(&name, d);
            obj_of.insert(m, id);
        }
        let id = obj_of[&m];
        let w = conv(file_global);
        let parent = created_parent(m, &obj_of);
        let local = match parent.and_then(|p| world_of.get(&p)) {
            Some(pw) => pw.inverse() * w,
            None => w,
        };
        world_of.insert(m, w);
        let o = scene.object_mut(id).unwrap();
        o.xf = Transform::from_matrix(local);
        o.parent = parent.and_then(|p| obj_of.get(&p).copied());
        created.push(id);
    }
    // armatures
    let mut bone_index: HashMap<i64, (u64, usize)> = HashMap::new(); // bone model -> (armature object, index)
    let mut arm_world: HashMap<u64, Mat4> = HashMap::new();
    for (root, bones) in &skeletons {
        let (arm_id, aw) = match arm_host.get(root).and_then(|h| obj_of.get(h).map(|o| (*o, world_of[h]))) {
            Some((o, w)) => (o, w),
            None => {
                let nm = scene.unique_name(&format!("{name_hint}_Armature"));
                let id = scene.add_object(&nm, ObjectData::Armature(Default::default()));
                created.push(id);
                (id, Mat4::IDENTITY)
            }
        };
        let awi = aw.inverse();
        let set: HashMap<i64, usize> = bones.iter().enumerate().map(|(i, &b)| (b, i)).collect();
        let ib: Vec<ImportBone> = bones
            .iter()
            .map(|&b| {
                let file_g = bone_link.get(&b).copied().or_else(|| bind_pose.get(&b).copied()).unwrap_or_else(|| global_at(b, None));
                ImportBone { name: by_id[&b].obj_name(), parent: parent_of.get(&b).and_then(|p| set.get(p).copied()), rest: awi * conv(file_g) }
            })
            .collect();
        let arm = make_armature(&ib);
        // current (non-animated) pose
        let cur: Vec<Mat4> = bones.iter().map(|&b| awi * conv(global_at(b, None))).collect();
        let pose = pose_from_globals(&arm, &cur);
        let o = scene.object_mut(arm_id).unwrap();
        o.data = ObjectData::Armature(arm);
        o.pose = pose;
        for (i, &b) in bones.iter().enumerate() {
            bone_index.insert(b, (arm_id, i));
        }
        arm_world.insert(arm_id, aw);
    }
    // resolve skin weights to bone indices + armature modifiers
    for (mesh_id, weights) in pending {
        let mut arm_obj = None;
        let ws: Vec<Vec<(u16, f32)>> = weights
            .iter()
            .map(|vw| {
                let mut out: Vec<(u16, f32)> = vw
                    .iter()
                    .filter_map(|(b, w)| {
                        let (a, i) = bone_index.get(b)?;
                        if arm_obj.is_none() {
                            arm_obj = Some(*a);
                        }
                        (arm_obj == Some(*a)).then_some((*i as u16, *w))
                    })
                    .collect();
                normalize_weights(&mut out);
                out
            })
            .collect();
        if let Some(a) = arm_obj {
            let o = scene.object_mut(mesh_id).unwrap();
            if let Some(m) = o.mesh_mut() {
                m.weights = ws;
                m.fix_arrays();
            }
            o.modifiers.push(ModifierEntry::new(Modifier::Armature { object: a }));
        }
    }
    // ---- animation -> one action per animated object / armature
    if !anim.is_empty() {
        let mut times: Vec<f64> = anim.values().flat_map(|a| a.iter().flatten().flat_map(|xyz| xyz.iter().flatten().flat_map(|c| c.times.clone()))).collect();
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let (t0, t1) = (times.first().copied().unwrap_or(0.0), times.last().copied().unwrap_or(0.0));
        // sample every frame between the first and last key (keys between frames are kept too)
        let nframes = (((t1 - t0) * fps as f64).round() as usize).min(5000);
        let mut samples: Vec<f64> = (0..=nframes).map(|i| t0 + i as f64 / fps as f64).collect();
        if times.len() < 5000 {
            samples.extend(times.iter().copied());
        }
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        samples.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
        let frame_of = |t: f64| 1.0 + ((t - t0) * scene.fps as f64) as f32;
        let animated_ancestor = |m: i64| -> bool {
            let mut cur = m;
            let mut guard = 0;
            loop {
                if anim.contains_key(&cur) {
                    return true;
                }
                match parent_of.get(&cur) {
                    Some(&p) if guard < 512 => {
                        cur = p;
                        guard += 1;
                    }
                    _ => return false,
                }
            }
        };
        let mut actions: Vec<(u64, Action)> = vec![];
        // objects (non-bone models) whose own transform is animated
        for &m in &order {
            if !anim.contains_key(&m) {
                continue;
            }
            let id = obj_of[&m];
            let mut act = Action { name: format!("{}Action", scene.object(id).map(|o| o.name.clone()).unwrap_or_default()), curves: vec![] };
            let mut kw = KeyWriter::default();
            let parent_model = created_parent(m, &obj_of);
            for &t in &samples {
                let w = conv(global_at(m, Some(t)));
                let local = match parent_model {
                    Some(p) => conv(global_at(p, Some(t))).inverse() * w,
                    None => w,
                };
                kw.key(&mut act, None, frame_of(t), Transform::from_matrix(local), [true, true, true]);
            }
            actions.push((id, act));
        }
        // armatures whose bones move
        for (_, bones) in &skeletons {
            if !bones.iter().any(|&b| animated_ancestor(b)) {
                continue;
            }
            let Some(&(arm_id, _)) = bone_index.get(&bones[0]) else { continue };
            let aw = arm_world.get(&arm_id).copied().unwrap_or(Mat4::IDENTITY);
            let host = arm_host.iter().find(|(_, h)| obj_of.get(h) == Some(&arm_id)).map(|(_, h)| *h);
            let Some(arm) = scene.object(arm_id).and_then(|o| o.armature()).cloned() else { continue };
            let idx = actions.iter().position(|a| a.0 == arm_id);
            let mut act = match idx {
                Some(i) => actions.remove(i).1,
                None => Action { name: format!("{}Action", scene.object(arm_id).map(|o| o.name.clone()).unwrap_or_default()), curves: vec![] },
            };
            let mut kw = KeyWriter::default();
            for &t in &samples {
                let awt = match host {
                    Some(h) => conv(global_at(h, Some(t))),
                    None => aw,
                };
                let awi = awt.inverse();
                let g: Vec<Mat4> = bones.iter().map(|&b| awi * conv(global_at(b, Some(t)))).collect();
                let pose = pose_from_globals(&arm, &g);
                for (i, b) in arm.bones.iter().enumerate() {
                    if animated_ancestor(bones[i]) {
                        kw.key(&mut act, Some(&b.name), frame_of(t), pose[i], [true, true, true]);
                    }
                }
            }
            actions.push((arm_id, act));
        }
        let mut last = 1.0f32;
        for (id, act) in actions {
            last = last.max(act.range().1);
            scene.actions.push(act);
            let ai = scene.actions.len() - 1;
            if let Some(o) = scene.object_mut(id) {
                o.anim.action = Some(ai);
            }
        }
        if last.ceil() as i32 > scene.frame_end {
            scene.frame_end = last.ceil() as i32;
        }
        crate::anim::evaluate(scene, scene.frame);
    }
    let _ = (Quat::IDENTITY, EulerRot::XYZ, Vec2::ZERO);
    Ok(created)
}

/// Read one FBX Geometry into a mesh. `geo` is the geometric transform (already in Rust axes) and
/// `k` converts file vectors to Rust axes/units. Returns ((mesh, per-vertex weights by bone model),
/// material slots).
#[allow(clippy::too_many_arguments)]
fn build_mesh(g: &FNode, geo: Mat4, _id: Mat4, k: Mat4, model_mats: &[i64], mat_index: &HashMap<i64, usize>, clusters: &[(i64, Vec<i64>, Vec<f64>)]) -> ((Mesh, Vec<Vec<(i64, f32)>>), Vec<usize>) {
    let raw = g.arr_f64("Vertices");
    let pvi = g.arr_i64("PolygonVertexIndex");
    let mut m = Mesh::new();
    m.verts = raw.chunks_exact(3).map(|c| geo.transform_point3(k.transform_point3(Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32)))).collect();
    // polygons
    let mut polys: Vec<Vec<u32>> = vec![];
    let mut cur = vec![];
    for &i in &pvi {
        if i < 0 {
            cur.push((-i - 1) as u32);
            polys.push(std::mem::take(&mut cur));
        } else {
            cur.push(i as u32);
        }
    }
    // UVs (first layer)
    let uv_layer = g.child("LayerElementUV");
    let uv_data: Vec<Vec2> = uv_layer.map(|l| l.arr_f64("UV").chunks_exact(2).map(|c| Vec2::new(c[0] as f32, c[1] as f32)).collect()).unwrap_or_default();
    let uv_index = uv_layer.map(|l| l.arr_i64("UVIndex")).unwrap_or_default();
    let uv_map = uv_layer.and_then(|l| l.str_child("MappingInformationType")).unwrap_or_default();
    let uv_ref = uv_layer.and_then(|l| l.str_child("ReferenceInformationType")).unwrap_or_default();
    // vertex colors (first layer)
    let col_layer = g.child("LayerElementColor");
    let col_data: Vec<[f32; 4]> = col_layer.map(|l| l.arr_f64("Colors").chunks_exact(4).map(|c| [c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32]).collect()).unwrap_or_default();
    let col_index = col_layer.map(|l| l.arr_i64("ColorIndex")).unwrap_or_default();
    let col_map = col_layer.and_then(|l| l.str_child("MappingInformationType")).unwrap_or_default();
    let col_ref = col_layer.and_then(|l| l.str_child("ReferenceInformationType")).unwrap_or_default();
    // materials
    let mat_layer = g.child("LayerElementMaterial");
    let mats = mat_layer.map(|l| l.arr_i64("Materials")).unwrap_or_default();
    let mat_map = mat_layer.and_then(|l| l.str_child("MappingInformationType")).unwrap_or_default();
    let lookup = |data_len: usize, map: &str, rf: &str, index: &[i64], pv: usize, cp: u32, poly: usize| -> Option<usize> {
        let direct = match map {
            "ByPolygonVertex" => pv,
            "ByVertice" | "ByVertex" | "ByControlPoint" => cp as usize,
            "ByPolygon" => poly,
            "AllSame" => 0,
            _ => pv,
        };
        let i = if rf == "IndexToDirect" || rf == "Index" { *index.get(direct)? as usize } else { direct };
        (i < data_len).then_some(i)
    };
    let mut col_acc: Vec<([f32; 4], u32)> = if col_data.is_empty() { vec![] } else { vec![([0.0; 4], 0); m.verts.len()] };
    let mut pv = 0usize;
    for (pi, poly) in polys.iter().enumerate() {
        let mut uvs = vec![];
        for &v in poly {
            let uv = lookup(uv_data.len(), &uv_map, &uv_ref, &uv_index, pv, v, pi).map(|i| uv_data[i]).unwrap_or_default();
            uvs.push(uv);
            if let Some(i) = lookup(col_data.len(), &col_map, &col_ref, &col_index, pv, v, pi) {
                if let Some(acc) = col_acc.get_mut(v as usize) {
                    for c in 0..4 {
                        acc.0[c] += col_data[i][c];
                    }
                    acc.1 += 1;
                }
            }
            pv += 1;
        }
        if poly.len() < 3 || poly.iter().any(|&v| v as usize >= m.verts.len()) {
            continue;
        }
        let mut f = Face::with_uv(poly.clone(), uvs);
        f.smooth = true;
        f.mat = match mat_map.as_str() {
            "AllSame" => mats.first().copied().unwrap_or(0),
            _ => mats.get(pi).copied().unwrap_or(0),
        }
        .max(0) as u16;
        m.faces.push(f);
    }
    if !col_acc.is_empty() {
        m.colors = col_acc.iter().map(|(c, n)| if *n > 0 { c.map(|x| x / *n as f32) } else { [1.0; 4] }).collect();
    }
    // weights per control point (bone model ids, resolved later)
    let mut weights: Vec<Vec<(i64, f32)>> = vec![];
    if !clusters.is_empty() {
        weights = vec![vec![]; m.verts.len()];
        for (bone, idx, w) in clusters {
            for (j, &vi) in idx.iter().enumerate() {
                if let (Some(slot), Some(&wt)) = (weights.get_mut(vi.max(0) as usize), w.get(j)) {
                    if wt > 1e-6 {
                        slot.push((*bone, wt as f32));
                    }
                }
            }
        }
    }
    m.fix_arrays();
    m.auto_smooth = 40.0;
    m.select_all(false);
    let slots: Vec<usize> = if model_mats.is_empty() { vec![0] } else { model_mats.iter().map(|mm| mat_index.get(mm).copied().unwrap_or(0)).collect() };
    ((m, weights), slots)
}
