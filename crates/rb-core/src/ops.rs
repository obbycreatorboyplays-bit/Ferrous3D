//! Edit-mode mesh operators. All act on the vertex selection.
use crate::mesh::{ek, EdgeKey, Face, Mesh};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Falloff {
    Smooth,
    Linear,
    Sharp,
    Constant,
    Sphere,
}

impl Falloff {
    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let x = 1.0 - t;
        match self {
            Falloff::Smooth => x * x * (3.0 - 2.0 * x),
            Falloff::Linear => x,
            Falloff::Sharp => x * x,
            Falloff::Constant => 1.0,
            Falloff::Sphere => (1.0 - t * t).max(0.0).sqrt(),
        }
    }
}

pub fn selection_center(m: &Mesh) -> Vec3 {
    let s = m.selected_verts();
    if s.is_empty() {
        return Vec3::ZERO;
    }
    s.iter().map(|&v| m.verts[v as usize]).sum::<Vec3>() / s.len() as f32
}

/// Apply `xf` (in mesh space) to selected verts, with optional proportional falloff.
pub fn transform_selection(m: &mut Mesh, xf: Mat4, proportional: Option<(f32, Falloff)>) {
    let sel = m.selected_verts();
    if sel.is_empty() {
        return;
    }
    let orig = m.verts.clone();
    for &v in &sel {
        m.verts[v as usize] = xf.transform_point3(orig[v as usize]);
    }
    if let Some((radius, fo)) = proportional {
        if radius > 0.0 {
            let selset: HashSet<u32> = sel.iter().copied().collect();
            for i in 0..orig.len() {
                if selset.contains(&(i as u32)) {
                    continue;
                }
                let d = sel.iter().map(|&s| orig[s as usize].distance(orig[i])).fold(f32::MAX, f32::min);
                if d < radius {
                    let w = fo.eval(d / radius);
                    let target = xf.transform_point3(orig[i]);
                    m.verts[i] = orig[i].lerp(target, w);
                }
            }
        }
    }
}

pub fn translate(m: &mut Mesh, d: Vec3) {
    transform_selection(m, Mat4::from_translation(d), None);
}

pub fn rotate_about(m: &mut Mesh, q: Quat, pivot: Vec3) -> Mat4 {
    let xf = Mat4::from_translation(pivot) * Mat4::from_quat(q) * Mat4::from_translation(-pivot);
    transform_selection(m, xf, None);
    xf
}

pub fn scale_about(m: &mut Mesh, s: Vec3, pivot: Vec3) {
    let xf = Mat4::from_translation(pivot) * Mat4::from_scale(s) * Mat4::from_translation(-pivot);
    transform_selection(m, xf, None);
}

pub fn snap_selection_to_grid(m: &mut Mesh, step: f32) {
    for v in m.selected_verts() {
        let p = &mut m.verts[v as usize];
        *p = (*p / step).round() * step;
    }
}

/// Average normal of selected faces (or vertex normals if no face).
pub fn selection_normal(m: &Mesh) -> Vec3 {
    let mut n = Vec3::ZERO;
    for fi in m.selected_faces() {
        n += m.face_normal(&m.faces[fi]);
    }
    if n.length_squared() < 1e-9 {
        let s: HashSet<u32> = m.selected_verts().into_iter().collect();
        for f in &m.faces {
            if f.v.iter().any(|v| s.contains(v)) {
                n += m.face_normal(f);
            }
        }
    }
    n.normalize_or(Vec3::Z)
}

/// Region extrude of selected faces (or selected edges if no faces). Moves new geometry by `dist` along normal.
pub fn extrude(m: &mut Mesh, dist: f32) -> usize {
    let faces = m.selected_faces();
    if faces.is_empty() {
        return extrude_edges(m, dist);
    }
    let fset: HashSet<usize> = faces.iter().copied().collect();
    let normal = selection_normal(m);
    // count edge usage by selected faces
    let mut use_cnt: HashMap<EdgeKey, usize> = HashMap::new();
    for &fi in &faces {
        let f = &m.faces[fi];
        for i in 0..f.v.len() {
            *use_cnt.entry(ek(f.v[i], f.v[(i + 1) % f.v.len()])).or_default() += 1;
        }
    }
    // vertices used by non-selected faces must be duplicated
    let mut shared: HashSet<u32> = HashSet::new();
    for (fi, f) in m.faces.iter().enumerate() {
        if !fset.contains(&fi) {
            shared.extend(f.v.iter().copied());
        }
    }
    let region_verts: BTreeSet<u32> = faces.iter().flat_map(|&fi| m.faces[fi].v.clone()).collect();
    let mut map: HashMap<u32, u32> = HashMap::new();
    for &v in &region_verts {
        let on_boundary = use_cnt.iter().any(|(e, c)| *c == 1 && (e.0 == v || e.1 == v));
        if shared.contains(&v) || on_boundary {
            let p = m.verts[v as usize];
            let nv = m.new_vert(p, Some(v));
            map.insert(v, nv);
        } else {
            map.insert(v, v);
        }
    }
    let mut side = Vec::new();
    for &fi in &faces {
        let f = m.faces[fi].clone();
        let n = f.v.len();
        for i in 0..n {
            let (a, b) = (f.v[i], f.v[(i + 1) % n]);
            if use_cnt[&ek(a, b)] == 1 {
                let (ua, ub) = (f.uv[i], f.uv[(i + 1) % n]);
                let mut sf = Face::with_uv(vec![a, b, map[&b], map[&a]], vec![ua, ub, ub, ua]);
                sf.mat = f.mat;
                sf.smooth = f.smooth;
                side.push(sf);
            }
        }
        for v in m.faces[fi].v.iter_mut() {
            *v = map[v];
        }
    }
    m.faces.extend(side);
    m.select_all(false);
    let moved: BTreeSet<u32> = map.values().copied().collect();
    for &v in &moved {
        m.sel[v as usize] = true;
    }
    for &v in &moved {
        m.verts[v as usize] += normal * dist;
    }
    faces.len()
}

