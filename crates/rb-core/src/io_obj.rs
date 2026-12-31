//! Wavefront OBJ/MTL export and import.
use crate::eval::evaluate;
use crate::io_gltf::{export_set, ExportOpts};
use crate::mesh::{Face, Mesh};
use crate::nodes::resolved;
use crate::scene::{Material, ObjectData, Scene};
use anyhow::Result;
use glam::{Vec2, Vec3};
use std::fmt::Write;

pub fn export_obj(scene: &Scene, opts: &ExportOpts, mtl_name: &str) -> Result<(String, String)> {
    let ev = evaluate(scene, None, opts.apply_modifiers);
    let ids = export_set(scene, opts.selected_only);
    let c = crate::io_gltf::basis(opts);
    let mut obj = String::new();
    let mut mtl = String::new();
    writeln!(obj, "# Rust Blender 0.1.0 OBJ")?;
    writeln!(obj, "mtllib {mtl_name}")?;
    let (mut vo, mut to, mut no) = (1usize, 1usize, 1usize);
    let mut used = vec![];
    for id in ids {
        let o = scene.object(id).unwrap();
        let Some(m) = ev.get(id).and_then(|e| e.mesh.as_ref()) else { continue };
        if m.faces.is_empty() {
            continue;
        }
        let w = ev.world[&id];
        let rm = m.to_render();
        writeln!(obj, "o {}", o.name.replace(' ', "_"))?;
        for p in &rm.positions {
            let q = c.transform_point3(w.transform_point3(*p)) * opts.scale;
            writeln!(obj, "v {:.6} {:.6} {:.6}", q.x, q.y, q.z)?;
        }
        for u in &rm.uvs {
            writeln!(obj, "vt {:.6} {:.6}", u.x, u.y)?;
        }
        let nm = w.inverse().transpose();
        for nn in &rm.normals {
            let q = c.transform_vector3(nm.transform_vector3(*nn)).normalize_or(Vec3::Y);
            writeln!(obj, "vn {:.6} {:.6} {:.6}", q.x, q.y, q.z)?;
        }
        for (slot, idx) in &rm.groups {
            let mi = o.materials.get(*slot as usize).copied().unwrap_or(0);
            let mname = scene.materials.get(mi).map(|m| m.name.replace(' ', "_")).unwrap_or("default".into());
            writeln!(obj, "usemtl {mname}")?;
            if !used.contains(&mi) {
                used.push(mi);
            }
            for t in idx.chunks(3) {
                write!(obj, "f")?;
                for &k in t {
                    let k = k as usize;
                    write!(obj, " {}/{}/{}", vo + k, to + k, no + k)?;
                }
                writeln!(obj)?;
            }
        }
        vo += rm.positions.len();
        to += rm.uvs.len();
        no += rm.normals.len();
    }
    for mi in used {
        let Some(m) = scene.materials.get(mi) else { continue };
        let m = resolved(m);
        writeln!(mtl, "newmtl {}", m.name.replace(' ', "_"))?;
        writeln!(mtl, "Kd {:.4} {:.4} {:.4}", m.base_color[0], m.base_color[1], m.base_color[2])?;
        writeln!(mtl, "Ke {:.4} {:.4} {:.4}", m.emission[0] * m.emission_strength, m.emission[1] * m.emission_strength, m.emission[2] * m.emission_strength)?;
        writeln!(mtl, "Ns {:.1}", (1.0 - m.roughness) * 1000.0)?;
        writeln!(mtl, "d {:.4}", m.base_color[3])?;
        writeln!(mtl, "Pr {:.4}\nPm {:.4}", m.roughness, m.metallic)?;
        if let Some(t) = m.base_color_tex.and_then(|t| scene.images.get(t)) {
            writeln!(mtl, "map_Kd {}.png", crate::io_fbx::sanitize(&t.name))?;
        }
        writeln!(mtl)?;
    }
    Ok((obj, mtl))
}

