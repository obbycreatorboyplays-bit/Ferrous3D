//! Headless CLI for Rust Blender: smoke test, script runner, converter, MCP self-test.
#[path = "viewport.rs"]
#[allow(dead_code)]
mod viewport;

use rb_core::commands::Doc;
use serde_json::json;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("help");
    let code = match cmd {
        "smoke" => smoke(PathBuf::from(args.get(2).cloned().unwrap_or("smoke_out".into()))),
        "run" => run_script(&args[2..]),
        "convert" => convert(&args[2..]),
        "mcp-test" => mcp_test(),
        "mcp-serve" => mcp_serve(args.get(2).and_then(|p| p.parse().ok()).unwrap_or(8765)),
        "cloud-serve" => cloud_serve(&args[2..]),
        "cloud-test" => cloud_test(args.get(2).cloned().unwrap_or(rb_mcp::DEFAULT_RELAY.into())),
        "bench" => bench(args.get(2).map(|s| s == "--quick").unwrap_or(false)),
        _ => {
            println!("rb-cli {}\n  smoke <dir>            build a test scene, run Python, export Roblox FBX/GLB/glTF/OBJ, render PNGs\n  run <script.py> [out.rblend]\n  convert <in> <out>     (.rblend/.glb/.gltf/.obj -> .glb/.gltf/.fbx/.obj/.rblend)\n  mcp-test               start the MCP server and exercise it with the MCP client\n  mcp-serve [port]       run the MCP server headless\n  cloud-serve [relay] [pairing key secret] [seconds]   connect to the cloud relay and serve tools (prints the public link)\n  cloud-test [relay]     connect to the relay and exercise the public MCP link with the built-in client\n  bench [--quick]        time voxel remesh, smoke step, FLIP step and path trace (rayon threads: all cores)", rb_core::VERSION);
            0
        }
    };
    std::process::exit(code);
}

fn check(ok: bool, what: &str, fails: &mut u32) {
    println!("[{}] {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *fails += 1;
    }
}