/// Extrude selected edges (with no faces selected) into quads.
pub fn extrude_edges(m: &mut Mesh, dist: f32) -> usize {
    let edges = m.selected_edges();
    if edges.is_empty() {
        return 0;
    }
    let ef = m.edge_faces();
    let normal = selection_normal(m);
    let verts: BTreeSet<u32> = edges.iter().flat_map(|e| [e.0, e.1]).collect();
    let mut map = HashMap::new();
    for &v in &verts {
        let p = m.verts[v as usize];
        map.insert(v, m.new_vert(p, Some(v)));
    }
    for &(a, b) in &edges {
        // orient opposite to existing face usage
        let (a, b) = match ef.get(&(a.min(b), a.max(b))).and_then(|l| l.first()) {
            Some(&(fi, k)) => {
                let f = &m.faces[fi];
                if f.v[k] == a { (b, a) } else { (a, b) }
            }
            None => (a, b),
        };
        m.faces.push(Face::with_uv(
            vec![a, b, map[&b], map[&a]],
            vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)],
        ));
    }
    m.select_all(false);
    for (_, &nv) in &map {
        m.sel[nv as usize] = true;
        m.verts[nv as usize] += normal * dist;
    }
    edges.len()
}

/// Inset each selected face individually. `thickness` is a fraction 0..1 toward the center.
pub fn inset(m: &mut Mesh, thickness: f32, depth: f32) -> usize {
    let faces = m.selected_faces();
    let t = thickness.clamp(0.0, 0.99);
    let mut new_sel = Vec::new();
    for &fi in &faces {
        let f = m.faces[fi].clone();
        let c = m.face_center(&f);
        let n = m.face_normal(&f);
        let uvc = f.uv.iter().copied().sum::<Vec2>() / f.uv.len() as f32;
        let inner: Vec<u32> = f
            .v
            .iter()
            .map(|&v| {
                let p = m.verts[v as usize].lerp(c, t) + n * depth;
                m.new_vert(p, Some(v))
            })
            .collect();
        let iuv: Vec<Vec2> = f.uv.iter().map(|u| u.lerp(uvc, t)).collect();
        let k = f.v.len();
        for i in 0..k {
            let j = (i + 1) % k;
            let mut q = Face::with_uv(vec![f.v[i], f.v[j], inner[j], inner[i]], vec![f.uv[i], f.uv[j], iuv[j], iuv[i]]);
            q.mat = f.mat;
            q.smooth = f.smooth;
            m.faces.push(q);
        }
        m.faces[fi].v = inner.clone();
        m.faces[fi].uv = iuv;
        new_sel.extend(inner);
    }
    m.select_all(false);
    for v in new_sel {
        m.sel[v as usize] = true;
    }
    faces.len()
}

/// Region inset (0.3.0): inset the selected faces as one region by `thickness` (distance) and
/// move it by `depth` along the region normal. Faces keep their neighbours (the mesh stays closed).
pub fn inset_region(m: &mut Mesh, thickness: f32, depth: f32) -> usize {
    let faces = m.selected_faces();
    if faces.is_empty() {
        return 0;
    }
    let fset: HashSet<usize> = faces.iter().copied().collect();
    // directed boundary edges of the region (a->b inside a selected face, b->a not in the region)
    let mut dir_edges: HashMap<(u32, u32), usize> = HashMap::new();
    for &fi in &faces {
        let f = &m.faces[fi];
        for i in 0..f.v.len() {
            dir_edges.insert((f.v[i], f.v[(i + 1) % f.v.len()]), fi);
        }
    }
    let boundary: Vec<((u32, u32), usize)> = dir_edges.iter().filter(|((a, b), _)| !dir_edges.contains_key(&(*b, *a))).map(|(e, f)| (*e, *f)).collect();
    if boundary.is_empty() {
        return 0; // closed region (whole mesh selected): nothing to inset against
    }
    let region_n = selection_normal(m);
    // inward offset per boundary vertex: sum of the inward perpendiculars of its boundary edges
    let mut inward: HashMap<u32, (Vec3, Vec<Vec3>)> = HashMap::new();
    for &((a, b), fi) in &boundary {
        let n = m.face_normal(&m.faces[fi]);
        let d = (m.verts[b as usize] - m.verts[a as usize]).normalize_or_zero();
        let perp = n.cross(d).normalize_or_zero();
        for v in [a, b] {
            let e = inward.entry(v).or_insert((Vec3::ZERO, vec![]));
            e.0 += perp;
            e.1.push(perp);
        }
    }
    let mut map: HashMap<u32, u32> = HashMap::new();
    let mut new_sel = vec![];
    for (&v, (sum, perps)) in &inward {
        let dir = sum.normalize_or_zero();
        // keep the inset distance constant along both edges (miter)
        let c = perps.iter().map(|p| p.dot(dir)).fold(1.0f32, f32::min).max(0.2);
        let p = m.verts[v as usize] + dir * (thickness / c) + region_n * depth;
        let nv = m.new_vert(p, Some(v));
        map.insert(v, nv);
        new_sel.push(nv);
    }
    // interior region vertices move by depth
    let interior: HashSet<u32> = faces.iter().flat_map(|&fi| m.faces[fi].v.clone()).filter(|v| !inward.contains_key(v)).collect();
    for &v in &interior {
        m.verts[v as usize] += region_n * depth;
        new_sel.push(v);
    }
    // side quads + rewire region faces
    for &((a, b), fi) in &boundary {
        let f = &m.faces[fi];
        let k = f.v.len();
        let ia = f.v.iter().position(|&x| x == a).unwrap();
        let ib = (ia + 1) % k;
        let (ua, ub) = (f.uv[ia], f.uv[ib]);
        let mut q = Face::with_uv(vec![a, b, map[&b], map[&a]], vec![ua, ub, ub, ua]);
        q.mat = f.mat;
        q.smooth = f.smooth;
        m.faces.push(q);
    }
    for &fi in &fset {
        for v in m.faces[fi].v.iter_mut() {
            if let Some(&nv) = map.get(v) {
                *v = nv;
            }
        }
    }
    m.select_all(false);
    for v in new_sel {
        m.sel[v as usize] = true;
    }
    faces.len()
}

