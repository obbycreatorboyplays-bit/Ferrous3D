//! Bevel for edges and vertices: chamfer, or (0.3.0) several segments following a profile curve.
use crate::mesh::{ek, EdgeKey, Face, Mesh};
use glam::{Vec2, Vec3};
use std::collections::{HashMap, HashSet};

/// Bevel the selected edges (or, when `vertex_only`, the selected vertices) by `width`.
pub fn bevel(m: &mut Mesh, width: f32, vertex_only: bool) -> usize {
    bevel_impl(m, width, vertex_only, None, 1, 0.5)
}

/// Bevel with `segments` and a `profile` shape (0.5 = round, 0 = flat chamfer, toward 1 = sharp/concave-out).
pub fn bevel_ex(m: &mut Mesh, width: f32, segments: usize, profile: f32, vertex_only: bool) -> usize {
    bevel_impl(m, width, vertex_only, None, segments, profile)
}

/// Bevel an explicit set of edges.
pub fn bevel_edges(m: &mut Mesh, width: f32, edges: HashSet<EdgeKey>) -> usize {
    bevel_impl(m, width, false, Some(edges), 1, 0.5)
}

/// Bevel an explicit set of edges with segments and profile.
pub fn bevel_edges_ex(m: &mut Mesh, width: f32, edges: HashSet<EdgeKey>, segments: usize, profile: f32) -> usize {
    bevel_impl(m, width, false, Some(edges), segments, profile)
}

/// Point on the bevel profile from `a` to `b` around the original corner `c` (rational quadratic Bezier).
fn profile_point(a: Vec3, b: Vec3, c: Vec3, t: f32, profile: f32) -> Vec3 {
    let (da, db) = ((a - c).normalize_or_zero(), (b - c).normalize_or_zero());
    let theta = da.dot(db).clamp(-1.0, 1.0).acos();
    let w_circle = (theta * 0.5).sin();
    // profile 0 = weight 0 = straight chamfer line (exactly on the chamfer plane)
    let p = profile.clamp(0.0, 0.99);
    let w = w_circle * p / (1.0 - p);
    let (u0, u1, u2) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t) * w, t * t);
    (a * u0 + c * u1 + b * u2) / (u0 + u1 + u2)
}