fn smoke(dir: PathBuf) -> i32 {
    let _ = std::fs::create_dir_all(&dir);
    let mut doc = Doc::new(dir.clone());
    let mut py = rb_script::PyRuntime::new();
    let mut fails = 0;
    let ex = |py: &mut rb_script::PyRuntime, doc: &mut Doc, c: &str, a: serde_json::Value| -> Result<serde_json::Value, String> {
        let r = rb_script::execute(py, doc, c, &a);
        if let Err(e) = &r {
            println!("    {c} error: {e}");
        }
        r
    };
    doc.scene.units = rb_core::scene::Units::Studs;
    // modeling
    check(ex(&mut py, &mut doc, "create_primitive", json!({"type": "cube", "name": "Body", "size": 2})).is_ok(), "create cube", &mut fails);
    check(ex(&mut py, &mut doc, "edit_mesh", json!({"name": "Body", "op": "select_faces", "params": {"indices": [1]}})).is_ok(), "select top face", &mut fails);
    check(ex(&mut py, &mut doc, "edit_mesh", json!({"name": "Body", "op": "extrude", "params": {"distance": 1.0}})).is_ok(), "extrude", &mut fails);
    check(ex(&mut py, &mut doc, "edit_mesh", json!({"name": "Body", "op": "inset", "params": {"thickness": 0.3}})).is_ok(), "inset", &mut fails);
    check(ex(&mut py, &mut doc, "edit_mesh", json!({"name": "Body", "op": "select_all"})).is_ok(), "select all", &mut fails);
    check(ex(&mut py, &mut doc, "edit_mesh", json!({"name": "Body", "op": "deselect_all"})).is_ok(), "deselect", &mut fails);
    check(ex(&mut py, &mut doc, "edit_mesh", json!({"name": "Body", "op": "loop_cut", "params": {"edge": [0, 1], "cuts": 2}})).is_ok(), "loop cut", &mut fails);
    check(ex(&mut py, &mut doc, "add_modifier", json!({"name": "Body", "type": "mirror", "params": {"axis": "x"}})).is_ok(), "mirror modifier", &mut fails);
    check(ex(&mut py, &mut doc, "add_modifier", json!({"name": "Body", "type": "subsurf", "params": {"levels": 1}})).is_ok(), "subsurf modifier", &mut fails);
    check(ex(&mut py, &mut doc, "set_material", json!({"name": "Body", "color": [0.9, 0.3, 0.2, 1], "roughness": 0.4, "metallic": 0.1})).is_ok(), "material", &mut fails);
    // texture
    let mut img = image::RgbaImage::new(64, 64);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = if (x / 8 + y / 8) % 2 == 0 { image::Rgba([240, 240, 240, 255]) } else { image::Rgba([40, 90, 200, 255]) };
    }
    let _ = img.save(dir.join("checker.png"));
    check(ex(&mut py, &mut doc, "create_primitive", json!({"type": "sphere", "name": "Head", "size": 1.2, "location": [0, 0, 3.2]})).is_ok(), "sphere", &mut fails);
    check(ex(&mut py, &mut doc, "load_texture", json!({"name": "Head", "path": "checker.png"})).is_ok(), "image texture", &mut fails);
    check(ex(&mut py, &mut doc, "uv_unwrap", json!({"name": "Head", "method": "lscm"})).is_ok(), "LSCM unwrap", &mut fails);
    // rig + animation
    let r = ex(&mut py, &mut doc, "add_r15_rig", json!({}));
    check(r.is_ok(), "R15 rig", &mut fails);
    for (f, z) in [(1.0, 0.0), (12.0, 45.0), (24.0, 0.0)] {
        let _ = ex(&mut py, &mut doc, "pose_bone", json!({"armature": "R15Rig", "bone": "RightUpperArm", "rotation_deg": [z, 0, 0]}));
        check(ex(&mut py, &mut doc, "add_keyframe", json!({"name": "R15Rig", "bone": "RightUpperArm", "frame": f, "channels": ["rotation"]})).is_ok(), &format!("bone key f{f}"), &mut fails);
    }
    check(ex(&mut py, &mut doc, "add_keyframe", json!({"name": "Head", "frame": 1, "channels": ["location"]})).is_ok(), "object key 1", &mut fails);
    let _ = ex(&mut py, &mut doc, "transform", json!({"name": "Head", "location": [0, 0, 4]}));
    check(ex(&mut py, &mut doc, "add_keyframe", json!({"name": "Head", "frame": 24, "channels": ["location"], "interpolation": "linear"})).is_ok(), "object key 24", &mut fails);
    // particles
    check(ex(&mut py, &mut doc, "create_primitive", json!({"type": "plane", "name": "Emitter", "size": 1, "location": [3, 0, 0]})).is_ok(), "emitter", &mut fails);
    check(ex(&mut py, &mut doc, "add_particles", json!({"name": "Emitter", "params": {"rate": 10, "lifetime": 20, "frame_end": 20}})).is_ok(), "particles", &mut fails);
    check(ex(&mut py, &mut doc, "bake_particles", json!({"name": "Emitter", "max": 20})).is_ok(), "bake particles", &mut fails);
    // python
    let r = py.run(&mut doc, "import rb\nt = rb.add('torus', name='Ring', location=(-3, 0, 1))\nt.modifier_add('decimate', ratio=0.5)\nprint('objects:', len(rb.objects()))\n");
    println!("    python output: {}", r.output.trim());
    check(r.ok && r.output.contains("objects:"), "python script via rb module", &mut fails);
    // validation + export
    let rep = rb_core::roblox::validate(&doc.scene, false);
    println!("    roblox report: ok={} errors={:?} warnings={}", rep.ok, rep.errors, rep.warnings.len());
    check(rep.ok, "roblox validation", &mut fails);
    let r = ex(&mut py, &mut doc, "export_for_roblox", json!({"format": "fbx", "path": "roblox_test"}));
    check(r.is_ok() && r.as_ref().unwrap()["files"].as_array().map(|a| !a.is_empty()).unwrap_or(false), "export for roblox (FBX)", &mut fails);
    let r = ex(&mut py, &mut doc, "export_for_roblox", json!({"format": "glb", "path": "roblox_test"}));
    check(r.is_ok(), "export for roblox (GLB)", &mut fails);
    for f in ["glb", "gltf", "fbx", "obj", "rblend"] {
        check(ex(&mut py, &mut doc, "export", json!({"format": f, "path": format!("scene.{f}")})).is_ok(), &format!("export .{f}"), &mut fails);
    }
    // reload project
    let bytes = std::fs::read(dir.join("scene.rblend")).unwrap_or_default();
    check(rb_core::project::load(&bytes).map(|s| s.objects.len() == doc.scene.objects.len()).unwrap_or(false), "reload .rblend", &mut fails);
    // CPU render
    let img = rb_core::render::render(&doc.scene, &rb_core::render::RenderSettings { width: 640, height: 480, frame: Some(12.0), ..Default::default() });
    let bg = [img.rgba[0] as i32, img.rgba[1] as i32, img.rgba[2] as i32];
    let nonbg = img.rgba.chunks(4).filter(|p| (p[0] as i32 - bg[0]).abs() + (p[1] as i32 - bg[1]).abs() + (p[2] as i32 - bg[2]).abs() > 30).count();
    let _ = std::fs::write(dir.join("render_cpu.png"), img.to_png());
    check(nonbg > 1000, &format!("CPU PBR render ({nonbg} non-background pixels)"), &mut fails);
    // GPU offscreen viewport render (0.4.0: shadows from every light, SSAO, sRGB output)
    match (gpu_render(&doc, &dir.join("render_gpu.png"), true), gpu_render(&doc, &dir.join("render_gpu_noao.png"), false)) {
        (Ok(a), Ok(b)) => {
            check(a.lit > 1000, &format!("wgpu offscreen viewport render ({} non-background pixels)", a.lit), &mut fails);
            println!("    object pixels: mean luminance {:.1} with AO, {:.1} without; near-black {:.1}%", a.mean, b.mean, a.dark * 100.0);
            check(a.mean < b.mean * 0.995 && a.mean > b.mean * 0.6, "viewport ambient occlusion darkens creases (not everything)", &mut fails);
            check(b.dark < 0.08, "viewport sides facing away from the light are not black (sRGB output)", &mut fails);
        }
        (a, b) => {
            println!("    wgpu: {:?} / {:?}", a.err(), b.err());
            check(false, "wgpu offscreen viewport render", &mut fails);
        }
    }
    // ---- 0.4.0
    let r = ex(&mut py, &mut doc, "export_rustudio", json!({"name": "SmokeRig"}));
    if let Ok(v) = &r {
        println!("    export_rustudio: {} {} bytes, {:?} studs, fixes {}", v["file"], v["bytes"], v["size_studs"], v["fixes"]);
    }
    check(r.as_ref().map(|v| v["file"] == "SmokeRig.fbx" && v["rigged"] == true && dir.join("SmokeRig_rustudio.fbx").exists()).unwrap_or(false), "export_rustudio (one FBX in studs with the rig)", &mut fails);
    for f in ["fbx", "glb"] {
        let mut s2 = rb_core::scene::Scene::default();
        s2.objects.clear();
        let r = rb_core::commands::import_file(&mut s2, &dir.join(format!("scene.{f}")));
        let meshes = s2.objects.iter().filter(|o| o.mesh().is_some()).count();
        let arm = s2.objects.iter().any(|o| o.armature().is_some());
        let skinned = s2.objects.iter().any(|o| o.modifiers.iter().any(|m| matches!(m.kind, rb_core::modifiers::Modifier::Armature { .. })));
        println!("    re-import scene.{f}: {:?} objects, {meshes} meshes, armature {arm}, skinned {skinned}, {} actions", r.as_ref().map(|v| v.len()).map_err(|e| e.clone()), s2.actions.len());
        check(r.is_ok() && meshes >= 4 && arm && skinned && !s2.actions.is_empty(), &format!("import .{f} with skin + animation"), &mut fails);
    }
    {
        let px: Vec<image::Rgb<f32>> = (0..32 * 16).map(|i| if i < 64 { image::Rgb([20.0, 18.0, 15.0]) } else { image::Rgb([0.3, 0.4, 0.6]) }).collect();
        let mut hdr = vec![];
        let _ = image::codecs::hdr::HdrEncoder::new(&mut hdr).encode(&px, 32, 16);
        let _ = std::fs::write(dir.join("sky.hdr"), &hdr);
        let r = ex(&mut py, &mut doc, "world", json!({"hdri": "sky.hdr", "strength": 1.0}));
        check(r.is_ok() && doc.scene.images.last().map(|i| i.is_hdr()).unwrap_or(false), "HDRI from .hdr keeps float radiance", &mut fails);
        let _ = ex(&mut py, &mut doc, "world", json!({"clear_hdri": true}));
    }
    check(ex(&mut py, &mut doc, "create_primitive", json!({"type": "cube", "name": "KnifeCube", "location": [6, 0, 0]})).is_ok(), "cube for knife", &mut fails);
    let before = doc.scene.by_name("KnifeCube").and_then(|o| o.mesh()).map(|m| m.faces.len()).unwrap_or(0);
    let r = ex(&mut py, &mut doc, "edit_mesh", json!({"name": "KnifeCube", "op": "knife_path", "params": {"points": [[-2, 0, 2], [0, 0, 2], [0, -2, 2]], "eye": [0, 0, 10]}}));
    let after = doc.scene.by_name("KnifeCube").and_then(|o| o.mesh()).map(|m| m.faces.len()).unwrap_or(0);
    check(r.is_ok() && after > before, &format!("freehand knife path ({before} -> {after} faces)"), &mut fails);
    check(ex(&mut py, &mut doc, "connected_ais", json!({})).is_ok(), "connected_ais tool", &mut fails);
    println!("\n{} failures. Output in {}", fails, dir.display());
    fails as i32
}

