//! Read-only `.blend` importer (0.5.0). Parses the file's own SDNA (struct layout catalog), so it
//! reads files from Blender 2.80 through 4.x by field *name*, and the 5.x "large block header"
//! layout (`BLENDER17-01v0500`). Gzip- and zstd-compressed files are decompressed first (pure Rust).
//!
//! Imported: meshes (positions, polygons, per-corner UVs, material slots, smooth flags; the
//! pre-3.4 MVert/MPoly/MLoop layout and the newer attribute layout), materials (Principled BSDF
//! inputs read from the node tree, falling back to the viewport color/metal/rough), packed image
//! textures on Base Color, object transforms (location, rotation in any euler order or quaternion,
//! scale) and parenting (with the parent inverse), cameras, lights and empties.
//! Not imported: modifiers, armatures/animation, curves, particles, geometry nodes, linked libraries.
use crate::mesh::{Face, Mesh};
use crate::scene::{Camera, Light, LightKind, Material, ObjectData, Scene, Transform};
use anyhow::{anyhow, bail, Result};
use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};
use std::collections::HashMap;

#[derive(Debug, Clone)]
struct Field {
    ty: usize,
    name: String,
    base: String,
    offset: usize,
    size: usize,
    ptr: bool,
    /// product of array dims (1 when not an array)
    count: usize,
}

#[derive(Debug, Clone)]
struct StructDef {
    ty: usize,
    fields: Vec<Field>,
}

#[derive(Debug, Default)]
struct Dna {
    types: Vec<String>,
    tlen: Vec<usize>,
    structs: Vec<StructDef>,
    by_type: HashMap<usize, usize>,
    by_name: HashMap<String, usize>,
}

#[derive(Debug, Clone)]
struct Block {
    code: [u8; 4],
    old: u64,
    sdna: usize,
    nr: usize,
    start: usize,
    len: usize,
}

pub struct BlendFile {
    data: Vec<u8>,
    ptr_size: usize,
    pub version: u32,
    blocks: Vec<Block>,
    by_old: HashMap<u64, usize>,
    dna: Dna,
}

/// Decompress gzip / zstd (multi-frame, skippable frames skipped) when needed.
pub fn decompress(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut out = Vec::new();
        flate2::read::MultiGzDecoder::new(bytes).read_to_end(&mut out)?;
        return Ok(out);
    }
    if bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        use std::io::Read;
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos + 8 <= bytes.len() {
            let magic = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap());
            if magic & 0xFFFF_FFF0 == 0x184D_2A50 {
                let sz = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
                pos += 8 + sz;
                continue;
            }
            if magic != 0xFD2F_B528 {
                break;
            }
            let mut cur = std::io::Cursor::new(&bytes[pos..]);
            let mut dec = ruzstd::decoding::StreamingDecoder::new(&mut cur).map_err(|e| anyhow!("zstd: {e}"))?;
            dec.read_to_end(&mut out)?;
            drop(dec);
            let used = cur.position() as usize;
            if used == 0 {
                break;
            }
            pos += used;
        }
        if out.is_empty() {
            bail!("zstd: no data");
        }
        return Ok(out);
    }
    Ok(bytes.to_vec())
}

fn rd_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn rd_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn rd_u64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

impl BlendFile {
    pub fn parse(raw: &[u8]) -> Result<BlendFile> {
        let data = decompress(raw)?;
        if data.len() < 12 || &data[0..7] != b"BLENDER" {
            bail!("not a .blend file (no BLENDER header)");
        }
        // legacy: BLENDER + ptr('_'|'-') + endian('v'|'V') + 3-digit version  (12 bytes)
        // 5.x:    BLENDER + "17" + '-' + "01" + 'v' + 4-digit version          (17 bytes)
        let (ptr_size, large, version, mut pos) = if data[7].is_ascii_digit() {
            let hsize: usize = std::str::from_utf8(&data[7..9])?.parse()?;
            if data[9] != b'-' || data.get(12) != Some(&b'v') {
                bail!("unsupported .blend header (big-endian or 32-bit 5.x files are not supported)");
            }
            let fmt: u32 = std::str::from_utf8(&data[10..12])?.parse()?;
            if fmt != 1 {
                bail!("unsupported .blend file format version {fmt}");
            }
            let v: u32 = std::str::from_utf8(&data[13..17])?.parse()?;
            (8, true, v, hsize)
        } else {
            let ps = match data[7] {
                b'_' => 4,
                b'-' => 8,
                _ => bail!("bad pointer size marker"),
            };
            if data[8] != b'v' {
                bail!("big-endian .blend files are not supported");
            }
            let v: u32 = std::str::from_utf8(&data[9..12])?.parse()?;
            (ps, false, v, 12)
        };
        let mut blocks = Vec::new();
        let mut dna_block = None;
        loop {
            let hlen = if large { 32 } else if ptr_size == 8 { 24 } else { 20 };
            if pos + hlen > data.len() {
                break;
            }
            let code: [u8; 4] = data[pos..pos + 4].try_into().unwrap();
            let (len, old, sdna, nr) = if large {
                (rd_u64(&data, pos + 16) as usize, rd_u64(&data, pos + 8), rd_u32(&data, pos + 4) as usize, rd_u64(&data, pos + 24) as usize)
            } else if ptr_size == 8 {
                (rd_u32(&data, pos + 4) as usize, rd_u64(&data, pos + 8), rd_u32(&data, pos + 16) as usize, rd_u32(&data, pos + 20) as usize)
            } else {
                (rd_u32(&data, pos + 4) as usize, rd_u32(&data, pos + 8) as u64, rd_u32(&data, pos + 12) as usize, rd_u32(&data, pos + 16) as usize)
            };
            let start = pos + hlen;
            if &code == b"ENDB" {
                break;
            }
            if start + len > data.len() {
                bail!("truncated .blend block");
            }
            if &code == b"DNA1" {
                dna_block = Some((start, len));
            }
            blocks.push(Block { code, old, sdna, nr, start, len });
            pos = start + len;
        }
        let (ds, dl) = dna_block.ok_or_else(|| anyhow!("no DNA1 block"))?;
        let dna = parse_dna(&data[ds..ds + dl], ptr_size)?;
        let mut by_old = HashMap::new();
        for (i, b) in blocks.iter().enumerate() {
            if b.old != 0 {
                by_old.insert(b.old, i);
            }
        }
        Ok(BlendFile { data, ptr_size, version, blocks, by_old, dna })
    }