fn bevel_impl(m: &mut Mesh, width: f32, vertex_only: bool, explicit: Option<HashSet<EdgeKey>>, segments: usize, profile: f32) -> usize {
    let segments = segments.clamp(1, 64);
    let sel_edges: HashSet<EdgeKey> = if vertex_only {
        HashSet::new()
    } else if let Some(e) = explicit {
        e
    } else {
        m.selected_edges().into_iter().collect()
    };
    let sel_verts: HashSet<u32> = if vertex_only {
        m.selected_verts().into_iter().collect()
    } else {
        sel_edges.iter().flat_map(|e| [e.0, e.1]).collect()
    };
    if sel_verts.is_empty() || (!vertex_only && sel_edges.is_empty()) {
        return 0;
    }
    let orig_faces = m.faces.clone();
    let orig_boundary: HashSet<EdgeKey> = m.edge_faces().into_iter().filter(|(_, l)| l.len() == 1).map(|(e, _)| e).collect();
    // clamp width per vertex to 45% of its shortest incident edge
    let mut minlen: HashMap<u32, f32> = HashMap::new();
    for f in &orig_faces {
        for i in 0..f.v.len() {
            let (a, b) = (f.v[i], f.v[(i + 1) % f.v.len()]);
            let l = m.verts[a as usize].distance(m.verts[b as usize]);
            for v in [a, b] {
                let e = minlen.entry(v).or_insert(f32::MAX);
                *e = e.min(l);
            }
        }
    }
    let w_at = |v: u32| width.min(minlen.get(&v).copied().unwrap_or(width) * 0.45);
    // point on edge v->o at distance w from v
    let mut edge_pt: HashMap<(u32, u32), u32> = HashMap::new();
    fn ep_fn(m: &mut Mesh, edge_pt: &mut HashMap<(u32, u32), u32>, w: f32, v: u32, o: u32) -> u32 {
        if let Some(&x) = edge_pt.get(&(v, o)) {
            return x;
        }
        let (pv, po) = (m.verts[v as usize], m.verts[o as usize]);
        let t = (w / pv.distance(po).max(1e-9)).min(0.49);
        let x = m.lerp_vert(v, o, t);
        edge_pt.insert((v, o), x);
        x
    }
    // corner replacement per (face, corner)
    let mut corner_new: HashMap<(usize, u32), Vec<u32>> = HashMap::new();
    let mut new_faces: Vec<Face> = Vec::new();
    for (fi, f) in orig_faces.iter().enumerate() {
        let n = f.v.len();
        let mut nv = Vec::new();
        let mut nuv = Vec::new();
        for k in 0..n {
            let v = f.v[k];
            let prev = f.v[(k + n - 1) % n];
            let next = f.v[(k + 1) % n];
            let (uprev, unext, u) = (f.uv[(k + n - 1) % n], f.uv[(k + 1) % n], f.uv[k]);
            if !sel_verts.contains(&v) {
                nv.push(v);
                nuv.push(u);
                continue;
            }
            let lerp_uv = |o: Vec2, m: &Mesh, x: u32| {
                let t = m.verts[v as usize].distance(m.verts[x as usize]) / m.verts[v as usize].distance(m.verts[if o == uprev { prev } else { next } as usize]).max(1e-9);
                u.lerp(o, t)
            };
            let sp = sel_edges.contains(&ek(prev, v));
            let sn = sel_edges.contains(&ek(v, next));
            let mut pts: Vec<(u32, Vec2)> = Vec::new();
            if vertex_only {
                let a = ep_fn(m, &mut edge_pt, w_at(v), v, prev);
                let b = ep_fn(m, &mut edge_pt, w_at(v), v, next);
                pts.push((a, lerp_uv(uprev, m, a)));
                pts.push((b, lerp_uv(unext, m, b)));
            } else if sp && sn {
                // bisector corner point (unique per face corner)
                let pv = m.verts[v as usize];
                let dp = (m.verts[prev as usize] - pv).normalize_or_zero();
                let dn = (m.verts[next as usize] - pv).normalize_or_zero();
                let w = w_at(v);
                let p = pv + (dp + dn) * w;
                let x = m.new_vert(p, Some(v));
                let uvx = u + ((uprev - u) + (unext - u)) * 0.3;
                pts.push((x, uvx));
            } else if sp {
                let x = ep_fn(m, &mut edge_pt, w_at(v), v, next);
                pts.push((x, lerp_uv(unext, m, x)));
            } else if sn {
                let x = ep_fn(m, &mut edge_pt, w_at(v), v, prev);
                pts.push((x, lerp_uv(uprev, m, x)));
            } else {
                // face touches a beveled vertex without beveled edges
                let a = edge_pt.get(&(v, prev)).copied();
                let b = edge_pt.get(&(v, next)).copied();
                match (a, b) {
                    (Some(a), Some(b)) => {
                        pts.push((a, lerp_uv(uprev, m, a)));
                        pts.push((b, lerp_uv(unext, m, b)));
                    }
                    (Some(a), None) => {
                        pts.push((a, lerp_uv(uprev, m, a)));
                        pts.push((v, u));
                    }
                    (None, Some(b)) => {
                        pts.push((v, u));
                        pts.push((b, lerp_uv(unext, m, b)));
                    }
                    (None, None) => pts.push((v, u)),
                }
            }
            corner_new.insert((fi, v), pts.iter().map(|p| p.0).collect());
            for (x, uvx) in pts {
                nv.push(x);
                nuv.push(uvx);
            }
        }
        new_faces.push(Face { v: nv, uv: nuv, mat: f.mat, smooth: f.smooth });
    }
    // second pass for faces processed before their neighbours created edge points
    for (fi, f) in orig_faces.iter().enumerate() {
        let n = f.v.len();
        let mut changed = false;
        let mut nv = Vec::new();
        let mut nuv = Vec::new();
        for k in 0..n {
            let v = f.v[k];
            let (prev, next) = (f.v[(k + n - 1) % n], f.v[(k + 1) % n]);
            let sp = sel_edges.contains(&ek(prev, v));
            let sn = sel_edges.contains(&ek(v, next));
            if sel_verts.contains(&v) && !vertex_only && !sp && !sn {
                let a = edge_pt.get(&(v, prev)).copied();
                let b = edge_pt.get(&(v, next)).copied();
                let mut pts = Vec::new();
                if let Some(a) = a {
                    pts.push(a);
                }
                if a.is_none() || b.is_none() {
                    pts.push(v);
                }
                if let Some(b) = b {
                    pts.push(b);
                }
                if corner_new.get(&(fi, v)) != Some(&pts) {
                    changed = true;
                }
                for p in pts {
                    nv.push(p);
                    nuv.push(f.uv[k]);
                }
            } else {
                for &p in corner_new.get(&(fi, v)).map(|x| x.as_slice()).unwrap_or(&[v]) {
                    nv.push(p);
                }
                let cnt = corner_new.get(&(fi, v)).map(|x| x.len()).unwrap_or(1);
                for j in 0..cnt {
                    nuv.push(new_faces[fi].uv.get(nv.len() - cnt + j).copied().unwrap_or(f.uv[k]));
                }
            }
        }
        if changed {
            new_faces[fi] = Face { v: nv, uv: nuv, mat: f.mat, smooth: f.smooth };
        }
    }
    // bevel quads along each selected edge
    let ef = {
        let mut tmp = Mesh::new();
        tmp.faces = orig_faces.clone();
        tmp.edge_faces()
    };
    let corner_pt = |fi: usize, v: u32, other: u32| -> u32 {
        // in new face fi, the replacement point of v adjacent to the edge toward `other`
        let pts = &corner_new[&(fi, v)];
        if pts.len() == 1 {
            return pts[0];
        }
        let f = &orig_faces[fi];
        let n = f.v.len();
        let k = f.v.iter().position(|&x| x == v).unwrap();
        if f.v[(k + n - 1) % n] == other { pts[0] } else { pts[pts.len() - 1] }
    };
    let mut quads = 0;
    for &(a, b) in &sel_edges {
        let Some(list) = ef.get(&(a, b)) else { continue };
        if list.len() != 2 {
            continue;
        }
        let (f1, k1) = list[0];
        let (f2, _) = list[1];
        // in f1 edge runs x->y
        let x = orig_faces[f1].v[k1];
        let y = orig_faces[f1].v[(k1 + 1) % orig_faces[f1].v.len()];
        let x1 = corner_pt(f1, x, y);
        let y1 = corner_pt(f1, y, x);
        let x2 = corner_pt(f2, x, y);
        let y2 = corner_pt(f2, y, x);
        if segments <= 1 {
            let mut q = Face::with_uv(vec![y1, x1, x2, y2], vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)]);
            q.mat = orig_faces[f1].mat;
            q.smooth = orig_faces[f1].smooth;
            new_faces.push(q);
            quads += 1;
            continue;
        }
        // profile chains across the strip at both ends
        let (cx, cy) = (m.verts[x as usize], m.verts[y as usize]);
        let mut chain = |a: u32, b: u32, c: Vec3, src: u32, m: &mut Mesh| -> Vec<u32> {
            let (pa, pb) = (m.verts[a as usize], m.verts[b as usize]);
            let mut ch = vec![a];
            for i in 1..segments {
                let t = i as f32 / segments as f32;
                let p = profile_point(pa, pb, c, t, profile);
                ch.push(m.new_vert(p, Some(src)));
            }
            ch.push(b);
            ch
        };
        let chx = chain(x1, x2, cx, x, m);
        let chy = chain(y1, y2, cy, y, m);
        for i in 0..segments {
            let (t0, t1) = (i as f32 / segments as f32, (i + 1) as f32 / segments as f32);
            let mut q = Face::with_uv(vec![chy[i], chx[i], chx[i + 1], chy[i + 1]], vec![Vec2::new(0.0, t0), Vec2::new(1.0, t0), Vec2::new(1.0, t1), Vec2::new(0.0, t1)]);
            q.mat = orig_faces[f1].mat;
            q.smooth = orig_faces[f1].smooth || segments > 1;
            new_faces.push(q);
            quads += 1;
        }
    }
    m.faces = new_faces;
    m.cleanup_faces();
    // fill corner holes: boundary loops made of edges that are not original boundaries
    let ef2 = m.edge_faces();
    let mut bedges: Vec<(u32, u32)> = Vec::new();
    for (e, l) in &ef2 {
        if l.len() == 1 && !orig_boundary.contains(e) {
            let (fi, k) = l[0];
            let f = &m.faces[fi];
            let (s, t) = (f.v[k], f.v[(k + 1) % f.v.len()]);
            bedges.push((t, s)); // hole runs opposite
        }
    }
    let mut next: HashMap<u32, u32> = HashMap::new();
    for &(s, t) in &bedges {
        next.insert(s, t);
    }
    let mut visited = HashSet::new();
    let mut fills = 0;
    for &(s, _) in &bedges {
        if visited.contains(&s) {
            continue;
        }
        let mut lp = vec![s];
        visited.insert(s);
        let mut cur = s;
        let mut ok = false;
        for _ in 0..512 {
            let Some(&nx) = next.get(&cur) else { break };
            if nx == s {
                ok = true;
                break;
            }
            if !visited.insert(nx) {
                break;
            }
            lp.push(nx);
            cur = nx;
        }
        if ok && lp.len() >= 3 && lp.len() <= 512 {
            let n = lp.len();
            let uv = (0..n).map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                Vec2::new(0.5 + 0.5 * a.cos(), 0.5 + 0.5 * a.sin())
            }).collect();
            m.faces.push(Face::with_uv(lp, uv));
            fills += 1;
        }
    }
    if segments > 1 {
        merge_coplanar_fills(m, fills);
    }
    m.remove_unused_verts();
    m.select_all(false);
    let _ = Vec3::ZERO;
    quads + fills + if vertex_only { sel_verts.len() } else { 0 }
}