/// Render the scene through the app's real wgpu viewport pipeline into an offscreen texture.
struct GpuShot {
    lit: usize,
    /// mean luminance (0-255) of the object pixels
    mean: f32,
    /// share of object pixels darker than 12/255
    dark: f32,
}

fn gpu_render(doc: &Doc, out: &std::path::Path, ao: bool) -> Result<GpuShot, String> {
    use eframe::egui_wgpu::{wgpu, CallbackResources, CallbackTrait, ScreenDescriptor};
    use glam::{Mat4, Vec3};
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor { backends: wgpu::Backends::all(), ..Default::default() });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::LowPower, force_fallback_adapter: false, compatible_surface: None })).map_err(|e| format!("no adapter: {e}"))?;
    println!("    adapter: {:?}", adapter.get_info().name);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| e.to_string())?;
    let fmt = wgpu::TextureFormat::Rgba8Unorm;
    let gpu = viewport::ViewportGpu::new(&device, fmt);
    let mut res = CallbackResources::default();
    res.insert(gpu);
    // frame data like the app builds it
    let ev = rb_core::eval::evaluate(&doc.scene, Some(12.0), true);
    let mut fd = viewport::FrameData { generation: 1, ..Default::default() };
    viewport::grid_lines(&mut fd.lines, 10, 1.0);
    for eo in &ev.objects {
        let Some(o) = doc.scene.object(eo.id) else { continue };
        let Some(m) = &eo.mesh else { continue };
        let rm = m.to_render();
        let verts = viewport::vertices_from(&rm, None);
        for (slot, idx) in &rm.groups {
            let mat = o.materials.get(*slot as usize).and_then(|&mi| doc.scene.materials.get(mi)).map(rb_core::nodes::resolved).unwrap_or_default();
            fd.items.push(viewport::DrawItem { vertices: verts.clone(), indices: idx.clone(), model: eo.world, color: mat.base_color, metallic: mat.metallic, roughness: mat.roughness, emission: mat.emission, texture: mat.base_color_tex, use_vcol: false });
        }
    }
    for (i, im) in doc.scene.images.iter().enumerate() {
        fd.images.push((((i as u64) << 32) | 1, im.width, im.height, im.rgba.clone()));
    }
    let (w, h) = (640u32, 480u32);
    let cam = viewport::OrbitCam { target: Vec3::new(0.0, 0.0, 1.5), dist: 12.0, ..Default::default() };
    let world: std::collections::HashMap<u64, Mat4> = ev.world.clone();
    let cb = viewport::ViewportCallback {
        frame: std::sync::Arc::new(std::sync::Mutex::new(fd)),
        params: viewport::ViewParams { view_proj: cam.proj(w as f32 / h as f32) * cam.view(), eye: cam.eye(), world: doc.scene.world_color, mode: 1, lights: viewport::lights_for(&doc.scene, &world), shadow_vps: viewport::shadow_matrices_for(&doc.scene), proj: cam.proj(w as f32 / h as f32), ao: ao.then(|| ((cam.dist * 0.06).clamp(0.02, 50.0), 1.5)) },
        size_px: [w, h],
    };
    let mut enc = device.create_command_encoder(&Default::default());
    let sd = ScreenDescriptor { size_in_pixels: [w, h], pixels_per_point: 1.0 };
    let _ = cb.prepare(&device, &queue, &sd, &mut enc, &mut res);
    let gpu = res.get::<viewport::ViewportGpu>().unwrap();
    let tex = gpu.color_texture().ok_or("no target")?;
    let bpr = (w * 4 + 255) / 256 * 256;
    let buf = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (bpr * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bpr), rows_per_image: Some(h) } },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit([enc.finish()]);
    let slice = buf.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::Wait);
    let data = slice.get_mapped_range();
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        px.extend_from_slice(&data[(y * bpr) as usize..(y * bpr + w * 4) as usize]);
    }
    drop(data);
    let bg = [px[0], px[1], px[2]];
    let lit = px.chunks(4).filter(|p| (p[0] as i32 - bg[0] as i32).abs() + (p[1] as i32 - bg[1] as i32).abs() + (p[2] as i32 - bg[2] as i32).abs() > 30).count();
    // object pixels: depth-tested meshes differ from the clear color and the grid line colors
    let lum = |p: &[u8]| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
    let obj: Vec<f32> = px.chunks(4).filter(|p| (p[0] as i32 - bg[0] as i32).abs() + (p[1] as i32 - bg[1] as i32).abs() + (p[2] as i32 - bg[2] as i32).abs() > 30).map(lum).collect();
    let mean = obj.iter().sum::<f32>() / obj.len().max(1) as f32;
    let dark = obj.iter().filter(|l| **l < 12.0).count() as f32 / obj.len().max(1) as f32;
    image::save_buffer(out, &px, w, h, image::ColorType::Rgba8).map_err(|e| e.to_string())?;
    Ok(GpuShot { lit, mean, dark })
}

