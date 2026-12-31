//! UV editor operations (0.3.0): UV vertex selection, islands, move/rotate/scale, pin, stitch,
//! pack islands. A "UV vertex" is a face corner; corners of the same mesh vertex with the same UV
//! (i.e. not split by a seam) form one UV vertex and are selected together.
use crate::mesh::Mesh;
use glam::Vec2;
use std::collections::{BTreeSet, HashMap, HashSet};

const EPS: f32 = 1e-5;

fn same(a: Vec2, b: Vec2) -> bool {
    (a - b).length_squared() < EPS * EPS
}

/// Drop selection entries that no longer exist (after topology edits).
pub fn sanitize(m: &mut Mesh) {
    let faces = &m.faces;
    m.uv_sel.retain(|&(f, c)| (f as usize) < faces.len() && (c as usize) < faces[f as usize].v.len());
}

/// All corners that share a mesh vertex and UV with (f, c).
fn uv_vertex(m: &Mesh, f: usize, c: usize, vert_faces: &[Vec<usize>]) -> Vec<(u32, u8)> {
    let v = m.faces[f].v[c];
    let uv = m.faces[f].uv[c];
    let mut out = vec![];
    for &g in &vert_faces[v as usize] {
        for (k, &w) in m.faces[g].v.iter().enumerate() {
            if w == v && same(m.faces[g].uv[k], uv) {
                out.push((g as u32, k as u8));
            }
        }
    }
    out
}

/// Faces connected through edges whose two corners have matching UVs on both sides.
pub fn islands(m: &Mesh) -> Vec<Vec<usize>> {
    let mut edge_map: HashMap<(u32, u32), Vec<(usize, Vec2, Vec2)>> = HashMap::new();
    for (fi, f) in m.faces.iter().enumerate() {
        let n = f.v.len();
        for i in 0..n {
            let (a, b) = (f.v[i], f.v[(i + 1) % n]);
            let (ua, ub) = (f.uv[i], f.uv[(i + 1) % n]);
            let key = if a < b { (a, b) } else { (b, a) };
            let (ka, kb) = if a < b { (ua, ub) } else { (ub, ua) };
            edge_map.entry(key).or_default().push((fi, ka, kb));
        }
    }
    let mut adj: Vec<Vec<usize>> = vec![vec![]; m.faces.len()];
    for list in edge_map.values() {
        for i in 0..list.len() {
            for j in (i + 1)..list.len() {
                if same(list[i].1, list[j].1) && same(list[i].2, list[j].2) {
                    adj[list[i].0].push(list[j].0);
                    adj[list[j].0].push(list[i].0);
                }
            }
        }
    }
    let mut seen = vec![false; m.faces.len()];
    let mut out = vec![];
    for s in 0..m.faces.len() {
        if seen[s] {
            continue;
        }
        let mut isl = vec![];
        let mut stack = vec![s];
        seen[s] = true;
        while let Some(f) = stack.pop() {
            isl.push(f);
            for &g in &adj[f] {
                if !seen[g] {
                    seen[g] = true;
                    stack.push(g);
                }
            }
        }
        out.push(isl);
    }
    out
}

/// Select the UV vertex nearest to `uv` (within `radius`). Returns how many corners were selected.
pub fn select_at(m: &mut Mesh, uv: Vec2, radius: f32, extend: bool) -> usize {
    if !extend {
        m.uv_sel.clear();
    }
    let mut best: Option<(f32, usize, usize)> = None;
    for (fi, f) in m.faces.iter().enumerate() {
        for (k, u) in f.uv.iter().enumerate() {
            let d = u.distance(uv);
            if d <= radius && best.map(|b| d < b.0).unwrap_or(true) {
                best = Some((d, fi, k));
            }
        }
    }
    let Some((_, f, c)) = best else { return 0 };
    let vf = m.vert_faces();
    let corners = uv_vertex(m, f, c, &vf);
    let toggle_off = extend && corners.iter().all(|x| m.uv_sel.contains(x));
    for x in &corners {
        if toggle_off {
            m.uv_sel.remove(x);
        } else {
            m.uv_sel.insert(*x);
        }
    }
    corners.len()
}

/// Select corners inside the box lo..hi.
pub fn select_box(m: &mut Mesh, lo: Vec2, hi: Vec2, extend: bool) -> usize {
    if !extend {
        m.uv_sel.clear();
    }
    let (lo, hi) = (lo.min(hi), lo.max(hi));
    let mut n = 0;
    for (fi, f) in m.faces.iter().enumerate() {
        for (k, u) in f.uv.iter().enumerate() {
            if u.x >= lo.x && u.y >= lo.y && u.x <= hi.x && u.y <= hi.y {
                m.uv_sel.insert((fi as u32, k as u8));
                n += 1;
            }
        }
    }
    n
}