    fn block_bytes(&self, i: usize) -> &[u8] {
        let b = &self.blocks[i];
        &self.data[b.start..b.start + b.len]
    }

    fn struct_of(&self, name: &str) -> Option<usize> {
        self.dna.by_name.get(name).copied()
    }

    /// Views onto every element of every block with this code ("OB", "ME", ...).
    fn blocks_with(&self, code: &[u8]) -> Vec<View<'_>> {
        let mut out = vec![];
        for (i, b) in self.blocks.iter().enumerate() {
            if &b.code[..code.len()] == code && (code.len() == 4 || b.code[code.len()] == 0) {
                if let Some(&si) = self.dna.by_type.get(&b.sdna) {
                    let _ = si;
                }
                let si = match self.dna.structs.get(b.sdna) {
                    Some(_) => b.sdna,
                    None => continue,
                };
                out.push(View { f: self, st: si, bytes: self.block_bytes(i), old: b.old });
            }
        }
        out
    }

    /// The struct at a pointer (first element of the block the pointer starts).
    fn deref(&self, ptr: u64) -> Option<View<'_>> {
        if ptr == 0 {
            return None;
        }
        let &bi = self.by_old.get(&ptr)?;
        let b = &self.blocks[bi];
        self.dna.structs.get(b.sdna)?;
        Some(View { f: self, st: b.sdna, bytes: self.block_bytes(bi), old: b.old })
    }

    fn deref_as(&self, ptr: u64, sname: &str) -> Option<View<'_>> {
        if ptr == 0 {
            return None;
        }
        let &bi = self.by_old.get(&ptr)?;
        let si = self.struct_of(sname)?;
        Some(View { f: self, st: si, bytes: self.block_bytes(bi), old: ptr })
    }

    /// Raw bytes of the block a pointer refers to.
    fn raw(&self, ptr: u64) -> Option<&[u8]> {
        let &bi = self.by_old.get(&ptr)?;
        Some(self.block_bytes(bi))
    }

    /// Elements of a pointer array block (e.g. Material **mat).
    fn ptr_array(&self, ptr: u64, n: usize) -> Vec<u64> {
        let Some(raw) = self.raw(ptr) else { return vec![] };
        (0..n).filter_map(|i| {
            let o = i * self.ptr_size;
            (o + self.ptr_size <= raw.len()).then(|| if self.ptr_size == 8 { rd_u64(raw, o) } else { rd_u32(raw, o) as u64 })
        }).collect()
    }

    /// Walk a ListBase starting at `first`, following `next`.
    fn list(&self, first: u64, sname: &str) -> Vec<View<'_>> {
        let mut out = vec![];
        let mut p = first;
        let mut guard = 0;
        while p != 0 && guard < 100_000 {
            let Some(v) = self.deref_as(p, sname) else { break };
            p = v.ptr("next");
            out.push(v);
            guard += 1;
        }
        out
    }
}

fn parse_dna(d: &[u8], ptr_size: usize) -> Result<Dna> {
    if d.len() < 8 || &d[0..4] != b"SDNA" {
        bail!("bad SDNA");
    }
    let mut p = 4;
    let align4 = |p: usize| (p + 3) & !3;
    let expect = |p: usize, tag: &[u8]| -> Result<()> {
        if d.get(p..p + 4) != Some(tag) {
            bail!("bad SDNA section, expected {}", String::from_utf8_lossy(tag));
        }
        Ok(())
    };
    expect(p, b"NAME")?;
    p += 4;
    let nn = rd_u32(d, p) as usize;
    p += 4;
    let mut names = Vec::with_capacity(nn);
    for _ in 0..nn {
        let e = d[p..].iter().position(|&c| c == 0).ok_or_else(|| anyhow!("bad name"))?;
        names.push(String::from_utf8_lossy(&d[p..p + e]).into_owned());
        p += e + 1;
    }
    p = align4(p);
    expect(p, b"TYPE")?;
    p += 4;
    let nt = rd_u32(d, p) as usize;
    p += 4;
    let mut types = Vec::with_capacity(nt);
    for _ in 0..nt {
        let e = d[p..].iter().position(|&c| c == 0).ok_or_else(|| anyhow!("bad type"))?;
        types.push(String::from_utf8_lossy(&d[p..p + e]).into_owned());
        p += e + 1;
    }
    p = align4(p);
    expect(p, b"TLEN")?;
    p += 4;
    let tlen: Vec<usize> = (0..nt).map(|i| rd_u16(d, p + i * 2) as usize).collect();
    p += nt * 2;
    p = align4(p);
    expect(p, b"STRC")?;
    p += 4;
    let ns = rd_u32(d, p) as usize;
    p += 4;
    let mut structs = Vec::with_capacity(ns);
    let mut by_type = HashMap::new();
    let mut by_name = HashMap::new();
    for si in 0..ns {
        let ty = rd_u16(d, p) as usize;
        let nf = rd_u16(d, p + 2) as usize;
        p += 4;
        let mut fields = Vec::with_capacity(nf);
        let mut off = 0;
        for _ in 0..nf {
            let fty = rd_u16(d, p) as usize;
            let fname = names.get(rd_u16(d, p + 2) as usize).cloned().unwrap_or_default();
            p += 4;
            let ptr = fname.starts_with('*') || fname.starts_with("(*");
            let mut count = 1;
            let mut rest = fname.as_str();
            while let Some(a) = rest.find('[') {
                let b = rest[a..].find(']').map(|x| x + a).unwrap_or(rest.len() - 1);
                count *= rest[a + 1..b].parse::<usize>().unwrap_or(1);
                rest = &rest[b + 1..];
            }
            let base: String = fname.split('[').next().unwrap_or("").chars().filter(|c| c.is_alphanumeric() || *c == '_').collect();
            let el = if ptr { ptr_size } else { tlen.get(fty).copied().unwrap_or(0) };
            let size = el * count;
            fields.push(Field { ty: fty, name: fname, base, offset: off, size, ptr, count });
            off += size;
        }
        by_type.insert(ty, si);
        if let Some(n) = types.get(ty) {
            by_name.insert(n.clone(), si);
        }
        structs.push(StructDef { ty, fields });
    }
    Ok(Dna { types, tlen, structs, by_type, by_name })
}

