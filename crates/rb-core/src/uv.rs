//! UV projections, LSCM unwrap and chart packing.
use crate::mesh::{ek, Mesh};
use glam::{Vec2, Vec3};
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;

fn target_faces(m: &Mesh) -> Vec<usize> {
    let s = m.selected_faces();
    if s.is_empty() { (0..m.faces.len()).collect() } else { s }
}

pub fn cube_project(m: &mut Mesh, size: f32) {
    let size = if size <= 0.0 { 1.0 } else { size };
    for fi in target_faces(m) {
        let n = m.face_normal(&m.faces[fi]);
        let a = n.abs();
        let f = m.faces[fi].clone();
        for (k, &v) in f.v.iter().enumerate() {
            let p = m.verts[v as usize] / size;
            let uv = if a.z >= a.x && a.z >= a.y {
                Vec2::new(p.x * n.z.signum(), p.y)
            } else if a.x >= a.y {
                Vec2::new(p.y * n.x.signum(), p.z)
            } else {
                Vec2::new(-p.x * n.y.signum(), p.z)
            };
            m.faces[fi].uv[k] = uv + Vec2::splat(0.5);
        }
    }
}

fn fix_wrap(uvs: &mut [Vec2]) {
    let maxu = uvs.iter().map(|u| u.x).fold(f32::MIN, f32::max);
    for u in uvs.iter_mut() {
        if maxu - u.x > 0.5 {
            u.x += 1.0;
        }
    }
}

pub fn cylinder_project(m: &mut Mesh) {
    let (lo, hi) = m.bounds();
    let c = (lo + hi) * 0.5;
    let h = (hi.z - lo.z).max(1e-6);
    for fi in target_faces(m) {
        let f = m.faces[fi].clone();
        let mut uvs: Vec<Vec2> = f
            .v
            .iter()
            .map(|&v| {
                let p = m.verts[v as usize] - c;
                Vec2::new(p.y.atan2(p.x) / (2.0 * PI) + 0.5, (p.z + h / 2.0) / h)
            })
            .collect();
        fix_wrap(&mut uvs);
        m.faces[fi].uv = uvs;
    }
}

pub fn sphere_project(m: &mut Mesh, _selected_only: bool) {
    let (lo, hi) = m.bounds();
    let c = (lo + hi) * 0.5;
    for fi in target_faces(m) {
        let f = m.faces[fi].clone();
        let mut uvs: Vec<Vec2> = f
            .v
            .iter()
            .map(|&v| {
                let p = (m.verts[v as usize] - c).normalize_or(Vec3::Z);
                Vec2::new(p.y.atan2(p.x) / (2.0 * PI) + 0.5, p.z.clamp(-1.0, 1.0).asin() / PI + 0.5)
            })
            .collect();
        fix_wrap(&mut uvs);
        m.faces[fi].uv = uvs;
    }
}

/// Group faces into charts: connected through edges that are not seams and (optionally) within an angle of the chart axis.
fn charts(m: &Mesh, faces: &[usize], angle_limit: Option<f32>) -> Vec<Vec<usize>> {
    let fset: HashSet<usize> = faces.iter().copied().collect();
    let ef = m.edge_faces();
    let normals: HashMap<usize, Vec3> = faces.iter().map(|&f| (f, m.face_normal(&m.faces[f]))).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    // seed largest faces first for smart project
    let mut order = faces.to_vec();
    order.sort_by(|&a, &b| {
        let area = |f: usize| face_area(m, f);
        area(b).partial_cmp(&area(a)).unwrap()
    });
    for &s in &order {
        if seen.contains(&s) {
            continue;
        }
        let axis = normals[&s];
        let mut chart = vec![s];
        seen.insert(s);
        let mut stack = vec![s];
        while let Some(f) = stack.pop() {
            let face = &m.faces[f];
            for i in 0..face.v.len() {
                let e = ek(face.v[i], face.v[(i + 1) % face.v.len()]);
                if m.seams.contains(&e) {
                    continue;
                }
                for &(g, _) in ef.get(&e).map(|x| x.as_slice()).unwrap_or(&[]) {
                    if g == f || seen.contains(&g) || !fset.contains(&g) {
                        continue;
                    }
                    if let Some(lim) = angle_limit {
                        if normals[&g].dot(axis) < lim.to_radians().cos() {
                            continue;
                        }
                    }
                    seen.insert(g);
                    chart.push(g);
                    stack.push(g);
                }
            }
        }
        out.push(chart);
    }
    out
}

