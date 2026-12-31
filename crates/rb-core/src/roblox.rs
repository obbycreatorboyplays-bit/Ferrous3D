//! Roblox helpers: stud scale, triangle limits, validation and "Export for Roblox".
use crate::eval::evaluate_ex;
use crate::io_gltf::{export_set, ExportOpts};
use crate::scene::{Scene, Units};
use serde::Serialize;

pub const STUD_METERS: f32 = 0.28;
pub const MAX_TRIS_PER_MESH: usize = 20_000;
pub const MAX_SIZE_STUDS: f32 = 2048.0;
pub const MAX_TEXTURE: u32 = 1024;

#[derive(Clone, Debug, Serialize, Default)]
pub struct MeshReport {
    pub name: String,
    pub tris: usize,
    pub size_studs: [f32; 3],
    pub over_limit: bool,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct Report {
    pub ok: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub meshes: Vec<MeshReport>,
}

/// Scale factor from scene units to studs.
pub fn to_studs(scene: &Scene) -> f32 {
    match scene.units {
        Units::Studs => 1.0,
        Units::Meters => 1.0 / STUD_METERS,
    }
}

pub fn validate(scene: &Scene, selected_only: bool) -> Report {
    let ev = evaluate_ex(scene, None, true, false);
    let ids = export_set(scene, selected_only);
    let k = to_studs(scene);
    let mut r = Report { ok: true, ..Default::default() };
    let mut any_mesh = false;
    for &id in &ids {
        let o = scene.object(id).unwrap();
        if let Some(m) = ev.get(id).and_then(|e| e.mesh.as_ref()) {
            if m.faces.is_empty() {
                continue;
            }
            any_mesh = true;
            let tris = m.tri_count();
            let w = ev.world[&id];
            let (mut lo, mut hi) = (glam::Vec3::splat(f32::MAX), glam::Vec3::splat(f32::MIN));
            for v in &m.verts {
                let p = w.transform_point3(*v) * k;
                lo = lo.min(p);
                hi = hi.max(p);
            }
            let size = hi - lo;
            let over = tris > MAX_TRIS_PER_MESH;
            if over {
                r.errors.push(format!("{}: {} triangles exceeds Roblox's {} per mesh (use Decimate)", o.name, tris, MAX_TRIS_PER_MESH));
            }
            if size.max_element() > MAX_SIZE_STUDS {
                r.errors.push(format!("{}: {:.0} studs exceeds the {} stud size limit", o.name, size.max_element(), MAX_SIZE_STUDS));
            }
            if size.min_element() < 0.001 && size.max_element() > 0.0 {
                r.warnings.push(format!("{}: very thin on one axis ({:.4} studs)", o.name, size.min_element()));
            }
            if m.weights.iter().any(|w| w.len() > 4) {
                r.warnings.push(format!("{}: some vertices have more than 4 bone influences (extra ones are dropped)", o.name));
            }
            if o.name.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')) {
                r.warnings.push(format!("{}: name has spaces/special characters; Roblox may rename it", o.name));
            }
            r.meshes.push(MeshReport { name: o.name.clone(), tris, size_studs: size.to_array(), over_limit: over });
        }
        if let Some(a) = o.armature() {
            let missing: Vec<&str> = crate::rig::R15_BONES.iter().copied().filter(|n| a.find(n).is_none()).collect();
            if !missing.is_empty() && missing.len() < crate::rig::R15_BONES.len() {
                r.warnings.push(format!("{}: not a full R15 rig, missing {}", o.name, missing.join(", ")));
            }
            if a.bones.len() > 200 {
                r.warnings.push(format!("{}: {} bones is a lot for Roblox", o.name, a.bones.len()));
            }
        }
    }
    for im in &scene.images {
        if im.width > MAX_TEXTURE || im.height > MAX_TEXTURE {
            r.warnings.push(format!("texture {} is {}x{}; Roblox downsizes above {}", im.name, im.width, im.height, MAX_TEXTURE));
        }
    }
    if !any_mesh {
        r.errors.push("nothing to export: no mesh objects".into());
    }
    r.ok = r.errors.is_empty();
    r
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RobloxFormat {
    Fbx,
    Glb,
}

/// Validate then export. Returns (report, files) — files empty if validation failed.
pub fn export_for_roblox(scene: &Scene, selected_only: bool, fmt: RobloxFormat, base_name: &str) -> anyhow::Result<(Report, Vec<(String, Vec<u8>)>)> {
    let rep = validate(scene, selected_only);
    if !rep.ok {
        return Ok((rep, vec![]));
    }
    let opts = ExportOpts { selected_only, apply_modifiers: true, scale: to_studs(scene), animations: true, y_up: true, unit_scale_factor: FBX_UNIT_METERS };
    let mut files = vec![];
    match fmt {
        RobloxFormat::Fbx => {
            let out = crate::io_fbx::export_fbx(scene, &opts)?;
            files.push((format!("{base_name}.fbx"), out.fbx));
            files.extend(out.textures);
        }
        RobloxFormat::Glb => {
            files.push((format!("{base_name}.glb"), crate::io_gltf::export_glb(scene, &opts)?));
        }
    }
    Ok((rep, files))
}

// ---------------------------------------------------------------- Rustudio (0.4.0)

/// FBX `UnitScaleFactor` for "one file unit = one metre". Roblox's importer and Rustudio read a
/// metre in the file as one stud, so a file written in studs with this factor lands 1:1.
pub const FBX_UNIT_METERS: f32 = 100.0;
/// Rustudio's `import_asset` takes at most 20 MiB of decoded `data`.
pub const RUSTUDIO_MAX_BYTES: usize = 20 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct RustudioOpts {
    pub selected_only: bool,
    /// Fbx (default: skeleton, skin, R15 animation and embedded textures, read by Rustudio's FBX importer)
    /// or Glb (Rustudio's glTF importer; written in metres, which it converts at 1 stud = 0.28 m).
    pub format: RobloxFormat,
    /// Decimate meshes above this many triangles (Roblox: 20,000 per MeshPart).
    pub max_tris: usize,
    /// Downscale textures above this size (Roblox: 1024).
    pub max_texture: u32,
    /// Apply the fixes above (otherwise they are only reported).
    pub fix: bool,
    /// File name without extension.
    pub name: String,
}

impl Default for RustudioOpts {
    fn default() -> Self {
        RustudioOpts { selected_only: false, format: RobloxFormat::Fbx, max_tris: MAX_TRIS_PER_MESH, max_texture: MAX_TEXTURE, fix: true, name: "RustBlender".into() }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RustudioPackage {
    /// File name with extension, e.g. `Crate.fbx` (what `import_asset` wants as `name`).
    pub file_name: String,
    #[serde(skip)]
    pub bytes: Vec<u8>,
    pub format: &'static str,
    pub report: Report,
    /// What was changed on the exported copy (your scene is not touched).
    pub fixes: Vec<String>,
    pub rigged: bool,
    pub animated: bool,
    pub size_studs: [f32; 3],
}

fn file_safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if t.trim_matches('_').is_empty() { "Model".into() } else { t }
}

/// Build exactly what Rustudio's `import_asset` accepts: one self-contained file (FBX with embedded
/// textures, or GLB), in studs, Y-up, every mesh under the triangle limit, textures at most
/// `max_texture`, names Roblox keeps. Works on a copy of the scene.
pub fn export_rustudio(scene: &Scene, o: &RustudioOpts) -> anyhow::Result<RustudioPackage> {
    use crate::modifiers::Modifier;
    use crate::scene::ObjectData;
    let mut sc = scene.clone();
    let ids = export_set(&sc, o.selected_only);
    let mut fixes = vec![];
    let ev = evaluate_ex(&sc, None, true, false);
    for &id in &ids {
        let Some(m) = ev.get(id).and_then(|e| e.mesh.clone()) else { continue };
        let tris = m.tri_count();
        if tris <= o.max_tris || m.faces.is_empty() {
            continue;
        }
        let ob = sc.object(id).unwrap();
        let name = ob.name.clone();
        let skinned = ob.modifiers.iter().any(|x| matches!(x.kind, Modifier::Armature { .. })) && !m.weights.is_empty();
        if !o.fix {
            continue;
        }
        if skinned {
            fixes.push(format!("{name}: {tris} triangles is over {} but it is skinned to a rig; decimate it yourself (decimation would lose its weights)", o.max_tris));
            continue;
        }
        let target = o.max_tris * 97 / 100;
        let d = crate::decimate::decimate(&m, target as f32 / tris as f32, Some(target));
        let after = d.tri_count();
        let obm = sc.object_mut(id).unwrap();
        obm.data = ObjectData::Mesh(d);
        obm.modifiers.clear(); // already applied into the decimated copy
        fixes.push(format!("{name}: decimated {tris} → {after} triangles (limit {})", o.max_tris));
    }
    // textures
    for im in sc.images.iter_mut() {
        if im.width > o.max_texture || im.height > o.max_texture {
            if !o.fix {
                continue;
            }
            let k = o.max_texture as f32 / im.width.max(im.height) as f32;
            let (w, h) = (((im.width as f32 * k).round() as u32).max(1), ((im.height as f32 * k).round() as u32).max(1));
            if let Some(src) = image::RgbaImage::from_raw(im.width, im.height, im.rgba.as_ref().clone()) {
                let dst = image::imageops::resize(&src, w, h, image::imageops::FilterType::Triangle);
                fixes.push(format!("texture {}: {}x{} → {w}x{h}", im.name, im.width, im.height));
                im.width = w;
                im.height = h;
                im.rgba = std::sync::Arc::new(dst.into_raw());
            }
        }
    }
    // names Roblox keeps as they are
    if o.fix {
        for &id in &ids {
            let old = sc.object(id).unwrap().name.clone();
            let mut new = file_safe(&old);
            if new != old {
                let mut k = 1;
                while sc.objects.iter().any(|x| x.id != id && x.name == new) {
                    k += 1;
                    new = format!("{}_{k}", file_safe(&old));
                }
                sc.object_mut(id).unwrap().name = new.clone();
                fixes.push(format!("renamed {old:?} → {new:?}"));
            }
        }
    }
    let report = validate(&sc, o.selected_only);
    let rigged = ids.iter().any(|id| sc.object(*id).map(|x| x.armature().is_some()).unwrap_or(false));
    let animated = ids.iter().any(|id| sc.object(*id).map(|x| x.anim.action.is_some()).unwrap_or(false));
    let mut size = [0f32; 3];
    {
        let ev = evaluate_ex(&sc, None, true, false);
        let k = to_studs(&sc);
        let (mut lo, mut hi) = (glam::Vec3::splat(f32::MAX), glam::Vec3::splat(f32::MIN));
        for &id in &ids {
            if let (Some(m), Some(w)) = (ev.get(id).and_then(|e| e.mesh.as_ref()), ev.world.get(&id)) {
                for v in &m.verts {
                    let p = w.transform_point3(*v) * k;
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        if lo.x <= hi.x {
            size = (hi - lo).to_array();
        }
    }
    let base = file_safe(&o.name);
    let (file_name, bytes, format) = if !report.ok {
        (String::new(), vec![], "none")
    } else {
        match o.format {
            RobloxFormat::Fbx => {
                let opts = ExportOpts { selected_only: o.selected_only, apply_modifiers: true, scale: to_studs(&sc), animations: true, y_up: true, unit_scale_factor: FBX_UNIT_METERS };
                (format!("{base}.fbx"), crate::io_fbx::export_fbx(&sc, &opts)?.fbx, "fbx")
            }
            RobloxFormat::Glb => {
                // glTF is metres by spec; Rustudio multiplies by 1/0.28 to get studs.
                let opts = ExportOpts { selected_only: o.selected_only, apply_modifiers: true, scale: to_studs(&sc) * STUD_METERS, animations: true, y_up: true, unit_scale_factor: FBX_UNIT_METERS };
                (format!("{base}.glb"), crate::io_gltf::export_glb(&sc, &opts)?, "glb")
            }
        }
    };
    let mut report = report;
    if bytes.len() > RUSTUDIO_MAX_BYTES {
        report.ok = false;
        report.errors.push(format!("{} is {:.1} MiB; Rustudio imports at most 20 MiB (use smaller textures or fewer objects)", file_name, bytes.len() as f64 / 1048576.0));
    }
    Ok(RustudioPackage { file_name, bytes, format, report, fixes, rigged, animated, size_studs: size })
}