/// Insert verts `mids` (ordered from a to b) into every face that has edge a-b, except `skip`.
pub fn insert_on_edge(m: &mut Mesh, a: u32, b: u32, mids: &[u32], skip: &HashSet<usize>) {
    if mids.is_empty() {
        return;
    }
    let pa = m.verts[a as usize];
    let pb = m.verts[b as usize];
    let len = pa.distance(pb).max(1e-12);
    for fi in 0..m.faces.len() {
        if skip.contains(&fi) {
            continue;
        }
        let f = &m.faces[fi];
        let n = f.v.len();
        for i in 0..n {
            let (x, y) = (f.v[i], f.v[(i + 1) % n]);
            if (x == a && y == b) || (x == b && y == a) {
                let (ux, uy) = (f.uv[i], f.uv[(i + 1) % n]);
                let ordered: Vec<u32> = if x == a { mids.to_vec() } else { mids.iter().rev().copied().collect() };
                let px = m.verts[x as usize];
                let uvs: Vec<Vec2> = ordered
                    .iter()
                    .map(|&v| ux.lerp(uy, m.verts[v as usize].distance(px) / len))
                    .collect();
                let f = &mut m.faces[fi];
                for (k, (&v, uv)) in ordered.iter().zip(uvs).enumerate() {
                    f.v.insert(i + 1 + k, v);
                    f.uv.insert(i + 1 + k, uv);
                }
                break;
            }
        }
    }
}