fn face_area(m: &Mesh, f: usize) -> f32 {
    let face = &m.faces[f];
    let p: Vec<Vec3> = face.v.iter().map(|&v| m.verts[v as usize]).collect();
    let mut a = Vec3::ZERO;
    for i in 1..p.len().saturating_sub(1) {
        a += (p[i] - p[0]).cross(p[i + 1] - p[0]);
    }
    a.length() * 0.5
}

/// Smart UV project: planar projection per normal cluster, then pack.
pub fn smart_project(m: &mut Mesh, angle_limit: f32, margin: f32) -> usize {
    let faces = target_faces(m);
    let cs = charts(m, &faces, Some(angle_limit));
    for c in &cs {
        let mut n = Vec3::ZERO;
        for &f in c {
            n += m.face_normal(&m.faces[f]) * face_area(m, f);
        }
        let n = n.normalize_or(Vec3::Z);
        let (u, v) = n.any_orthonormal_pair();
        for &f in c {
            let face = m.faces[f].clone();
            m.faces[f].uv = face.v.iter().map(|&x| Vec2::new(m.verts[x as usize].dot(u), m.verts[x as usize].dot(v))).collect();
        }
    }
    pack(m, &cs, margin);
    cs.len()
}

/// LSCM unwrap using seams to cut charts. Returns number of charts.
pub fn unwrap_lscm(m: &mut Mesh, margin: f32) -> usize {
    let faces = target_faces(m);
    let cs = charts(m, &faces, None);
    let mut packable = vec![];
    for c in &cs {
        // charts with pinned UVs stay where the pins put them (0.3.0)
        if !lscm_chart(m, c) {
            packable.push(c.clone());
        }
    }
    pack(m, &packable, margin);
    cs.len()
}

/// Returns true when the chart was positioned by pinned UVs (so it must not be packed).
fn lscm_chart(m: &mut Mesh, chart: &[usize]) -> bool {
    // current UV of each pinned vertex in this chart
    let mut pin_uv: HashMap<u32, Vec2> = HashMap::new();
    if !m.uv_pins.is_empty() {
        for &f in chart {
            for (k, &v) in m.faces[f].v.iter().enumerate() {
                if m.uv_pins.contains(&v) {
                    pin_uv.entry(v).or_insert(m.faces[f].uv[k]);
                }
            }
        }
    }
    let fixed = lscm_solve(m, chart, &pin_uv);
    if pin_uv.len() == 1 {
        // one pin: keep the solved shape, move it so the pin stays put
        let (&v, &target) = pin_uv.iter().next().unwrap();
        let cur = chart.iter().find_map(|&f| m.faces[f].v.iter().position(|&x| x == v).map(|k| m.faces[f].uv[k]));
        if let Some(cur) = cur {
            let d = target - cur;
            for &f in chart {
                for u in m.faces[f].uv.iter_mut() {
                    *u += d;
                }
            }
        }
        return true;
    }
    fixed
}