#[derive(Clone, Copy)]
struct View<'a> {
    f: &'a BlendFile,
    st: usize,
    bytes: &'a [u8],
    #[allow(dead_code)]
    old: u64,
}

impl<'a> View<'a> {
    fn sdef(&self) -> &'a StructDef {
        &self.f.dna.structs[self.st]
    }
    fn type_name(&self) -> &'a str {
        &self.f.dna.types[self.sdef().ty]
    }
    fn field(&self, name: &str) -> Option<&'a Field> {
        self.sdef().fields.iter().find(|x| x.base == name)
    }
    fn has(&self, name: &str) -> bool {
        self.field(name).is_some()
    }
    fn size(&self) -> usize {
        self.f.dna.tlen[self.sdef().ty]
    }
    /// Element `i` of an array block of this struct.
    fn elem(&self, i: usize) -> Option<View<'a>> {
        let s = self.size();
        if s == 0 || (i + 1) * s > self.bytes.len() {
            return None;
        }
        Some(View { bytes: &self.bytes[i * s..(i + 1) * s], ..*self })
    }
    fn count(&self) -> usize {
        let s = self.size();
        if s == 0 { 0 } else { self.bytes.len() / s }
    }
    fn ptr(&self, name: &str) -> u64 {
        let Some(fd) = self.field(name) else { return 0 };
        if !fd.ptr || fd.offset + self.f.ptr_size > self.bytes.len() {
            return 0;
        }
        if self.f.ptr_size == 8 { rd_u64(self.bytes, fd.offset) } else { rd_u32(self.bytes, fd.offset) as u64 }
    }
    /// Numeric field (element `k` of an array field), any primitive type.
    fn num_at(&self, name: &str, k: usize) -> Option<f64> {
        let fd = self.field(name)?;
        if fd.ptr {
            return None;
        }
        let tn = self.f.dna.types[fd.ty].as_str();
        let el = self.f.dna.tlen[fd.ty];
        let o = fd.offset + k * el;
        if k >= fd.count || o + el > self.bytes.len() {
            return None;
        }
        let b = self.bytes;
        Some(match tn {
            "float" => f32::from_le_bytes(b[o..o + 4].try_into().ok()?) as f64,
            "double" => f64::from_le_bytes(b[o..o + 8].try_into().ok()?),
            "int" | "int32_t" => i32::from_le_bytes(b[o..o + 4].try_into().ok()?) as f64,
            "uint" | "uint32_t" => u32::from_le_bytes(b[o..o + 4].try_into().ok()?) as f64,
            "short" | "int16_t" => i16::from_le_bytes(b[o..o + 2].try_into().ok()?) as f64,
            "ushort" | "uint16_t" => u16::from_le_bytes(b[o..o + 2].try_into().ok()?) as f64,
            "char" | "int8_t" => b[o] as i8 as f64,
            "uchar" | "uint8_t" => b[o] as f64,
            "int64_t" => i64::from_le_bytes(b[o..o + 8].try_into().ok()?) as f64,
            "uint64_t" => u64::from_le_bytes(b[o..o + 8].try_into().ok()?) as f64,
            _ => return None,
        })
    }
    fn num(&self, name: &str) -> Option<f64> {
        self.num_at(name, 0)
    }
    fn f32(&self, name: &str) -> Option<f32> {
        self.num(name).map(|x| x as f32)
    }
    fn int(&self, name: &str) -> Option<i64> {
        self.num(name).map(|x| x as i64)
    }
    fn vec3(&self, name: &str) -> Option<Vec3> {
        Some(Vec3::new(self.num_at(name, 0)? as f32, self.num_at(name, 1)? as f32, self.num_at(name, 2)? as f32))
    }
    fn floats(&self, name: &str) -> Option<Vec<f32>> {
        let fd = self.field(name)?;
        (0..fd.count).map(|k| self.num_at(name, k).map(|x| x as f32)).collect()
    }
    fn string(&self, name: &str) -> Option<String> {
        let fd = self.field(name)?;
        if fd.ptr {
            let p = self.ptr(name);
            return self.f.raw(p).map(cstr);
        }
        self.bytes.get(fd.offset..fd.offset + fd.size).map(cstr)
    }
    /// Embedded struct field.
    fn sub(&self, name: &str) -> Option<View<'a>> {
        let fd = self.field(name)?;
        if fd.ptr {
            return None;
        }
        let si = *self.f.dna.by_type.get(&fd.ty)?;
        Some(View { f: self.f, st: si, bytes: self.bytes.get(fd.offset..fd.offset + fd.size)?, old: 0 })
    }
    fn id_name(&self) -> String {
        self.sub("id").and_then(|id| id.string("name")).map(|n| n.get(2..).unwrap_or("").to_string()).unwrap_or_default()
    }
}

// ---------------------------------------------------------------- CustomData

struct Layer<'a> {
    ty: i64,
    name: String,
    data: &'a [u8],
}

fn layers<'a>(cd: Option<View<'a>>) -> Vec<Layer<'a>> {
    let Some(cd) = cd else { return vec![] };
    let n = cd.int("totlayer").unwrap_or(0).max(0) as usize;
    let p = cd.ptr("layers");
    let Some(arr) = cd.f.deref_as(p, "CustomDataLayer") else { return vec![] };
    (0..n.min(arr.count()))
        .filter_map(|i| {
            let l = arr.elem(i)?;
            let data = cd.f.raw(l.ptr("data")).unwrap_or(&[]);
            Some(Layer { ty: l.int("type").unwrap_or(-1), name: l.string("name").unwrap_or_default(), data })
        })
        .collect()
}