/// The last `n` faces are hole fills. A fill that shares an edge with a coplanar face (the
/// profile end of a strip next to an unbeveled face) is spliced into that face.
fn merge_coplanar_fills(m: &mut Mesh, n: usize) {
    let start = m.faces.len().saturating_sub(n);
    let mut remove = vec![];
    for fi in start..m.faces.len() {
        let f = m.faces[fi].clone();
        let nf = m.face_normal(&f);
        let k = f.v.len();
        'edges: for i in 0..k {
            let (a, b) = (f.v[i], f.v[(i + 1) % k]);
            for gi in 0..start {
                if remove.contains(&gi) {
                    continue;
                }
                let g = &m.faces[gi];
                let gk = g.v.len();
                if let Some(j) = (0..gk).find(|&j| g.v[j] == b && g.v[(j + 1) % gk] == a) {
                    if m.face_normal(g).dot(nf) < 0.999 {
                        continue;
                    }
                    // splice: g = ... b, [f's verts from b around to a, excluding endpoints], a ...
                    let mut ins = vec![];
                    let mut p = (i + 2) % k;
                    while p != i {
                        ins.push(f.v[p]);
                        p = (p + 1) % k;
                    }
                    let mut nv = vec![];
                    let mut nuv = vec![];
                    for q in 0..gk {
                        nv.push(g.v[q]);
                        nuv.push(g.uv[q]);
                        if q == j {
                            let ub = g.uv[j];
                            let ua = g.uv[(j + 1) % gk];
                            for (t, &v) in ins.iter().enumerate() {
                                nv.push(v);
                                nuv.push(ub.lerp(ua, (t + 1) as f32 / (ins.len() + 1) as f32));
                            }
                        }
                    }
                    let g = &mut m.faces[gi];
                    g.v = nv;
                    g.uv = nuv;
                    remove.push(fi);
                    break 'edges;
                }
            }
        }
    }
    remove.sort();
    for fi in remove.into_iter().rev() {
        m.faces.remove(fi);
    }
}