fn run_script(a: &[String]) -> i32 {
    let Some(path) = a.first() else {
        eprintln!("usage: rb-cli run script.py [out.rblend]");
        return 2;
    };
    let code = std::fs::read_to_string(path).unwrap_or_default();
    let mut doc = Doc::new(PathBuf::from("."));
    let mut py = rb_script::PyRuntime::new();
    let r = py.run(&mut doc, &code);
    print!("{}", r.output);
    if let Some(e) = &r.error {
        eprintln!("{e}");
    }
    if let Some(out) = a.get(1) {
        let _ = std::fs::write(out, rb_core::project::save(&doc.scene).unwrap());
    }
    if r.ok { 0 } else { 1 }
}

fn convert(a: &[String]) -> i32 {
    if a.len() < 2 {
        eprintln!("usage: rb-cli convert in out");
        return 2;
    }
    let mut doc = Doc::new(PathBuf::from("."));
    doc.scene = rb_core::scene::Scene::default();
    if let Err(e) = rb_core::commands::import_file(&mut doc.scene, std::path::Path::new(&a[0])) {
        eprintln!("{e}");
        return 1;
    }
    let sc = &doc.scene;
    let tris: usize = sc.objects.iter().filter_map(|o| o.mesh()).map(|m| m.tri_count()).sum();
    let bones: usize = sc.objects.iter().filter_map(|o| o.armature()).map(|a| a.bones.len()).sum();
    let weighted = sc.objects.iter().filter_map(|o| o.mesh()).filter(|m| m.weights.iter().any(|w| !w.is_empty())).count();
    let keys: usize = sc.actions.iter().flat_map(|a| a.curves.iter()).map(|c| c.keys.len()).sum();
    println!("imported {}: {} objects, {} meshes, {tris} triangles, {} materials, {} images, {bones} bones, {weighted} skinned meshes, {} actions ({keys} keys)", a[0], sc.objects.len(), sc.objects.iter().filter(|o| o.mesh().is_some()).count(), sc.materials.len(), sc.images.len(), sc.actions.len());
    let ext = a[1].rsplit('.').next().unwrap_or("glb").to_string();
    match rb_core::commands::export_bytes(&doc, &ext, &Default::default(), std::path::Path::new(&a[1])) {
        Ok(n) => {
            println!("wrote {} ({n} bytes)", a[1]);
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn mcp_test() -> i32 {
    let tools = rb_mcp::tool_defs_from_specs(rb_script::tool_specs());
    let srv = rb_mcp::McpServer::start(0, tools, Some("secret".into())).expect("start server");
    let url = format!("http://127.0.0.1:{}/mcp", srv.port);
    println!("server at {url}");
    let client = std::thread::spawn(move || -> Result<Vec<String>, String> {
        let mut log = vec![];
        let mut bad = rb_mcp::McpClient::new(&url, "wrong");
        log.push(format!("auth rejected: {}", bad.initialize().is_err()));
        let mut c = rb_mcp::McpClient::new(&url, "secret");
        let init = c.initialize().map_err(|e| e.to_string())?;
        log.push(format!("initialize: {}", init["serverInfo"]));
        let t = c.list_tools().map_err(|e| e.to_string())?;
        log.push(format!("tools: {}", t.len()));
        let (r, e) = c.call_tool("create_primitive", json!({"type": "cone", "name": "McpCone"})).map_err(|e| e.to_string())?;
        log.push(format!("create_primitive -> {r} err={e}"));
        let (r, _) = c.call_tool("run_python", json!({"code": "import rb\nprint([o.name for o in rb.objects()])"})).map_err(|e| e.to_string())?;
        log.push(format!("run_python -> {r}"));
        let (r, _) = c.call_tool("list_objects", json!({})).map_err(|e| e.to_string())?;
        log.push(format!("list_objects has McpCone: {}", r.contains("McpCone")));
        let (r, _) = c.call_tool("screenshot", json!({"width": 64, "height": 48})).map_err(|e| e.to_string())?;
        log.push(format!("screenshot -> {}", r));
        let (r, e) = c.call_tool("edit_mesh", json!({"name": "nope", "op": "extrude"})).map_err(|e| e.to_string())?;
        log.push(format!("error path -> isError={e} ({r})"));
        let (r, _) = c.call_tool("connected_ais", json!({})).map_err(|e| e.to_string())?;
        log.push(format!("connected_ais -> {}", rb_mcp::truncate(&r, 300)));
        let v: serde_json::Value = serde_json::from_str(&r).unwrap_or_default();
        log.push(format!("lists itself: {}", v["clients"].as_array().map(|a| a.iter().any(|x| x["label"] == "Rust Blender" && x["via"] == "lan" && x["calls"].as_u64().unwrap_or(0) >= 5)).unwrap_or(false)));
        Ok(log)
    });
    let mut doc = Doc::new(std::env::temp_dir());
    let mut py = rb_script::PyRuntime::new();
    let start = std::time::Instant::now();
    while !client.is_finished() && start.elapsed().as_secs() < 60 {
        srv.pump(|n, a| rb_script::execute(&mut py, &mut doc, n, a));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    match client.join() {
        Ok(Ok(log)) => {
            for l in &log {
                println!("  {l}");
            }
            let ok = log.iter().any(|l| l.contains("has McpCone: true")) && log.iter().any(|l| l == "auth rejected: true") && log.iter().any(|l| l.contains("[image content]")) && log.iter().any(|l| l == "lists itself: true");
            println!("[{}] MCP server round trip", if ok { "PASS" } else { "FAIL" });
            if ok { 0 } else { 1 }
        }
        Ok(Err(e)) => {
            println!("[FAIL] MCP client error: {e}");
            1
        }
        Err(_) => 1,
    }
}

fn mcp_serve(port: u16) -> i32 {
    let tools = rb_mcp::tool_defs_from_specs(rb_script::tool_specs());
    let srv = rb_mcp::McpServer::start(port, tools, None).expect("start");
    println!("Rust Blender MCP server on http://0.0.0.0:{}/mcp", srv.port);
    let mut doc = Doc::new(PathBuf::from("."));
    let mut py = rb_script::PyRuntime::new();
    loop {
        srv.pump(|n, a| rb_script::execute(&mut py, &mut doc, n, a));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn cloud_cfg(a: &[String]) -> rb_mcp::CloudConfig {
    let g = |i: usize| a.get(i).cloned().filter(|s| !s.is_empty() && s != "-");
    rb_mcp::CloudConfig {
        relay: g(0).unwrap_or(rb_mcp::DEFAULT_RELAY.into()),
        pairing: g(1).unwrap_or_else(|| rb_mcp::cloud::random_token(20)),
        access_key: g(2).unwrap_or_else(|| rb_mcp::cloud::random_token(32)),
        device_secret: g(3).unwrap_or_else(|| rb_mcp::cloud::random_token(32)),
    }
}

/// Headless app connected to the cloud relay (same code path as the phone's "Connect to cloud").
fn cloud_serve(a: &[String]) -> i32 {
    let cfg = cloud_cfg(a);
    let secs: u64 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
    let tools = rb_mcp::tool_defs_from_specs(rb_script::tool_specs());
    println!("public MCP link (Streamable HTTP): {}", cfg.mcp_url());
    println!("legacy SSE link:                   {}", cfg.sse_url());
    let link = rb_mcp::CloudLink::start(cfg, tools);
    let mut doc = Doc::new(PathBuf::from("."));
    let mut py = rb_script::PyRuntime::new();
    let start = std::time::Instant::now();
    let mut last = String::new();
    loop {
        let n = link.pump(|n, a| rb_script::execute(&mut py, &mut doc, n, a));
        let st = link.status.lock().map(|s| format!("{:?}", s.state).split_whitespace().next().unwrap_or("").to_string()).unwrap_or_default();
        if st != last {
            println!("link state: {st}");
            last = st;
        }
        if n > 0 {
            println!("served {n} tool call(s); scene has {} objects", doc.scene.objects.len());
        }
        if secs > 0 && start.elapsed().as_secs() >= secs {
            return 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn cloud_test(relay: String) -> i32 {
    let cfg = cloud_cfg(&[relay]);
    let url = cfg.mcp_url();
    let tools = rb_mcp::tool_defs_from_specs(rb_script::tool_specs());
    // offline first: the link answers with a clear error before the app connects
    let mut c0 = rb_mcp::McpClient::new(&url, "");
    let offline = c0.call_tool("list_objects", json!({}));
    println!("offline call -> {:?}", offline.as_ref().map(|r| rb_mcp::truncate(&r.0, 80)).map_err(|e| rb_mcp::truncate(&e.to_string(), 120)));
    let link = rb_mcp::CloudLink::start(cfg, tools);
    let mut doc = Doc::new(std::env::temp_dir());
    let mut py = rb_script::PyRuntime::new();
    let start = std::time::Instant::now();
    while !link.is_online() && start.elapsed().as_secs() < 120 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    println!("link online: {} after {:.1}s", link.is_online(), start.elapsed().as_secs_f32());
    let u2 = url.clone();
    let client = std::thread::spawn(move || -> Result<Vec<String>, String> {
        let mut log = vec![];
        let mut bad = rb_mcp::McpClient::new(&format!("{}x", u2), "");
        log.push(format!("wrong key rejected: {}", bad.list_tools().is_err()));
        let mut c = rb_mcp::McpClient::new(&u2, "");
        let t = c.list_tools().map_err(|e| e.to_string())?;
        log.push(format!("tools: {}", t.len()));
        let (r, e) = c.call_tool("create_primitive", json!({"type": "cube", "name": "CloudCube"})).map_err(|e| e.to_string())?;
        log.push(format!("create_primitive -> {} err={e}", rb_mcp::truncate(&r, 100)));
        let (r, _) = c.call_tool("list_objects", json!({})).map_err(|e| e.to_string())?;
        log.push(format!("list_objects has CloudCube: {}", r.contains("CloudCube")));
        let (r, _) = c.call_tool("screenshot", json!({"width": 64, "height": 48})).map_err(|e| e.to_string())?;
        log.push(format!("screenshot -> {r}"));
        // 0.4.0: the relay reports this client (pushed to the app over the WebSocket)
        std::thread::sleep(std::time::Duration::from_secs(6));
        let _ = c.call_tool("scene_info", json!({}));
        std::thread::sleep(std::time::Duration::from_secs(1));
        let (r, _) = c.call_tool("connected_ais", json!({})).map_err(|e| e.to_string())?;
        log.push(format!("connected_ais -> {}", rb_mcp::truncate(&r, 400)));
        let v: serde_json::Value = serde_json::from_str(&r).unwrap_or_default();
        log.push(format!("relay lists this client: {}", v["clients"].as_array().map(|a| a.iter().any(|x| x["label"] == "Rust Blender" && x["via"] == "cloud")).unwrap_or(false)));
        Ok(log)
    });
    while !client.is_finished() && start.elapsed().as_secs() < 240 {
        link.pump(|n, a| rb_script::execute(&mut py, &mut doc, n, a));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    match client.join() {
        Ok(Ok(log)) => {
            for l in &log {
                println!("  {l}");
            }
            let ok = log.iter().any(|l| l.contains("has CloudCube: true")) && log.iter().any(|l| l == "wrong key rejected: true") && log.iter().any(|l| l.contains("[image content]"));
            let listed = log.iter().any(|l| l == "relay lists this client: true");
            println!("[{}] connected AIs reported by the relay{}", if listed { "PASS" } else { "FAIL" }, if listed { "" } else { " (needs relay 0.4.0)" });
            let ok = ok && listed;
            println!("[{}] cloud relay round trip via {}", if ok { "PASS" } else { "FAIL" }, url.split("/mcp/").next().unwrap_or(""));
            if ok { 0 } else { 1 }
        }
        Ok(Err(e)) => {
            println!("[FAIL] client error: {e}");
            1
        }
        Err(_) => 1,
    }
}

/// 0.5.0: micro-benchmarks for the heavy kernels. Prints one line per case and a JSON summary.
fn bench(quick: bool) -> i32 {
    let dir = std::env::temp_dir().join("rb_bench");
    let _ = std::fs::create_dir_all(&dir);
    let threads = rayon::current_num_threads();
    let mut results = serde_json::Map::new();
    let mut fails = 0u32;
    let mut time = |name: &str, f: &mut dyn FnMut() -> Result<serde_json::Value, String>| {
        let t = std::time::Instant::now();
        match f() {
            Ok(v) => {
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                println!("{name:<28} {ms:>9.1} ms   {v}");
                results.insert(name.into(), json!({"ms": ms, "info": v}));
            }
            Err(e) => {
                println!("{name:<28} FAILED: {e}");
                fails += 1;
            }
        }
    };
    let run = |d: &mut Doc, c: &str, a: serde_json::Value| rb_core::commands::execute(d, c, &a);
    // 1. voxel remesh of a dense sphere
    let (seg, vox) = if quick { (48, 0.05) } else { (128, 0.02) };
    let mut d = Doc::new(dir.clone());
    let _ = run(&mut d, "create_primitive", json!({"type": "sphere", "name": "S", "segments": seg, "size": 1.0}));
    time(&format!("remesh voxel={vox}"), &mut || run(&mut d, "remesh", json!({"name": "S", "voxel_size": vox})));
    // 2. smoke: per-frame cost of the stable-fluids solver
    let (res, frames) = if quick { (24, 4) } else { (64, 10) };
    let mut d = Doc::new(dir.clone());
    let _ = run(&mut d, "create_primitive", json!({"type": "cube", "name": "Dom", "size": 4.0}));
    let _ = run(&mut d, "create_primitive", json!({"type": "sphere", "name": "Src", "size": 0.6, "location": [0, 0, -1.2]}));
    let _ = run(&mut d, "fluid", json!({"name": "Dom", "action": "domain", "kind": "smoke", "resolution": res}));
    let _ = run(&mut d, "fluid", json!({"name": "Src", "action": "flow", "flow_type": "both"}));
    time(&format!("smoke {res}^3 x{frames} frames"), &mut || run(&mut d, "fluid", json!({"name": "Dom", "action": "bake", "frame_start": 1, "frame_end": frames})));
    // 3. FLIP liquid
    let mut d = Doc::new(dir.clone());
    let _ = run(&mut d, "create_primitive", json!({"type": "cube", "name": "Dom", "size": 4.0}));
    let _ = run(&mut d, "create_primitive", json!({"type": "cube", "name": "Water", "size": 1.5, "location": [-0.8, 0, 0.5]}));
    let _ = run(&mut d, "fluid", json!({"name": "Dom", "action": "domain", "kind": "liquid", "resolution": res}));
    let _ = run(&mut d, "fluid", json!({"name": "Water", "action": "flow", "flow_type": "liquid", "mode": "geometry"}));
    time(&format!("FLIP {res}^3 x{frames} frames"), &mut || run(&mut d, "fluid", json!({"name": "Dom", "action": "bake", "frame_start": 1, "frame_end": frames})));
    // 4. path trace of the startup scene
    let (w, h, spp) = if quick { (160, 120, 8) } else { (640, 480, 32) };
    let mut d = Doc::new(dir.clone());
    let _ = run(&mut d, "create_primitive", json!({"type": "torus", "name": "T", "location": [2, 0, 0]}));
    let p = dir.join("bench_pt.png").display().to_string();
    time(&format!("path trace {w}x{h} {spp}spp"), &mut || run(&mut d, "render", json!({"width": w, "height": h, "engine": "path", "samples": spp, "path": p})).map(|_| json!({"rays_approx": w * h * spp})));
    println!("{}", json!({"version": rb_core::VERSION, "threads": threads, "quick": quick, "results": results}));
    if fails > 0 { 1 } else { 0 }
}
