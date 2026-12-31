//! Catmull-Clark subdivision surface (with boundary rules, linear UVs).
use crate::mesh::{ek, EdgeKey, Face, Mesh};
use glam::{Vec2, Vec3};
use std::collections::HashMap;

pub fn catmull_clark(m: &Mesh, levels: usize) -> Mesh {
    let mut cur = m.clone();
    for _ in 0..levels {
        cur = cc_once(&cur);
    }
    cur
}

fn cc_once(m: &Mesh) -> Mesh {
    let nv = m.verts.len();
    let ef = m.edge_faces();
    let face_pts: Vec<Vec3> = m.faces.iter().map(|f| m.face_center(f)).collect();
    let mut out = Mesh::new();
    out.auto_smooth = m.auto_smooth;
    out.seams.clear();
    // new vertex layout: [orig verts][face points][edge points]
    let mut verts = vec![Vec3::ZERO; nv];
    // vertex adjacency
    let mut vedges: Vec<Vec<EdgeKey>> = vec![Vec::new(); nv];
    for (&e, _) in &ef {
        vedges[e.0 as usize].push(e);
        vedges[e.1 as usize].push(e);
    }
    let vf = m.vert_faces();
    for v in 0..nv {
        let p = m.verts[v];
        let bnd: Vec<&EdgeKey> = vedges[v].iter().filter(|e| ef[e].len() == 1).collect();
        if bnd.len() >= 2 {
            // boundary vertex: (6p + neighbours) / 8 along boundary
            let mut s = Vec3::ZERO;
            for e in bnd.iter().take(2) {
                let o = if e.0 as usize == v { e.1 } else { e.0 };
                s += m.verts[o as usize];
            }
            verts[v] = (p * 6.0 + s) / 8.0;
        } else if vf[v].is_empty() {
            verts[v] = p;
        } else {
            let n = vf[v].len() as f32;
            let f_avg = vf[v].iter().map(|&fi| face_pts[fi]).sum::<Vec3>() / n;
            let ne = vedges[v].len() as f32;
            let r_avg = vedges[v].iter().map(|e| (m.verts[e.0 as usize] + m.verts[e.1 as usize]) * 0.5).sum::<Vec3>() / ne;
            verts[v] = (f_avg + r_avg * 2.0 + p * (n - 3.0)) / n;
        }
    }
    let fbase = verts.len() as u32;
    verts.extend_from_slice(&face_pts);
    let mut emap: HashMap<EdgeKey, u32> = HashMap::new();
    let mut keys: Vec<&EdgeKey> = ef.keys().collect();
    keys.sort();
    for e in keys {
        let l = &ef[e];
        let mid = (m.verts[e.0 as usize] + m.verts[e.1 as usize]) * 0.5;
        let p = if l.len() == 2 {
            (m.verts[e.0 as usize] + m.verts[e.1 as usize] + face_pts[l[0].0] + face_pts[l[1].0]) / 4.0
        } else {
            mid
        };
        emap.insert(*e, verts.len() as u32);
        verts.push(p);
    }
    out.verts = verts;
    // attributes
    let total = out.verts.len();
    let blend_attr = |a: &[u32]| -> Vec<(u16, f32)> {
        let mut acc: HashMap<u16, f32> = HashMap::new();
        for &v in a {
            for &(j, w) in &m.weights[v as usize] {
                *acc.entry(j).or_default() += w / a.len() as f32;
            }
        }
        let mut r: Vec<_> = acc.into_iter().collect();
        r.sort_by_key(|x| x.0);
        r
    };
    if !m.weights.is_empty() {
        let mut w = m.weights.clone();
        w.resize(total, Vec::new());
        for (fi, f) in m.faces.iter().enumerate() {
            w[fbase as usize + fi] = blend_attr(&f.v);
        }
        for (e, &i) in &emap {
            w[i as usize] = blend_attr(&[e.0, e.1]);
        }
        out.weights = w;
    }
    if !m.colors.is_empty() {
        let mut c = m.colors.clone();
        c.resize(total, [1.0; 4]);
        let avg = |a: &[u32]| -> [f32; 4] {
            let mut s = [0.0; 4];
            for &v in a {
                for k in 0..4 {
                    s[k] += m.colors[v as usize][k] / a.len() as f32;
                }
            }
            s
        };
        for (fi, f) in m.faces.iter().enumerate() {
            c[fbase as usize + fi] = avg(&f.v);
        }
        for (e, &i) in &emap {
            c[i as usize] = avg(&[e.0, e.1]);
        }
        out.colors = c;
    }
    for (fi, f) in m.faces.iter().enumerate() {
        let n = f.v.len();
        let cuv = f.uv.iter().copied().sum::<Vec2>() / n as f32;
        for i in 0..n {
            let p = (i + n - 1) % n;
            let e_next = emap[&ek(f.v[i], f.v[(i + 1) % n])];
            let e_prev = emap[&ek(f.v[p], f.v[i])];
            out.faces.push(Face {
                v: vec![f.v[i], e_next, fbase + fi as u32, e_prev],
                uv: vec![f.uv[i], f.uv[i].lerp(f.uv[(i + 1) % n], 0.5), cuv, f.uv[p].lerp(f.uv[i], 0.5)],
                mat: f.mat,
                smooth: f.smooth,
            });
        }
    }
    out.sel = vec![false; out.verts.len()];
    out
}