pub fn select_all(m: &mut Mesh, on: bool) {
    m.uv_sel.clear();
    if on {
        for (fi, f) in m.faces.iter().enumerate() {
            for k in 0..f.v.len() {
                m.uv_sel.insert((fi as u32, k as u8));
            }
        }
    }
}

/// Select the given faces' corners.
pub fn select_faces(m: &mut Mesh, faces: &[usize], extend: bool) {
    if !extend {
        m.uv_sel.clear();
    }
    for &fi in faces {
        if let Some(f) = m.faces.get(fi) {
            for k in 0..f.v.len() {
                m.uv_sel.insert((fi as u32, k as u8));
            }
        }
    }
}

/// Grow the selection to whole islands.
pub fn select_linked(m: &mut Mesh) -> usize {
    sanitize(m);
    let sel_faces: HashSet<u32> = m.uv_sel.iter().map(|x| x.0).collect();
    let isl = islands(m);
    let mut faces = vec![];
    for i in isl {
        if i.iter().any(|f| sel_faces.contains(&(*f as u32))) {
            faces.extend(i);
        }
    }
    select_faces(m, &faces, true);
    faces.len()
}

pub fn selection_center(m: &Mesh) -> Option<Vec2> {
    let mut lo = Vec2::splat(f32::MAX);
    let mut hi = Vec2::splat(f32::MIN);
    let mut any = false;
    for &(f, c) in &m.uv_sel {
        if let Some(u) = m.faces.get(f as usize).and_then(|x| x.uv.get(c as usize)) {
            lo = lo.min(*u);
            hi = hi.max(*u);
            any = true;
        }
    }
    any.then(|| (lo + hi) * 0.5)
}

/// Move / rotate (radians) / scale the selected UVs around `pivot` (default: selection center).
pub fn transform(m: &mut Mesh, translate: Vec2, rotate: f32, scale: Vec2, pivot: Option<Vec2>) -> usize {
    sanitize(m);
    let Some(c) = pivot.or_else(|| selection_center(m)) else { return 0 };
    let (s, co) = rotate.sin_cos();
    let sel: Vec<(u32, u8)> = m.uv_sel.iter().copied().collect();
    for &(f, k) in &sel {
        let u = &mut m.faces[f as usize].uv[k as usize];
        let d = (*u - c) * scale;
        *u = c + Vec2::new(d.x * co - d.y * s, d.x * s + d.y * co) + translate;
    }
    sel.len()
}

/// Pin (or unpin) the mesh vertices of the selected UVs.
pub fn pin(m: &mut Mesh, on: bool) -> usize {
    sanitize(m);
    let verts: BTreeSet<u32> = m.uv_sel.iter().map(|&(f, c)| m.faces[f as usize].v[c as usize]).collect();
    for v in &verts {
        if on {
            m.uv_pins.insert(*v);
        } else {
            m.uv_pins.remove(v);
        }
    }
    verts.len()
}

/// Stitch: selected corners of the same mesh vertex that were split apart (seams) are merged to
/// their average UV. Returns how many vertices were stitched.
pub fn stitch(m: &mut Mesh) -> usize {
    sanitize(m);
    let mut by_vert: HashMap<u32, Vec<(u32, u8)>> = HashMap::new();
    for &(f, c) in &m.uv_sel {
        by_vert.entry(m.faces[f as usize].v[c as usize]).or_default().push((f, c));
    }
    let mut n = 0;
    for (_, corners) in by_vert {
        let uvs: Vec<Vec2> = corners.iter().map(|&(f, c)| m.faces[f as usize].uv[c as usize]).collect();
        if uvs.iter().all(|u| same(*u, uvs[0])) {
            continue;
        }
        let avg = uvs.iter().copied().sum::<Vec2>() / uvs.len() as f32;
        for (f, c) in corners {
            m.faces[f as usize].uv[c as usize] = avg;
        }
        n += 1;
    }
    n
}

/// Pack all islands (or the islands touched by the selection) into the 0..1 square.
pub fn pack_islands(m: &mut Mesh, margin: f32, selected_only: bool) -> usize {
    sanitize(m);
    let mut isl = islands(m);
    if selected_only && !m.uv_sel.is_empty() {
        let sel_faces: HashSet<u32> = m.uv_sel.iter().map(|x| x.0).collect();
        isl.retain(|i| i.iter().any(|f| sel_faces.contains(&(*f as u32))));
    }
    crate::uv::pack(m, &isl, margin);
    isl.len()
}