/// Loop cut through the edge ring containing edge (a,b).
pub fn loop_cut(m: &mut Mesh, a: u32, b: u32, cuts: usize) -> usize {
    let cuts = cuts.max(1);
    let ef = m.edge_faces();
    // ring edges as oriented (p,q) and ring faces
    let walk = |start: (u32, u32), from_face: Option<usize>| -> (Vec<(u32, u32)>, Vec<usize>, bool) {
        let mut edges = vec![start];
        let mut faces = Vec::new();
        let mut prev_face = from_face;
        let mut cur = start;
        let mut closed = false;
        loop {
            let list = match ef.get(&ek(cur.0, cur.1)) {
                Some(l) => l,
                None => break,
            };
            let next = list.iter().find(|(fi, _)| Some(*fi) != prev_face && m.faces[*fi].v.len() == 4);
            let Some(&(fi, _)) = next else { break };
            if faces.contains(&fi) {
                break;
            }
            let f = &m.faces[fi];
            let kp = f.v.iter().position(|&x| x == cur.0).unwrap();
            let kq = f.v.iter().position(|&x| x == cur.1).unwrap();
            // opposite edge: vertex adjacent to p (not q) and adjacent to q (not p)
            let np = if f.v[(kp + 1) % 4] == cur.1 { f.v[(kp + 3) % 4] } else { f.v[(kp + 1) % 4] };
            let nq = if f.v[(kq + 1) % 4] == cur.0 { f.v[(kq + 3) % 4] } else { f.v[(kq + 1) % 4] };
            faces.push(fi);
            let ne = (np, nq);
            if ek(ne.0, ne.1) == ek(start.0, start.1) {
                closed = true;
                break;
            }
            edges.push(ne);
            prev_face = Some(fi);
            cur = ne;
        }
        (edges, faces, closed)
    };
    let (mut e1, mut f1, closed) = walk((a, b), None);
    if !closed {
        // walk the other way from start
        let first_face = f1.first().copied();
        let (e2, f2, _) = walk((a, b), first_face);
        let mut ee: Vec<_> = e2.into_iter().skip(1).rev().collect();
        ee.extend(e1);
        let mut ff: Vec<_> = f2.into_iter().rev().collect();
        ff.extend(f1);
        e1 = ee;
        f1 = ff;
    }
    if f1.is_empty() {
        return 0;
    }
    // create cut verts per ring edge
    let mut cutmap: HashMap<EdgeKey, (u32, Vec<u32>)> = HashMap::new(); // key -> (p, verts from p)
    for &(p, q) in &e1 {
        cutmap.entry(ek(p, q)).or_insert_with(|| {
            let vs = (1..=cuts).map(|j| m.lerp_vert(p, q, j as f32 / (cuts + 1) as f32)).collect();
            (p, vs)
        });
    }
    let line = |p: u32, q: u32, cm: &HashMap<EdgeKey, (u32, Vec<u32>)>| -> Vec<u32> {
        let (p0, vs) = &cm[&ek(p, q)];
        let mut l = vec![p];
        if *p0 == p {
            l.extend(vs.iter().copied());
        } else {
            l.extend(vs.iter().rev().copied());
        }
        l.push(q);
        l
    };
    let ring: HashSet<usize> = f1.iter().copied().collect();
    let mut new_faces = Vec::new();
    for &fi in &f1 {
        let f = m.faces[fi].clone();
        // find the two ring edges in this face
        let n = 4;
        let mut found = None;
        for k in 0..n {
            let (x, y) = (f.v[k], f.v[(k + 1) % n]);
            let (z, w) = (f.v[(k + 2) % n], f.v[(k + 3) % n]);
            if cutmap.contains_key(&ek(x, y)) && cutmap.contains_key(&ek(z, w)) {
                found = Some(k);
                break;
            }
        }
        let Some(k) = found else { continue };
        let (p0, q0, q1, p1) = (f.v[k], f.v[(k + 1) % 4], f.v[(k + 2) % 4], f.v[(k + 3) % 4]);
        let (u0, u1, u2, u3) = (f.uv[k], f.uv[(k + 1) % 4], f.uv[(k + 2) % 4], f.uv[(k + 3) % 4]);
        let l0 = line(p0, q0, &cutmap);
        let l1 = line(p1, q1, &cutmap);
        for j in 0..=cuts {
            let (t0, t1) = (j as f32 / (cuts + 1) as f32, (j + 1) as f32 / (cuts + 1) as f32);
            let mut nf = Face::with_uv(
                vec![l0[j], l0[j + 1], l1[j + 1], l1[j]],
                vec![u0.lerp(u1, t0), u0.lerp(u1, t1), u3.lerp(u2, t1), u3.lerp(u2, t0)],
            );
            nf.mat = f.mat;
            nf.smooth = f.smooth;
            new_faces.push(nf);
        }
    }
    // patch non-ring faces that share ring edges
    for (key, (p0, vs)) in cutmap.clone() {
        let q = if key.0 == p0 { key.1 } else { key.0 };
        insert_on_edge(m, p0, q, &vs, &ring);
    }
    let mut keep: Vec<Face> = m.faces.iter().enumerate().filter(|(i, _)| !ring.contains(i)).map(|x| x.1.clone()).collect();
    keep.extend(new_faces);
    m.faces = keep;
    m.select_all(false);
    for (_, (_, vs)) in &cutmap {
        for &v in vs {
            m.sel[v as usize] = true;
        }
    }
    f1.len()
}

/// Merge selected verts at their center.
pub fn merge_center(m: &mut Mesh) -> usize {
    let s = m.selected_verts();
    if s.len() < 2 {
        return 0;
    }
    let c = selection_center(m);
    let t = s[0];
    m.verts[t as usize] = c;
    let sset: HashSet<u32> = s.iter().copied().collect();
    for f in &mut m.faces {
        for v in f.v.iter_mut() {
            if sset.contains(v) {
                *v = t;
            }
        }
    }
    m.cleanup_faces();
    m.remove_unused_verts();
    s.len() - 1
}

/// Merge vertices closer than `dist` (remove doubles). Only selected if any selected, else all.
pub fn remove_doubles(m: &mut Mesh, dist: f32) -> usize {
    let n = m.verts.len();
    let any_sel = m.sel.iter().any(|&s| s);
    let cand: Vec<u32> = (0..n as u32).filter(|&v| !any_sel || m.is_sel(v)).collect();
    let cell = dist.max(1e-7);
    let mut grid: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    let mut target: Vec<u32> = (0..n as u32).collect();
    let key = |p: Vec3| [(p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64];
    let mut merged = 0;
    for &v in &cand {
        let p = m.verts[v as usize];
        let k = key(p);
        let mut hit = None;
        'o: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(l) = grid.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) {
                        for &w in l {
                            if m.verts[w as usize].distance(p) <= dist {
                                hit = Some(w);
                                break 'o;
                            }
                        }
                    }
                }
            }
        }
        match hit {
            Some(w) => {
                target[v as usize] = w;
                merged += 1;
            }
            None => grid.entry(k).or_default().push(v),
        }
    }
    if merged == 0 {
        return 0;
    }
    for f in &mut m.faces {
        for v in f.v.iter_mut() {
            *v = target[*v as usize];
        }
    }
    m.seams = m.seams.iter().map(|&(a, b)| ek(target[a as usize], target[b as usize])).filter(|e| e.0 != e.1).collect();
    m.cleanup_faces();
    let t2 = target.clone();
    m.remove_verts_where(|i| t2[i] != i as u32);
    merged
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeleteMode {
    Verts,
    Edges,
    Faces,
    OnlyFaces,
}

