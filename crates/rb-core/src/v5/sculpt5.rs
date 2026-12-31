//! 0.5.0 sculpting: more brushes (Clay, Clay Strips, Layer, Pinch, Snake Hook, Scrape, Mask,
//! Elastic Deform via regularized Kelvinlets), X/Y/Z symmetry, masks, auto-masking (topology,
//! face set, boundary), face sets, mesh filters (smooth, inflate, randomize, sphere) and
//! multires-lite (Catmull-Clark levels with stored sculpted displacement). Brush work is
//! parallel over vertices with rayon.
use crate::mesh::Mesh;
use crate::modifiers::vertex_normals;
use crate::sculpt::{Brush, Stroke};
use glam::Vec3;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Brush5 {
    Draw,
    Smooth,
    Grab,
    Inflate,
    Crease,
    Flatten,
    Clay,
    ClayStrips,
    Layer,
    Pinch,
    SnakeHook,
    Scrape,
    Mask,
    ElasticDeform,
}

impl Brush5 {
    pub fn parse(s: &str) -> Option<Brush5> {
        Some(match s.to_ascii_lowercase().replace(['_', ' ', '-'], "").as_str() {
            "draw" => Brush5::Draw,
            "smooth" => Brush5::Smooth,
            "grab" => Brush5::Grab,
            "inflate" | "blob" => Brush5::Inflate,
            "crease" => Brush5::Crease,
            "flatten" => Brush5::Flatten,
            "clay" => Brush5::Clay,
            "claystrips" | "strips" => Brush5::ClayStrips,
            "layer" => Brush5::Layer,
            "pinch" | "magnify" => Brush5::Pinch,
            "snakehook" | "snake" => Brush5::SnakeHook,
            "scrape" | "fill" => Brush5::Scrape,
            "mask" => Brush5::Mask,
            "elasticdeform" | "elastic" => Brush5::ElasticDeform,
            _ => return None,
        })
    }
    pub const NAMES: [&'static str; 14] = ["draw", "smooth", "grab", "inflate", "crease", "flatten", "clay", "clay_strips", "layer", "pinch", "snake_hook", "scrape", "mask", "elastic_deform"];
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Automask {
    /// Only vertices connected (through edges inside the brush) to the vertex under the brush.
    pub topology: bool,
    /// Only faces in the face set under the brush.
    pub face_set: bool,
    /// Leave open boundary vertices alone.
    pub boundary: bool,
}

#[derive(Clone, Debug)]
pub struct SculptOpts {
    pub brush: Brush5,
    pub radius: f32,
    pub strength: f32,
    pub invert: bool,
    /// Mirror the stroke across the object's X, Y and/or Z axes.
    pub symmetry: [bool; 3],
    pub automask: Automask,
    /// Respect the vertex mask (masked vertices don't move).
    pub use_mask: bool,
    /// Layer brush height (fraction of radius).
    pub layer_height: f32,
    pub view_dir: Vec3,
}

impl Default for SculptOpts {
    fn default() -> Self {
        SculptOpts { brush: Brush5::Draw, radius: 0.5, strength: 0.5, invert: false, symmetry: [false; 3], automask: Automask::default(), use_mask: true, layer_height: 0.3, view_dir: Vec3::NEG_Z }
    }
}

fn mirror(v: Vec3, m: [bool; 3]) -> Vec3 {
    Vec3::new(if m[0] { -v.x } else { v.x }, if m[1] { -v.y } else { v.y }, if m[2] { -v.z } else { v.z })
}

/// Combinations of mirrored axes for a symmetry setting (identity first).
pub fn symmetry_passes(sym: [bool; 3]) -> Vec<[bool; 3]> {
    let mut out = vec![[false; 3]];
    for a in 0..3 {
        if sym[a] {
            let cur = out.clone();
            for c in cur {
                let mut d = c;
                d[a] = true;
                out.push(d);
            }
        }
    }
    out
}

pub fn ensure_layers(m: &mut Mesh) {
    if m.mask.len() != m.verts.len() {
        m.mask = vec![0.0; m.verts.len()];
    }
    if m.face_sets.len() != m.faces.len() {
        m.face_sets = vec![1; m.faces.len()];
    }
}

fn adjacency(m: &Mesh) -> Vec<Vec<u32>> {
    let mut adj = vec![Vec::new(); m.verts.len()];
    for f in &m.faces {
        let k = f.v.len();
        for i in 0..k {
            let (a, b) = (f.v[i], f.v[(i + 1) % k]);
            if !adj[a as usize].contains(&b) {
                adj[a as usize].push(b);
                adj[b as usize].push(a);
            }
        }
    }
    adj
}

fn boundary_verts(m: &Mesh) -> Vec<bool> {
    let mut out = vec![false; m.verts.len()];
    for (e, fs) in m.edge_faces() {
        if fs.len() == 1 {
            out[e.0 as usize] = true;
            out[e.1 as usize] = true;
        }
    }
    out
}

/// Stroke-wide state (Layer keeps the positions at stroke start; Snake Hook follows the path).
pub struct StrokeState {
    pub start_pos: Vec<Vec3>,
    pub layer: Vec<f32>,
}

impl StrokeState {
    pub fn new(m: &Mesh) -> Self {
        StrokeState { start_pos: m.verts.clone(), layer: vec![0.0; m.verts.len()] }
    }
}

fn smooth_falloff(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let x = 1.0 - t * t;
    x * x * (3.0 - 2.0 * x).max(0.0).min(1.0) // smooth bump
}

/// Kelvinlet displacement for a unit grab at the origin, normalized to 1 at r = 0.
fn kelvinlet(r: Vec3, force: Vec3, eps: f32) -> Vec3 {
    let nu = 0.4;
    let a = 1.0;
    let b = a / (4.0 * (1.0 - nu));
    let re = (r.length_squared() + eps * eps).sqrt();
    let re3 = re * re * re;
    let u = force * ((a - b) / re) + r * (b / re3 * r.dot(force)) + force * (a * eps * eps / (2.0 * re3));
    let norm = (1.5 * a - b) / eps;
    u / norm
}

/// One dab (with symmetry). `delta` is the brush motion since the last dab (grab, snake hook, elastic).
pub fn dab(m: &mut Mesh, center: Vec3, delta: Vec3, o: &SculptOpts, st: &mut StrokeState) -> usize {
    ensure_layers(m);
    let mut total = 0;
    for pass in symmetry_passes(o.symmetry) {
        let c = mirror(center, pass);
        let d = mirror(delta, pass);
        let vd = mirror(o.view_dir, pass);
        total += dab_once(m, c, d, vd, o, st);
    }
    total
}

fn dab_once(m: &mut Mesh, center: Vec3, delta: Vec3, view_dir: Vec3, o: &SculptOpts, st: &mut StrokeState) -> usize {
    let n = m.verts.len();
    if st.start_pos.len() != n {
        *st = StrokeState::new(m);
    }
    let r = o.radius.max(1e-5);
    let sign = if o.invert { -1.0 } else { 1.0 };
    // elastic deform affects the whole mesh
    if o.brush == Brush5::ElasticDeform {
        let eps = r;
        let mask = &m.mask;
        let use_mask = o.use_mask;
        m.verts.par_iter_mut().enumerate().for_each(|(i, p)| {
            let k = if use_mask { 1.0 - mask[i].clamp(0.0, 1.0) } else { 1.0 };
            *p += kelvinlet(*p - center, delta * o.strength.max(0.0) * 2.0, eps) * k;
        });
        return n;
    }
    let verts = &m.verts;
    // candidates in radius
    let mut affected: Vec<(usize, f32)> = (0..n).into_par_iter().filter_map(|i| {
        let d = verts[i].distance(center);
        (d < r).then(|| (i, smooth_falloff(d / r)))
    }).collect();
    if affected.is_empty() {
        return 0;
    }
    // auto-masking
    if o.automask.topology {
        let start = affected.iter().min_by(|a, b| verts[a.0].distance(center).partial_cmp(&verts[b.0].distance(center)).unwrap()).map(|x| x.0).unwrap();
        let adj = adjacency(m);
        let mut keep = vec![false; n];
        let mut q = VecDeque::from([start]);
        keep[start] = true;
        while let Some(v) = q.pop_front() {
            for &w in &adj[v] {
                let w = w as usize;
                if !keep[w] && m.verts[w].distance(center) < r {
                    keep[w] = true;
                    q.push_back(w);
                }
            }
        }
        affected.retain(|(i, _)| keep[*i]);
    }
    if o.automask.face_set {
        let start = affected.iter().min_by(|a, b| verts[a.0].distance(center).partial_cmp(&verts[b.0].distance(center)).unwrap()).map(|x| x.0).unwrap();
        let vf = m.vert_faces();
        let active = vf[start].first().map(|&f| m.face_sets[f]).unwrap_or(1);
        affected.retain(|(i, _)| vf[*i].iter().all(|&f| m.face_sets[f] == active));
    }
    if o.automask.boundary {
        let b = boundary_verts(m);
        affected.retain(|(i, _)| !b[*i]);
    }
    if o.use_mask && o.brush != Brush5::Mask {
        for a in affected.iter_mut() {
            a.1 *= 1.0 - m.mask[a.0].clamp(0.0, 1.0);
        }
        affected.retain(|a| a.1 > 0.0);
    }
    if o.brush == Brush5::Mask {
        for &(i, w) in &affected {
            m.mask[i] = (m.mask[i] + sign * o.strength * w).clamp(0.0, 1.0);
        }
        return affected.len();
    }
    let normals = vertex_normals(m);
    let wsum = affected.iter().map(|x| x.1).sum::<f32>().max(1e-6);
    let area_n = affected.iter().map(|&(i, w)| normals[i] * w).sum::<Vec3>().normalize_or(-view_dir);
    let area_c = affected.iter().map(|&(i, w)| m.verts[i] * w).sum::<Vec3>() / wsum;
    // strip frame for clay strips: x along the stroke, y = n x x
    let sx = if delta.length_squared() > 1e-12 { (delta - area_n * delta.dot(area_n)).normalize_or(area_n.any_orthonormal_vector()) } else { area_n.any_orthonormal_vector() };
    let sy = area_n.cross(sx);
    let adj = if o.brush == Brush5::Smooth { Some(adjacency(m)) } else { None };
    let orig = m.verts.clone();
    let s = o.strength;
    let new_pos: Vec<(usize, Vec3)> = affected
        .par_iter()
        .map(|&(i, w)| {
            let p = orig[i];
            let amt = s * w;
            let q = match o.brush {
                Brush5::Draw => p + area_n * amt * r * 0.1 * sign,
                Brush5::Inflate => p + normals[i] * amt * r * 0.1 * sign,
                Brush5::Grab | Brush5::SnakeHook => p + delta * w * if o.brush == Brush5::SnakeHook { 1.0 } else { 1.0 },
                Brush5::Smooth => {
                    let nb = &adj.as_ref().unwrap()[i];
                    if nb.is_empty() { p } else { p.lerp(nb.iter().map(|&j| orig[j as usize]).sum::<Vec3>() / nb.len() as f32, amt.min(1.0)) }
                }
                Brush5::Flatten => p - area_n * (p - area_c).dot(area_n) * amt.min(1.0),
                Brush5::Crease => p + (center - p) * amt * 0.3 - area_n * amt * r * 0.08 * sign,
                Brush5::Clay => {
                    // fill toward a plane a little above the surface (only pushes outward)
                    let plane = area_c + area_n * r * 0.15 * sign;
                    let d = (p - plane).dot(area_n) * sign;
                    if d < 0.0 { p - area_n * d * sign * amt.min(1.0) } else { p }
                }
                Brush5::ClayStrips => {
                    let lp = p - area_c;
                    let (x, y) = (lp.dot(sx).abs() / r, lp.dot(sy).abs() / r);
                    let sq = 1.0 - x.max(y).clamp(0.0, 1.0);
                    let plane = area_c + area_n * r * 0.12 * sign;
                    let d = (p - plane).dot(area_n) * sign;
                    if d < 0.0 { p - area_n * d * sign * (s * sq.sqrt()).min(1.0) } else { p }
                }
                Brush5::Scrape => {
                    // flatten only what sticks out above the brush plane
                    let d = (p - area_c).dot(area_n) * sign;
                    if d > 0.0 { p - area_n * d * sign * amt.min(1.0) } else { p }
                }
                Brush5::Pinch => {
                    let to_c = center - p;
                    let tang = to_c - area_n * to_c.dot(area_n);
                    p + tang * amt * 0.5 * sign
                }
                Brush5::Layer => {
                    // raise toward start + height along normal, never beyond it within a stroke
                    let h = o.layer_height * r * sign;
                    let target = st.start_pos[i] + normals[i] * h;
                    let cur = (p - st.start_pos[i]).dot(normals[i]);
                    if (h > 0.0 && cur < h) || (h < 0.0 && cur > h) { p.lerp(target, amt.min(1.0)) } else { p }
                }
                Brush5::Mask | Brush5::ElasticDeform => p,
            };
            (i, q)
        })
        .collect();
    for (i, q) in &new_pos {
        m.verts[*i] = *q;
    }
    new_pos.len()
}

/// A whole stroke through `points` (object space), with dabs spaced at a quarter radius.
pub fn stroke(m: &mut Mesh, points: &[Vec3], o: &SculptOpts) -> usize {
    let mut st = StrokeState::new(m);
    let mut total = 0;
    if points.is_empty() {
        return 0;
    }
    let spacing = (o.radius * 0.25).max(1e-4);
    let mut prev = points[0];
    total += dab(m, prev, Vec3::ZERO, o, &mut st);
    for &p in &points[1..] {
        let seg = p - prev;
        let steps = (seg.length() / spacing).ceil().max(1.0) as usize;
        for k in 1..=steps {
            let c = prev + seg * (k as f32 / steps as f32);
            let d = seg / steps as f32;
            // grab-like brushes use the motion, centred where the brush was
            let at = if matches!(o.brush, Brush5::Grab | Brush5::SnakeHook | Brush5::ElasticDeform) { c - d } else { c };
            total += dab(m, at, d, o, &mut st);
        }
        prev = p;
    }
    total
}

/// Apply an old-style (0.1–0.4) Stroke through the new engine so symmetry/masks work with it.
pub fn legacy_to_opts(s: &Stroke) -> SculptOpts {
    let brush = match s.brush {
        Brush::Draw => Brush5::Draw,
        Brush::Smooth => Brush5::Smooth,
        Brush::Grab => Brush5::Grab,
        Brush::Inflate => Brush5::Inflate,
        Brush::Crease => Brush5::Crease,
        Brush::Flatten => Brush5::Flatten,
    };
    SculptOpts { brush, radius: s.radius, strength: s.strength, invert: s.invert, view_dir: s.view_dir, ..Default::default() }
}

// ---------------------------------------------------------------- masks & face sets

pub fn mask_op(m: &mut Mesh, op: &str, value: f32) -> Result<usize, String> {
    ensure_layers(m);
    let n = m.verts.len();
    match op {
        "clear" => m.mask.iter_mut().for_each(|x| *x = 0.0),
        "fill" => m.mask.iter_mut().for_each(|x| *x = value.clamp(0.0, 1.0)),
        "invert" => m.mask.iter_mut().for_each(|x| *x = 1.0 - *x),
        "grow" | "shrink" => {
            let adj = adjacency(m);
            let cur = m.mask.clone();
            for i in 0..n {
                let it = adj[i].iter().map(|&j| cur[j as usize]);
                m.mask[i] = if op == "grow" { it.fold(cur[i], f32::max) } else { it.fold(cur[i], f32::min) };
            }
        }
        "smooth" => {
            let adj = adjacency(m);
            let cur = m.mask.clone();
            for i in 0..n {
                if !adj[i].is_empty() {
                    m.mask[i] = (cur[i] + adj[i].iter().map(|&j| cur[j as usize]).sum::<f32>() / adj[i].len() as f32) * 0.5;
                }
            }
        }
        "from_selection" => {
            for i in 0..n {
                m.mask[i] = if m.sel.get(i).copied().unwrap_or(false) { 0.0 } else { 1.0 };
            }
        }
        "cavity" => {
            // mask concave areas (vertex below the average of its neighbours)
            let adj = adjacency(m);
            let nrm = vertex_normals(m);
            for i in 0..n {
                if adj[i].is_empty() {
                    continue;
                }
                let avg = adj[i].iter().map(|&j| m.verts[j as usize]).sum::<Vec3>() / adj[i].len() as f32;
                let e = adj[i].iter().map(|&j| m.verts[j as usize].distance(m.verts[i])).sum::<f32>() / adj[i].len() as f32;
                m.mask[i] = ((avg - m.verts[i]).dot(nrm[i]) / e.max(1e-6) * 2.0).clamp(0.0, 1.0);
            }
        }
        _ => return Err(format!("unknown mask op '{op}' (clear, fill, invert, grow, shrink, smooth, from_selection, cavity)")),
    }
    Ok(m.mask.iter().filter(|&&x| x > 0.5).count())
}

/// Face set operations. Returns the number of distinct face sets.
pub fn face_set_op(m: &mut Mesh, op: &str, angle_deg: f32) -> Result<usize, String> {
    ensure_layers(m);
    match op {
        "clear" => m.face_sets.iter_mut().for_each(|x| *x = 1),
        "from_mask" => {
            let next = m.face_sets.iter().max().copied().unwrap_or(0) + 1;
            for (fi, f) in m.faces.iter().enumerate() {
                if f.v.iter().all(|&v| m.mask[v as usize] > 0.5) {
                    m.face_sets[fi] = next;
                }
            }
        }
        "from_selection" => {
            let next = m.face_sets.iter().max().copied().unwrap_or(0) + 1;
            for fi in m.selected_faces() {
                m.face_sets[fi] = next;
            }
        }
        "loose_parts" | "normals" => {
            let ef = m.edge_faces();
            let fnorm: Vec<Vec3> = m.faces.iter().map(|f| m.face_normal(f)).collect();
            let cos_lim = angle_deg.to_radians().cos();
            let mut id = vec![0u32; m.faces.len()];
            let mut next = 0;
            for s in 0..m.faces.len() {
                if id[s] != 0 {
                    continue;
                }
                next += 1;
                id[s] = next;
                let mut q = VecDeque::from([s]);
                while let Some(f) = q.pop_front() {
                    let k = m.faces[f].v.len();
                    for i in 0..k {
                        let e = crate::mesh::ek(m.faces[f].v[i], m.faces[f].v[(i + 1) % k]);
                        for &(g, _) in ef.get(&e).map(|v| v.as_slice()).unwrap_or(&[]) {
                            if id[g] == 0 && (op == "loose_parts" || fnorm[g].dot(fnorm[s]) >= cos_lim) {
                                id[g] = next;
                                q.push_back(g);
                            }
                        }
                    }
                }
            }
            m.face_sets = id;
        }
        "mask_from_set" => {
            // mask everything outside the first selected face's set
            let active = m.selected_faces().first().map(|&f| m.face_sets[f]).unwrap_or(1);
            let vf = m.vert_faces();
            for v in 0..m.verts.len() {
                m.mask[v] = if vf[v].iter().any(|&f| m.face_sets[f] == active) { 0.0 } else { 1.0 };
            }
        }
        _ => return Err(format!("unknown face set op '{op}' (clear, from_mask, from_selection, loose_parts, normals, mask_from_set)")),
    }
    let mut s: Vec<u32> = m.face_sets.clone();
    s.sort();
    s.dedup();
    Ok(s.len())
}

// ---------------------------------------------------------------- filters

/// Mesh filter over every (unmasked) vertex: smooth, inflate, randomize, sphere, scale.
pub fn mesh_filter(m: &mut Mesh, kind: &str, strength: f32, iterations: usize, seed: u32) -> Result<usize, String> {
    ensure_layers(m);
    let n = m.verts.len();
    let w: Vec<f32> = m.mask.iter().map(|k| 1.0 - k.clamp(0.0, 1.0)).collect();
    let (lo, hi) = m.bounds();
    let c = (lo + hi) * 0.5;
    let size = (hi - lo).length() * 0.5;
    let adj = adjacency(m);
    for it in 0..iterations.max(1) {
        let cur = m.verts.clone();
        let nrm = vertex_normals(m);
        let avg_edge = {
            let e = m.edges();
            e.iter().map(|&(a, b)| cur[a as usize].distance(cur[b as usize])).sum::<f32>() / e.len().max(1) as f32
        };
        let rad = cur.iter().map(|p| p.distance(c)).sum::<f32>() / n.max(1) as f32;
        m.verts.par_iter_mut().enumerate().for_each(|(i, p)| {
            let k = w[i] * strength;
            *p = match kind {
                "smooth" => {
                    if adj[i].is_empty() { cur[i] } else { cur[i].lerp(adj[i].iter().map(|&j| cur[j as usize]).sum::<Vec3>() / adj[i].len() as f32, k.clamp(0.0, 1.0)) }
                }
                "inflate" => cur[i] + nrm[i] * k * avg_edge,
                "randomize" => {
                    let h = crate::v5::geom::hash01(i as u32, seed, it as u32) * 2.0 - 1.0;
                    cur[i] + nrm[i] * h * k * avg_edge
                }
                "sphere" => cur[i].lerp(c + (cur[i] - c).normalize_or(Vec3::Z) * rad, k.clamp(0.0, 1.0)),
                "scale" => c + (cur[i] - c) * (1.0 + k * 0.1),
                _ => cur[i],
            };
        });
        let _ = size;
    }
    if !matches!(kind, "smooth" | "inflate" | "randomize" | "sphere" | "scale") {
        return Err(format!("unknown filter '{kind}' (smooth, inflate, randomize, sphere, scale)"));
    }
    Ok(n)
}

// ---------------------------------------------------------------- multires-lite

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct Multires {
    /// The cage the levels are built from.
    pub base: Mesh,
    /// Highest subdivision level.
    pub levels: usize,
    /// Level shown (and sculpted).
    pub level: usize,
    /// Sculpted offsets of the highest level, per vertex (fine minus plain subdivision).
    pub disp: Vec<Vec3>,
}

/// Start multires on a mesh: keep it as the base and show `levels` subdivisions.
pub fn multires_add(m: &mut Mesh, levels: usize) -> Result<usize, String> {
    let levels = levels.clamp(1, 4);
    let mut base = m.clone();
    base.multires = None;
    base.mask.clear();
    let fine = crate::subdiv::catmull_clark(&base, levels);
    if fine.verts.len() > 2_000_000 {
        return Err("too many vertices for multires (max 2,000,000)".into());
    }
    let nv = fine.verts.len();
    let mut shown = fine;
    shown.multires = Some(Box::new(Multires { base, levels, level: levels, disp: vec![Vec3::ZERO; nv] }));
    *m = shown;
    Ok(nv)
}

/// Store the current (sculpted) shape as displacement of the shown level.
pub fn multires_store(m: &mut Mesh) {
    let Some(mr) = m.multires.take() else { return };
    let mut mr = *mr;
    if mr.level == mr.levels {
        let plain = crate::subdiv::catmull_clark(&mr.base, mr.levels);
        if plain.verts.len() == m.verts.len() {
            mr.disp = m.verts.iter().zip(&plain.verts).map(|(a, b)| *a - *b).collect();
        }
    } else {
        // sculpting at a lower level: add the change to the base of the higher levels
        let plain = crate::subdiv::catmull_clark(&mr.base, mr.level);
        if plain.verts.len() == m.verts.len() {
            let shown_before: Vec<Vec3> = plain.verts.iter().enumerate().map(|(i, p)| *p + mr.disp.get(i).copied().unwrap_or(Vec3::ZERO)).collect();
            for (i, v) in m.verts.iter().enumerate() {
                let d = *v - shown_before[i];
                if let Some(x) = mr.disp.get_mut(i) {
                    *x += d;
                }
            }
        }
    }
    m.multires = Some(Box::new(mr));
}

/// Show another level (0 = the base cage). Displacement of coarse vertices is kept because
/// Catmull-Clark puts the coarser level's vertices first.
pub fn multires_set_level(m: &mut Mesh, level: usize) -> Result<usize, String> {
    multires_store(m);
    let mr = m.multires.take().ok_or("this mesh has no multires")?;
    let mut mr = *mr;
    mr.level = level.min(mr.levels);
    let mut shown = crate::subdiv::catmull_clark(&mr.base, mr.level);
    for (i, v) in shown.verts.iter_mut().enumerate() {
        *v += mr.disp.get(i).copied().unwrap_or(Vec3::ZERO);
    }
    let n = shown.verts.len();
    shown.multires = Some(Box::new(mr));
    *m = shown;
    Ok(n)
}

/// Bake the highest level into a plain mesh.
pub fn multires_apply(m: &mut Mesh) -> Result<usize, String> {
    let lv = m.multires.as_ref().map(|x| x.levels).ok_or("this mesh has no multires")?;
    multires_set_level(m, lv)?;
    m.multires = None;
    Ok(m.verts.len())
}