fn first_of<'a>(v: &View<'a>, names: &[&str]) -> Option<View<'a>> {
    names.iter().find_map(|n| v.sub(n))
}
fn first_num(v: &View, names: &[&str]) -> Option<i64> {
    names.iter().find_map(|n| v.int(n))
}

const CD_MLOOPUV: i64 = 16;
const CD_PROP_FLOAT2: i64 = 49;
const CD_PROP_FLOAT3: i64 = 48;
const CD_PROP_INT32: i64 = 11;
const CD_PROP_BOOL: i64 = 50;

fn read_mesh(me: &View) -> Result<(Mesh, usize)> {
    let f = me.f;
    let nv = first_num(me, &["verts_num", "totvert"]).unwrap_or(0).max(0) as usize;
    let np = first_num(me, &["faces_num", "totpoly"]).unwrap_or(0).max(0) as usize;
    let nl = first_num(me, &["corners_num", "totloop"]).unwrap_or(0).max(0) as usize;
    let vdata = layers(first_of(me, &["vert_data", "vdata"]));
    let pdata = layers(first_of(me, &["face_data", "pdata"]));
    let ldata = layers(first_of(me, &["corner_data", "ldata"]));
    // positions
    let mut verts = Vec::with_capacity(nv);
    if let Some(l) = vdata.iter().find(|l| l.name == "position" && l.ty == CD_PROP_FLOAT3) {
        for i in 0..nv {
            let o = i * 12;
            if o + 12 > l.data.len() {
                break;
            }
            verts.push(Vec3::new(f32::from_le_bytes(l.data[o..o + 4].try_into()?), f32::from_le_bytes(l.data[o + 4..o + 8].try_into()?), f32::from_le_bytes(l.data[o + 8..o + 12].try_into()?)));
        }
    } else if let Some(mv) = f.deref_as(me.ptr("mvert"), "MVert") {
        for i in 0..nv.min(mv.count()) {
            verts.push(mv.elem(i).and_then(|e| e.vec3("co")).unwrap_or(Vec3::ZERO));
        }
    }
    if verts.len() != nv {
        bail!("mesh '{}': could not read vertex positions", me.id_name());
    }
    // polygons: (loopstart, total, material, smooth)
    let mut polys: Vec<(usize, usize, u16, bool)> = Vec::with_capacity(np);
    let offsets_ptr = me.ptr("face_offset_indices");
    let offsets_ptr = if offsets_ptr == 0 { me.ptr("poly_offset_indices") } else { offsets_ptr };
    let mat_idx: Option<&Layer> = pdata.iter().find(|l| l.name == "material_index" && l.ty == CD_PROP_INT32);
    let sharp: Option<&Layer> = pdata.iter().find(|l| l.name == "sharp_face" && l.ty == CD_PROP_BOOL);
    if offsets_ptr != 0 {
        let raw = f.raw(offsets_ptr).ok_or_else(|| anyhow!("missing face offsets"))?;
        for i in 0..np {
            if (i + 2) * 4 > raw.len() {
                break;
            }
            let a = rd_u32(raw, i * 4) as usize;
            let b = rd_u32(raw, (i + 1) * 4) as usize;
            let mi = mat_idx.and_then(|l| l.data.get(i * 4..i * 4 + 4)).map(|x| i32::from_le_bytes(x.try_into().unwrap()).max(0) as u16).unwrap_or(0);
            let sm = sharp.map(|l| l.data.get(i).copied().unwrap_or(0) == 0).unwrap_or(true);
            polys.push((a, b.saturating_sub(a), mi, sm));
        }
    } else if let Some(mp) = f.deref_as(me.ptr("mpoly"), "MPoly") {
        for i in 0..np.min(mp.count()) {
            let e = mp.elem(i).unwrap();
            let flag = e.int("flag").unwrap_or(0);
            let mi = mat_idx.and_then(|l| l.data.get(i * 4..i * 4 + 4)).map(|x| i32::from_le_bytes(x.try_into().unwrap()).max(0) as u16).unwrap_or(e.int("mat_nr").unwrap_or(0).max(0) as u16);
            let sm = match sharp {
                Some(l) => l.data.get(i).copied().unwrap_or(0) == 0,
                None => flag & 1 != 0,
            };
            polys.push((e.int("loopstart").unwrap_or(0).max(0) as usize, e.int("totloop").unwrap_or(0).max(0) as usize, mi, sm));
        }
    }
    // corner vertices
    let mut corner_vert: Vec<u32> = Vec::with_capacity(nl);
    if let Some(l) = ldata.iter().find(|l| l.name == ".corner_vert" && l.ty == CD_PROP_INT32) {
        for i in 0..nl {
            corner_vert.push(l.data.get(i * 4..i * 4 + 4).map(|x| u32::from_le_bytes(x.try_into().unwrap())).unwrap_or(0));
        }
    } else if let Some(ml) = f.deref_as(me.ptr("mloop"), "MLoop") {
        for i in 0..nl.min(ml.count()) {
            corner_vert.push(ml.elem(i).and_then(|e| e.int("v")).unwrap_or(0) as u32);
        }
    }
    // UVs: first float2 layer that isn't internal, or legacy MLoopUV
    let mut uvs: Option<Vec<Vec2>> = None;
    if let Some(l) = ldata.iter().find(|l| l.ty == CD_PROP_FLOAT2 && !l.name.starts_with('.')) {
        uvs = Some((0..nl).map(|i| l.data.get(i * 8..i * 8 + 8).map(|x| Vec2::new(f32::from_le_bytes(x[0..4].try_into().unwrap()), f32::from_le_bytes(x[4..8].try_into().unwrap()))).unwrap_or_default()).collect());
    } else if let Some(l) = ldata.iter().find(|l| l.ty == CD_MLOOPUV) {
        // MLoopUV { float uv[2]; int flag; } = 12 bytes
        uvs = Some((0..nl).map(|i| l.data.get(i * 12..i * 12 + 8).map(|x| Vec2::new(f32::from_le_bytes(x[0..4].try_into().unwrap()), f32::from_le_bytes(x[4..8].try_into().unwrap()))).unwrap_or_default()).collect());
    }
    let mut m = Mesh::new();
    m.verts = verts;
    for (start, total, mi, smooth) in polys {
        if total < 3 || start + total > corner_vert.len() {
            continue;
        }
        let v: Vec<u32> = corner_vert[start..start + total].to_vec();
        if v.iter().any(|&x| x as usize >= nv) {
            continue;
        }
        let uv: Vec<Vec2> = match &uvs {
            Some(u) => (start..start + total).map(|k| u.get(k).copied().unwrap_or_default()).collect(),
            None => vec![Vec2::ZERO; total],
        };
        let mut fc = Face::with_uv(v, uv);
        fc.mat = mi;
        fc.smooth = smooth;
        m.faces.push(fc);
    }
    m.auto_smooth = 180.0;
    m.fix_arrays();
    let totcol = me.int("totcol").unwrap_or(0).max(0) as usize;
    Ok((m, totcol))
}