pub fn delete(m: &mut Mesh, mode: DeleteMode) -> usize {
    let before = m.faces.len();
    match mode {
        DeleteMode::Verts => {
            let s: Vec<bool> = m.sel.clone();
            m.remove_verts_where(|i| s[i]);
            // faces with removed verts were shrunk; drop faces touching removed verts entirely
        }
        DeleteMode::Edges => {
            let se: HashSet<EdgeKey> = m.selected_edges().into_iter().collect();
            m.faces.retain(|f| (0..f.v.len()).all(|i| !se.contains(&ek(f.v[i], f.v[(i + 1) % f.v.len()]))));
            m.remove_unused_verts();
        }
        DeleteMode::Faces | DeleteMode::OnlyFaces => {
            let sf: HashSet<usize> = m.selected_faces().into_iter().collect();
            let mut i = 0;
            m.faces.retain(|_| {
                let k = !sf.contains(&i);
                i += 1;
                k
            });
            if mode == DeleteMode::Faces {
                m.remove_unused_verts();
            }
        }
    }
    before.saturating_sub(m.faces.len())
}

/// Delete selected verts, removing any face that uses them (Blender "Delete Vertices").
pub fn delete_verts(m: &mut Mesh) -> usize {
    let s = m.sel.clone();
    let before = m.verts.len();
    m.faces.retain(|f| f.v.iter().all(|&v| !s[v as usize]));
    m.remove_verts_where(|i| s[i]);
    m.remove_unused_verts();
    before - m.verts.len()
}

/// Simple subdivide of selected faces (`cuts` times). Quads -> 4 quads, tris -> 4 tris, ngons -> quads fan.
pub fn subdivide(m: &mut Mesh, cuts: usize) -> usize {
    let mut total = 0;
    for _ in 0..cuts.max(1) {
        let faces = m.selected_faces();
        if faces.is_empty() {
            break;
        }
        total = faces.len();
        let fset: HashSet<usize> = faces.iter().copied().collect();
        let first_new = m.verts.len();
        let mut mid: HashMap<EdgeKey, u32> = HashMap::new();
        for &fi in &faces {
            let f = m.faces[fi].clone();
            for i in 0..f.v.len() {
                let (a, b) = (f.v[i], f.v[(i + 1) % f.v.len()]);
                if !mid.contains_key(&ek(a, b)) {
                    let v = m.lerp_vert(a, b, 0.5);
                    mid.insert(ek(a, b), v);
                }
            }
        }
        let mut new_faces = Vec::new();
        for &fi in &faces {
            let f = m.faces[fi].clone();
            let n = f.v.len();
            let mv: Vec<u32> = (0..n).map(|i| mid[&ek(f.v[i], f.v[(i + 1) % n])]).collect();
            let muv: Vec<Vec2> = (0..n).map(|i| f.uv[i].lerp(f.uv[(i + 1) % n], 0.5)).collect();
            let mk = |v: Vec<u32>, uv: Vec<Vec2>| Face { v, uv, mat: f.mat, smooth: f.smooth };
            if n == 3 {
                new_faces.push(mk(vec![f.v[0], mv[0], mv[2]], vec![f.uv[0], muv[0], muv[2]]));
                new_faces.push(mk(vec![mv[0], f.v[1], mv[1]], vec![muv[0], f.uv[1], muv[1]]));
                new_faces.push(mk(vec![mv[2], mv[1], f.v[2]], vec![muv[2], muv[1], f.uv[2]]));
                new_faces.push(mk(vec![mv[0], mv[1], mv[2]], vec![muv[0], muv[1], muv[2]]));
            } else {
                let c = m.face_center(&f);
                let ci = m.new_vert(c, Some(f.v[0]));
                let cuv = f.uv.iter().copied().sum::<Vec2>() / n as f32;
                for i in 0..n {
                    let p = (i + n - 1) % n;
                    new_faces.push(mk(vec![f.v[i], mv[i], ci, mv[p]], vec![f.uv[i], muv[i], cuv, muv[p]]));
                }
            }
        }
        // patch neighbors
        for (&(a, b), &v) in &mid {
            insert_on_edge(m, a, b, &[v], &fset);
        }
        let mut keep: Vec<Face> = m.faces.iter().enumerate().filter(|(i, _)| !fset.contains(i)).map(|x| x.1.clone()).collect();
        keep.extend(new_faces);
        m.faces = keep;
        m.sel.resize(m.verts.len(), false);
        for i in first_new..m.verts.len() {
            m.sel[i] = true;
        }
    }
    total
}

/// Laplacian smooth of selected verts.
pub fn smooth_verts(m: &mut Mesh, factor: f32, iterations: usize) {
    let edges = m.edges();
    for _ in 0..iterations {
        let mut acc = vec![Vec3::ZERO; m.verts.len()];
        let mut cnt = vec![0u32; m.verts.len()];
        for &(a, b) in &edges {
            acc[a as usize] += m.verts[b as usize];
            acc[b as usize] += m.verts[a as usize];
            cnt[a as usize] += 1;
            cnt[b as usize] += 1;
        }
        let any = m.sel.iter().any(|&s| s);
        for i in 0..m.verts.len() {
            if (any && !m.sel[i]) || cnt[i] == 0 {
                continue;
            }
            let avg = acc[i] / cnt[i] as f32;
            m.verts[i] = m.verts[i].lerp(avg, factor);
        }
    }
}

/// Duplicate selected faces (new geometry becomes the selection).
pub fn duplicate(m: &mut Mesh) -> usize {
    let faces = m.selected_faces();
    let mut map = HashMap::new();
    let mut nf = Vec::new();
    for &fi in &faces {
        let mut f = m.faces[fi].clone();
        for v in f.v.iter_mut() {
            let old = *v;
            *v = *map.entry(old).or_insert_with(|| {
                let p = m.verts[old as usize];
                m.new_vert(p, Some(old))
            });
        }
        nf.push(f);
    }
    m.faces.extend(nf);
    m.select_all(false);
    for (_, &v) in &map {
        m.sel[v as usize] = true;
    }
    faces.len()
}