/// Import OBJ text (+ optional MTL text). Returns created object ids.
pub fn import_obj(scene: &mut Scene, text: &str, mtl: Option<&str>, name_hint: &str) -> Result<Vec<u64>> {
    let c = glam::Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2); // OBJ is Y-up
    let mut mats: Vec<(String, usize)> = vec![];
    if let Some(mt) = mtl {
        let mut cur: Option<Material> = None;
        for line in mt.lines() {
            let mut it = line.split_whitespace();
            match it.next() {
                Some("newmtl") => {
                    if let Some(m) = cur.take() {
                        let n = m.name.clone();
                        mats.push((n, scene.add_material(m)));
                    }
                    cur = Some(Material { name: it.next().unwrap_or("mat").into(), ..Default::default() });
                }
                Some("Kd") => {
                    if let Some(m) = cur.as_mut() {
                        let v: Vec<f32> = it.filter_map(|x| x.parse().ok()).collect();
                        if v.len() >= 3 {
                            m.base_color = [v[0], v[1], v[2], m.base_color[3]];
                        }
                    }
                }
                Some("d") => {
                    if let (Some(m), Some(v)) = (cur.as_mut(), it.next().and_then(|x| x.parse().ok())) {
                        m.base_color[3] = v;
                    }
                }
                _ => {}
            }
        }
        if let Some(m) = cur.take() {
            let n = m.name.clone();
            mats.push((n, scene.add_material(m)));
        }
    }
    let mut pos: Vec<Vec3> = vec![];
    let mut uvs: Vec<Vec2> = vec![];
    let mut created = vec![];
    let mut cur_name = name_hint.to_string();
    let mut mesh = Mesh::new();
    let mut slots: Vec<usize> = vec![];
    let mut cur_slot = 0u16;
    let mut vmap: std::collections::HashMap<usize, u32> = std::collections::HashMap::new();
    let mut flush = |scene: &mut Scene, mesh: &mut Mesh, slots: &mut Vec<usize>, vmap: &mut std::collections::HashMap<usize, u32>, name: &str, created: &mut Vec<u64>| {
        if !mesh.faces.is_empty() {
            mesh.fix_arrays();
            let id = scene.add_object(name, ObjectData::Mesh(std::mem::replace(mesh, Mesh::new())));
            scene.object_mut(id).unwrap().materials = if slots.is_empty() { vec![0] } else { slots.clone() };
            created.push(id);
        }
        *mesh = Mesh::new();
        slots.clear();
        vmap.clear();
    };
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.filter_map(|x| x.parse().ok()).collect();
                if v.len() >= 3 {
                    pos.push(c.transform_point3(Vec3::new(v[0], v[1], v[2])));
                }
            }
            Some("vt") => {
                let v: Vec<f32> = it.filter_map(|x| x.parse().ok()).collect();
                uvs.push(Vec2::new(*v.first().unwrap_or(&0.0), *v.get(1).unwrap_or(&0.0)));
            }
            Some("o") | Some("g") => {
                flush(scene, &mut mesh, &mut slots, &mut vmap, &cur_name, &mut created);
                cur_name = it.next().unwrap_or(name_hint).to_string();
                cur_slot = 0;
            }
            Some("usemtl") => {
                let n = it.next().unwrap_or("");
                if let Some((_, mi)) = mats.iter().find(|(m, _)| m == n) {
                    cur_slot = match slots.iter().position(|s| s == mi) {
                        Some(p) => p as u16,
                        None => {
                            slots.push(*mi);
                            (slots.len() - 1) as u16
                        }
                    };
                }
            }
            Some("f") => {
                let mut fv = vec![];
                let mut fuv = vec![];
                for tok in it {
                    let mut parts = tok.split('/');
                    let vi: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                    let ti: Option<i64> = parts.next().and_then(|x| x.parse().ok());
                    let vi = if vi < 0 { pos.len() as i64 + vi } else { vi - 1 } as usize;
                    if vi >= pos.len() {
                        continue;
                    }
                    let local = *vmap.entry(vi).or_insert_with(|| {
                        mesh.verts.push(pos[vi]);
                        (mesh.verts.len() - 1) as u32
                    });
                    fv.push(local);
                    let uv = ti.map(|t| if t < 0 { uvs.len() as i64 + t } else { t - 1 } as usize).and_then(|t| uvs.get(t).copied()).unwrap_or_default();
                    fuv.push(uv);
                }
                if fv.len() >= 3 {
                    let mut f = Face::with_uv(fv, fuv);
                    f.mat = cur_slot;
                    mesh.faces.push(f);
                }
            }
            _ => {}
        }
    }
    flush(scene, &mut mesh, &mut slots, &mut vmap, &cur_name, &mut created);
    Ok(created)
}