// ---------------------------------------------------------------- materials

fn socket_value(f: &BlendFile, sock: &View) -> Option<Vec<f32>> {
    let p = sock.ptr("default_value");
    let raw = f.raw(p)?;
    let ty = sock.int("type").unwrap_or(-1);
    // SOCK_FLOAT 0, SOCK_VECTOR 1, SOCK_RGBA 2
    // bNodeSocketValueFloat/Vector start with `int subtype`; RGBA doesn't
    let (n, off) = match ty {
        0 => (1, 4),
        1 => (3, 4),
        2 => (4, 0),
        _ => return None,
    };
    (0..n).map(|i| raw.get(off + i * 4..off + i * 4 + 4).map(|x| f32::from_le_bytes(x.try_into().unwrap()))).collect()
}

fn read_material(f: &BlendFile, ma: &View, scene: &mut Scene) -> Material {
    let mut m = Material { name: ma.id_name(), ..Default::default() };
    if let (Some(r), Some(g), Some(b)) = (ma.f32("r"), ma.f32("g"), ma.f32("b")) {
        m.base_color = [r, g, b, ma.f32("a").unwrap_or(1.0)];
    }
    if let Some(x) = ma.f32("metallic") {
        m.metallic = x;
    }
    if let Some(x) = ma.f32("roughness") {
        m.roughness = x;
    }
    // node tree: Principled BSDF inputs (and a packed image on Base Color)
    if let Some(nt) = f.deref_as(ma.ptr("nodetree"), "bNodeTree") {
        let nodes_lb = nt.sub("nodes");
        let links_lb = nt.sub("links");
        let nodes = nodes_lb.map(|lb| f.list(lb.ptr("first"), "bNode")).unwrap_or_default();
        let links = links_lb.map(|lb| f.list(lb.ptr("first"), "bNodeLink")).unwrap_or_default();
        for n in &nodes {
            let idname = n.string("idname").unwrap_or_default();
            if idname != "ShaderNodeBsdfPrincipled" {
                continue;
            }
            let inputs = n.sub("inputs").map(|lb| f.list(lb.ptr("first"), "bNodeSocket")).unwrap_or_default();
            for s in &inputs {
                let name = s.string("name").unwrap_or_default();
                let v = socket_value(f, s);
                match (name.as_str(), v) {
                    ("Base Color", Some(v)) if v.len() == 4 => m.base_color = [v[0], v[1], v[2], m.base_color[3]],
                    ("Metallic", Some(v)) => m.metallic = v[0],
                    ("Roughness", Some(v)) => m.roughness = v[0],
                    ("Alpha", Some(v)) => m.base_color[3] = v[0],
                    ("Emission" | "Emission Color", Some(v)) if v.len() >= 3 => m.emission = [v[0], v[1], v[2]],
                    ("Emission Strength", Some(v)) => m.emission_strength = v[0],
                    ("IOR", Some(v)) => m.ext.ior = v[0],
                    ("Transmission" | "Transmission Weight", Some(v)) => m.ext.transmission = v[0],
                    ("Coat" | "Coat Weight" | "Clearcoat", Some(v)) => m.ext.coat = v[0],
                    ("Coat Roughness" | "Clearcoat Roughness", Some(v)) => m.ext.coat_roughness = v[0],
                    ("Sheen" | "Sheen Weight", Some(v)) => m.ext.sheen = v[0],
                    ("Subsurface" | "Subsurface Weight", Some(v)) => m.ext.subsurface = v[0],
                    ("Anisotropic", Some(v)) => m.ext.anisotropy = v[0],
                    _ => {}
                }
                // Base Color linked from an Image Texture node with a packed image
                if name == "Base Color" {
                    let sock_addr = s.old;
                    for l in &links {
                        if l.ptr("tosock") == sock_addr {
                            if let Some(from) = f.deref_as(l.ptr("fromnode"), "bNode") {
                                if from.string("idname").as_deref() == Some("ShaderNodeTexImage") {
                                    if let Some(img) = f.deref_as(from.ptr("id"), "Image") {
                                        if let Some(ix) = read_packed_image(f, &img, scene) {
                                            m.base_color_tex = Some(ix);
                                            m.base_color = [1.0, 1.0, 1.0, m.base_color[3]];
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            break;
        }
    }
    m
}

fn read_packed_image(f: &BlendFile, img: &View, scene: &mut Scene) -> Option<usize> {
    let name = img.id_name();
    if let Some(i) = scene.images.iter().position(|x| x.name == name) {
        return Some(i);
    }
    // Image.packedfile (older) or packedfiles ListBase of ImagePackedFile
    let mut pf_ptr = img.ptr("packedfile");
    if pf_ptr == 0 {
        if let Some(lb) = img.sub("packedfiles") {
            if let Some(ipf) = f.deref_as(lb.ptr("first"), "ImagePackedFile") {
                pf_ptr = ipf.ptr("packedfile");
            }
        }
    }
    let pf = f.deref_as(pf_ptr, "PackedFile")?;
    let size = pf.int("size")? as usize;
    let data = f.raw(pf.ptr("data"))?;
    let bytes = data.get(..size.min(data.len()))?;
    let tex = crate::scene::ImageTex::from_bytes(&name, bytes).ok()?;
    scene.images.push(tex);
    Some(scene.images.len() - 1)
}

// ---------------------------------------------------------------- objects

fn object_basis(ob: &View) -> Mat4 {
    let loc = ob.vec3("loc").unwrap_or(Vec3::ZERO);
    let size = ob.vec3("scale").or_else(|| ob.vec3("size")).unwrap_or(Vec3::ONE);
    let rotmode = ob.int("rotmode").unwrap_or(1);
    let q = match rotmode {
        0 => {
            let q = ob.floats("quat").unwrap_or(vec![1.0, 0.0, 0.0, 0.0]);
            Quat::from_xyzw(q[1], q[2], q[3], q[0]).normalize()
        }
        -1 => {
            let ax = ob.vec3("rotAxis").unwrap_or(Vec3::Y);
            Quat::from_axis_angle(ax.normalize_or(Vec3::Y), ob.f32("rotAngle").unwrap_or(0.0))
        }
        _ => {
            let r = ob.vec3("rot").unwrap_or(Vec3::ZERO);
            // Blender euler orders: 1 XYZ, 2 XZY, 3 YXZ, 4 YZX, 5 ZXY, 6 ZYX (applied in that order)
            let (qx, qy, qz) = (Quat::from_rotation_x(r.x), Quat::from_rotation_y(r.y), Quat::from_rotation_z(r.z));
            match rotmode {
                2 => qy * qz * qx,
                3 => qz * qx * qy,
                4 => qx * qz * qy,
                5 => qy * qx * qz,
                6 => qx * qy * qz,
                _ => qz * qy * qx,
            }
        }
    };
    Mat4::from_scale_rotation_translation(size, q, loc)
}

pub struct BlendInfo {
    pub version: u32,
    pub objects: usize,
    pub meshes: usize,
    pub skipped: Vec<String>,
}

/// Import every object of a .blend into `scene`. Returns the new object ids.
pub fn import(scene: &mut Scene, raw: &[u8]) -> Result<(Vec<u64>, BlendInfo)> {
    let f = BlendFile::parse(raw)?;
    let mut info = BlendInfo { version: f.version, objects: 0, meshes: 0, skipped: vec![] };
    let obs = f.blocks_with(b"OB");
    let obs: Vec<View> = obs.into_iter().filter(|v| v.type_name() == "Object").collect();
    // world matrices, computed recursively through parents (parent * parentinv * basis)
    let addr: Vec<u64> = obs.iter().map(|v| v.old).collect();
    let mut world: HashMap<u64, Mat4> = HashMap::new();
    fn world_of(f: &BlendFile, addr: u64, cache: &mut HashMap<u64, Mat4>, depth: usize) -> Mat4 {
        if let Some(m) = cache.get(&addr) {
            return *m;
        }
        let Some(ob) = f.deref_as(addr, "Object") else { return Mat4::IDENTITY };
        let basis = object_basis(&ob);
        let par = ob.ptr("parent");
        let m = if par != 0 && depth < 64 {
            let pinv = ob.floats("parentinv").filter(|v| v.len() == 16).map(|v| Mat4::from_cols_slice(&v)).unwrap_or(Mat4::IDENTITY);
            world_of(f, par, cache, depth + 1) * pinv * basis
        } else {
            basis
        };
        cache.insert(addr, m);
        m
    }
    for &a in &addr {
        world_of(&f, a, &mut world, 0);
    }
    let mut mat_cache: HashMap<u64, usize> = HashMap::new();
    let mut id_of: HashMap<u64, u64> = HashMap::new();
    let mut ids = vec![];
    for ob in &obs {
        let name = ob.id_name();
        let ty = ob.int("type").unwrap_or(0);
        let data_ptr = ob.ptr("data");
        let mut slots: Vec<u64> = vec![];
        let data = match ty {
            1 => {
                let Some(me) = f.deref_as(data_ptr, "Mesh") else {
                    info.skipped.push(format!("{name}: mesh data missing"));
                    continue;
                };
                match read_mesh(&me) {
                    Ok((m, totcol)) => {
                        info.meshes += 1;
                        slots = f.ptr_array(me.ptr("mat"), totcol);
                        // object-level material overrides
                        let ototcol = ob.int("totcol").unwrap_or(0).max(0) as usize;
                        let omats = f.ptr_array(ob.ptr("mat"), ototcol);
                        let matbits = f.raw(ob.ptr("matbits")).map(|b| b.to_vec()).unwrap_or_default();
                        for (k, om) in omats.iter().enumerate() {
                            if matbits.get(k).copied().unwrap_or(0) != 0 && *om != 0 && k < slots.len() {
                                slots[k] = *om;
                            }
                        }
                        ObjectData::Mesh(m)
                    }
                    Err(e) => {
                        info.skipped.push(format!("{name}: {e}"));
                        continue;
                    }
                }
            }
            10 => {
                let mut l = Light::default();
                if let Some(la) = f.deref_as(data_ptr, "Light").or_else(|| f.deref_as(data_ptr, "Lamp")) {
                    l.kind = match la.int("type").unwrap_or(0) {
                        1 => LightKind::Sun,
                        2 => LightKind::Spot,
                        _ => LightKind::Point,
                    };
                    l.color = [la.f32("r").unwrap_or(1.0), la.f32("g").unwrap_or(1.0), la.f32("b").unwrap_or(1.0)];
                    l.energy = la.f32("energy").unwrap_or(l.energy);
                    if let Some(sz) = la.f32("spotsize") {
                        l.spot_angle = sz * 0.5;
                    }
                    if let Some(r) = la.f32("radius").or_else(|| la.f32("area_size")) {
                        l.radius = r;
                    }
                }
                ObjectData::Light(l)
            }
            11 => {
                let mut c = Camera::default();
                if let Some(ca) = f.deref_as(data_ptr, "Camera") {
                    let lens = ca.f32("lens").unwrap_or(50.0).max(1.0);
                    let sensor = ca.f32("sensor_x").unwrap_or(36.0);
                    c.fov_deg = (2.0 * (sensor * 0.5 / lens).atan()).to_degrees();
                    c.near = ca.f32("clip_start").unwrap_or(c.near);
                    c.far = ca.f32("clip_end").unwrap_or(c.far);
                }
                ObjectData::Camera(c)
            }
            0 => ObjectData::Empty,
            other => {
                info.skipped.push(format!("{name}: object type {other} imported as an empty"));
                ObjectData::Empty
            }
        };
        let id = scene.add_object(&name, data);
        id_of.insert(ob.old, id);
        let mut mats = vec![];
        for mp in slots {
            if mp == 0 {
                mats.push(0);
                continue;
            }
            let ix = match mat_cache.get(&mp) {
                Some(&i) => i,
                None => {
                    let Some(ma) = f.deref_as(mp, "Material") else {
                        mats.push(0);
                        continue;
                    };
                    let m = read_material(&f, &ma, scene);
                    let i = scene.add_material(m);
                    mat_cache.insert(mp, i);
                    i
                }
            };
            mats.push(ix);
        }
        if mats.is_empty() && matches!(scene.object(id).map(|o| &o.data), Some(ObjectData::Mesh(_))) {
            mats.push(0);
        }
        scene.object_mut(id).unwrap().materials = mats;
        ids.push(id);
        info.objects += 1;
    }
    // transforms + parenting (local = parent_world^-1 * world)
    for ob in &obs {
        let Some(&id) = id_of.get(&ob.old) else { continue };
        let w = world.get(&ob.old).copied().unwrap_or(Mat4::IDENTITY);
        let par = ob.ptr("parent");
        let (parent, local) = match id_of.get(&par) {
            Some(&pid) => (Some(pid), world.get(&par).copied().unwrap_or(Mat4::IDENTITY).inverse() * w),
            None => (None, w),
        };
        let o = scene.object_mut(id).unwrap();
        o.parent = parent;
        o.xf = Transform::from_matrix(local);
        let _ = EulerRot::XYZ;
    }
    Ok((ids, info))
}

/// Quick facts about a .blend without importing (version, object and mesh names).
pub fn inspect(raw: &[u8]) -> Result<serde_json::Value> {
    let f = BlendFile::parse(raw)?;
    let obs: Vec<serde_json::Value> = f
        .blocks_with(b"OB")
        .into_iter()
        .filter(|v| v.type_name() == "Object")
        .map(|o| serde_json::json!({"name": o.id_name(), "type": o.int("type")}))
        .collect();
    Ok(serde_json::json!({"version": f.version, "pointer_size": f.ptr_size, "blocks": f.blocks.len(), "structs": f.dna.structs.len(), "objects": obs}))
}

// ---------------------------------------------------------------- tiny writer for tests

/// Write a minimal legacy-layout .blend (Blender 2.9x-style MVert/MPoly/MLoop meshes) with the
/// given meshes and object transforms. Used by the tests to cover the old layout and as a
/// fixture generator when no Blender is available; real Blender files are tested separately.
pub fn write_minimal_legacy(objects: &[(&str, &Mesh, Vec3)]) -> Vec<u8> {
    // SDNA with just the structs this reader needs.
    struct S {
        name: &'static str,
        fields: Vec<(&'static str, &'static str)>,
    }
    let types: Vec<(&str, u16)> = vec![("char", 1), ("short", 2), ("int", 4), ("float", 4), ("ID", 0), ("Object", 0), ("Mesh", 0), ("MVert", 0), ("MPoly", 0), ("MLoop", 0), ("ListBase", 0), ("CustomData", 0), ("CustomDataLayer", 0), ("void", 0)];
    let structs = vec![
        S { name: "ListBase", fields: vec![("void", "*first"), ("void", "*last")] },
        S { name: "ID", fields: vec![("void", "*next"), ("void", "*prev"), ("char", "name[66]"), ("short", "flag")] },
        S { name: "CustomDataLayer", fields: vec![("int", "type"), ("int", "offset"), ("char", "name[68]"), ("void", "*data")] },
        S { name: "CustomData", fields: vec![("CustomDataLayer", "*layers"), ("int", "totlayer")] },
        S { name: "MVert", fields: vec![("float", "co[3]"), ("short", "no[3]"), ("char", "flag"), ("char", "bweight")] },
        S { name: "MPoly", fields: vec![("int", "loopstart"), ("int", "totloop"), ("short", "mat_nr"), ("char", "flag"), ("char", "pad")] },
        S { name: "MLoop", fields: vec![("int", "v"), ("int", "e")] },
        S { name: "Mesh", fields: vec![("ID", "id"), ("MVert", "*mvert"), ("MPoly", "*mpoly"), ("MLoop", "*mloop"), ("CustomData", "ldata"), ("int", "totvert"), ("int", "totpoly"), ("int", "totloop"), ("short", "totcol"), ("short", "pad")] },
        S { name: "Object", fields: vec![("ID", "id"), ("short", "type"), ("short", "rotmode"), ("void", "*data"), ("void", "*parent"), ("float", "loc[3]"), ("float", "rot[3]"), ("float", "scale[3]"), ("float", "parentinv[4][4]")] },
    ];
    let tidx = |n: &str| types.iter().position(|t| t.0 == n).unwrap() as u16;
    // sizes
    let ptr = 8usize;
    let mut tlen: Vec<u16> = types.iter().map(|t| t.1).collect();
    let field_size = |ty: &str, name: &str, tlen: &Vec<u16>| -> usize {
        let mut count = 1;
        let mut rest = name;
        while let Some(a) = rest.find('[') {
            let b = rest[a..].find(']').unwrap() + a;
            count *= rest[a + 1..b].parse::<usize>().unwrap();
            rest = &rest[b + 1..];
        }
        if name.starts_with('*') { ptr * count } else { tlen[types.iter().position(|t| t.0 == ty).unwrap()] as usize * count }
    };
    for s in &structs {
        let sz: usize = s.fields.iter().map(|(t, n)| field_size(t, n, &tlen)).sum();
        tlen[tidx(s.name) as usize] = sz as u16;
    }
    let mut names: Vec<String> = vec![];
    let mut name_idx = |n: &str, names: &mut Vec<String>| -> u16 {
        if let Some(i) = names.iter().position(|x| x == n) {
            return i as u16;
        }
        names.push(n.to_string());
        (names.len() - 1) as u16
    };
    let mut strc: Vec<u8> = vec![];
    let mut struct_index: HashMap<&str, u32> = HashMap::new();
    for (si, s) in structs.iter().enumerate() {
        struct_index.insert(s.name, si as u32);
        strc.extend(tidx(s.name).to_le_bytes());
        strc.extend((s.fields.len() as u16).to_le_bytes());
        for (t, n) in &s.fields {
            strc.extend(tidx(t).to_le_bytes());
            strc.extend(name_idx(n, &mut names).to_le_bytes());
        }
    }
    let pad4 = |v: &mut Vec<u8>| {
        while v.len() % 4 != 0 {
            v.push(0);
        }
    };
    let mut dna = b"SDNANAME".to_vec();
    dna.extend((names.len() as u32).to_le_bytes());
    for n in &names {
        dna.extend(n.as_bytes());
        dna.push(0);
    }
    pad4(&mut dna);
    dna.extend(b"TYPE");
    dna.extend((types.len() as u32).to_le_bytes());
    for t in &types {
        dna.extend(t.0.as_bytes());
        dna.push(0);
    }
    pad4(&mut dna);
    dna.extend(b"TLEN");
    for l in &tlen {
        dna.extend(l.to_le_bytes());
    }
    pad4(&mut dna);
    dna.extend(b"STRC");
    dna.extend((structs.len() as u32).to_le_bytes());
    dna.extend(&strc);
    let mut out = b"BLENDER-v293".to_vec();
    let mut addr = 0x1000u64;
    let mut block = |out: &mut Vec<u8>, code: &[u8; 4], sdna: u32, nr: u32, data: &[u8], addr: u64| {
        out.extend(code);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(addr.to_le_bytes());
        out.extend(sdna.to_le_bytes());
        out.extend(nr.to_le_bytes());
        out.extend(data);
    };
    let mut name66 = |prefix: &str, n: &str| {
        let mut b = vec![0u8; 66];
        let s = format!("{prefix}{n}");
        b[..s.len().min(65)].copy_from_slice(&s.as_bytes()[..s.len().min(65)]);
        b
    };
    for (name, mesh, loc) in objects {
        let me_addr = {
            addr += 0x1000;
            addr
        };
        let (mv_a, mp_a, ml_a) = (me_addr + 0x100, me_addr + 0x200, me_addr + 0x300);
        // MVert
        let mut mv = vec![];
        for v in &mesh.verts {
            for c in v.to_array() {
                mv.extend(c.to_le_bytes());
            }
            mv.extend([0u8; 8]);
        }
        let mut mp = vec![];
        let mut ml = vec![];
        let mut ls = 0i32;
        for f in &mesh.faces {
            mp.extend(ls.to_le_bytes());
            mp.extend((f.v.len() as i32).to_le_bytes());
            mp.extend((f.mat as i16).to_le_bytes());
            mp.push(f.smooth as u8);
            mp.push(0);
            for &v in &f.v {
                ml.extend((v as i32).to_le_bytes());
                ml.extend(0i32.to_le_bytes());
            }
            ls += f.v.len() as i32;
        }
        let mut me = vec![];
        me.extend([0u8; 16]);
        me.extend(name66("ME", name));
        me.extend([0u8; 2]);
        me.extend(mv_a.to_le_bytes());
        me.extend(mp_a.to_le_bytes());
        me.extend(ml_a.to_le_bytes());
        me.extend(0u64.to_le_bytes());
        me.extend(0i32.to_le_bytes());
        me.extend((mesh.verts.len() as i32).to_le_bytes());
        me.extend((mesh.faces.len() as i32).to_le_bytes());
        me.extend(ls.to_le_bytes());
        me.extend(0i16.to_le_bytes());
        me.extend(0i16.to_le_bytes());
        block(&mut out, b"ME\0\0", struct_index["Mesh"], 1, &me, me_addr);
        block(&mut out, b"DATA", struct_index["MVert"], mesh.verts.len() as u32, &mv, mv_a);
        block(&mut out, b"DATA", struct_index["MPoly"], mesh.faces.len() as u32, &mp, mp_a);
        block(&mut out, b"DATA", struct_index["MLoop"], ls as u32, &ml, ml_a);
        let mut ob = vec![];
        ob.extend([0u8; 16]);
        ob.extend(name66("OB", name));
        ob.extend([0u8; 2]);
        ob.extend(1i16.to_le_bytes());
        ob.extend(1i16.to_le_bytes());
        ob.extend(me_addr.to_le_bytes());
        ob.extend(0u64.to_le_bytes());
        for c in loc.to_array() {
            ob.extend(c.to_le_bytes());
        }
        for _ in 0..3 {
            ob.extend(0f32.to_le_bytes());
        }
        for _ in 0..3 {
            ob.extend(1f32.to_le_bytes());
        }
        for c in Mat4::IDENTITY.to_cols_array() {
            ob.extend(c.to_le_bytes());
        }
        addr += 0x1000;
        block(&mut out, b"OB\0\0", struct_index["Object"], 1, &ob, addr);
    }
    block(&mut out, b"DNA1", 0, 1, &dna, 0);
    out.extend(b"ENDB");
    out.extend([0u8; 20]);
    out
}