/// Bisect / straight knife: cut faces (selected, or all if none) with plane (point, normal).
pub fn bisect(m: &mut Mesh, point: Vec3, normal: Vec3, only_selected: bool) -> usize {
    let n = normal.normalize_or(Vec3::Z);
    let target: HashSet<usize> = if only_selected && !m.selected_faces().is_empty() {
        m.selected_faces().into_iter().collect()
    } else {
        (0..m.faces.len()).collect()
    };
    bisect_faces(m, point, n, target)
}

/// Where the plane (point, normal) crosses each face's edges (positions only, nothing is changed).
fn plane_crossings(m: &Mesh, point: Vec3, n: Vec3, fi: usize) -> Vec<Vec3> {
    let f = &m.faces[fi];
    let k = f.v.len();
    let mut out = vec![];
    for i in 0..k {
        let (a, b) = (m.verts[f.v[i] as usize], m.verts[f.v[(i + 1) % k] as usize]);
        let (da, db) = ((a - point).dot(n), (b - point).dot(n));
        if da.abs() < 1e-6 {
            out.push(a);
        }
        if (da < -1e-6 && db > 1e-6) || (da > 1e-6 && db < -1e-6) {
            out.push(a.lerp(b, da / (da - db)));
        }
    }
    out
}

/// 0.4.0 freehand knife: cut along a path drawn on screen. `points` are the path's points in the
/// mesh's space (anywhere along their view rays); `eye` is the camera position in the same space
/// (None for an orthographic view looking along `view_dir`). Each path segment cuts, with the plane
/// through the eye and the segment, every face whose crossing lies inside the segment's wedge, so
/// the cut follows the path instead of slicing the whole mesh. Returns the number of faces cut and
/// leaves the new cut vertices selected.
pub fn knife_path(m: &mut Mesh, points: &[Vec3], eye: Option<Vec3>, view_dir: Vec3) -> usize {
    let mut total = 0;
    let mut cut_verts: Vec<u32> = vec![];
    for seg in points.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        if a.distance(b) < 1e-6 {
            continue;
        }
        let (n, sa, sb): (Vec3, Box<dyn Fn(Vec3) -> f32>, Box<dyn Fn(Vec3) -> f32>) = match eye {
            Some(e) => {
                let n = (a - e).cross(b - e).normalize_or(Vec3::ZERO);
                if n == Vec3::ZERO {
                    continue;
                }
                let mut ca = n.cross(a - e);
                if ca.dot(b - e) < 0.0 {
                    ca = -ca;
                }
                let mut cb = n.cross(b - e);
                if cb.dot(a - e) < 0.0 {
                    cb = -cb;
                }
                (n, Box::new(move |x: Vec3| (x - e).dot(ca)), Box::new(move |x: Vec3| (x - e).dot(cb)))
            }
            None => {
                let n = (b - a).cross(view_dir).normalize_or(Vec3::ZERO);
                if n == Vec3::ZERO {
                    continue;
                }
                let d = b - a;
                (n, Box::new(move |x: Vec3| (x - a).dot(d)), Box::new(move |x: Vec3| (x - b).dot(-d)))
            }
        };
        let scale = a.distance(b).max(1e-3) * 1e-4;
        let target: HashSet<usize> = (0..m.faces.len())
            .filter(|&fi| {
                let c = plane_crossings(m, a, n, fi);
                c.len() >= 2 && c.iter().any(|&x| sa(x) >= -scale && sb(x) >= -scale)
            })
            .collect();
        if target.is_empty() {
            continue;
        }
        total += bisect_faces(m, a, n, target);
        cut_verts.extend(m.sel.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| i as u32));
    }
    m.select_all(false);
    for v in cut_verts {
        if (v as usize) < m.sel.len() {
            m.sel[v as usize] = true;
        }
    }
    total
}