fn lscm_solve(m: &mut Mesh, chart: &[usize], pin_uv: &HashMap<u32, Vec2>) -> bool {
    // local vertex ids
    let mut idx: HashMap<u32, usize> = HashMap::new();
    for &f in chart {
        for &v in &m.faces[f].v {
            let n = idx.len();
            idx.entry(v).or_insert(n);
        }
    }
    let n = idx.len();
    if n < 3 {
        return false;
    }
    // pins: two farthest vertices (approx)
    let verts: Vec<u32> = {
        let mut v = vec![0u32; n];
        for (&k, &i) in &idx {
            v[i] = k;
        }
        v
    };
    let p0 = m.verts[verts[0] as usize];
    let far = |from: Vec3| (0..n).max_by(|&a, &b| m.verts[verts[a] as usize].distance(from).partial_cmp(&m.verts[verts[b] as usize].distance(from)).unwrap()).unwrap();
    let pa = far(p0);
    let pb = far(m.verts[verts[pa] as usize]);
    if pa == pb && pin_uv.len() < 2 {
        return false;
    }
    let dist = m.verts[verts[pa] as usize].distance(m.verts[verts[pb] as usize]);
    // rows of the real system: sum coef * x = 0, x = [u0..un, v0..vn]
    let mut rows: Vec<Vec<(usize, f64)>> = Vec::new();
    for &f in chart {
        let face = &m.faces[f];
        let pts: Vec<Vec3> = face.v.iter().map(|&v| m.verts[v as usize]).collect();
        for t in crate::mesh::triangulate(&pts) {
            let (a, b, c) = (pts[t[0]], pts[t[1]], pts[t[2]]);
            let ids = [idx[&face.v[t[0]]], idx[&face.v[t[1]]], idx[&face.v[t[2]]]];
            let x = (b - a).normalize_or(Vec3::X);
            let nrm = (b - a).cross(c - a);
            let area = nrm.length() * 0.5;
            if area < 1e-12 {
                continue;
            }
            let y = nrm.normalize().cross(x);
            let l = [Vec2::ZERO, Vec2::new((b - a).dot(x), 0.0), Vec2::new((c - a).dot(x), (c - a).dot(y))];
            let s = 1.0 / (2.0 * area as f64).sqrt();
            let w = [l[2] - l[1], l[0] - l[2], l[1] - l[0]];
            let mut re = Vec::new();
            let mut im = Vec::new();
            for j in 0..3 {
                let (wr, wi) = (w[j].x as f64 * s, w[j].y as f64 * s);
                re.push((ids[j], wr));
                re.push((n + ids[j], -wi));
                im.push((ids[j], wi));
                im.push((n + ids[j], wr));
            }
            rows.push(re);
            rows.push(im);
        }
    }
    // pinned values: user pins (2 or more) or the two farthest vertices
    let mut pinned: HashMap<usize, f64> = HashMap::new();
    let user = pin_uv.len() >= 2;
    if user {
        for (v, uv) in pin_uv {
            if let Some(&i) = idx.get(v) {
                pinned.insert(i, uv.x as f64);
                pinned.insert(n + i, uv.y as f64);
            }
        }
    } else {
        pinned.insert(pa, 0.0);
        pinned.insert(n + pa, 0.0);
        pinned.insert(pb, dist as f64);
        pinned.insert(n + pb, 0.0);
    }
    // free variable mapping
    let mut free = vec![usize::MAX; 2 * n];
    let mut nf = 0;
    for i in 0..2 * n {
        if !pinned.contains_key(&i) {
            free[i] = nf;
            nf += 1;
        }
    }
    // A x = b  (b = -sum pinned)
    let mut arows: Vec<Vec<(usize, f64)>> = Vec::with_capacity(rows.len());
    let mut bvec = Vec::with_capacity(rows.len());
    for r in &rows {
        let mut ar = Vec::new();
        let mut b = 0.0;
        for &(c, v) in r {
            if let Some(&pv) = pinned.get(&c) {
                b -= v * pv;
            } else {
                ar.push((free[c], v));
            }
        }
        arows.push(ar);
        bvec.push(b);
    }
    // initial guess: planar projection
    let mut x = vec![0.0f64; nf];
    {
        let pdir = (m.verts[verts[pb] as usize] - m.verts[verts[pa] as usize]).normalize_or(Vec3::X);
        let mut nn = Vec3::ZERO;
        for &f in chart {
            nn += m.face_normal(&m.faces[f]);
        }
        let other = nn.normalize_or(Vec3::Z).cross(pdir).normalize_or(Vec3::Y);
        let o = m.verts[verts[pa] as usize];
        for i in 0..n {
            let p = m.verts[verts[i] as usize] - o;
            if free[i] != usize::MAX {
                x[free[i]] = p.dot(pdir) as f64;
            }
            if free[n + i] != usize::MAX {
                x[free[n + i]] = p.dot(other) as f64;
            }
        }
    }
    // CG on normal equations
    let atx = |v: &[f64]| -> Vec<f64> {
        arows.iter().map(|r| r.iter().map(|&(c, a)| a * v[c]).sum()).collect()
    };
    let at = |w: &[f64]| -> Vec<f64> {
        let mut out = vec![0.0; nf];
        for (r, &wi) in arows.iter().zip(w) {
            for &(c, a) in r {
                out[c] += a * wi;
            }
        }
        out
    };
    let ax = atx(&x);
    let res: Vec<f64> = bvec.iter().zip(&ax).map(|(b, a)| b - a).collect();
    let mut r = at(&res);
    let mut p = r.clone();
    let mut rs: f64 = r.iter().map(|v| v * v).sum();
    let tol = 1e-12 * (1.0 + rs);
    for _ in 0..(nf * 2).clamp(50, 3000) {
        if rs < tol {
            break;
        }
        let ap = at(&atx(&p));
        let pap: f64 = p.iter().zip(&ap).map(|(a, b)| a * b).sum();
        if pap.abs() < 1e-30 {
            break;
        }
        let alpha = rs / pap;
        for i in 0..nf {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
        }
        let rs2: f64 = r.iter().map(|v| v * v).sum();
        let beta = rs2 / rs;
        for i in 0..nf {
            p[i] = r[i] + beta * p[i];
        }
        rs = rs2;
    }
    let val = |i: usize| -> f64 { pinned.get(&i).copied().unwrap_or_else(|| x[free[i]]) };
    for &f in chart {
        let face = m.faces[f].clone();
        m.faces[f].uv = face.v.iter().map(|v| {
            let i = idx[v];
            Vec2::new(val(i) as f32, val(n + i) as f32)
        }).collect();
    }
    user
}

/// Pack charts into the unit square (shelf packing), preserving relative scale.
pub fn pack(m: &mut Mesh, charts: &[Vec<usize>], margin: f32) {
    struct C {
        faces: Vec<usize>,
        lo: Vec2,
        size: Vec2,
    }
    let mut cs: Vec<C> = charts
        .iter()
        .filter(|c| !c.is_empty())
        .map(|c| {
            let mut lo = Vec2::splat(f32::MAX);
            let mut hi = Vec2::splat(f32::MIN);
            for &f in c {
                for u in &m.faces[f].uv {
                    lo = lo.min(*u);
                    hi = hi.max(*u);
                }
            }
            C { faces: c.clone(), lo, size: (hi - lo).max(Vec2::splat(1e-6)) }
        })
        .collect();
    if cs.is_empty() {
        return;
    }
    // rotate tall charts to be wide
    let total_area: f32 = cs.iter().map(|c| c.size.x * c.size.y).sum();
    let gap = margin.max(0.0) * total_area.sqrt();
    cs.sort_by(|a, b| b.size.y.partial_cmp(&a.size.y).unwrap());
    let width = (total_area.sqrt() * 1.15).max(cs.iter().map(|c| c.size.x).fold(0.0, f32::max));
    let mut x = 0.0;
    let mut y = 0.0;
    let mut row_h = 0.0f32;
    let mut place = Vec::new();
    for c in &cs {
        if x + c.size.x > width && x > 0.0 {
            x = 0.0;
            y += row_h + gap;
            row_h = 0.0;
        }
        place.push(Vec2::new(x, y));
        x += c.size.x + gap;
        row_h = row_h.max(c.size.y);
    }
    let extent = width.max(y + row_h).max(1e-6);
    for (c, off) in cs.iter().zip(place) {
        for &f in &c.faces {
            for u in m.faces[f].uv.iter_mut() {
                *u = (*u - c.lo + off) / extent;
            }
        }
    }
}

/// Mark selected edges as seams (or clear).
pub fn mark_seams(m: &mut Mesh, mark: bool) {
    for e in m.selected_edges() {
        if mark {
            m.seams.insert(e);
        } else {
            m.seams.remove(&e);
        }
    }
}

/// Measure UV stretch: mean ratio deviation of triangle areas (0 = perfect).
pub fn area_distortion(m: &Mesh) -> f32 {
    let mut a3 = Vec::new();
    let mut a2 = Vec::new();
    for f in &m.faces {
        for i in 1..f.v.len() - 1 {
            let p = [m.verts[f.v[0] as usize], m.verts[f.v[i] as usize], m.verts[f.v[i + 1] as usize]];
            a3.push((p[1] - p[0]).cross(p[2] - p[0]).length() * 0.5);
            let u = [f.uv[0], f.uv[i], f.uv[i + 1]];
            a2.push(((u[1] - u[0]).perp_dot(u[2] - u[0])).abs() * 0.5);
        }
    }
    let s3: f32 = a3.iter().sum();
    let s2: f32 = a2.iter().sum();
    if s3 <= 0.0 || s2 <= 0.0 {
        return 1.0;
    }
    a3.iter().zip(&a2).map(|(x, y)| (x / s3 - y / s2).abs()).sum::<f32>() / 2.0
}