fn bisect_faces(m: &mut Mesh, point: Vec3, n: Vec3, target: HashSet<usize>) -> usize {
    let dist: Vec<f32> = m.verts.iter().map(|p| (*p - point).dot(n)).collect();
    let mut cutv: HashMap<EdgeKey, u32> = HashMap::new();
    let mut new_faces = Vec::new();
    let mut cut_count = 0;
    let mut on_plane: HashSet<u32> = HashSet::new();
    for fi in 0..m.faces.len() {
        let f = m.faces[fi].clone();
        if !target.contains(&fi) {
            new_faces.push(f);
            continue;
        }
        let k = f.v.len();
        let mut verts = Vec::new();
        let mut uvs = Vec::new();
        let mut cut_idx = Vec::new();
        for i in 0..k {
            let (a, b) = (f.v[i], f.v[(i + 1) % k]);
            let (da, db) = (dist[a as usize], dist[b as usize]);
            verts.push(a);
            uvs.push(f.uv[i]);
            if da.abs() < 1e-6 {
                cut_idx.push(verts.len() - 1);
                on_plane.insert(a);
            }
            if (da < -1e-6 && db > 1e-6) || (da > 1e-6 && db < -1e-6) {
                let t = da / (da - db);
                let nv = *cutv.entry(ek(a, b)).or_insert_with(|| {
                    let (x, y, tt) = if a < b { (a, b, t) } else { (b, a, 1.0 - t) };
                    m.lerp_vert(x, y, tt)
                });
                on_plane.insert(nv);
                verts.push(nv);
                uvs.push(f.uv[i].lerp(f.uv[(i + 1) % k], t));
                cut_idx.push(verts.len() - 1);
            }
        }
        if cut_idx.len() == 2 {
            let (i0, i1) = (cut_idx[0], cut_idx[1]);
            if i1 - i0 >= 2 && verts.len() - (i1 - i0) >= 2 {
                let fa: Vec<usize> = (i0..=i1).collect();
                let fb: Vec<usize> = (i1..verts.len()).chain(0..=i0).collect();
                for part in [fa, fb] {
                    new_faces.push(Face {
                        v: part.iter().map(|&j| verts[j]).collect(),
                        uv: part.iter().map(|&j| uvs[j]).collect(),
                        mat: f.mat,
                        smooth: f.smooth,
                    });
                }
                cut_count += 1;
                continue;
            }
        }
        new_faces.push(Face { v: verts, uv: uvs, mat: f.mat, smooth: f.smooth });
    }
    // faces that were not cut but share a cut edge get the new vertex too (no T-junctions)
    if !cutv.is_empty() {
        for f in new_faces.iter_mut() {
            let k = f.v.len();
            let mut nv = Vec::with_capacity(k + 2);
            let mut nuv = Vec::with_capacity(k + 2);
            let mut changed = false;
            for i in 0..k {
                let (a, b) = (f.v[i], f.v[(i + 1) % k]);
                nv.push(a);
                nuv.push(f.uv[i]);
                if let Some(&c) = cutv.get(&ek(a, b)) {
                    if c != a && c != b {
                        let (pa, pb, pc) = (m.verts[a as usize], m.verts[b as usize], m.verts[c as usize]);
                        let t = ((pc - pa).length() / (pb - pa).length().max(1e-12)).clamp(0.0, 1.0);
                        nv.push(c);
                        nuv.push(f.uv[i].lerp(f.uv[(i + 1) % k], t));
                        changed = true;
                    }
                }
            }
            if changed {
                f.v = nv;
                f.uv = nuv;
            }
        }
    }
    m.faces = new_faces;
    m.select_all(false);
    for v in on_plane {
        m.sel[v as usize] = true;
    }
    cut_count
}

/// Order a set of edges into connected chains/loops. Returns (ordered verts, closed).
pub fn edge_chains(edges: &[EdgeKey]) -> Vec<(Vec<u32>, bool)> {
    let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(a, b) in edges {
        adj.entry(a).or_default().push(b);
        adj.entry(b).or_default().push(a);
    }
    let mut used: HashSet<EdgeKey> = HashSet::new();
    let mut out = Vec::new();
    let mut starts: Vec<u32> = adj.iter().filter(|(_, l)| l.len() == 1).map(|(v, _)| *v).collect();
    starts.sort();
    let mut all: Vec<u32> = adj.keys().copied().collect();
    all.sort();
    starts.extend(all);
    for s in starts {
        if adj[&s].iter().all(|&w| used.contains(&ek(s, w))) {
            continue;
        }
        let mut chain = vec![s];
        let mut cur = s;
        let mut closed = false;
        loop {
            let next = adj[&cur].iter().copied().find(|&w| !used.contains(&ek(cur, w)));
            match next {
                Some(w) => {
                    used.insert(ek(cur, w));
                    if w == s {
                        closed = true;
                        break;
                    }
                    chain.push(w);
                    cur = w;
                }
                None => break,
            }
        }
        out.push((chain, closed));
    }
    out
}

/// Bridge two selected edge loops with quads.
pub fn bridge_loops(m: &mut Mesh) -> Result<usize, String> {
    let edges = m.selected_edges();
    let chains = edge_chains(&edges);
    if chains.len() != 2 {
        return Err(format!("bridge needs exactly 2 edge loops, found {}", chains.len()));
    }
    let (mut a, ca) = chains[0].clone();
    let (mut b, cb) = chains[1].clone();
    if a.len() != b.len() {
        return Err(format!("loops have different vertex counts ({} vs {})", a.len(), b.len()));
    }
    let closed = ca && cb;
    let ef = m.edge_faces();
    // orient each loop to follow its face winding (if it has a face)
    let orient = |l: &mut Vec<u32>| {
        if l.len() < 2 {
            return;
        }
        if let Some(list) = ef.get(&ek(l[0], l[1])) {
            if let Some(&(fi, k)) = list.first() {
                if m.faces[fi].v[k] != l[0] {
                    l.reverse();
                    if closed {
                        l.rotate_right(1);
                    }
                }
            }
        }
    };
    orient(&mut a);
    orient(&mut b);
    b.reverse(); // B must run against its winding
    let n = a.len();
    // best rotation
    if closed {
        let mut best = (f32::MAX, 0);
        for r in 0..n {
            let s: f32 = (0..n).map(|i| m.verts[a[i] as usize].distance(m.verts[b[(i + r) % n] as usize])).sum();
            if s < best.0 {
                best = (s, r);
            }
        }
        b.rotate_left(best.1);
    }
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        let j = (i + 1) % n;
        m.faces.push(Face::with_uv(
            vec![a[j], a[i], b[i], b[j]],
            vec![Vec2::new(j as f32 / n as f32, 0.0), Vec2::new(i as f32 / n as f32, 0.0), Vec2::new(i as f32 / n as f32, 1.0), Vec2::new(j as f32 / n as f32, 1.0)],
        ));
    }
    Ok(segs)
}

/// Spin selected geometry (edges become surfaces) around `axis` through `center`.
pub fn spin(m: &mut Mesh, center: Vec3, axis: Vec3, angle_deg: f32, steps: usize) -> usize {
    let steps = steps.max(1);
    let full = (angle_deg.abs() - 360.0).abs() < 1e-3;
    let sel = m.selected_verts();
    let edges = m.selected_edges();
    if sel.is_empty() {
        return 0;
    }
    let mut layers: Vec<HashMap<u32, u32>> = vec![sel.iter().map(|&v| (v, v)).collect()];
    let count = if full { steps - 1 } else { steps };
    for s in 1..=count {
        let q = Quat::from_axis_angle(axis.normalize_or(Vec3::Z), (angle_deg * s as f32 / steps as f32).to_radians());
        let mut map = HashMap::new();
        for &v in &sel {
            let p = center + q * (m.verts[v as usize] - center);
            map.insert(v, m.new_vert(p, Some(v)));
        }
        layers.push(map);
    }
    if full {
        layers.push(layers[0].clone());
    }
    let mut made = 0;
    for s in 0..layers.len() - 1 {
        for &(a, b) in &edges {
            let (l0, l1) = (&layers[s], &layers[s + 1]);
            let u0 = s as f32 / steps as f32;
            let u1 = (s + 1) as f32 / steps as f32;
            m.faces.push(Face::with_uv(
                vec![l0[&a], l0[&b], l1[&b], l1[&a]],
                vec![Vec2::new(u0, 0.0), Vec2::new(u0, 1.0), Vec2::new(u1, 1.0), Vec2::new(u1, 0.0)],
            ));
            made += 1;
        }
    }
    m.select_all(false);
    if let Some(last) = layers.last() {
        for (_, &v) in last {
            m.sel[v as usize] = true;
        }
    }
    made
}

/// Make a face from the selection (F key): uses a selected boundary loop, else orders verts around center.
pub fn fill(m: &mut Mesh) -> Result<usize, String> {
    let sel = m.selected_verts();
    if sel.len() < 3 {
        return Err("select at least 3 vertices".into());
    }
    let edges = m.selected_edges();
    let ef = m.edge_faces();
    let boundary: Vec<EdgeKey> = edges.iter().copied().filter(|e| ef.get(e).map(|l| l.len()).unwrap_or(0) <= 1).collect();
    let chains = edge_chains(&boundary);
    let mut loopv: Vec<u32> = if chains.len() == 1 && chains[0].1 && chains[0].0.len() == sel.len() {
        chains[0].0.clone()
    } else {
        let c = selection_center(m);
        let pts: Vec<Vec3> = sel.iter().map(|&v| m.verts[v as usize]).collect();
        let nrm = crate::mesh::poly_normal(&pts);
        let nrm = if nrm.length_squared() < 0.5 { Vec3::Z } else { nrm };
        let (u, w) = nrm.any_orthonormal_pair();
        let mut s = sel.clone();
        s.sort_by(|&a, &b| {
            let pa = m.verts[a as usize] - c;
            let pb = m.verts[b as usize] - c;
            pa.dot(w).atan2(pa.dot(u)).partial_cmp(&pb.dot(w).atan2(pb.dot(u))).unwrap()
        });
        s
    };
    // orientation: edge l0->l1 should run opposite to the existing face using it
    if let Some(list) = ef.get(&ek(loopv[0], loopv[1])) {
        if let Some(&(fi, k)) = list.first() {
            if m.faces[fi].v[k] == loopv[0] {
                loopv.reverse();
            }
        }
    }
    let n = loopv.len();
    let c = selection_center(m);
    let pts: Vec<Vec3> = loopv.iter().map(|&v| m.verts[v as usize]).collect();
    let nrm = crate::mesh::poly_normal(&pts);
    let (u, w) = nrm.any_orthonormal_pair();
    let uv = pts.iter().map(|p| Vec2::new((*p - c).dot(u), (*p - c).dot(w)) * 0.5 + Vec2::splat(0.5)).collect();
    m.faces.push(Face::with_uv(loopv, uv));
    Ok(n)
}

/// Triangulate selected faces (all if none).
pub fn triangulate_faces(m: &mut Mesh) -> usize {
    let sel: HashSet<usize> = m.selected_faces().into_iter().collect();
    let all = sel.is_empty();
    let mut out = Vec::new();
    let mut n = 0;
    for (i, f) in m.faces.iter().enumerate() {
        if (all || sel.contains(&i)) && f.v.len() > 3 {
            let pts: Vec<Vec3> = f.v.iter().map(|&v| m.verts[v as usize]).collect();
            for t in crate::mesh::triangulate(&pts) {
                out.push(Face { v: t.iter().map(|&k| f.v[k]).collect(), uv: t.iter().map(|&k| f.uv[k]).collect(), mat: f.mat, smooth: f.smooth });
                n += 1;
            }
        } else {
            out.push(f.clone());
        }
    }
    m.faces = out;
    n
}

/// Select every vertex whose faces were changed; helper for UI after subdivide.
pub fn select_faces_verts(m: &mut Mesh, faces: &[usize]) {
    for &fi in faces {
        m.select_face(fi, true);
    }
}
