//! Touch-first egui UI for Rust Blender.
use crate::ios;
use crate::viewport::{self, line, FrameData, LineVertex, OrbitCam, ViewParams, ViewportCallback, ViewportGpu};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2 as EVec2};
use eframe::egui_wgpu;
use glam::{Mat4, Quat, Vec2, Vec3};
use rb_core::anim::{Channel, Interp};
use rb_core::commands::{self, Doc};
use rb_core::mesh::{ek, SelectMode};
use rb_core::modifiers::{Modifier, ModifierEntry};
use rb_core::nodes::{NodeKind, NodeTree};
use rb_core::scene::*;
use rb_core::sculpt::Brush;
use rb_mcp::{AiConfig, CloudLink, CloudState, McpServer, RemoteServer};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

#[path = "app_v3.rs"]
mod v3;
#[path = "app_v4.rs"]
mod v4;
#[path = "app_v5.rs"]
mod v5ui;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Object,
    Edit,
    Sculpt,
    Pose,
    Weight,
    VertexPaint,
    TexturePaint,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    View,
    Select,
    Box,
    Move,
    Rotate,
    Scale,
    Knife,
    /// Grease pencil drawing (0.3.0).
    Draw,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Outliner,
    Object,
    Modifiers,
    Material,
    Uv,
    Rig,
    Anim,
    Particles,
    Physics,
    Scene,
    Roblox,
    Files,
    Script,
    Ai,
    Settings,
    Fx5,
}

const PANELS: [(Panel, &str); 16] = [
    (Panel::Outliner, "Outliner"),
    (Panel::Object, "Object"),
    (Panel::Modifiers, "Modifiers"),
    (Panel::Material, "Material"),
    (Panel::Uv, "UV"),
    (Panel::Rig, "Rig"),
    (Panel::Anim, "Animation"),
    (Panel::Particles, "Particles"),
    (Panel::Physics, "Physics"),
    (Panel::Fx5, "FX / Sim 0.5"),
    (Panel::Scene, "Scene/Render"),
    (Panel::Roblox, "Roblox"),
    (Panel::Files, "Files"),
    (Panel::Script, "Python"),
    (Panel::Ai, "AI Chat"),
    (Panel::Settings, "Settings/MCP"),
];

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)] // settings.json from 0.1.0 lacks the cloud fields; keep everything else it has
pub struct Settings {
    pub mcp_enabled: bool,
    pub mcp_port: u16,
    pub mcp_token: String,
    pub remotes: Vec<RemoteServer>,
    pub ai: AiConfig,
    pub autosave: bool,
    pub ui_scale: f32,
    /// Connect outward to the cloud relay so cloud AIs can use one public MCP link.
    pub cloud_enabled: bool,
    pub cloud_relay: String,
    pub cloud_pairing: String,
    pub cloud_key: String,
    pub cloud_secret: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mcp_enabled: true, mcp_port: 8765, mcp_token: String::new(), remotes: vec![], ai: AiConfig::default(), autosave: true,
            ui_scale: 1.0,
            cloud_enabled: false,
            cloud_relay: rb_mcp::DEFAULT_RELAY.into(),
            cloud_pairing: String::new(),
            cloud_key: String::new(),
            cloud_secret: String::new(),
        }
    }
}

struct DragState {
    start: Pos2,
    before: Scene,
    obj: u64,
}

struct ToolCall {
    name: String,
    args: Value,
    reply: Sender<Result<Value, String>>,
}

enum AiEvent {
    Log(String),
    Done(Result<String, String>, Vec<Value>),
}

pub struct RbApp {
    doc: Doc,
    py: rb_script::PyRuntime,
    cam: OrbitCam,
    mode: Mode,
    sel_mode: SelectMode,
    tool: Tool,
    axis: Option<usize>,
    extend: bool,
    proportional: bool,
    prop_radius: f32,
    snap: bool,
    snap_step: f32,
    /// 0.3.0: what Move snaps to while Snap is on: 0 = increment, 1 = vertex, 2 = face.
    snap_target: u8,
    frame: Arc<Mutex<FrameData>>,
    generation: u64,
    dirty: bool,
    panel: Panel,
    show_panel: bool,
    shading: u32,
    wire: bool,
    xray: bool,
    playing: bool,
    play_accum: f64,
    drag: Option<DragState>,
    box_start: Option<Pos2>,
    knife_start: Option<Pos2>,
    status: String,
    script: String,
    script_out: String,
    console_line: String,
    console_hist: Vec<String>,
    settings: Settings,
    mcp: Option<McpServer>,
    mcp_error: String,
    cloud: Option<CloudLink>,
    cloud_note: String,
    cloud_ai: usize,
    tool_tx: Sender<ToolCall>,
    tool_rx: Receiver<ToolCall>,
    ai_rx: Option<Receiver<AiEvent>>,
    ai_history: Vec<Value>,
    ai_log: Vec<(bool, String)>,
    ai_input: String,
    remote_status: String,
    file_name: String,
    brush: Brush,
    brush_radius: f32,
    brush_strength: f32,
    dyntopo: bool,
    dyntopo_detail: f32,
    paint_color: [f32; 4],
    active_bone: usize,
    last_stroke: Option<Vec3>,
    keyboard: ios::Keyboard,
    autosave_t: f64,
    render_tex: Option<egui::TextureHandle>,
    uv_zoom: f32,
    uv_drag: Option<Pos2>,
    new_remote: RemoteServer,
    loop_cuts: i32,
    op_amount: f32,
    image_versions: HashMap<usize, u64>,
    image_ptrs: HashMap<usize, usize>,
    v3: v3::V3State,
    v4: v4::V4State,
    v5: v5ui::V5State,
}

fn docs_dir() -> PathBuf {
    #[cfg(target_os = "ios")]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        return PathBuf::from(home).join("Documents");
    }
    #[allow(unreachable_code)]
    std::env::var("RB_DOCS").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("rb_documents"))
}

impl RbApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let dir = docs_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Some(rs) = cc.wgpu_render_state.as_ref() {
            let gpu = ViewportGpu::new(&rs.device, rs.target_format);
            rs.renderer.write().callback_resources.insert(gpu);
        }
        let mut style = (*cc.egui_ctx.style()).clone();
        style.spacing.button_padding = EVec2::new(10.0, 8.0);
        style.spacing.item_spacing = EVec2::new(8.0, 8.0);
        style.spacing.interact_size = EVec2::new(44.0, 34.0);
        style.spacing.slider_width = 160.0;
        for (_, f) in style.text_styles.iter_mut() {
            f.size *= 1.15;
        }
        cc.egui_ctx.set_style(style);
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let settings: Settings = std::fs::read(dir.join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut doc = Doc::new(dir.clone());
        // recover autosave if present
        if let Ok(b) = std::fs::read(dir.join("autosave.rblend")) {
            if let Ok(s) = rb_core::project::load(&b) {
                doc.scene = s;
            }
        }
        let (tool_tx, tool_rx) = channel();
        let mut app = RbApp {
            doc,
            py: rb_script::PyRuntime::new(),
            cam: OrbitCam::default(),
            mode: Mode::Object,
            sel_mode: SelectMode::Vertex,
            tool: Tool::Select,
            axis: None,
            extend: false,
            proportional: false,
            prop_radius: 1.0,
            snap: false,
            snap_step: 0.25,
            snap_target: 0,
            frame: Arc::new(Mutex::new(FrameData::default())),
            generation: 1,
            dirty: true,
            panel: Panel::Object,
            show_panel: true,
            shading: 0,
            wire: false,
            xray: false,
            playing: false,
            play_accum: 0.0,
            drag: None,
            box_start: None,
            knife_start: None,
            status: "Welcome to Rust Blender".into(),
            script: "import rb\n\n# make a little tower\nfor i in range(4):\n    c = rb.add('cube', size=1, location=(0, 0, i * 1.1 + 0.5))\n    c.rotate(z=i * 15)\n    c.material(color=(0.2 + i * 0.2, 0.4, 0.9, 1), roughness=0.4)\nprint(len(rb.objects()), 'objects')\n".into(),
            script_out: String::new(),
            console_line: String::new(),
            console_hist: vec![],
            settings,
            mcp: None,
            mcp_error: String::new(),
            cloud: None,
            cloud_note: String::new(),
            cloud_ai: 0,
            tool_tx,
            tool_rx,
            ai_rx: None,
            ai_history: vec![],
            ai_log: vec![],
            ai_input: String::new(),
            remote_status: String::new(),
            file_name: "untitled".into(),
            brush: Brush::Draw,
            brush_radius: 0.5,
            brush_strength: 0.5,
            dyntopo: false,
            dyntopo_detail: 0.15,
            paint_color: [1.0, 0.2, 0.2, 1.0],
            active_bone: 0,
            last_stroke: None,
            keyboard: ios::Keyboard::new(),
            autosave_t: 0.0,
            render_tex: None,
            uv_zoom: 1.0,
            uv_drag: None,
            new_remote: RemoteServer { enabled: true, ..Default::default() },
            loop_cuts: 1,
            op_amount: 0.3,
            image_versions: HashMap::new(),
            image_ptrs: HashMap::new(),
            v3: Default::default(),
            v4: Default::default(),
            v5: Default::default(),
        };
        app.restart_mcp();
        app.restart_cloud();
        app
    }

    fn save_settings(&self) {
        if let Ok(b) = serde_json::to_vec_pretty(&self.settings) {
            let _ = std::fs::write(self.doc.docs_dir.join("settings.json"), b);
        }
    }

    fn restart_mcp(&mut self) {
        self.mcp = None;
        self.mcp_error.clear();
        if !self.settings.mcp_enabled {
            return;
        }
        let tools = rb_mcp::tool_defs_from_specs(rb_script::tool_specs());
        let tok = Some(self.settings.mcp_token.clone()).filter(|t| !t.is_empty());
        match McpServer::start(self.settings.mcp_port, tools, tok) {
            Ok(s) => self.mcp = Some(s),
            Err(e) => self.mcp_error = e.to_string(),
        }
    }

    /// Make sure the pairing id, access key and device secret exist (generated once, kept in settings.json).
    fn ensure_cloud_ids(&mut self) {
        let s = &mut self.settings;
        let mut changed = false;
        if s.cloud_relay.trim().is_empty() {
            s.cloud_relay = rb_mcp::DEFAULT_RELAY.into();
            changed = true;
        }
        if s.cloud_pairing.len() < 8 {
            s.cloud_pairing = rb_mcp::cloud::random_token(20);
            changed = true;
        }
        if s.cloud_key.len() < 16 {
            s.cloud_key = rb_mcp::cloud::random_token(32);
            changed = true;
        }
        if s.cloud_secret.len() < 16 {
            s.cloud_secret = rb_mcp::cloud::random_token(32);
            changed = true;
        }
        if changed {
            self.save_settings();
        }
    }

    fn cloud_config(&self) -> rb_mcp::CloudConfig {
        rb_mcp::CloudConfig {
            relay: self.settings.cloud_relay.trim().trim_end_matches('/').to_string(),
            pairing: self.settings.cloud_pairing.clone(),
            access_key: self.settings.cloud_key.clone(),
            device_secret: self.settings.cloud_secret.clone(),
        }
    }

    fn restart_cloud(&mut self) {
        self.cloud = None; // dropping stops the old link
        if !self.settings.cloud_enabled {
            return;
        }
        self.ensure_cloud_ids();
        let tools = rb_mcp::tool_defs_from_specs(rb_script::tool_specs());
        self.cloud = Some(CloudLink::start(self.cloud_config(), tools));
    }

    fn run_cmd(&mut self, cmd: &str, args: Value) -> Result<Value, String> {
        let r = rb_script::execute(&mut self.py, &mut self.doc, cmd, &args);
        self.dirty = true;
        match &r {
            Ok(_) => self.status = format!("{cmd}: ok"),
            Err(e) => self.status = format!("{cmd}: {e}"),
        }
        r
    }

    fn checkpoint(&mut self, label: &str) {
        self.doc.checkpoint(label);
        self.dirty = true;
    }

    fn active_name(&self) -> Option<String> {
        self.doc.scene.active_object().map(|o| o.name.clone())
    }

    fn active_id(&self) -> Option<u64> {
        self.doc.scene.active
    }

    // ---------------- frame data ----------------
    fn rebuild_frame(&mut self) {
        let sc = &self.doc.scene;
        let ev = rb_core::eval::evaluate(sc, None, true);
        let mut fd = FrameData { generation: self.generation, ..Default::default() };
        viewport::grid_lines(&mut fd.lines, 20, 1.0);
        let active = sc.active;
        for eo in &ev.objects {
            let Some(o) = sc.object(eo.id) else { continue };
            if !o.visible || !sc.collections.get(o.collection).map(|c| c.visible).unwrap_or(true) {
                continue;
            }
            let is_active = Some(o.id) == active;
            let selected = sc.selected.contains(&o.id);
            let editing = is_active && self.mode != Mode::Object && self.mode != Mode::Pose;
            // geometry
            let mesh_for_display = if editing { o.mesh().map(|m| m.with_shape_keys().into_owned()) } else { eo.mesh.clone() };
            if let Some(m) = &mesh_for_display {
                let rm = m.to_render();
                let mut colors: Option<Vec<[f32; 4]>> = None;
                let mut use_vcol = !m.colors.is_empty();
                if editing && self.mode == Mode::Edit {
                    let sf: std::collections::HashSet<usize> = m.selected_faces().into_iter().collect();
                    let mut c = vec![[1.0f32; 4]; m.verts.len()];
                    for (fi, f) in m.faces.iter().enumerate() {
                        if sf.contains(&fi) {
                            for &v in &f.v {
                                c[v as usize] = [1.0, 0.65, 0.35, 1.0];
                            }
                        }
                    }
                    colors = Some(c);
                    use_vcol = true;
                } else if editing && self.mode == Mode::Weight {
                    let b = self.active_bone as u16;
                    colors = Some((0..m.verts.len()).map(|v| heat(rb_core::rig::weight_of(m, v, b))).collect());
                    use_vcol = true;
                }
                let verts = viewport::vertices_from(&rm, colors.as_deref());
                for (slot, idx) in &rm.groups {
                    let mut mat = o.materials.get(*slot as usize).and_then(|&mi| sc.materials.get(mi)).map(rb_core::nodes::resolved).unwrap_or_default();
                    if o.materials.is_empty() && matches!(o.data, ObjectData::GreasePencil(_)) {
                        mat.base_color = [1.0; 4];
                        mat.roughness = 1.0;
                    }
                    let flat = self.mode == Mode::Weight && editing;
                    fd.items.push(viewport::DrawItem {
                        vertices: verts.clone(),
                        indices: idx.clone(),
                        model: eo.world,
                        color: if flat { [1.0; 4] } else { mat.base_color },
                        metallic: mat.metallic,
                        roughness: mat.roughness,
                        emission: if flat { [0.0; 3] } else { (Vec3::from(mat.emission) * mat.emission_strength).to_array() },
                        texture: if flat { None } else { mat.base_color_tex },
                        use_vcol,
                    });
                }
                // wire overlays
                if self.wire || (selected && self.mode == Mode::Object) || editing {
                    let col = if editing { [0.0, 0.0, 0.0, 0.8] } else if is_active { [1.0, 0.6, 0.2, 1.0] } else if selected { [0.9, 0.4, 0.1, 0.9] } else { [0.1, 0.1, 0.1, 0.6] };
                    let base = if editing { m } else { m };
                    if base.verts.len() < 60_000 {
                        for (a, b) in base.edges() {
                            let (pa, pb) = (eo.world.transform_point3(base.verts[a as usize]), eo.world.transform_point3(base.verts[b as usize]));
                            let c = if editing && self.mode == Mode::Edit && base.is_sel(a) && base.is_sel(b) { [1.0, 0.55, 0.1, 1.0] } else if editing && base.seams.contains(&(a, b)) { [0.9, 0.1, 0.1, 1.0] } else { col };
                            line(if self.xray && editing { &mut fd.overlay_lines } else { &mut fd.lines }, pa, pb, c);
                        }
                    }
                }
            }
            // non-mesh gizmos
            let w = eo.world;
            let gcol = if is_active { [1.0, 0.6, 0.2, 1.0] } else if selected { [0.9, 0.4, 0.1, 1.0] } else { [0.05, 0.05, 0.05, 1.0] };
            match &o.data {
                ObjectData::Light(l) => {
                    let p = w.transform_point3(Vec3::ZERO);
                    for k in 0..8 {
                        let a = k as f32 / 8.0 * std::f32::consts::TAU;
                        let d = Vec3::new(a.cos(), a.sin(), 0.0) * 0.3;
                        line(&mut fd.lines, p + d * 0.5, p + d, gcol);
                    }
                    if l.kind != LightKind::Point {
                        line(&mut fd.lines, p, w.transform_point3(Vec3::new(0.0, 0.0, -2.0)), gcol);
                    }
                }
                ObjectData::Camera(_) => {
                    let o0 = w.transform_point3(Vec3::ZERO);
                    let c = [Vec3::new(-0.5, -0.3, -1.0), Vec3::new(0.5, -0.3, -1.0), Vec3::new(0.5, 0.3, -1.0), Vec3::new(-0.5, 0.3, -1.0)].map(|p| w.transform_point3(p));
                    for k in 0..4 {
                        line(&mut fd.lines, o0, c[k], gcol);
                        line(&mut fd.lines, c[k], c[(k + 1) % 4], gcol);
                    }
                    line(&mut fd.lines, w.transform_point3(Vec3::new(-0.2, 0.35, -1.0)), w.transform_point3(Vec3::new(0.0, 0.55, -1.0)), gcol);
                    line(&mut fd.lines, w.transform_point3(Vec3::new(0.2, 0.35, -1.0)), w.transform_point3(Vec3::new(0.0, 0.55, -1.0)), gcol);
                }
                ObjectData::Empty => {
                    let p = w.transform_point3(Vec3::ZERO);
                    for ax in [Vec3::X, Vec3::Y, Vec3::Z] {
                        line(&mut fd.lines, p - ax * 0.5, p + ax * 0.5, gcol);
                    }
                }
                ObjectData::Armature(arm) => {
                    let pm = arm.pose_matrices(&ev.scene.object(o.id).map(|x| x.pose.clone()).unwrap_or_default());
                    for (bi, b) in arm.bones.iter().enumerate() {
                        let h = w.transform_point3(pm[bi].transform_point3(Vec3::ZERO));
                        let t = w.transform_point3(pm[bi].transform_point3(Vec3::new(0.0, b.length(), 0.0)));
                        let c = if self.mode == Mode::Pose && is_active && bi == self.active_bone { [0.3, 0.8, 1.0, 1.0] } else if self.mode == Mode::Weight && bi == self.active_bone { [0.3, 0.8, 1.0, 1.0] } else { [0.85, 0.85, 0.85, 1.0] };
                        let dir = (t - h).normalize_or(Vec3::Z);
                        let side = dir.any_orthonormal_pair();
                        let r = b.length() * 0.1;
                        let mid = h + (t - h) * 0.2;
                        for s in [side.0, -side.0, side.1, -side.1] {
                            line(&mut fd.overlay_lines, h, mid + s * r, c);
                            line(&mut fd.overlay_lines, mid + s * r, t, c);
                        }
                    }
                }
                _ => {}
            }
            // particles preview
            if let Some(ps) = &o.particles {
                let parts = ps.simulate(o.mesh(), w, sc.frame, sc.fps);
                let ico = rb_core::primitives::ico_sphere(1.0, 0);
                let rm = ico.to_render();
                let mut verts = vec![];
                let mut idx = vec![];
                for p in parts.iter().take(3000) {
                    let base = verts.len() as u32;
                    for k in 0..rm.positions.len() {
                        verts.push(viewport::Vertex { pos: (p.pos + rm.positions[k] * p.size).to_array(), nrm: rm.normals[k].to_array(), uv: [0.0, 0.0], col: [1.0; 4] });
                    }
                    for &i in &rm.all_indices() {
                        idx.push(base + i);
                    }
                }
                fd.items.push(viewport::DrawItem { vertices: verts, indices: idx, model: Mat4::IDENTITY, color: ps.color, metallic: 0.0, roughness: 0.6, emission: [ps.color[0] * 0.4, ps.color[1] * 0.4, ps.color[2] * 0.4], texture: None, use_vcol: false });
            }
        }
        // 3D cursor
        let c = sc.cursor;
        for ax in [Vec3::X, Vec3::Y, Vec3::Z] {
            line(&mut fd.overlay_lines, c - ax * 0.15, c + ax * 0.15, [0.9, 0.2, 0.2, 1.0]);
        }
        // images
        for (i, im) in sc.images.iter().enumerate() {
            let ptr = Arc::as_ptr(&im.rgba) as usize;
            let v = self.image_versions.entry(i).or_insert(1);
            if self.image_ptrs.get(&i) != Some(&ptr) {
                *v += 1;
                self.image_ptrs.insert(i, ptr);
            }
            fd.images.push((((i as u64) << 32) | (*v & 0xffff_ffff), im.width, im.height, im.rgba.clone()));
        }
        *self.frame.lock().unwrap() = fd;
    }

    // ---------------- picking ----------------
    fn pick_object(&self, p: Vec2, size: Vec2) -> Option<u64> {
        let (o, d) = self.cam.ray(p, size);
        let ev = rb_core::eval::evaluate(&self.doc.scene, None, true);
        let mut best: Option<(f32, u64)> = None;
        for eo in &ev.objects {
            let Some(ob) = self.doc.scene.object(eo.id) else { continue };
            if !ob.visible {
                continue;
            }
            match &eo.mesh {
                Some(m) => {
                    let inv = eo.world.inverse();
                    let lo = inv.transform_point3(o);
                    let ld = inv.transform_vector3(d);
                    if let Some(h) = rb_core::sculpt::raycast(m, lo, ld) {
                        let wp = eo.world.transform_point3(h.point);
                        let t = wp.distance(o);
                        if best.map(|b| t < b.0).unwrap_or(true) {
                            best = Some((t, eo.id));
                        }
                    }
                }
                None => {
                    let wp = eo.world.transform_point3(Vec3::ZERO);
                    if let Some(sp) = self.cam.project(wp, size) {
                        if sp.distance(p) < 36.0 {
                            let t = wp.distance(o) - 0.01;
                            if best.map(|b| t < b.0).unwrap_or(true) {
                                best = Some((t, eo.id));
                            }
                        }
                    }
                }
            }
        }
        best.map(|b| b.1)
    }

    fn edit_pick(&mut self, p: Vec2, size: Vec2) {
        let Some(id) = self.active_id() else { return };
        let w = self.doc.scene.world_matrix(id);
        let (ro, rd) = self.cam.ray(p, size);
        let inv = w.inverse();
        let (lo, ld) = (inv.transform_point3(ro), inv.transform_vector3(rd));
        let sel_mode = self.sel_mode;
        let extend = self.extend;
        let cam = self.cam;
        let xray = self.xray;
        self.checkpoint("select");
        let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.mesh_mut()) else { return };
        m.fix_arrays();
        let hit = rb_core::sculpt::raycast(m, lo, ld);
        let visible = |q: Vec3| -> bool {
            if xray {
                return true;
            }
            match hit {
                Some(h) => q.distance(lo) <= h.point.distance(lo) + 1e-3 * (1.0 + h.t),
                None => true,
            }
        };
        if !extend {
            m.select_all(false);
        }
        match sel_mode {
            SelectMode::Vertex => {
                let mut best: Option<(f32, usize)> = None;
                for (i, v) in m.verts.iter().enumerate() {
                    if let Some(sp) = cam.project(w.transform_point3(*v), size) {
                        let d = sp.distance(p);
                        if d < 40.0 && visible(*v) && best.map(|b| d < b.0).unwrap_or(true) {
                            best = Some((d, i));
                        }
                    }
                }
                if let Some((_, i)) = best {
                    m.sel[i] = !(extend && m.sel[i]);
                }
            }
            SelectMode::Edge => {
                let mut best: Option<(f32, (u32, u32))> = None;
                for (a, b) in m.edges() {
                    let (pa, pb) = (m.verts[a as usize], m.verts[b as usize]);
                    if let (Some(sa), Some(sb)) = (cam.project(w.transform_point3(pa), size), cam.project(w.transform_point3(pb), size)) {
                        let ab = sb - sa;
                        let t = ((p - sa).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
                        let d = (sa + ab * t).distance(p);
                        if d < 30.0 && visible(pa.lerp(pb, t)) && best.map(|bb| d < bb.0).unwrap_or(true) {
                            best = Some((d, (a, b)));
                        }
                    }
                }
                if let Some((_, (a, b))) = best {
                    let on = !(extend && m.sel[a as usize] && m.sel[b as usize]);
                    m.sel[a as usize] = on;
                    m.sel[b as usize] = on;
                }
            }
            SelectMode::Face => {
                if let Some(h) = hit {
                    let all = m.faces[h.face].v.iter().all(|&v| m.sel[v as usize]);
                    m.select_face(h.face, !(extend && all));
                }
            }
        }
        self.dirty = true;
    }

    fn box_select(&mut self, a: Pos2, b: Pos2, origin: Pos2, size: Vec2) {
        let Some(id) = self.active_id() else { return };
        let w = self.doc.scene.world_matrix(id);
        let r = Rect::from_two_pos(a, b);
        let cam = self.cam;
        let extend = self.extend;
        self.checkpoint("box select");
        if let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.mesh_mut()) {
            m.fix_arrays();
            if !extend {
                m.select_all(false);
            }
            for i in 0..m.verts.len() {
                if let Some(sp) = cam.project(w.transform_point3(m.verts[i]), size) {
                    if r.contains(Pos2::new(origin.x + sp.x, origin.y + sp.y)) {
                        m.sel[i] = true;
                    }
                }
            }
        }
    }

    // ---------------- transform drag ----------------
    fn apply_drag(&mut self, cur: Pos2, size: Vec2, cur_local: Vec2) {
        let Some(d) = &self.drag else { return };
        let delta = Vec2::new(cur.x - d.start.x, cur.y - d.start.y);
        let before = &d.before;
        let id = d.obj;
        let cam = self.cam;
        let view_inv = cam.view().inverse();
        let right = view_inv.transform_vector3(Vec3::X);
        let up = view_inv.transform_vector3(Vec3::Y);
        let fwd = view_inv.transform_vector3(Vec3::NEG_Z);
        let scale = 2.0 * cam.dist * (cam.fov_deg.to_radians() / 2.0).tan() / size.y.max(1.0);
        let mut world_d = (right * delta.x - up * delta.y) * scale;
        if let Some(ax) = self.axis {
            let mut axv = Vec3::ZERO;
            axv[ax] = 1.0;
            // project screen drag onto the axis' screen direction
            let o = cam.project(cam.target, size).unwrap_or_default();
            let e = cam.project(cam.target + axv, size).unwrap_or(o + Vec2::X);
            let sdir = (e - o).normalize_or(Vec2::X);
            let amount = delta.dot(sdir) / (e - o).length().max(1e-3);
            world_d = axv * amount;
        }
        // 0.4.0: rotate / scale snap onto a vertex, edge, edge center or face too
        let start_local = cur_local - delta;
        let mut snap_ang: Option<f32> = None;
        let mut snap_scale: Option<Vec3> = None;
        if self.snap && self.snap_target != 0 && matches!(self.tool, Tool::Rotate | Tool::Scale) {
            if let Some(target) = self.snap_point(before, id, cur_local, size) {
                let pivot = self.drag_pivot(before, id);
                // the point under the finger when the drag started, at the pivot's depth
                let (o, dir) = cam.ray(start_local, size);
                let denom = dir.dot(fwd);
                let from = if denom.abs() > 1e-6 { o + dir * ((pivot - o).dot(fwd) / denom) } else { pivot + right };
                let ax = self.axis.map(|a| { let mut v = Vec3::ZERO; v[a] = 1.0; v }).unwrap_or(-fwd);
                if self.tool == Tool::Rotate {
                    snap_ang = Some(rb_core::snapping::rotation_to(pivot, ax, from, target).to_degrees());
                } else {
                    snap_scale = Some(rb_core::snapping::scale_to(pivot, from, target, self.axis));
                }
            }
        }
        if self.snap && self.snap_target != 0 && self.tool == Tool::Move {
            // vertex / edge / face snapping: move the selection pivot onto the target under the finger
            if let Some(target) = self.snap_point(before, id, cur_local, size) {
                let pivot = self.drag_pivot(before, id);
                let mut wd = target - pivot;
                if let Some(ax) = self.axis {
                    let mut axv = Vec3::ZERO;
                    axv[ax] = 1.0;
                    wd = axv * wd.dot(axv);
                }
                world_d = wd;
            }
        } else if self.snap {
            world_d = (world_d / self.snap_step).round() * self.snap_step;
        }
        let mut ang = delta.x * 0.5f32;
        if self.snap {
            ang = (ang / 15.0).round() * 15.0;
        }
        if let Some(a) = snap_ang {
            ang = a;
        }
        let rot_axis = self.axis.map(|a| { let mut v = Vec3::ZERO; v[a] = 1.0; v }).unwrap_or(-fwd);
        let mut sfac = (delta.x * 0.01).exp();
        if self.snap {
            sfac = (sfac * 10.0).round() / 10.0;
        }
        let svec = match (snap_scale, self.axis) {
            (Some(v), _) => v,
            (None, Some(a)) => {
                let mut v = Vec3::ONE;
                v[a] = sfac;
                v
            }
            (None, None) => Vec3::splat(sfac),
        };
        let tool = self.tool;
        let mode = self.mode;
        let prop = if self.proportional { Some((self.prop_radius, rb_core::ops::Falloff::Smooth)) } else { None };
        let bone = self.active_bone;
        let mut scene = before.clone();
        match mode {
            Mode::Object => {
                let ids: Vec<u64> = if before.selected.contains(&id) { before.selected.clone() } else { vec![id] };
                for oid in ids {
                    let pw = scene.object(oid).and_then(|o| o.parent).map(|p| before.world_matrix(p)).unwrap_or(Mat4::IDENTITY);
                    let o = scene.object_mut(oid).unwrap();
                    match tool {
                        Tool::Move => o.xf.loc += pw.inverse().transform_vector3(world_d),
                        Tool::Rotate => {
                            let q = Quat::from_axis_angle(rot_axis.normalize_or(Vec3::Z), ang.to_radians());
                            o.xf.rot = quat_to_euler(q * o.xf.quat());
                        }
                        Tool::Scale => o.xf.scale *= svec,
                        _ => {}
                    }
                }
            }
            Mode::Edit => {
                let w = before.world_matrix(id);
                let inv = w.inverse();
                if let Some(m) = scene.object_mut(id).and_then(|o| o.mesh_mut()) {
                    let c = rb_core::ops::selection_center(m);
                    let xf = match tool {
                        Tool::Move => Mat4::from_translation(inv.transform_vector3(world_d)),
                        Tool::Rotate => {
                            let la = inv.transform_vector3(rot_axis).normalize_or(Vec3::Z);
                            Mat4::from_translation(c) * Mat4::from_quat(Quat::from_axis_angle(la, ang.to_radians())) * Mat4::from_translation(-c)
                        }
                        Tool::Scale => Mat4::from_translation(c) * Mat4::from_scale(svec) * Mat4::from_translation(-c),
                        _ => Mat4::IDENTITY,
                    };
                    rb_core::ops::transform_selection(m, xf, prop);
                }
            }
            Mode::Pose => {
                let aw = before.world_matrix(id);
                if let Some(o) = scene.object_mut(id) {
                    if let Some(arm) = o.armature().cloned() {
                        if bone < arm.bones.len() {
                            o.pose.resize(arm.bones.len(), Transform::default());
                            let g = arm.pose_matrices(&o.pose);
                            let (_, bq, _) = (aw * g[bone]).to_scale_rotation_translation();
                            match tool {
                                Tool::Rotate => {
                                    let la = bq.inverse() * rot_axis.normalize_or(Vec3::Z);
                                    let q = o.pose[bone].quat() * Quat::from_axis_angle(la.normalize_or(Vec3::Z), ang.to_radians());
                                    o.pose[bone].rot = quat_to_euler(q);
                                }
                                Tool::Move => o.pose[bone].loc += bq.inverse() * world_d,
                                Tool::Scale => o.pose[bone].scale *= svec,
                                _ => {}
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        self.doc.scene = scene;
        self.dirty = true;
    }

    /// World-space pivot of what a drag moves: the selected vertices' center in Edit mode,
    /// otherwise the active object's origin.
    fn drag_pivot(&self, before: &Scene, id: u64) -> Vec3 {
        let w = before.world_matrix(id);
        if self.mode == Mode::Edit {
            if let Some(m) = before.object(id).and_then(|o| o.mesh()) {
                if m.sel.iter().any(|&s| s) {
                    return w.transform_point3(rb_core::ops::selection_center(m));
                }
            }
        }
        w.transform_point3(Vec3::ZERO)
    }

    /// Snapping target under the screen point `p` (viewport-local), from the scene as it was when the
    /// drag started: vertex, edge (closest point), edge center (within 24 px) or face (ray hit) of
    /// other objects, plus the edited mesh's unselected part (rb_core::snapping, 0.4.0).
    fn snap_point(&self, before: &Scene, id: u64, p: Vec2, size: Vec2) -> Option<Vec3> {
        let cam = self.cam;
        let owned = self.snap_meshes(before, id);
        let meshes: Vec<(Mat4, &rb_core::mesh::Mesh)> = owned.iter().map(|(w, m)| (*w, m)).collect();
        let project = |q: Vec3| cam.project(q, size);
        rb_core::snapping::find(&meshes, self.snap_kind(), p, cam.ray(p, size), &project, 24.0)
    }

    // ---------------- brushes ----------------
    fn brush_at(&mut self, p: Vec2, size: Vec2) {
        let Some(id) = self.active_id() else { return };
        let w = self.doc.scene.world_matrix(id);
        let (ro, rd) = self.cam.ray(p, size);
        let inv = w.inverse();
        let (lo, ld) = (inv.transform_point3(ro), inv.transform_vector3(rd).normalize_or(Vec3::NEG_Z));
        let mode = self.mode;
        let brush = self.brush;
        let (radius, strength) = (self.brush_radius, self.brush_strength);
        let color = self.paint_color;
        let bone = self.active_bone as u16;
        let dyn_detail = if self.dyntopo { Some(self.dyntopo_detail) } else { None };
        let last = self.last_stroke;
        let use5 = self.v5.brush5.is_some();
        // texture paint needs material image
        if mode == Mode::TexturePaint {
            let tex = self.ensure_paint_texture(id);
            let sc = &mut self.doc.scene;
            let m = sc.object(id).and_then(|o| o.mesh()).cloned();
            if let (Some(m), Some(ti)) = (m, tex) {
                if let Some(h) = rb_core::sculpt::raycast(&m, lo, ld) {
                    let img = &mut sc.images[ti];
                    let rpx = radius * img.width as f32 * 0.05;
                    rb_core::sculpt::texture_paint(&m, &h, img, rpx, color, strength);
                    self.dirty = true;
                }
            }
            return;
        }
        let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.mesh_mut()) else { return };
        let Some(hit) = rb_core::sculpt::raycast(m, lo, ld) else { return };
        match mode {
            Mode::Sculpt if use5 => {
                let delta = last.map(|l| hit.point - l).unwrap_or(Vec3::ZERO);
                let _ = m;
                self.sculpt5_dab(id, hit.point, delta, ld, last.is_none());
            }
            Mode::Sculpt => {
                if let Some(d) = dyn_detail {
                    rb_core::sculpt::dyntopo(m, hit.point, radius, d, 300);
                }
                let delta = last.map(|l| hit.point - l).unwrap_or(Vec3::ZERO);
                rb_core::sculpt::sculpt_dab(m, &rb_core::sculpt::Stroke { brush, center: if brush == Brush::Grab { last.unwrap_or(hit.point) } else { hit.point }, radius, strength, delta, invert: self.extend, view_dir: ld });
            }
            Mode::Weight => {
                rb_core::rig::paint_weight(m, bone, hit.point, radius, strength * 0.3, self.extend);
            }
            Mode::VertexPaint => {
                rb_core::sculpt::vertex_paint(m, hit.point, radius, color, strength);
            }
            _ => {}
        }
        self.last_stroke = Some(hit.point);
        self.dirty = true;
    }

    fn ensure_paint_texture(&mut self, id: u64) -> Option<usize> {
        let sc = &mut self.doc.scene;
        let mi = sc.object(id)?.materials.first().copied();
        let mi = match mi {
            Some(m) if m != 0 => m,
            _ => {
                let name = format!("{}Paint", sc.object(id)?.name);
                let m = sc.add_material(Material { name, base_color: [1.0; 4], ..Default::default() });
                let o = sc.object_mut(id)?;
                if o.materials.is_empty() {
                    o.materials.push(m);
                } else {
                    o.materials[0] = m;
                }
                m
            }
        };
        if let Some(t) = sc.materials[mi].base_color_tex {
            return Some(t);
        }
        let name = format!("{}_paint", sc.object(id)?.name);
        sc.images.push(ImageTex::new_blank(&name, 512, 512, [230, 230, 230, 255]));
        let ti = sc.images.len() - 1;
        sc.materials[mi].base_color_tex = Some(ti);
        sc.materials[mi].base_color = [1.0; 4];
        if let Some(m) = sc.object_mut(id).and_then(|o| o.mesh_mut()) {
            if m.faces.iter().all(|f| f.uv.iter().all(|u| *u == glam::Vec2::ZERO)) {
                rb_core::uv::smart_project(m, 66.0, 0.02);
            }
        }
        Some(ti)
    }

    // ---------------- AI ----------------
    fn start_ai(&mut self, text: String) {
        if self.ai_rx.is_some() || text.trim().is_empty() {
            return;
        }
        self.ai_log.push((true, text.clone()));
        self.ai_history.push(json!({"role": "user", "content": text}));
        let cfg = self.settings.ai.clone();
        let mut history = self.ai_history.clone();
        let local: Vec<rb_mcp::ToolDef> = rb_mcp::tool_defs_from_specs(rb_script::tool_specs());
        let remotes: Vec<RemoteServer> = self.settings.remotes.iter().filter(|r| r.enabled).cloned().collect();
        let tool_tx = self.tool_tx.clone();
        let (etx, erx) = channel();
        self.ai_rx = Some(erx);
        std::thread::spawn(move || {
            let mut tools: Vec<Value> = local.iter().filter(|t| t.name != "screenshot").map(|t| t.to_openai("")).collect();
            let mut clients: HashMap<String, rb_mcp::McpClient> = HashMap::new();
            for r in &remotes {
                let mut c = rb_mcp::McpClient::new(&r.url, &r.token);
                match c.list_tools() {
                    Ok(ts) => {
                        let prefix = format!("mcp_{}__", sanitize(&r.name));
                        for t in ts.iter().take(64) {
                            tools.push(t.to_openai(&prefix));
                        }
                        clients.insert(prefix, c);
                    }
                    Err(e) => {
                        let _ = etx.send(AiEvent::Log(format!("remote {} unavailable: {e}", r.name)));
                    }
                }
            }
            let etx2 = etx.clone();
            let mut exec = |name: &str, args: Value| -> Result<Value, String> {
                for (prefix, c) in clients.iter_mut() {
                    if let Some(t) = name.strip_prefix(prefix.as_str()) {
                        return c.call_tool(t, args).map(|(txt, err)| json!({"text": txt, "isError": err})).map_err(|e| e.to_string());
                    }
                }
                let (rtx, rrx) = channel();
                tool_tx.send(ToolCall { name: name.to_string(), args, reply: rtx }).map_err(|_| "app closed".to_string())?;
                rrx.recv().map_err(|_| "app closed".to_string())?
            };
            let mut on_event = |s: String| {
                let _ = etx2.send(AiEvent::Log(s));
            };
            let r = rb_mcp::run_agent(&cfg, &mut history, &tools, &mut exec, 16, &mut on_event).map_err(|e| e.to_string());
            let _ = etx.send(AiEvent::Done(r, history));
        });
    }

    fn pump_background(&mut self) {
        // MCP server requests
        if let Some(srv) = self.mcp.take() {
            let mut n = 0;
            while let Ok(r) = srv.requests.try_recv() {
                self.doc.viewport_view = Some(self.cam.view());
                let out = self.exec_tool(&r.name, &r.args);
                let _ = r.reply.send(out);
                n += 1;
            }
            if n > 0 {
                self.dirty = true;
                self.status = format!("MCP: ran {n} tool call(s)");
            }
            self.mcp = Some(srv);
        }
        // cloud relay requests (same tools as the LAN server)
        if let Some(link) = self.cloud.take() {
            let mut n = 0;
            while let Ok(r) = link.requests.try_recv() {
                self.doc.viewport_view = Some(self.cam.view());
                let out = self.exec_tool(&r.name, &r.args);
                let _ = r.reply.send(out);
                n += 1;
            }
            if n > 0 {
                self.dirty = true;
                self.status = format!("Cloud MCP: ran {n} tool call(s)");
            }
            self.cloud = Some(link);
        }
        // AI tool calls
        self.pump_v4();
        while let Ok(c) = self.tool_rx.try_recv() {
            self.doc.viewport_view = Some(self.cam.view());
            let out = self.exec_tool(&c.name, &c.args);
            let _ = c.reply.send(out);
            self.dirty = true;
        }
        if let Some(rx) = &self.ai_rx {
            let mut done = false;
            while let Ok(e) = rx.try_recv() {
                match e {
                    AiEvent::Log(s) => self.ai_log.push((false, s)),
                    AiEvent::Done(r, h) => {
                        match r {
                            Ok(t) => self.ai_log.push((false, t)),
                            Err(e) => self.ai_log.push((false, format!("Error: {e}"))),
                        }
                        self.ai_history = h;
                        done = true;
                    }
                }
            }
            if done {
                self.ai_rx = None;
            }
        }
    }

    // ---------------- actions ----------------
    fn set_mode(&mut self, m: Mode) {
        if m == self.mode {
            return;
        }
        let kind = self.doc.scene.active_object().map(|o| o.data.kind());
        let ok = match m {
            Mode::Object => true,
            Mode::Pose => kind == Some("ARMATURE"),
            _ => kind == Some("MESH"),
        };
        if !ok {
            self.status = format!("{m:?} mode needs a {} as the active object", if m == Mode::Pose { "armature" } else { "mesh" });
            return;
        }
        self.mode = m;
        self.tool = match m {
            Mode::Object | Mode::Edit | Mode::Pose => Tool::Select,
            _ => Tool::View,
        };
        if matches!(m, Mode::Sculpt | Mode::Weight | Mode::VertexPaint | Mode::TexturePaint) {
            self.tool = Tool::Select; // drag paints
        }
        self.dirty = true;
    }

    fn frame_selected(&mut self) {
        let sc = &self.doc.scene;
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        let ids: Vec<u64> = if sc.selected.is_empty() { sc.objects.iter().map(|o| o.id).collect() } else { sc.selected.clone() };
        for id in ids {
            let w = sc.world_matrix(id);
            match sc.object(id).and_then(|o| o.mesh()) {
                Some(m) => {
                    let only_sel = self.mode == Mode::Edit && m.sel.iter().any(|&s| s);
                    for (i, v) in m.verts.iter().enumerate() {
                        if !only_sel || m.sel[i] {
                            let p = w.transform_point3(*v);
                            lo = lo.min(p);
                            hi = hi.max(p);
                        }
                    }
                }
                None => {
                    let p = w.transform_point3(Vec3::ZERO);
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        if lo.x <= hi.x {
            self.cam.target = (lo + hi) * 0.5;
            self.cam.dist = ((hi - lo).length() * 1.6).max(1.0);
        }
    }

    fn autosave(&mut self, now: f64) {
        if !self.settings.autosave || !self.doc.dirty || now - self.autosave_t < 60.0 {
            return;
        }
        self.autosave_t = now;
        if let Ok(b) = rb_core::project::save(&self.doc.scene) {
            let _ = std::fs::write(self.doc.docs_dir.join("autosave.rblend"), b);
        }
    }
}

thread_local! {
    static GN_EDIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static GN_SHOWN: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn heat(w: f32) -> [f32; 4] {
    let w = w.clamp(0.0, 1.0);
    if w < 0.5 {
        [0.0, w * 2.0, 1.0 - w * 2.0, 1.0]
    } else {
        [(w - 0.5) * 2.0, 1.0 - (w - 0.5) * 2.0, 0.0, 1.0]
    }
}

pub fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

fn big(ui: &mut egui::Ui, label: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Button::new(label).min_size(EVec2::new(48.0, 40.0)))
}
fn toggle_btn(ui: &mut egui::Ui, on: bool, label: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(label).color(if on { Color32::BLACK } else { Color32::LIGHT_GRAY })).fill(if on { Color32::from_rgb(240, 150, 60) } else { Color32::from_gray(50) }).min_size(EVec2::new(48.0, 40.0)))
}
fn vec3_edit(ui: &mut egui::Ui, v: &mut Vec3, speed: f32) -> bool {
    let mut ch = false;
    ui.horizontal(|ui| {
        for (k, l) in ["X", "Y", "Z"].iter().enumerate() {
            ui.label(*l);
            ch |= ui.add(egui::DragValue::new(&mut v[k]).speed(speed).max_decimals(3)).changed();
        }
    });
    ch
}

impl eframe::App for RbApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let want = ctx.wants_keyboard_input();
        self.keyboard.update(want, &mut raw.events);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        let dt = ctx.input(|i| i.stable_dt) as f64;
        self.pump_background();
        if self.playing {
            self.play_accum += dt * self.doc.scene.fps as f64;
            if self.play_accum >= 1.0 {
                let steps = self.play_accum.floor();
                self.play_accum -= steps;
                let sc = &mut self.doc.scene;
                let mut f = sc.frame + steps as f32;
                if f > sc.frame_end as f32 {
                    f = sc.frame_start as f32;
                }
                sc.frame = f;
                rb_core::anim::evaluate(sc, f);
                self.dirty = true;
            }
            ctx.request_repaint();
        }
        if self.mcp.is_some() || self.cloud.is_some() || self.ai_rx.is_some() || self.v4.rs_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.autosave(now);
        let (top, left, bottom, right) = ios::insets();
        let portrait = ctx.screen_rect().height() > ctx.screen_rect().width();

        // ---- top bar ----
        egui::TopBottomPanel::top("top").frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin { left: (left + 6.0) as i8, right: (right + 6.0) as i8, top: (top + 4.0).min(127.0) as i8, bottom: 4 })).show(ctx, |ui| {
            egui::ScrollArea::horizontal().id_salt("topscroll").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Rust Blender").strong().color(Color32::from_rgb(240, 150, 60)));
                    self.ai_badge(ui);
                    egui::ComboBox::from_id_salt("mode").selected_text(format!("{:?}", self.mode)).width(130.0).show_ui(ui, |ui| {
                        for m in [Mode::Object, Mode::Edit, Mode::Sculpt, Mode::Pose, Mode::Weight, Mode::VertexPaint, Mode::TexturePaint] {
                            if ui.selectable_label(self.mode == m, format!("{m:?}")).clicked() {
                                self.set_mode(m);
                            }
                        }
                    });
                    if big(ui, "↶").on_hover_text("Undo").clicked() {
                        if let Some(l) = self.doc.history.undo(&mut self.doc.scene) {
                            self.status = format!("Undo {l}");
                        }
                        self.dirty = true;
                    }
                    if big(ui, "↷").on_hover_text("Redo").clicked() {
                        if let Some(l) = self.doc.history.redo(&mut self.doc.scene) {
                            self.status = format!("Redo {l}");
                        }
                        self.dirty = true;
                    }
                    egui::ComboBox::from_id_salt("shade").selected_text(["Solid", "Material", "Flat"][self.shading as usize]).width(100.0).show_ui(ui, |ui| {
                        for (i, n) in ["Solid", "Material", "Flat"].iter().enumerate() {
                            ui.selectable_value(&mut self.shading, i as u32, *n);
                        }
                    });
                    if toggle_btn(ui, self.wire, "Wire").clicked() {
                        self.wire = !self.wire;
                        self.dirty = true;
                    }
                    if toggle_btn(ui, self.xray, "X-ray").clicked() {
                        self.xray = !self.xray;
                        self.dirty = true;
                    }
                    if big(ui, "⌖").on_hover_text("Frame selected").clicked() {
                        self.frame_selected();
                    }
                    egui::ComboBox::from_id_salt("viewmenu").selected_text("View").width(80.0).show_ui(ui, |ui| {
                        for (n, yaw, pitch) in [("Front", 0.0, 0.0), ("Back", std::f32::consts::PI, 0.0), ("Right", std::f32::consts::FRAC_PI_2, 0.0), ("Left", -std::f32::consts::FRAC_PI_2, 0.0), ("Top", 0.0, 1.5699), ("Bottom", 0.0, -1.5699)] {
                            if ui.button(n).clicked() {
                                self.cam.yaw = yaw;
                                self.cam.pitch = pitch;
                            }
                        }
                        if ui.button(if self.cam.ortho { "Perspective" } else { "Orthographic" }).clicked() {
                            self.cam.ortho = !self.cam.ortho;
                        }
                    });
                    if toggle_btn(ui, self.show_panel, "☰ Panels").clicked() {
                        self.show_panel = !self.show_panel;
                    }
                });
            });
        });

        // ---- bottom: status + toolbar + timeline ----
        egui::TopBottomPanel::bottom("bottom").frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin { left: (left + 6.0) as i8, right: (right + 6.0) as i8, top: 4, bottom: (bottom + 4.0).min(127.0) as i8 })).show(ctx, |ui| {
            self.timeline_ui(ui);
            egui::ScrollArea::horizontal().id_salt("toolscroll").show(ui, |ui| {
                ui.horizontal(|ui| self.toolbar_ui(ui));
            });
            ui.horizontal(|ui| {
                ui.small(&self.status);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tris = self.doc.scene.total_tris();
                    ui.small(format!("{} objects · {} tris · frame {}", self.doc.scene.objects.len(), tris, self.doc.scene.frame));
                });
            });
        });

        // ---- properties panel ----
        if self.show_panel {
            let render = |app: &mut RbApp, ui: &mut egui::Ui| {
                egui::ScrollArea::horizontal().id_salt("tabs").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (p, n) in PANELS {
                            if ui.selectable_label(app.panel == p, n).clicked() {
                                app.panel = p;
                            }
                        }
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical().id_salt("panelbody").auto_shrink([false, false]).show(ui, |ui| app.panel_ui(ui, ctx));
            };
            if portrait {
                egui::TopBottomPanel::bottom("props").resizable(true).default_height(ctx.screen_rect().height() * 0.38).min_height(120.0).show(ctx, |ui| render(self, ui));
            } else {
                egui::SidePanel::right("props").resizable(true).default_width((ctx.screen_rect().width() * 0.36).min(480.0)).min_width(220.0).show(ctx, |ui| render(self, ui));
            }
        }

        // ---- viewport ----
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| self.viewport_ui(ui, ctx));
    }
}

impl RbApp {
    fn timeline_ui(&mut self, ui: &mut egui::Ui) {
        let show = matches!(self.panel, Panel::Anim) || self.doc.scene.objects.iter().any(|o| o.anim.action.is_some() || o.particles.is_some());
        if !show {
            return;
        }
        ui.horizontal(|ui| {
            if big(ui, if self.playing { "⏸" } else { "▶" }).clicked() {
                self.playing = !self.playing;
            }
            if big(ui, "⏮").clicked() {
                let f = self.doc.scene.frame_start as f32;
                let _ = self.run_cmd("set_frame", json!({"frame": f}));
            }
            let (fs, fe) = (self.doc.scene.frame_start as f32, self.doc.scene.frame_end as f32);
            let mut f = self.doc.scene.frame;
            let resp = ui.add(egui::Slider::new(&mut f, fs..=fe).step_by(1.0).text("frame"));
            // keyframe markers
            if let Some(a) = self.doc.scene.active_object().and_then(|o| o.anim.action).and_then(|a| self.doc.scene.actions.get(a)) {
                let r = resp.rect;
                let w = ui.spacing().slider_width;
                for k in a.key_frames() {
                    let t = ((k - fs) / (fe - fs).max(1.0)).clamp(0.0, 1.0);
                    let x = r.left() + 6.0 + t * (w - 12.0);
                    ui.painter().circle_filled(Pos2::new(x, r.bottom() - 2.0), 3.0, Color32::YELLOW);
                }
            }
            if resp.changed() {
                self.doc.scene.frame = f;
                rb_core::anim::evaluate(&mut self.doc.scene, f);
                self.dirty = true;
            }
            if big(ui, "◆ Key").on_hover_text("Insert keyframe (location, rotation, scale)").clicked() {
                if let Some(n) = self.active_name() {
                    let mut a = json!({"name": n, "frame": self.doc.scene.frame});
                    if self.mode == Mode::Pose {
                        if let Some(b) = self.doc.scene.active_object().and_then(|o| o.armature()).and_then(|ar| ar.bones.get(self.active_bone)) {
                            a["bone"] = json!(b.name);
                        }
                    }
                    let _ = self.run_cmd("add_keyframe", a);
                }
            }
        });
    }

    fn toolbar_ui(&mut self, ui: &mut egui::Ui) {
        let tools: &[(Tool, &str)] = &[(Tool::View, "✋ View"), (Tool::Select, "☝ Select"), (Tool::Box, "▭ Box"), (Tool::Move, "✥ Move"), (Tool::Rotate, "⟳ Rotate"), (Tool::Scale, "⤢ Scale")];
        match self.mode {
            Mode::Object | Mode::Edit | Mode::Pose => {
                for (t, n) in tools {
                    if *t == Tool::Box && self.mode != Mode::Edit {
                        continue;
                    }
                    if toggle_btn(ui, self.tool == *t, n).clicked() {
                        self.tool = *t;
                    }
                }
                if self.mode == Mode::Edit && self.tool == Tool::Knife && ui.button(if self.v4.knife_free { "〰 Freehand" } else { "／ Straight" }).on_hover_text("Knife: cut along the path you draw, or a straight line").clicked() {
                    self.v4.knife_free = !self.v4.knife_free;
                }
                if self.mode == Mode::Edit && toggle_btn(ui, self.tool == Tool::Knife, "✂ Knife").clicked() {
                    self.tool = Tool::Knife;
                }
                if self.mode == Mode::Object && self.is_gp_active() && toggle_btn(ui, self.tool == Tool::Draw, "✏ Draw").clicked() {
                    self.tool = Tool::Draw;
                }
                ui.separator();
                for (k, n) in ["X", "Y", "Z"].iter().enumerate() {
                    if toggle_btn(ui, self.axis == Some(k), n).clicked() {
                        self.axis = if self.axis == Some(k) { None } else { Some(k) };
                    }
                }
                if toggle_btn(ui, self.snap, "🧲 Snap").clicked() {
                    self.snap = !self.snap;
                }
                if self.snap {
                    let label = self.snap_kind().label();
                    if ui.button(format!("to {label}")).on_hover_text("What Move, Rotate and Scale snap to").clicked() {
                        self.snap_target = (self.snap_target + 1) % rb_core::snapping::SnapTarget::ALL.len() as u8;
                    }
                }
                if toggle_btn(ui, self.extend, "+ Extend").clicked() {
                    self.extend = !self.extend;
                }
            }
            _ => {
                if toggle_btn(ui, self.tool == Tool::View, "✋ Orbit").clicked() {
                    self.tool = if self.tool == Tool::View { Tool::Select } else { Tool::View };
                }
                if toggle_btn(ui, self.extend, "− Invert").clicked() {
                    self.extend = !self.extend;
                }
            }
        }
        ui.separator();
        match self.mode {
            Mode::Object => {
                egui::ComboBox::from_id_salt("addmenu").selected_text("＋ Add").width(90.0).show_ui(ui, |ui| {
                    for p in ["cube", "sphere", "ico_sphere", "cylinder", "cone", "torus", "plane", "grid"] {
                        if ui.button(p).clicked() {
                            let _ = self.run_cmd("create_primitive", json!({"type": p}));
                        }
                    }
                    ui.separator();
                    if ui.button("Grease pencil").clicked() {
                        let c = self.doc.scene.cursor;
                        if self.run_cmd("grease_pencil", json!({"action": "add", "name": "Stroke", "location": c.to_array()})).is_ok() {
                            self.tool = Tool::Draw;
                            self.v3.gp_points.clear();
                        }
                    }
                    if ui.button("Point light").clicked() {
                        let _ = self.run_cmd("add_light", json!({"type": "point", "location": self.doc.scene.cursor.to_array()}));
                    }
                    if ui.button("Sun").clicked() {
                        let _ = self.run_cmd("add_light", json!({"type": "sun", "location": [0, 0, 6]}));
                    }
                    if ui.button("Camera").clicked() {
                        let _ = self.run_cmd("add_camera", json!({}));
                    }
                    if ui.button("Empty").clicked() {
                        self.checkpoint("add empty");
                        let id = self.doc.scene.add_object("Empty", ObjectData::Empty);
                        self.doc.scene.object_mut(id).unwrap().xf.loc = self.doc.scene.cursor;
                    }
                    if ui.button("Bezier curve").clicked() {
                        let _ = self.run_cmd("add_curve", json!({"points": [[-2, 0, 0], [-1, 1, 0.5], [1, -1, 0.5], [2, 0, 0]], "bevel_depth": 0.1}));
                    }
                    if ui.button("Text").clicked() {
                        let _ = self.run_cmd("add_text", json!({"text": "HELLO", "size": 1.0, "extrude": 0.15}));
                    }
                    if ui.button("Armature (1 bone)").clicked() {
                        let _ = self.run_cmd("add_armature", json!({"bones": [{"name": "Bone", "head": [0, 0, 0], "tail": [0, 0, 1]}]}));
                    }
                    if ui.button("R15 rig (Roblox)").clicked() {
                        let _ = self.run_cmd("add_r15_rig", json!({}));
                    }
                });
                if big(ui, "⧉ Dup").clicked() {
                    if let Some(n) = self.active_name() {
                        let _ = self.run_cmd("duplicate_object", json!({"name": n}));
                    }
                }
                if big(ui, "🗑 Del").clicked() {
                    let ids = self.doc.scene.selected.clone();
                    self.checkpoint("delete");
                    for id in ids {
                        self.doc.scene.remove_object(id);
                    }
                }
                if big(ui, "Smooth").clicked() {
                    self.shade_selected(true);
                }
                if big(ui, "Flat").clicked() {
                    self.shade_selected(false);
                }
                if big(ui, "Join").on_hover_text("Join selected meshes into the active one").clicked() {
                    self.join_selected();
                }
            }
            Mode::Edit => self.edit_toolbar(ui),
            Mode::Sculpt => {
                for (b, n) in [(Brush::Draw, "Draw"), (Brush::Smooth, "Smooth"), (Brush::Grab, "Grab"), (Brush::Inflate, "Inflate"), (Brush::Crease, "Crease"), (Brush::Flatten, "Flatten")] {
                    if toggle_btn(ui, self.brush == b, n).clicked() {
                        self.brush = b;
                    }
                }
                ui.add(egui::Slider::new(&mut self.brush_radius, 0.02..=3.0).text("radius"));
                ui.add(egui::Slider::new(&mut self.brush_strength, 0.01..=1.0).text("strength"));
                if toggle_btn(ui, self.dyntopo, "Dyntopo").clicked() {
                    self.dyntopo = !self.dyntopo;
                }
                if self.dyntopo {
                    ui.add(egui::Slider::new(&mut self.dyntopo_detail, 0.02..=1.0).text("detail"));
                }
                self.sculpt5_toolbar(ui);
            }
            Mode::Weight | Mode::VertexPaint | Mode::TexturePaint => {
                ui.add(egui::Slider::new(&mut self.brush_radius, 0.02..=3.0).text("radius"));
                ui.add(egui::Slider::new(&mut self.brush_strength, 0.01..=1.0).text("strength"));
                if self.mode != Mode::Weight {
                    ui.color_edit_button_rgba_unmultiplied(&mut self.paint_color);
                } else {
                    let bones: Vec<String> = self.weight_bones();
                    egui::ComboBox::from_id_salt("wbone").selected_text(bones.get(self.active_bone).cloned().unwrap_or("(no armature)".into())).show_ui(ui, |ui| {
                        for (i, b) in bones.iter().enumerate() {
                            if ui.selectable_label(i == self.active_bone, b).clicked() {
                                self.active_bone = i;
                                self.dirty = true;
                            }
                        }
                    });
                }
            }
            Mode::Pose => {
                let bones: Vec<String> = self.doc.scene.active_object().and_then(|o| o.armature()).map(|a| a.bones.iter().map(|b| b.name.clone()).collect()).unwrap_or_default();
                egui::ComboBox::from_id_salt("pbone").selected_text(bones.get(self.active_bone).cloned().unwrap_or_default()).show_ui(ui, |ui| {
                    for (i, b) in bones.iter().enumerate() {
                        if ui.selectable_label(i == self.active_bone, b).clicked() {
                            self.active_bone = i;
                            self.dirty = true;
                        }
                    }
                });
                if big(ui, "Reset pose").clicked() {
                    self.checkpoint("reset pose");
                    if let Some(o) = self.doc.scene.active_object_mut() {
                        o.pose.iter_mut().for_each(|p| *p = Transform::default());
                    }
                }
            }
        }
    }

    fn weight_bones(&self) -> Vec<String> {
        let sc = &self.doc.scene;
        let arm = sc.active_object().and_then(|o| o.modifiers.iter().find_map(|m| if let Modifier::Armature { object } = m.kind { Some(object) } else { None })).and_then(|a| sc.object(a)).and_then(|o| o.armature());
        arm.map(|a| a.bones.iter().map(|b| b.name.clone()).collect()).unwrap_or_default()
    }

    fn shade_selected(&mut self, smooth: bool) {
        self.checkpoint("shade");
        let ids = self.doc.scene.selected.clone();
        for id in ids {
            if let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.mesh_mut()) {
                m.set_smooth(smooth);
            }
        }
    }

    fn join_selected(&mut self) {
        let Some(act) = self.active_id() else { return };
        let others: Vec<u64> = self.doc.scene.selected.iter().copied().filter(|&i| i != act).collect();
        if others.is_empty() || self.doc.scene.object(act).and_then(|o| o.mesh()).is_none() {
            return;
        }
        self.checkpoint("join");
        let aw = self.doc.scene.world_matrix(act);
        for id in others {
            let Some(o) = self.doc.scene.object(id).cloned() else { continue };
            let Some(m) = o.mesh() else { continue };
            let mut m = m.clone();
            m.transform(aw.inverse() * self.doc.scene.world_matrix(id));
            // remap material slots
            let act_o = self.doc.scene.object_mut(act).unwrap();
            for f in m.faces.iter_mut() {
                let mi = o.materials.get(f.mat as usize).copied().unwrap_or(0);
                let slot = match act_o.materials.iter().position(|&x| x == mi) {
                    Some(s) => s,
                    None => {
                        act_o.materials.push(mi);
                        act_o.materials.len() - 1
                    }
                };
                f.mat = slot as u16;
            }
            act_o.mesh_mut().unwrap().append(&m);
            self.doc.scene.remove_object(id);
        }
        self.doc.scene.selected = vec![act];
    }

    fn edit_toolbar(&mut self, ui: &mut egui::Ui) {
        for (m, n) in [(SelectMode::Vertex, "•Vert"), (SelectMode::Edge, "╱Edge"), (SelectMode::Face, "▰Face")] {
            if toggle_btn(ui, self.sel_mode == m, n).clicked() {
                self.sel_mode = m;
            }
        }
        let Some(name) = self.active_name() else { return };
        let mut op = |app: &mut RbApp, o: &str, p: Value| {
            let _ = app.run_cmd("edit_mesh", json!({"name": name, "op": o, "params": p}));
        };
        if big(ui, "All").clicked() {
            let all = self.doc.scene.active_object().and_then(|o| o.mesh()).map(|m| m.sel.iter().all(|&s| s)).unwrap_or(false);
            op(self, if all { "deselect_all" } else { "select_all" }, json!({}));
        }
        if big(ui, "Linked").clicked() {
            op(self, "select_linked", json!({}));
        }
        ui.add(egui::DragValue::new(&mut self.op_amount).speed(0.01).range(0.0..=10.0).prefix("amt "));
        if big(ui, "Extrude").clicked() {
            op(self, "extrude", json!({"distance": self.op_amount}));
            self.tool = Tool::Move;
        }
        if big(ui, "Inset").clicked() {
            op(self, "inset", json!({"thickness": self.op_amount.min(0.95)}));
        }
        if big(ui, "Bevel").clicked() {
            let vo = self.sel_mode == SelectMode::Vertex && self.doc.scene.active_object().and_then(|o| o.mesh()).map(|m| m.selected_edges().is_empty()).unwrap_or(false);
            op(self, "bevel", json!({"width": self.op_amount * 0.5, "vertex_only": vo}));
        }
        ui.add(egui::DragValue::new(&mut self.loop_cuts).range(1..=16).prefix("cuts "));
        if big(ui, "Loop cut").clicked() {
            op(self, "loop_cut", json!({"cuts": self.loop_cuts}));
        }
        if big(ui, "Subdiv").clicked() {
            op(self, "subdivide", json!({"cuts": 1}));
        }
        if big(ui, "Merge").clicked() {
            op(self, "merge", json!({}));
        }
        if big(ui, "Doubles").on_hover_text("Merge by distance").clicked() {
            op(self, "remove_doubles", json!({"distance": 0.001}));
        }
        if big(ui, "Fill").clicked() {
            op(self, "fill", json!({}));
        }
        if big(ui, "Bridge").clicked() {
            op(self, "bridge", json!({}));
        }
        if big(ui, "Spin").clicked() {
            let c = self.doc.scene.cursor.to_array();
            op(self, "spin", json!({"angle_deg": 360, "steps": 12, "center": c}));
        }
        if big(ui, "Smooth").clicked() {
            op(self, "smooth", json!({"factor": 0.5}));
        }
        if big(ui, "Dup").clicked() {
            op(self, "duplicate", json!({}));
            self.tool = Tool::Move;
        }
        if big(ui, "Flip").clicked() {
            op(self, "flip_normals", json!({}));
        }
        if big(ui, "Seam").clicked() {
            op(self, "mark_seam", json!({}));
        }
        egui::ComboBox::from_id_salt("delmenu").selected_text("🗑 Delete").width(100.0).show_ui(ui, |ui| {
            for (m, n) in [("verts", "Vertices"), ("edges", "Edges"), ("faces", "Faces"), ("only_faces", "Only faces")] {
                if ui.button(n).clicked() {
                    let _ = self.run_cmd("edit_mesh", json!({"name": name, "op": "delete", "params": {"mode": m}}));
                }
            }
        });
        if toggle_btn(ui, self.proportional, "◎ Prop").clicked() {
            self.proportional = !self.proportional;
        }
        if self.proportional {
            ui.add(egui::DragValue::new(&mut self.prop_radius).speed(0.02).range(0.01..=50.0).prefix("r "));
        }
    }

    // ---------------- viewport ----------------
    fn viewport_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let size = Vec2::new(rect.width().max(1.0), rect.height().max(1.0));
        let to_local = |p: Pos2| Vec2::new(p.x - rect.left(), p.y - rect.top());
        // multi-touch: pinch zoom + two-finger pan always navigate
        let mut navigating = false;
        if let Some(mt) = ctx.multi_touch() {
            if resp.hovered() || resp.dragged() || resp.contains_pointer() {
                navigating = true;
                if (mt.zoom_delta - 1.0).abs() > 1e-4 {
                    self.cam.zoom(mt.zoom_delta);
                }
                self.cam.pan(Vec2::new(mt.translation_delta.x, mt.translation_delta.y), size.y);
            }
        }
        // mouse wheel zoom (desktop)
        if resp.hovered() {
            let scroll = ctx.input(|i| i.raw_scroll_delta.y);
            if scroll != 0.0 {
                self.cam.zoom((scroll * 0.003).exp());
            }
        }
        let paint_mode = matches!(self.mode, Mode::Sculpt | Mode::Weight | Mode::VertexPaint | Mode::TexturePaint);
        if !navigating {
            let tool = self.tool;
            if resp.drag_started() {
                let p = resp.interact_pointer_pos().unwrap_or(rect.center());
                match (tool, self.mode) {
                    (Tool::Move | Tool::Rotate | Tool::Scale, Mode::Object | Mode::Edit | Mode::Pose) => {
                        if let Some(id) = self.active_id() {
                            self.doc.checkpoint(match tool {
                                Tool::Move => "move",
                                Tool::Rotate => "rotate",
                                _ => "scale",
                            });
                            self.drag = Some(DragState { start: p, before: self.doc.scene.clone(), obj: id });
                        }
                    }
                    (Tool::Box, Mode::Edit) => self.box_start = Some(p),
                    (Tool::Draw, Mode::Object) if self.is_gp_active() => {
                        self.v3.gp_points.clear();
                        if let Some(q) = self.gp_point(to_local(p), size) {
                            self.v3.gp_points.push((q, 1.0));
                        }
                    }
                    (Tool::Knife, Mode::Edit) => {
                        self.knife_start = Some(p);
                        self.v4.knife_path = vec![p];
                    }
                    (Tool::Select, _) if paint_mode => {
                        self.checkpoint("stroke");
                        self.last_stroke = None;
                    }
                    _ => {}
                }
            }
            if resp.dragged() {
                let d = resp.drag_delta();
                let p = resp.interact_pointer_pos().unwrap_or(rect.center());
                if self.drag.is_some() {
                    self.apply_drag(p, size, to_local(p));
                } else if tool == Tool::Draw && self.mode == Mode::Object && self.is_gp_active() {
                    if let Some(q) = self.gp_point(to_local(p), size) {
                        let force = ctx.input(|i| i.events.iter().rev().find_map(|e| if let egui::Event::Touch { force: Some(f), .. } = e { Some(*f) } else { None }));
                        let pr = force.map(|f| (f * 1.6).clamp(0.15, 2.0)).unwrap_or(1.0);
                        self.v3.gp_points.push((q, pr));
                    }
                } else if self.knife_start.is_some() {
                    if self.v4.knife_free && self.v4.knife_path.last().map(|l| l.distance(p) > 6.0).unwrap_or(true) {
                        self.v4.knife_path.push(p);
                    }
                } else if self.box_start.is_some() {
                } else if paint_mode && tool == Tool::Select {
                    self.brush_at(to_local(p), size);
                } else if ctx.input(|i| i.modifiers.shift || i.pointer.secondary_down()) {
                    self.cam.pan(Vec2::new(d.x, d.y), size.y);
                } else {
                    self.cam.orbit(Vec2::new(-d.x, d.y));
                }
            }
            if resp.drag_stopped() {
                self.drag = None;
                self.last_stroke = None;
                if tool == Tool::Draw && !self.v3.gp_points.is_empty() {
                    self.gp_finish_stroke();
                }
                if let (Some(a), Some(b)) = (self.box_start.take(), resp.interact_pointer_pos()) {
                    self.box_select(a, b, rect.min, size);
                }
                if let (Some(a), Some(b)) = (self.knife_start.take(), resp.interact_pointer_pos()) {
                    let mut path: Vec<Vec2> = std::mem::take(&mut self.v4.knife_path).into_iter().map(to_local).collect();
                    path.push(to_local(b));
                    // a nearly straight stroke is a straight cut through; a curved one follows the path
                    let (sa, sb) = (to_local(a), to_local(b));
                    let dev = path.iter().map(|p| {
                        let ab = sb - sa;
                        let t = ((*p - sa).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
                        p.distance(sa + ab * t)
                    }).fold(0.0f32, f32::max);
                    if self.v4.knife_free && path.len() > 2 && dev > 12.0 {
                        self.knife_path_cut(&path, size);
                    } else {
                        self.knife(sa, sb, size);
                    }
                }
            }
            if resp.clicked() {
                let p = to_local(resp.interact_pointer_pos().unwrap_or(rect.center()));
                match self.mode {
                    Mode::Object => {
                        let hit = self.pick_object(p, size);
                        let sc = &mut self.doc.scene;
                        match hit {
                            Some(id) => {
                                if self.extend {
                                    if sc.selected.contains(&id) && sc.active == Some(id) {
                                        sc.selected.retain(|&x| x != id);
                                    } else if !sc.selected.contains(&id) {
                                        sc.selected.push(id);
                                    }
                                } else {
                                    sc.selected = vec![id];
                                }
                                sc.active = Some(id);
                            }
                            None => {
                                if !self.extend {
                                    sc.selected.clear();
                                }
                            }
                        }
                        self.dirty = true;
                    }
                    Mode::Edit => self.edit_pick(p, size),
                    Mode::Pose => self.pose_pick(p, size),
                    _ if paint_mode => {
                        self.checkpoint("dab");
                        self.last_stroke = None;
                        self.brush_at(p, size);
                    }
                    _ => {}
                }
            }
            if resp.double_clicked() && self.mode == Mode::Object {
                // place 3D cursor on surface
                let p = to_local(resp.interact_pointer_pos().unwrap_or(rect.center()));
                let (o, d) = self.cam.ray(p, size);
                let t = if d.z.abs() > 1e-6 { -o.z / d.z } else { -1.0 };
                if t > 0.0 {
                    self.doc.scene.cursor = o + d * t;
                    self.dirty = true;
                }
            }
        }
        if self.dirty {
            self.generation += 1;
            self.rebuild_frame();
            self.dirty = false;
        }
        let ppp = ctx.pixels_per_point();
        let view = self.cam.view();
        let ev_world: HashMap<u64, Mat4> = self.doc.scene.objects.iter().map(|o| (o.id, self.doc.scene.world_matrix(o.id))).collect();
        let params = ViewParams {
            view_proj: self.cam.proj(size.x / size.y) * view,
            eye: self.cam.eye(),
            world: self.doc.scene.world_color,
            mode: self.shading,
            lights: viewport::lights_for(&self.doc.scene, &ev_world),
            shadow_vps: self.shadow_matrices(),
            proj: self.cam.proj(size.x / size.y),
            ao: self.v4.vp_ao.then(|| ((self.cam.dist * 0.06).clamp(0.02, 50.0), self.v4.vp_ao_strength)),
        };
        let cb = ViewportCallback { frame: self.frame.clone(), params, size_px: [(rect.width() * ppp) as u32, (rect.height() * ppp) as u32] };
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, cb));
        // overlays via painter
        let painter = ui.painter_at(rect);
        if self.mode == Mode::Edit && self.sel_mode == SelectMode::Vertex {
            if let Some(id) = self.active_id() {
                let w = self.doc.scene.world_matrix(id);
                if let Some(m) = self.doc.scene.object(id).and_then(|o| o.mesh()) {
                    if m.verts.len() < 20_000 {
                        for (i, v) in m.verts.iter().enumerate() {
                            if let Some(sp) = self.cam.project(w.transform_point3(*v), size) {
                                let sel = m.sel.get(i).copied().unwrap_or(false);
                                painter.circle_filled(Pos2::new(rect.left() + sp.x, rect.top() + sp.y), if sel { 4.5 } else { 3.0 }, if sel { Color32::from_rgb(255, 160, 40) } else { Color32::BLACK });
                            }
                        }
                    }
                }
            }
        }
        if self.v3.gp_points.len() > 1 {
            let c = self.v3.gp_color;
            let col = Color32::from_rgba_unmultiplied((c[0].powf(1.0 / 2.2) * 255.0) as u8, (c[1].powf(1.0 / 2.2) * 255.0) as u8, (c[2].powf(1.0 / 2.2) * 255.0) as u8, 255);
            let pts: Vec<Pos2> = self.v3.gp_points.iter().filter_map(|(q, _)| self.cam.project(*q, size)).map(|sp| Pos2::new(rect.left() + sp.x, rect.top() + sp.y)).collect();
            painter.add(egui::Shape::line(pts, Stroke::new(2.5, col)));
        }
        if let (Some(a), Some(b)) = (self.box_start, resp.interact_pointer_pos()) {
            painter.rect_stroke(Rect::from_two_pos(a, b), 0.0, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Middle);
        }
        if let (Some(a), Some(b)) = (self.knife_start, resp.interact_pointer_pos()) {
            if self.v4.knife_free && self.v4.knife_path.len() > 1 {
                let mut pts = self.v4.knife_path.clone();
                pts.push(b);
                painter.add(egui::Shape::line(pts, Stroke::new(2.0, Color32::from_rgb(255, 80, 80))));
            } else {
                painter.line_segment([a, b], Stroke::new(2.0, Color32::from_rgb(255, 80, 80)));
            }
        }
        if let Some(d) = &self.drag {
            if let Some(p) = resp.interact_pointer_pos() {
                painter.line_segment([d.start, p], Stroke::new(1.0, Color32::from_white_alpha(120)));
            }
        }
        // axis gizmo
        let g0 = Pos2::new(rect.right() - 50.0, rect.top() + 50.0);
        for (k, col, l) in [(0, Color32::from_rgb(230, 70, 80), "X"), (1, Color32::from_rgb(120, 200, 60), "Y"), (2, Color32::from_rgb(70, 130, 240), "Z")] {
            let mut ax = Vec3::ZERO;
            ax[k] = 1.0;
            let v = view.transform_vector3(ax);
            let e = Pos2::new(g0.x + v.x * 30.0, g0.y - v.y * 30.0);
            painter.line_segment([g0, e], Stroke::new(2.5, col));
            painter.circle_filled(e, 9.0, col);
            painter.text(e, egui::Align2::CENTER_CENTER, l, egui::FontId::proportional(11.0), Color32::BLACK);
        }
        if paint_mode {
            if let Some(p) = resp.hover_pos() {
                painter.circle_stroke(p, 30.0 * self.brush_radius.sqrt(), Stroke::new(1.0, Color32::WHITE));
            }
        }
        let _ = LineVertex { pos: [0.0; 3], col: [0.0; 4] };
    }

    fn pose_pick(&mut self, p: Vec2, size: Vec2) {
        let Some(id) = self.active_id() else { return };
        let w = self.doc.scene.world_matrix(id);
        let Some(o) = self.doc.scene.object(id) else { return };
        let Some(arm) = o.armature() else { return };
        let pm = arm.pose_matrices(&o.pose);
        let mut best: Option<(f32, usize)> = None;
        for (bi, b) in arm.bones.iter().enumerate() {
            let h = w.transform_point3(pm[bi].transform_point3(Vec3::ZERO));
            let t = w.transform_point3(pm[bi].transform_point3(Vec3::new(0.0, b.length(), 0.0)));
            if let (Some(sa), Some(sb)) = (self.cam.project(h, size), self.cam.project(t, size)) {
                let ab = sb - sa;
                let tt = ((p - sa).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
                let d = (sa + ab * tt).distance(p);
                if d < 40.0 && best.map(|x| d < x.0).unwrap_or(true) {
                    best = Some((d, bi));
                }
            }
        }
        if let Some((_, bi)) = best {
            self.active_bone = bi;
            self.status = format!("Bone {}", arm.bones[bi].name);
            self.dirty = true;
        }
    }

    fn knife(&mut self, a: Vec2, b: Vec2, size: Vec2) {
        let Some(id) = self.active_id() else { return };
        let Some(name) = self.active_name() else { return };
        if a.distance(b) < 5.0 {
            return;
        }
        let w = self.doc.scene.world_matrix(id);
        let inv = w.inverse();
        let (oa, da) = self.cam.ray(a, size);
        let (_, db) = self.cam.ray(b, size);
        let n_world = da.cross(db).normalize_or(Vec3::Z);
        let p_local = inv.transform_point3(oa + da * self.cam.dist);
        let n_local = inv.transpose().transform_vector3(n_world).normalize_or(Vec3::Z);
        let _ = self.run_cmd("edit_mesh", json!({"name": name, "op": "knife", "params": {"point": p_local.to_array(), "normal": n_local.to_array()}}));
    }

    // ---------------- panels ----------------
    fn panel_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        match self.panel {
            Panel::Outliner => self.outliner_ui(ui),
            Panel::Object => self.object_ui(ui),
            Panel::Modifiers => self.modifiers_ui(ui),
            Panel::Material => self.material_ui(ui),
            Panel::Uv => self.uv_ui(ui),
            Panel::Rig => self.rig_ui(ui),
            Panel::Anim => self.anim_ui(ui),
            Panel::Particles => self.particles_ui(ui),
            Panel::Physics => self.physics_ui(ui),
            Panel::Scene => self.scene_ui(ui, ctx),
            Panel::Roblox => self.roblox_ui(ui),
            Panel::Files => self.files_ui(ui),
            Panel::Script => self.script_ui(ui),
            Panel::Ai => self.ai_ui(ui),
            Panel::Settings => self.settings_ui(ui),
            Panel::Fx5 => self.v5_ui(ui),
        }
    }

    fn outliner_ui(&mut self, ui: &mut egui::Ui) {
        let ncol = self.doc.scene.collections.len();
        for ci in 0..ncol {
            let (cname, cvis) = {
                let c = &self.doc.scene.collections[ci];
                (c.name.clone(), c.visible)
            };
            ui.horizontal(|ui| {
                if ui.button(if cvis { "👁" } else { "—" }).clicked() {
                    self.doc.scene.collections[ci].visible = !cvis;
                    self.dirty = true;
                }
                ui.label(RichText::new(format!("📁 {cname}")).strong());
            });
            let roots: Vec<u64> = self.doc.scene.objects.iter().filter(|o| o.collection == ci && o.parent.map(|p| self.doc.scene.object(p).is_none()).unwrap_or(true)).map(|o| o.id).collect();
            for id in roots {
                self.outliner_row(ui, id, 1);
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("New collection").clicked() {
                let n = format!("Collection {}", self.doc.scene.collections.len() + 1);
                let _ = self.run_cmd("collection", json!({"action": "add", "collection": n}));
            }
            if let Some(id) = self.active_id() {
                egui::ComboBox::from_id_salt("movecol").selected_text("Move active to…").show_ui(ui, |ui| {
                    for ci in 0..self.doc.scene.collections.len() {
                        let n = self.doc.scene.collections[ci].name.clone();
                        if ui.button(&n).clicked() {
                            self.checkpoint("move to collection");
                            if let Some(o) = self.doc.scene.object_mut(id) {
                                o.collection = ci;
                            }
                        }
                    }
                });
            }
        });
    }

    fn outliner_row(&mut self, ui: &mut egui::Ui, id: u64, depth: usize) {
        let Some(o) = self.doc.scene.object(id) else { return };
        let (name, kind, vis) = (o.name.clone(), o.data.kind(), o.visible);
        let icon = match kind {
            "MESH" => "▣",
            "ARMATURE" => "🦴",
            "LIGHT" => "💡",
            "CAMERA" => "🎥",
            "CURVE" => "〰",
            "TEXT" => "T",
            _ => "✣",
        };
        let selected = self.doc.scene.selected.contains(&id);
        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * 16.0);
            if ui.small_button(if vis { "👁" } else { "—" }).clicked() {
                if let Some(o) = self.doc.scene.object_mut(id) {
                    o.visible = !vis;
                }
                self.dirty = true;
            }
            if ui.selectable_label(selected, format!("{icon} {name}")).clicked() {
                self.doc.scene.active = Some(id);
                if self.extend {
                    if !selected {
                        self.doc.scene.selected.push(id);
                    }
                } else {
                    self.doc.scene.selected = vec![id];
                }
                self.dirty = true;
            }
        });
        for c in self.doc.scene.children(id) {
            self.outliner_row(ui, c, depth + 1);
        }
    }

    fn object_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.active_id() else {
            ui.label("No active object. Tap one in the viewport or the Outliner.");
            return;
        };
        let names: Vec<(u64, String)> = self.doc.scene.objects.iter().filter(|o| o.id != id).map(|o| (o.id, o.name.clone())).collect();
        let before = self.doc.scene.clone();
        let mut changed = false;
        {
            let o = self.doc.scene.object_mut(id).unwrap();
            ui.horizontal(|ui| {
                ui.label(o.data.kind());
                changed |= ui.text_edit_singleline(&mut o.name).lost_focus();
            });
            ui.label("Location");
            changed |= vec3_edit(ui, &mut o.xf.loc, 0.02);
            ui.label("Rotation (°)");
            let mut r = o.xf.rot * (180.0 / std::f32::consts::PI);
            if vec3_edit(ui, &mut r, 0.5) {
                o.xf.rot = r * (std::f32::consts::PI / 180.0);
                changed = true;
            }
            ui.label("Scale");
            changed |= vec3_edit(ui, &mut o.xf.scale, 0.01);
            changed |= ui.checkbox(&mut o.visible, "Visible").changed();
        }
        if changed {
            self.doc.history.push("object props", &before);
            self.dirty = true;
        }
        // parent
        let cur_parent = self.doc.scene.object(id).and_then(|o| o.parent).and_then(|p| self.doc.scene.object(p)).map(|p| p.name.clone()).unwrap_or("(none)".into());
        let my = self.active_name().unwrap_or_default();
        egui::ComboBox::from_label("Parent").selected_text(cur_parent).show_ui(ui, |ui| {
            if ui.button("(none)").clicked() {
                let _ = self.run_cmd("parent", json!({"child": my, "parent": ""}));
            }
            for (_, n) in &names {
                if ui.button(n).clicked() {
                    let _ = self.run_cmd("parent", json!({"child": my, "parent": n}));
                }
            }
        });
        // type-specific
        let mut data_changed = false;
        let before = self.doc.scene.clone();
        {
            let o = self.doc.scene.object_mut(id).unwrap();
            match &mut o.data {
                ObjectData::Mesh(m) => {
                    ui.separator();
                    ui.label(format!("{} verts · {} faces · {} tris", m.verts.len(), m.faces.len(), m.tri_count()));
                    data_changed |= ui.add(egui::Slider::new(&mut m.auto_smooth, 0.0..=180.0).text("auto smooth °")).changed();
                    ui.label("Shape keys");
                    let mut del = None;
                    for (k, sk) in m.shape_keys.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(&sk.name);
                            if k > 0 {
                                data_changed |= ui.add(egui::Slider::new(&mut sk.value, 0.0..=1.0)).changed();
                                if ui.small_button("✕").clicked() {
                                    del = Some(k);
                                }
                            }
                        });
                    }
                    if let Some(k) = del {
                        m.shape_keys.remove(k);
                        data_changed = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("+ Shape key").clicked() {
                            if m.shape_keys.is_empty() {
                                m.shape_keys.push(rb_core::mesh::ShapeKey { name: "Basis".into(), verts: m.verts.clone(), value: 0.0 });
                            }
                            let n = format!("Key {}", m.shape_keys.len());
                            m.shape_keys.push(rb_core::mesh::ShapeKey { name: n, verts: m.verts.clone(), value: 1.0 });
                            data_changed = true;
                        }
                        ui.small("Edit the key: set its value to 1, then sculpt/edit; use 'Store edit in key'.");
                    });
                    if !m.shape_keys.is_empty() && ui.button("Store current shape in last key (and reset base)").clicked() {
                        let base = m.shape_keys[0].verts.clone();
                        let cur = m.verts.clone();
                        if let Some(k) = m.shape_keys.last_mut() {
                            k.verts = cur;
                        }
                        if base.len() == m.verts.len() {
                            m.verts = base;
                        }
                        data_changed = true;
                    }
                }
                ObjectData::Light(l) => {
                    ui.separator();
                    ui.horizontal(|ui| {
                        for (k, n) in [(LightKind::Point, "Point"), (LightKind::Sun, "Sun"), (LightKind::Spot, "Spot")] {
                            data_changed |= ui.selectable_value(&mut l.kind, k, n).changed();
                        }
                    });
                    data_changed |= ui.color_edit_button_rgb(&mut l.color).changed();
                    data_changed |= ui.add(egui::Slider::new(&mut l.energy, 0.0..=5000.0).logarithmic(true).text("power")).changed();
                    if l.kind == LightKind::Spot {
                        let mut a = l.spot_angle.to_degrees();
                        if ui.add(egui::Slider::new(&mut a, 1.0..=180.0).text("spot °")).changed() {
                            l.spot_angle = a.to_radians();
                            data_changed = true;
                        }
                    }
                }
                ObjectData::Camera(c) => {
                    ui.separator();
                    data_changed |= ui.add(egui::Slider::new(&mut c.fov_deg, 5.0..=140.0).text("FOV °")).changed();
                }
                ObjectData::Curve(c) => {
                    ui.separator();
                    data_changed |= ui.add(egui::Slider::new(&mut c.bevel_depth, 0.0..=1.0).text("bevel depth")).changed();
                    data_changed |= ui.add(egui::Slider::new(&mut c.extrude, 0.0..=1.0).text("extrude")).changed();
                    data_changed |= ui.add(egui::Slider::new(&mut c.resolution, 1..=64).text("resolution")).changed();
                    data_changed |= ui.checkbox(&mut c.closed, "Cyclic").changed();
                    data_changed |= ui.checkbox(&mut c.fill, "Fill (closed 2D)").changed();
                    ui.label("Control points");
                    for p in c.points.iter_mut() {
                        data_changed |= vec3_edit(ui, &mut p.co, 0.02);
                    }
                    if data_changed {
                        rb_core::curve::auto_handles(c);
                    }
                    if ui.button("+ point").clicked() {
                        let last = c.points.last().map(|p| p.co).unwrap_or(Vec3::ZERO);
                        c.points.push(CurvePoint { co: last + Vec3::X, handle_l: last, handle_r: last, radius: 1.0 });
                        rb_core::curve::auto_handles(c);
                        data_changed = true;
                    }
                }
                ObjectData::Text(t) => {
                    ui.separator();
                    data_changed |= ui.text_edit_singleline(&mut t.body).changed();
                    data_changed |= ui.add(egui::Slider::new(&mut t.size, 0.1..=10.0).text("size")).changed();
                    data_changed |= ui.add(egui::Slider::new(&mut t.extrude, 0.0..=2.0).text("extrude")).changed();
                }
                _ => {}
            }
        }
        if data_changed {
            self.doc.history.push("data", &before);
            self.dirty = true;
        }
        if self.is_gp_active() {
            self.gpencil_ui(ui, id);
            if ui.button("Convert to mesh").clicked() {
                let n = self.active_name().unwrap_or_default();
                let _ = self.run_cmd("grease_pencil", json!({"action": "to_mesh", "name": n}));
            }
        }
        self.drivers_ui(ui, id);
        if matches!(self.doc.scene.object(id).map(|o| &o.data), Some(ObjectData::Curve(_)) | Some(ObjectData::Text(_))) && ui.button("Convert to mesh").clicked() {
            self.checkpoint("convert");
            let ev = rb_core::eval::evaluate(&self.doc.scene, None, false);
            if let Some(m) = ev.get(id).and_then(|e| e.mesh.clone()) {
                self.doc.scene.object_mut(id).unwrap().data = ObjectData::Mesh(m);
            }
        }
        // constraints
        ui.separator();
        ui.label(RichText::new("Constraints").strong());
        let mut remove = None;
        let cons = self.doc.scene.object(id).map(|o| o.constraints.clone()).unwrap_or_default();
        for (k, c) in cons.iter().enumerate() {
            ui.horizontal(|ui| {
                let label = match c {
                    Constraint::CopyLocation { target, .. } => format!("Copy Location ← {}", self.doc.scene.object(*target).map(|o| o.name.as_str()).unwrap_or("?")),
                    Constraint::CopyRotation { target, .. } => format!("Copy Rotation ← {}", self.doc.scene.object(*target).map(|o| o.name.as_str()).unwrap_or("?")),
                    Constraint::CopyScale { target, .. } => format!("Copy Scale ← {}", self.doc.scene.object(*target).map(|o| o.name.as_str()).unwrap_or("?")),
                    Constraint::TrackTo { target, .. } => format!("Track To → {}", self.doc.scene.object(*target).map(|o| o.name.as_str()).unwrap_or("?")),
                    Constraint::LimitLocation { .. } => "Limit Location".into(),
                    Constraint::Ik { bone, target, chain_len, .. } => format!("IK {bone} → {} (chain {chain_len})", self.doc.scene.object(*target).map(|o| o.name.as_str()).unwrap_or("?")),
                };
                ui.label(label);
                if ui.small_button("✕").clicked() {
                    remove = Some(k);
                }
            });
        }
        if let Some(k) = remove {
            self.checkpoint("remove constraint");
            self.doc.scene.object_mut(id).unwrap().constraints.remove(k);
        }
        let other_sel: Option<String> = self.doc.scene.selected.iter().find(|&&s| s != id).and_then(|&s| self.doc.scene.object(s)).map(|o| o.name.clone());
        ui.horizontal_wrapped(|ui| {
            ui.small("Add (target = other selected object):");
            for (t, n) in [("copy_location", "Copy Loc"), ("copy_rotation", "Copy Rot"), ("copy_scale", "Copy Scale"), ("track_to", "Track To")] {
                if ui.add_enabled(other_sel.is_some(), egui::Button::new(n)).clicked() {
                    let _ = self.run_cmd("add_constraint", json!({"name": my, "type": t, "target": other_sel}));
                }
            }
        });
    }

    fn modifiers_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.active_id() else { return };
        let others: Vec<(u64, String, &'static str)> = self.doc.scene.objects.iter().filter(|o| o.id != id).map(|o| (o.id, o.name.clone(), o.data.kind())).collect();
        egui::ComboBox::from_id_salt("addmod").selected_text("＋ Add modifier").show_ui(ui, |ui| {
            for t in ["mirror", "subsurf", "array", "solidify", "bevel", "decimate", "triangulate", "smooth", "weld", "geometry_nodes"] {
                if ui.button(t).clicked() {
                    self.checkpoint("add modifier");
                    if let (Some(o), Some(m)) = (self.doc.scene.object_mut(id), Modifier::default_for(t)) {
                        o.modifiers.push(ModifierEntry::new(m));
                    }
                }
            }
            for (oid, n, k) in &others {
                if *k == "MESH" && ui.button(format!("boolean with {n}")).clicked() {
                    self.checkpoint("add modifier");
                    self.doc.scene.object_mut(id).unwrap().modifiers.push(ModifierEntry::new(Modifier::Boolean { object: *oid, op: rb_core::csg::BoolOp::Difference }));
                }
                if *k == "ARMATURE" && ui.button(format!("armature {n}")).clicked() {
                    self.checkpoint("add modifier");
                    self.doc.scene.object_mut(id).unwrap().modifiers.push(ModifierEntry::new(Modifier::Armature { object: *oid }));
                }
            }
        });
        let before = self.doc.scene.clone();
        let mut changed = false;
        let mut action: Option<(usize, &str)> = None;
        let names: HashMap<u64, String> = self.doc.scene.objects.iter().map(|o| (o.id, o.name.clone())).collect();
        if let Some(o) = self.doc.scene.object_mut(id) {
            let n = o.modifiers.len();
            for (k, e) in o.modifiers.iter_mut().enumerate() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut e.enabled, RichText::new(e.kind.name()).strong()).changed();
                        if k > 0 && ui.small_button("▲").clicked() {
                            action = Some((k, "up"));
                        }
                        if k + 1 < n && ui.small_button("▼").clicked() {
                            action = Some((k, "down"));
                        }
                        if ui.small_button("Apply").clicked() {
                            action = Some((k, "apply"));
                        }
                        if ui.small_button("✕").clicked() {
                            action = Some((k, "remove"));
                        }
                    });
                    match &mut e.kind {
                        Modifier::Mirror { axis, merge, merge_dist } => {
                            ui.horizontal(|ui| {
                                for (i, l) in ["X", "Y", "Z"].iter().enumerate() {
                                    changed |= ui.checkbox(&mut axis[i], *l).changed();
                                }
                                changed |= ui.checkbox(merge, "Merge").changed();
                            });
                            changed |= ui.add(egui::Slider::new(merge_dist, 0.0..=0.1).text("merge dist")).changed();
                        }
                        Modifier::Subsurf { levels } => changed |= ui.add(egui::Slider::new(levels, 0..=3).text("levels")).changed(),
                        Modifier::Array { count, relative, constant, merge } => {
                            changed |= ui.add(egui::Slider::new(count, 1..=50).text("count")).changed();
                            ui.label("relative offset");
                            changed |= vec3_edit(ui, relative, 0.01);
                            ui.label("constant offset");
                            changed |= vec3_edit(ui, constant, 0.01);
                            changed |= ui.checkbox(merge, "Merge").changed();
                        }
                        Modifier::Solidify { thickness, offset } => {
                            changed |= ui.add(egui::Slider::new(thickness, -1.0..=1.0).text("thickness")).changed();
                            changed |= ui.add(egui::Slider::new(offset, -1.0..=1.0).text("offset")).changed();
                        }
                        Modifier::Boolean { object, op } => {
                            ui.label(format!("with {}", names.get(object).cloned().unwrap_or("?".into())));
                            ui.horizontal(|ui| {
                                for (v, l) in [(rb_core::csg::BoolOp::Difference, "Difference"), (rb_core::csg::BoolOp::Union, "Union"), (rb_core::csg::BoolOp::Intersect, "Intersect")] {
                                    changed |= ui.selectable_value(op, v, l).changed();
                                }
                            });
                        }
                        Modifier::Decimate { ratio } => changed |= ui.add(egui::Slider::new(ratio, 0.01..=1.0).text("ratio")).changed(),
                        Modifier::Bevel { width, angle_deg, segments, profile } => {
                            changed |= ui.add(egui::Slider::new(width, 0.0..=1.0).text("width")).changed();
                            changed |= ui.add(egui::Slider::new(segments, 1..=12).text("segments")).changed();
                            if *segments > 1 {
                                changed |= ui.add(egui::Slider::new(profile, 0.0..=1.0).text("profile")).changed();
                            }
                            changed |= ui.add(egui::Slider::new(angle_deg, 0.0..=180.0).text("angle limit")).changed();
                        }
                        Modifier::Armature { object } => {
                            ui.label(format!("armature {}", names.get(object).cloned().unwrap_or("?".into())));
                        }
                        Modifier::Smooth { factor, iterations } => {
                            changed |= ui.add(egui::Slider::new(factor, 0.0..=1.0).text("factor")).changed();
                            changed |= ui.add(egui::Slider::new(iterations, 1..=30).text("repeat")).changed();
                        }
                        Modifier::Weld { distance } => changed |= ui.add(egui::Slider::new(distance, 0.0..=0.5).text("distance")).changed(),
                        Modifier::Triangulate => {}
                        Modifier::GeometryNodes { tree } => {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} nodes · {} links", tree.nodes.len(), tree.links.len()));
                                if ui.small_button("Edit nodes").clicked() {
                                    GN_EDIT.with(|g| g.set(Some(k)));
                                }
                            });
                        }
                        other => changed |= RbApp::modifier5_ui(ui, other, &names),
                    }
                });
            }
        }
        if changed {
            self.doc.history.push("modifier", &before);
            self.dirty = true;
        }
        if let Some((k, a)) = action {
            self.checkpoint("modifier stack");
            match a {
                "up" => self.doc.scene.object_mut(id).unwrap().modifiers.swap(k, k - 1),
                "down" => self.doc.scene.object_mut(id).unwrap().modifiers.swap(k, k + 1),
                "remove" => {
                    self.doc.scene.object_mut(id).unwrap().modifiers.remove(k);
                }
                "apply" => {
                    if let Err(e) = commands::apply_modifier(&mut self.doc.scene, id, k) {
                        self.status = e;
                    }
                }
                _ => {}
            }
        }
        // geometry nodes editor (the requested one, else the first GN modifier)
        if let Some(k) = GN_EDIT.with(|g| g.take()) {
            self.v3.geo_view = Default::default();
            GN_SHOWN.with(|g| g.set(Some(k)));
        }
        let gn = self.doc.scene.object(id).map(|o| o.modifiers.iter().enumerate().filter(|(_, m)| matches!(m.kind, Modifier::GeometryNodes { .. })).map(|(k, _)| k).collect::<Vec<_>>()).unwrap_or_default();
        if !gn.is_empty() {
            let shown = GN_SHOWN.with(|g| g.get()).filter(|k| gn.contains(k)).unwrap_or(gn[0]);
            self.geonodes_editor(ui, id, shown);
        }
        if let Some(m) = self.doc.scene.object(id).and_then(|o| o.mesh()) {
            let ev = rb_core::eval::evaluate(&self.doc.scene, None, true);
            let t = ev.get(id).and_then(|e| e.mesh.as_ref()).map(|m| m.tri_count()).unwrap_or(0);
            ui.label(format!("Base {} tris → evaluated {} tris", m.tri_count(), t));
        }
    }

    fn material_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.active_id() else { return };
        let mats: Vec<String> = self.doc.scene.materials.iter().map(|m| m.name.clone()).collect();
        let slots = self.doc.scene.object(id).map(|o| o.materials.clone()).unwrap_or_default();
        ui.label(RichText::new("Material slots").strong());
        let mut set_slot: Option<(usize, usize)> = None;
        for (s, &mi) in slots.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{s}:"));
                egui::ComboBox::from_id_salt(("slot", s)).selected_text(mats.get(mi).cloned().unwrap_or_default()).show_ui(ui, |ui| {
                    for (k, n) in mats.iter().enumerate() {
                        if ui.button(n).clicked() {
                            set_slot = Some((s, k));
                        }
                    }
                });
                if self.mode == Mode::Edit && ui.button("Assign to faces").clicked() {
                    if let Some(n) = self.active_name() {
                        let _ = self.run_cmd("assign_material_to_selection", json!({"name": n, "slot": s}));
                    }
                }
            });
        }
        if let Some((s, k)) = set_slot {
            self.checkpoint("material slot");
            self.doc.scene.object_mut(id).unwrap().materials[s] = k;
        }
        ui.horizontal(|ui| {
            if ui.button("+ Slot").clicked() {
                self.checkpoint("add slot");
                self.doc.scene.object_mut(id).unwrap().materials.push(0);
            }
            if ui.button("New material").clicked() {
                self.checkpoint("new material");
                let n = format!("Material.{:03}", self.doc.scene.materials.len());
                let mi = self.doc.scene.add_material(Material { name: n, ..Default::default() });
                let o = self.doc.scene.object_mut(id).unwrap();
                if o.materials.is_empty() {
                    o.materials.push(mi);
                } else {
                    o.materials[0] = mi;
                }
            }
        });
        let Some(&mi) = slots.first() else { return };
        ui.separator();
        let images: Vec<String> = self.doc.scene.images.iter().map(|i| i.name.clone()).collect();
        let before = self.doc.scene.clone();
        let mut changed = false;
        let mut want_nodes = false;
        {
            let m = &mut self.doc.scene.materials[mi];
            ui.horizontal(|ui| {
                ui.label("Name");
                changed |= ui.text_edit_singleline(&mut m.name).lost_focus();
            });
            if m.nodes.is_none() {
                ui.horizontal(|ui| {
                    ui.label("Base color");
                    changed |= ui.color_edit_button_rgba_unmultiplied(&mut m.base_color).changed();
                });
                changed |= ui.add(egui::Slider::new(&mut m.metallic, 0.0..=1.0).text("Metallic")).changed();
                changed |= ui.add(egui::Slider::new(&mut m.roughness, 0.0..=1.0).text("Roughness")).changed();
                ui.horizontal(|ui| {
                    ui.label("Emission");
                    changed |= ui.color_edit_button_rgb(&mut m.emission).changed();
                    changed |= ui.add(egui::DragValue::new(&mut m.emission_strength).speed(0.05).range(0.0..=100.0)).changed();
                });
                for (label, slot) in [("Base color texture", &mut m.base_color_tex), ("Normal map", &mut m.normal_tex), ("Emission texture", &mut m.emission_tex)] {
                    egui::ComboBox::from_label(label).selected_text(slot.and_then(|t| images.get(t).cloned()).unwrap_or("(none)".into())).show_ui(ui, |ui| {
                        if ui.button("(none)").clicked() {
                            *slot = None;
                            changed = true;
                        }
                        for (k, n) in images.iter().enumerate() {
                            if ui.button(n).clicked() {
                                *slot = Some(k);
                                changed = true;
                            }
                        }
                    });
                }
                if m.normal_tex.is_some() {
                    changed |= ui.add(egui::Slider::new(&mut m.normal_strength, 0.0..=2.0).text("normal strength")).changed();
                }
                changed |= ui.checkbox(&mut m.double_sided, "Double sided").changed();
                want_nodes = ui.button("Use shader nodes").clicked();
            }
        }
        if want_nodes {
            self.checkpoint("use nodes");
            let m = &mut self.doc.scene.materials[mi];
            m.nodes = Some(NodeTree::default_for(m));
        }
        if changed {
            self.doc.history.push("material", &before);
            self.dirty = true;
        }
        ui.small("Import images from Documents in the Files tab (put PNG/JPG in 'On My iPhone › Rust Blender').");
        if self.doc.scene.materials[mi].nodes.is_some() {
            self.node_editor(ui, mi, &images);
        }
    }

    fn node_editor(&mut self, ui: &mut egui::Ui, mi: usize, images: &[String]) {
        ui.separator();
        ui.label(RichText::new("Shader nodes").strong());
        self.shader_canvas(ui, mi);
        let sel_node = self.v3.shader_view.selected;
        if sel_node.is_some() {
            ui.small("Showing the selected node (tap the empty canvas to show all).");
        }
        let before = self.doc.scene.clone();
        let mut changed = false;
        let mut remove_node = None;
        let mut disable = false;
        {
            let m = &mut self.doc.scene.materials[mi];
            let tree = m.nodes.as_mut().unwrap();
            let ids: Vec<(u32, String)> = tree.nodes.iter().map(|n| (n.id, format!("{} #{}", n.kind.title(), n.id))).collect();
            // node cards
            let links = tree.links.clone();
            for n in tree.nodes.iter_mut() {
                if sel_node.map(|s| s != n.id).unwrap_or(false) {
                    continue;
                }
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{} #{}", n.kind.title(), n.id)).strong());
                        if !matches!(n.kind, NodeKind::Output) && ui.small_button("✕").clicked() {
                            remove_node = Some(n.id);
                        }
                    });
                    match &mut n.kind {
                        NodeKind::Principled { base_color, metallic, roughness, emission, emission_strength } => {
                            changed |= ui.color_edit_button_rgba_unmultiplied(base_color).changed();
                            changed |= ui.add(egui::Slider::new(metallic, 0.0..=1.0).text("metallic")).changed();
                            changed |= ui.add(egui::Slider::new(roughness, 0.0..=1.0).text("roughness")).changed();
                            changed |= ui.color_edit_button_rgb(emission).changed();
                            changed |= ui.add(egui::Slider::new(emission_strength, 0.0..=20.0).text("emission strength")).changed();
                        }
                        NodeKind::Emission { color, strength } => {
                            changed |= ui.color_edit_button_rgb(color).changed();
                            changed |= ui.add(egui::Slider::new(strength, 0.0..=50.0).text("strength")).changed();
                        }
                        NodeKind::Rgb { color } => changed |= ui.color_edit_button_rgba_unmultiplied(color).changed(),
                        NodeKind::Value { value } => changed |= ui.add(egui::DragValue::new(value).speed(0.01)).changed(),
                        NodeKind::ImageTexture { image } => {
                            egui::ComboBox::from_id_salt(("img", n.id)).selected_text(image.and_then(|i| images.get(i).cloned()).unwrap_or("(none)".into())).show_ui(ui, |ui| {
                                for (k, nm) in images.iter().enumerate() {
                                    if ui.button(nm).clicked() {
                                        *image = Some(k);
                                        changed = true;
                                    }
                                }
                            });
                        }
                        NodeKind::MixRgb { mode, fac, a, b } => {
                            ui.horizontal(|ui| {
                                for (v, l) in [(rb_core::nodes::MixMode::Mix, "Mix"), (rb_core::nodes::MixMode::Multiply, "Multiply"), (rb_core::nodes::MixMode::Add, "Add")] {
                                    changed |= ui.selectable_value(mode, v, l).changed();
                                }
                            });
                            changed |= ui.add(egui::Slider::new(fac, 0.0..=1.0).text("fac")).changed();
                            changed |= ui.color_edit_button_rgba_unmultiplied(a).changed();
                            changed |= ui.color_edit_button_rgba_unmultiplied(b).changed();
                        }
                        NodeKind::Math { a, b, .. } => {
                            changed |= ui.add(egui::DragValue::new(a).speed(0.01)).changed();
                            changed |= ui.add(egui::DragValue::new(b).speed(0.01)).changed();
                        }
                        NodeKind::NormalMap { strength } => changed |= ui.add(egui::Slider::new(strength, 0.0..=2.0).text("strength")).changed(),
                        NodeKind::Output => {}
                        NodeKind::ProcTexture { tex } => {
                            use rb_core::v5::shade::TexKind;
                            match &mut tex.kind {
                                TexKind::Noise { scale, detail, roughness, distortion } => {
                                    changed |= ui.add(egui::Slider::new(scale, 0.1..=50.0).logarithmic(true).text("scale")).changed();
                                    changed |= ui.add(egui::Slider::new(detail, 0.0..=8.0).text("detail")).changed();
                                    changed |= ui.add(egui::Slider::new(roughness, 0.0..=1.0).text("roughness")).changed();
                                    changed |= ui.add(egui::Slider::new(distortion, 0.0..=5.0).text("distortion")).changed();
                                }
                                TexKind::Voronoi { scale, randomness, output_color } => {
                                    changed |= ui.add(egui::Slider::new(scale, 0.1..=50.0).logarithmic(true).text("scale")).changed();
                                    changed |= ui.add(egui::Slider::new(randomness, 0.0..=1.0).text("randomness")).changed();
                                    changed |= ui.checkbox(output_color, "Color").changed();
                                }
                                TexKind::Checker { scale, color1, color2 } => {
                                    changed |= ui.add(egui::Slider::new(scale, 0.1..=50.0).logarithmic(true).text("scale")).changed();
                                    changed |= ui.color_edit_button_rgb(color1).changed();
                                    changed |= ui.color_edit_button_rgb(color2).changed();
                                }
                                TexKind::Wave { scale, distortion, rings, .. } => {
                                    changed |= ui.add(egui::Slider::new(scale, 0.1..=50.0).logarithmic(true).text("scale")).changed();
                                    changed |= ui.add(egui::Slider::new(distortion, 0.0..=20.0).text("distortion")).changed();
                                    changed |= ui.checkbox(rings, "Rings").changed();
                                }
                                TexKind::Gradient { .. } => {}
                            }
                        }
                        NodeKind::ColorRamp { stops, constant } => {
                            for s in stops.iter_mut() {
                                ui.horizontal(|ui| {
                                    changed |= ui.add(egui::Slider::new(&mut s.pos, 0.0..=1.0)).changed();
                                    changed |= ui.color_edit_button_rgba_unmultiplied(&mut s.color).changed();
                                });
                            }
                            changed |= ui.checkbox(constant, "Constant").changed();
                        }
                    }
                    // input links
                    let inputs = n.kind.inputs();
                    for sock in inputs {
                        let cur = links.iter().find(|l| l.to == n.id && l.to_socket == *sock).map(|l| l.from);
                        let label = cur.and_then(|c| ids.iter().find(|x| x.0 == c)).map(|x| x.1.clone()).unwrap_or("—".into());
                        let nid = n.id;
                        egui::ComboBox::from_id_salt(("sock", nid, *sock)).selected_text(format!("{sock} ← {label}")).show_ui(ui, |ui| {
                            if ui.button("— (unlinked)").clicked() {
                                changed = true;
                                PENDING.with(|p| p.borrow_mut().push((nid, sock.to_string(), None)));
                            }
                            for (oid, on) in &ids {
                                if *oid != nid && ui.button(on).clicked() {
                                    changed = true;
                                    PENDING.with(|p| p.borrow_mut().push((nid, sock.to_string(), Some(*oid))));
                                }
                            }
                        });
                    }
                });
            }
            PENDING.with(|p| {
                for (to, sock, from) in p.borrow_mut().drain(..) {
                    match from {
                        Some(f) => tree.link(f, to, &sock),
                        None => tree.unlink(to, &sock),
                    }
                }
            });
            if let Some(r) = remove_node {
                tree.remove(r);
                changed = true;
            }
            ui.horizontal_wrapped(|ui| {
                let pos = [-300.0 - tree.nodes.len() as f32 * 40.0, tree.nodes.len() as f32 * 60.0];
                for (k, n) in [
                    (NodeKind::Rgb { color: [1.0, 0.5, 0.2, 1.0] }, "+RGB"),
                    (NodeKind::Value { value: 0.5 }, "+Value"),
                    (NodeKind::ImageTexture { image: None }, "+Image"),
                    (NodeKind::MixRgb { mode: rb_core::nodes::MixMode::Mix, fac: 0.5, a: [1.0; 4], b: [0.0, 0.0, 0.0, 1.0] }, "+Mix"),
                    (NodeKind::Math { op: rb_core::nodes::MathOp::Multiply, a: 1.0, b: 1.0 }, "+Math"),
                    (NodeKind::NormalMap { strength: 1.0 }, "+NormalMap"),
                    (NodeKind::Emission { color: [1.0, 1.0, 1.0], strength: 1.0 }, "+Emission"),
                    (NodeKind::Principled { base_color: [0.8, 0.8, 0.8, 1.0], metallic: 0.0, roughness: 0.5, emission: [0.0; 3], emission_strength: 1.0 }, "+Principled"),
                ] {
                    if ui.button(n).clicked() {
                        tree.add(k, pos);
                        changed = true;
                    }
                }
            });
            if ui.button("Stop using nodes (bake values)").clicked() {
                disable = true;
            }
        }
        if disable {
            let m = &mut self.doc.scene.materials[mi];
            let baked = rb_core::nodes::resolved(m);
            *m = baked;
            changed = true;
        }
        if changed {
            self.doc.history.push("nodes", &before);
            self.dirty = true;
        }
    }

    fn uv_ui(&mut self, ui: &mut egui::Ui) {
        let Some(name) = self.active_name() else { return };
        ui.horizontal_wrapped(|ui| {
            for m in ["smart", "lscm", "cube", "cylinder", "sphere"] {
                if big(ui, m).clicked() {
                    let r = self.run_cmd("uv_unwrap", json!({"name": name, "method": m}));
                    if let Ok(v) = r {
                        self.status = format!("UV {m}: {} charts, distortion {:.3}", v["charts"], v["distortion"].as_f64().unwrap_or(0.0));
                    }
                }
            }
            if big(ui, "Mark seam").clicked() {
                let _ = self.run_cmd("edit_mesh", json!({"name": name, "op": "mark_seam"}));
            }
            if big(ui, "Clear seam").clicked() {
                let _ = self.run_cmd("edit_mesh", json!({"name": name, "op": "clear_seam"}));
            }
        });
        ui.small("Unwrap acts on selected faces in Edit mode (all faces otherwise). LSCM cuts charts along seams.");
        ui.add(egui::Slider::new(&mut self.uv_zoom, 0.25..=4.0).text("zoom"));
        let side = ui.available_width().min(420.0);
        let (rect, resp) = ui.allocate_exact_size(EVec2::splat(side), Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, Color32::from_gray(35));
        let z = self.uv_zoom;
        let map = |u: glam::Vec2| Pos2::new(rect.left() + u.x * side * z, rect.bottom() - u.y * side * z);
        let unmap = |q: Pos2| glam::Vec2::new((q.x - rect.left()) / (side * z), (rect.bottom() - q.y) / (side * z));
        // texture behind
        let Some(id) = self.active_id() else { return };
        if let Some(t) = self.doc.scene.object(id).and_then(|o| o.materials.first()).and_then(|&mi| self.doc.scene.materials.get(mi)).and_then(|m| m.base_color_tex) {
            if let Some(img) = self.doc.scene.images.get(t) {
                let ci = egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba);
                let th = ui.ctx().load_texture(format!("uvbg{t}"), ci, Default::default());
                p.image(th.id(), Rect::from_min_max(map(glam::Vec2::new(0.0, 1.0)), map(glam::Vec2::new(1.0, 0.0))), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::from_white_alpha(140));
            }
        }
        p.rect_stroke(Rect::from_min_max(map(glam::Vec2::new(0.0, 1.0)), map(glam::Vec2::new(1.0, 0.0))), 0.0, Stroke::new(1.0, Color32::GRAY), egui::StrokeKind::Middle);
        let Some(m) = self.doc.scene.object(id).and_then(|o| o.mesh()) else { return };
        let show_all = self.mode != Mode::Edit || m.selected_faces().is_empty();
        let sel: std::collections::HashSet<usize> = m.selected_faces().into_iter().collect();
        let uv_sel_faces: std::collections::HashSet<u32> = m.uv_sel.iter().map(|x| x.0).collect();
        for (fi, f) in m.faces.iter().enumerate() {
            if !show_all && !sel.contains(&fi) && !uv_sel_faces.contains(&(fi as u32)) {
                continue;
            }
            let pts: Vec<Pos2> = f.uv.iter().map(|u| map(*u)).collect();
            let col = if sel.contains(&fi) { Color32::from_rgb(255, 160, 60) } else { Color32::from_gray(200) };
            for k in 0..pts.len() {
                p.line_segment([pts[k], pts[(k + 1) % pts.len()]], Stroke::new(1.0, col));
            }
        }
        // 0.3.0: selected UV vertices (yellow) and pinned UVs (red)
        for &(f, c) in &m.uv_sel {
            if let Some(u) = m.faces.get(f as usize).and_then(|ff| ff.uv.get(c as usize)) {
                p.circle_filled(map(*u), 3.0, Color32::from_rgb(255, 230, 80));
            }
        }
        if !m.uv_pins.is_empty() {
            for f in &m.faces {
                for (k, v) in f.v.iter().enumerate() {
                    if m.uv_pins.contains(v) {
                        p.circle_stroke(map(f.uv[k]), 4.0, Stroke::new(1.5, Color32::from_rgb(230, 60, 60)));
                    }
                }
            }
        }
        let n_uv_sel = m.uv_sel.len();
        let sel_faces: Vec<usize> = sel.iter().copied().collect();
        // tap: select the UV vertex under the finger (Extend adds/toggles)
        if resp.clicked() {
            if let Some(q) = resp.interact_pointer_pos() {
                let extend = self.extend;
                let radius = 14.0 / (side * z);
                self.checkpoint("uv select");
                if let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.mesh_mut()) {
                    let n = rb_core::uv_edit::select_at(m, unmap(q), radius, extend);
                    self.status = format!("UV: {n} selected");
                }
            }
        }
        // drag: move the selected UVs (UV vertex selection, or the selected faces when nothing is picked in the UV editor)
        if resp.drag_started() {
            self.checkpoint("uv move");
            self.uv_drag = resp.interact_pointer_pos();
            if n_uv_sel == 0 && !sel_faces.is_empty() {
                if let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.mesh_mut()) {
                    rb_core::uv_edit::select_faces(m, &sel_faces, false);
                }
            }
        }
        if resp.dragged() && self.uv_drag.is_some() {
            let d = resp.drag_delta();
            let du = glam::Vec2::new(d.x / (side * z), -d.y / (side * z));
            if let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.mesh_mut()) {
                rb_core::uv_edit::transform(m, du, 0.0, glam::Vec2::ONE, None);
            }
            self.dirty = true;
        }
        if resp.drag_stopped() {
            self.uv_drag = None;
        }
        ui.small("Tap a UV vertex to select it (+ Extend adds), drag to move the selected UVs.");
        // 0.3.0 UV editor tools (uv_edit command)
        let mut act: Option<Value> = None;
        ui.horizontal_wrapped(|ui| {
            if big(ui, "All").clicked() { act = Some(json!({"action": "select_all"})); }
            if big(ui, "None").clicked() { act = Some(json!({"action": "select_none"})); }
            if big(ui, "Linked").clicked() { act = Some(json!({"action": "select_linked"})); }
            if !sel_faces.is_empty() && big(ui, "From faces").clicked() {
                act = Some(json!({"action": "select_faces", "indices": sel_faces.clone()}));
            }
        });
        ui.horizontal_wrapped(|ui| {
            if big(ui, "⟲ 90°").clicked() { act = Some(json!({"action": "transform", "rotate_deg": 90.0})); }
            if big(ui, "⟳ 90°").clicked() { act = Some(json!({"action": "transform", "rotate_deg": -90.0})); }
            if big(ui, "Scale ×2").clicked() { act = Some(json!({"action": "transform", "scale": 2.0})); }
            if big(ui, "Scale ½").clicked() { act = Some(json!({"action": "transform", "scale": 0.5})); }
            if big(ui, "Flip U").clicked() { act = Some(json!({"action": "transform", "scale": [-1.0, 1.0]})); }
            if big(ui, "Flip V").clicked() { act = Some(json!({"action": "transform", "scale": [1.0, -1.0]})); }
        });
        ui.horizontal_wrapped(|ui| {
            if big(ui, "📌 Pin").clicked() { act = Some(json!({"action": "pin"})); }
            if big(ui, "Unpin").clicked() { act = Some(json!({"action": "unpin"})); }
            if big(ui, "Stitch").clicked() { act = Some(json!({"action": "stitch"})); }
            if big(ui, "Pack").clicked() { act = Some(json!({"action": "pack", "margin": 0.02})); }
            if big(ui, "Pack selected").clicked() { act = Some(json!({"action": "pack", "margin": 0.02, "selected_only": true})); }
        });
        if let Some(mut a) = act {
            a["name"] = json!(name);
            let what = a["action"].as_str().unwrap_or("").to_string();
            if let Ok(v) = self.run_cmd("uv_edit", a) {
                self.status = format!("UV {what}: {} (selected {}, pinned {})", v["result"], v["selected"], v["pins"]);
            }
        }
        ui.small(format!("{n_uv_sel} UV corners selected. Pinned UVs (red) stay put when you unwrap with LSCM."));
    }

    fn rig_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if big(ui, "+ Armature").clicked() {
                let _ = self.run_cmd("add_armature", json!({"bones": [{"name": "Root", "head": [0, 0, 0], "tail": [0, 0, 1]}]}));
            }
            if big(ui, "+ R15 template").clicked() {
                let _ = self.run_cmd("add_r15_rig", json!({}));
            }
        });
        let Some(id) = self.active_id() else { return };
        let kind = self.doc.scene.object(id).map(|o| o.data.kind());
        if kind == Some("ARMATURE") {
            let bones: Vec<(String, Option<usize>)> = self.doc.scene.object(id).and_then(|o| o.armature()).map(|a| a.bones.iter().map(|b| (b.name.clone(), b.parent)).collect()).unwrap_or_default();
            ui.label(RichText::new("Bones").strong());
            for (i, (n, p)) in bones.iter().enumerate() {
                let depth = { let mut d = 0; let mut c = *p; while let Some(x) = c { d += 1; c = bones.get(x).and_then(|b| b.1); if d > 32 { break; } } d };
                ui.horizontal(|ui| {
                    ui.add_space(depth as f32 * 12.0);
                    if ui.selectable_label(i == self.active_bone, n).clicked() {
                        self.active_bone = i;
                        self.dirty = true;
                    }
                });
            }
            let before = self.doc.scene.clone();
            let mut changed = false;
            let ab = self.active_bone;
            if let Some(o) = self.doc.scene.object_mut(id) {
                if let Some(arm) = o.armature_mut() {
                    if let Some(b) = arm.bones.get_mut(ab) {
                        ui.separator();
                        changed |= ui.text_edit_singleline(&mut b.name).lost_focus();
                        ui.label("Head");
                        changed |= vec3_edit(ui, &mut b.head, 0.02);
                        ui.label("Tail");
                        changed |= vec3_edit(ui, &mut b.tail, 0.02);
                    }
                }
            }
            if changed {
                self.doc.history.push("bone", &before);
                self.dirty = true;
            }
            ui.horizontal_wrapped(|ui| {
                if big(ui, "Extrude bone").clicked() {
                    self.checkpoint("extrude bone");
                    if let Some(o) = self.doc.scene.object_mut(id) {
                        if let Some(arm) = o.armature_mut() {
                            if let Some(b) = arm.bones.get(ab).cloned() {
                                let dir = (b.tail - b.head).normalize_or(Vec3::Z) * b.length();
                                let n = format!("Bone.{:03}", arm.bones.len());
                                arm.bones.push(Bone { name: n, parent: Some(ab), head: b.tail, tail: b.tail + dir, roll: 0.0 });
                                let len = arm.bones.len();
                                o.pose.resize(len, Transform::default());
                                self.active_bone = len - 1;
                            }
                        }
                    }
                }
                if big(ui, "Delete bone").clicked() && bones.len() > 1 {
                    self.checkpoint("delete bone");
                    if let Some(arm) = self.doc.scene.object_mut(id).and_then(|o| o.armature_mut()) {
                        let removed = ab;
                        let parent = arm.bones[removed].parent;
                        arm.bones.remove(removed);
                        for b in arm.bones.iter_mut() {
                            b.parent = match b.parent {
                                Some(p) if p == removed => parent,
                                Some(p) if p > removed => Some(p - 1),
                                x => x,
                            };
                        }
                    }
                    self.active_bone = 0;
                }
            });
            // IK
            let others: Vec<String> = self.doc.scene.objects.iter().filter(|o| o.id != id).map(|o| o.name.clone()).collect();
            let my = self.active_name().unwrap_or_default();
            egui::ComboBox::from_id_salt("ik").selected_text("Add IK to active bone → target").show_ui(ui, |ui| {
                for n in &others {
                    if ui.button(n).clicked() {
                        let bn = bones.get(ab).map(|b| b.0.clone()).unwrap_or_default();
                        let _ = self.run_cmd("add_constraint", json!({"name": my, "type": "ik", "target": n, "params": {"bone": bn, "chain_len": 2}}));
                    }
                }
            });
            if big(ui, "Pose mode").clicked() {
                self.set_mode(Mode::Pose);
            }
        } else if kind == Some("MESH") {
            let arms: Vec<String> = self.doc.scene.objects.iter().filter(|o| o.armature().is_some()).map(|o| o.name.clone()).collect();
            let my = self.active_name().unwrap_or_default();
            ui.label("Parent this mesh to an armature with automatic weights:");
            for a in arms {
                if big(ui, format!("→ {a}")).clicked() {
                    let _ = self.run_cmd("parent_with_weights", json!({"mesh": my, "armature": a}));
                }
            }
            if big(ui, "Weight paint mode").clicked() {
                self.set_mode(Mode::Weight);
            }
        }
    }

    fn anim_ui(&mut self, ui: &mut egui::Ui) {
        let sc = &mut self.doc.scene;
        let mut changed = false;
        ui.horizontal(|ui| {
            changed |= ui.add(egui::DragValue::new(&mut sc.frame_start).prefix("start ")).changed();
            changed |= ui.add(egui::DragValue::new(&mut sc.frame_end).prefix("end ")).changed();
            changed |= ui.add(egui::DragValue::new(&mut sc.fps).prefix("fps ").range(1.0..=120.0)).changed();
        });
        let Some(name) = self.active_name() else { return };
        let frame = self.doc.scene.frame;
        let bone = if self.mode == Mode::Pose { self.doc.scene.active_object().and_then(|o| o.armature()).and_then(|a| a.bones.get(self.active_bone)).map(|b| b.name.clone()) } else { None };
        ui.horizontal_wrapped(|ui| {
            for (ch, label) in [(vec!["location"], "Key Loc"), (vec!["rotation"], "Key Rot"), (vec!["scale"], "Key Scale"), (vec!["location", "rotation", "scale"], "Key All")] {
                if big(ui, label).clicked() {
                    let mut a = json!({"name": name, "frame": frame, "channels": ch});
                    if let Some(b) = &bone {
                        a["bone"] = json!(b);
                    }
                    let _ = self.run_cmd("add_keyframe", a);
                }
            }
            if big(ui, "Delete key").clicked() {
                if let Some(id) = self.active_id() {
                    self.checkpoint("delete key");
                    rb_core::anim::delete_keyframe(&mut self.doc.scene, id, frame);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Interpolation:");
            for (i, n) in [(Interp::Linear, "Linear"), (Interp::Bezier, "Bezier"), (Interp::Constant, "Constant")] {
                if ui.button(n).clicked() {
                    if let Some(id) = self.active_id() {
                        self.checkpoint("interpolation");
                        rb_core::anim::set_interpolation(&mut self.doc.scene, id, i);
                    }
                }
            }
        });
        if let Some(n) = &bone {
            ui.small(format!("Keys go to pose bone '{n}' (Pose mode)."));
        }
        // shape key keyframes
        if let Some(m) = self.doc.scene.active_object().and_then(|o| o.mesh()) {
            let keys: Vec<String> = m.shape_keys.iter().skip(1).map(|k| k.name.clone()).collect();
            for (i, k) in keys.iter().enumerate() {
                if ui.button(format!("Key shape '{k}'")).clicked() {
                    if let Some(id) = self.active_id() {
                        self.checkpoint("key shape");
                        let _ = rb_core::anim::insert_keyframe(&mut self.doc.scene, id, None, &[Channel::ShapeKey((i + 1) as u16)], frame, Interp::Bezier);
                    }
                }
            }
        }
        ui.separator();
        self.graph_editor(ui);
        ui.separator();
        ui.label(RichText::new("Actions / NLA").strong());
        let acts: Vec<String> = self.doc.scene.actions.iter().map(|a| a.name.clone()).collect();
        let (active_act, strips) = self.doc.scene.active_object().map(|o| (o.anim.action, o.anim.nla.clone())).unwrap_or((None, vec![]));
        egui::ComboBox::from_label("Active action").selected_text(active_act.and_then(|a| acts.get(a).cloned()).unwrap_or("(none)".into())).show_ui(ui, |ui| {
            for (i, a) in acts.iter().enumerate() {
                if ui.button(a).clicked() {
                    let _ = self.run_cmd("nla", json!({"action": "set_action", "name": name, "action_index": i}));
                }
            }
        });
        if ui.button("Push down to NLA strip").clicked() {
            let _ = self.run_cmd("nla", json!({"action": "push", "name": name, "start": self.doc.scene.frame_start}));
        }
        let mut strip_changed = false;
        let before = self.doc.scene.clone();
        if let Some(o) = self.doc.scene.active_object_mut() {
            for (k, s) in o.anim.nla.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("{}: {}", k, acts.get(s.action).cloned().unwrap_or_default()));
                    strip_changed |= ui.add(egui::DragValue::new(&mut s.start).prefix("start ")).changed();
                    strip_changed |= ui.add(egui::DragValue::new(&mut s.repeat).prefix("×").speed(0.1).range(0.1..=100.0)).changed();
                    strip_changed |= ui.checkbox(&mut s.mute, "mute").changed();
                });
            }
        }
        let _ = strips;
        if strip_changed || changed {
            self.doc.history.push("nla", &before);
            let f = self.doc.scene.frame;
            rb_core::anim::evaluate(&mut self.doc.scene, f);
            self.dirty = true;
        }
    }

    fn particles_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.active_id() else { return };
        let name = self.active_name().unwrap_or_default();
        let has = self.doc.scene.object(id).map(|o| o.particles.is_some()).unwrap_or(false);
        if !has {
            if big(ui, "+ Particle emitter").clicked() {
                let _ = self.run_cmd("add_particles", json!({"name": name}));
            }
            return;
        }
        let before = self.doc.scene.clone();
        let mut changed = false;
        let mut remove = false;
        if let Some(ps) = self.doc.scene.object_mut(id).and_then(|o| o.particles.as_mut()) {
            changed |= ui.add(egui::Slider::new(&mut ps.rate, 1.0..=500.0).text("rate /s")).changed();
            changed |= ui.add(egui::Slider::new(&mut ps.lifetime, 1.0..=500.0).text("lifetime (frames)")).changed();
            changed |= ui.add(egui::Slider::new(&mut ps.frame_start, 0.0..=500.0).text("start")).changed();
            changed |= ui.add(egui::Slider::new(&mut ps.frame_end, 0.0..=1000.0).text("end")).changed();
            changed |= ui.add(egui::Slider::new(&mut ps.normal_velocity, -20.0..=20.0).text("normal velocity")).changed();
            ui.label("velocity");
            changed |= vec3_edit(ui, &mut ps.velocity, 0.05);
            changed |= ui.add(egui::Slider::new(&mut ps.random, 0.0..=2.0).text("random")).changed();
            changed |= ui.add(egui::Slider::new(&mut ps.gravity, -20.0..=20.0).text("gravity")).changed();
            changed |= ui.add(egui::Slider::new(&mut ps.size_start, 0.0..=2.0).text("size start")).changed();
            changed |= ui.add(egui::Slider::new(&mut ps.size_end, 0.0..=2.0).text("size end")).changed();
            changed |= ui.color_edit_button_rgba_unmultiplied(&mut ps.color).changed();
            ui.horizontal(|ui| {
                for (v, l) in [(rb_core::particles::EmitFrom::Faces, "Faces"), (rb_core::particles::EmitFrom::Verts, "Verts"), (rb_core::particles::EmitFrom::Origin, "Origin")] {
                    changed |= ui.selectable_value(&mut ps.emit_from, v, l).changed();
                }
            });
            changed |= ui.add(egui::DragValue::new(&mut ps.seed).prefix("seed ")).changed();
            remove = ui.button("Remove emitter").clicked();
        }
        if remove {
            self.checkpoint("remove particles");
            self.doc.scene.object_mut(id).unwrap().particles = None;
        }
        if changed {
            self.doc.history.push("particles", &before);
            self.dirty = true;
        }
        if big(ui, "Bake to animated instances (for export)").clicked() {
            let _ = self.run_cmd("bake_particles", json!({"name": name, "max": 200}));
        }
    }

    fn scene_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let before = self.doc.scene.clone();
        let mut changed = false;
        {
            let sc = &mut self.doc.scene;
            ui.horizontal(|ui| {
                ui.label("Units");
                changed |= ui.selectable_value(&mut sc.units, Units::Meters, "Meters").changed();
                changed |= ui.selectable_value(&mut sc.units, Units::Studs, "Studs (Roblox)").changed();
            });
            ui.horizontal(|ui| {
                ui.label("World color");
                changed |= ui.color_edit_button_rgb(&mut sc.world_color).changed();
            });
            ui.label("3D cursor (double-tap the ground in Object mode)");
            changed |= vec3_edit(ui, &mut sc.cursor, 0.05);
        }
        if changed {
            self.doc.history.push("scene", &before);
            self.dirty = true;
        }
        let cams: Vec<(u64, String)> = self.doc.scene.objects.iter().filter(|o| matches!(o.data, ObjectData::Camera(_))).map(|o| (o.id, o.name.clone())).collect();
        egui::ComboBox::from_label("Active camera").selected_text(self.doc.scene.active_camera.and_then(|c| self.doc.scene.object(c)).map(|o| o.name.clone()).unwrap_or("(viewport)".into())).show_ui(ui, |ui| {
            if ui.button("(none: use default view)").clicked() {
                self.doc.scene.active_camera = None;
            }
            for (id, n) in &cams {
                if ui.button(n).clicked() {
                    self.doc.scene.active_camera = Some(*id);
                }
            }
        });
        ui.separator();
        self.render_settings_ui(ui, ctx);
        ui.separator();
        ui.label(RichText::new("Render (offscreen)").strong());
        let pt = self.doc.scene.render.engine == rb_core::render::Engine::PathTrace;
        ui.horizontal(|ui| {
            if big(ui, "Render camera").clicked() {
                if pt { self.start_path_trace(ctx, false) } else { self.render_preview(ctx, false) }
            }
            if big(ui, "Render viewport angle").clicked() {
                if pt { self.start_path_trace(ctx, true) } else { self.render_preview(ctx, true) }
            }
        });
        if let Some(t) = &self.render_tex {
            let w = ui.available_width().min(480.0);
            ui.image((t.id(), EVec2::new(w, w * 0.75)));
            ui.small("Saved as render.png in Documents.");
        }
    }

    fn render_preview(&mut self, ctx: &egui::Context, viewport_angle: bool) {
        let view = if viewport_angle { Some(self.cam.view()) } else { None };
        let img = rb_core::render::render(&self.doc.scene, &rb_core::render::RenderSettings { width: 800, height: 600, view, fov_y_deg: self.cam.fov_deg, frame: Some(self.doc.scene.frame), ..Default::default() });
        let _ = std::fs::write(self.doc.docs_dir.join("render.png"), img.to_png());
        let ci = egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba);
        self.render_tex = Some(ctx.load_texture("render", ci, Default::default()));
        self.status = "Rendered render.png".into();
    }

    fn roblox_ui(&mut self, ui: &mut egui::Ui) {
        if big(ui, "Use Roblox scale (studs)").clicked() {
            let _ = self.run_cmd("set_scene", json!({"units": "studs"}));
        }
        ui.label(RichText::new("Triangle meter (limit 20,000 per mesh)").strong());
        let ev = rb_core::eval::evaluate(&self.doc.scene, None, true);
        for eo in &ev.objects {
            let Some(m) = &eo.mesh else { continue };
            let n = self.doc.scene.object(eo.id).map(|o| o.name.clone()).unwrap_or_default();
            let t = m.tri_count();
            let frac = t as f32 / rb_core::roblox::MAX_TRIS_PER_MESH as f32;
            ui.horizontal(|ui| {
                ui.label(&n);
                ui.add(egui::ProgressBar::new(frac.min(1.0)).text(format!("{t} / 20000")).fill(if frac > 1.0 { Color32::RED } else if frac > 0.8 { Color32::YELLOW } else { Color32::from_rgb(60, 170, 90) }));
                if frac > 1.0 && ui.button("Decimate to fit").clicked() {
                    let _ = self.run_cmd("decimate", json!({"name": n, "target_tris": 19000}));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if big(ui, "Validate").clicked() {
                if let Ok(v) = self.run_cmd("validate_roblox", json!({})) {
                    self.status = format!("Roblox check: {} errors, {} warnings", v["errors"].as_array().map(|a| a.len()).unwrap_or(0), v["warnings"].as_array().map(|a| a.len()).unwrap_or(0));
                    self.script_out = serde_json::to_string_pretty(&v).unwrap_or_default();
                }
            }
            if big(ui, "Export for Roblox (FBX)").clicked() {
                let p = format!("{}_roblox", self.file_name);
                if let Ok(v) = self.run_cmd("export_for_roblox", json!({"format": "fbx", "path": p})) {
                    self.script_out = serde_json::to_string_pretty(&v).unwrap_or_default();
                }
            }
            if big(ui, "Export for Roblox (GLB)").clicked() {
                let p = format!("{}_roblox", self.file_name);
                if let Ok(v) = self.run_cmd("export_for_roblox", json!({"format": "glb", "path": p})) {
                    self.script_out = serde_json::to_string_pretty(&v).unwrap_or_default();
                }
            }
            if big(ui, "R15 rig template").clicked() {
                let _ = self.run_cmd("add_r15_rig", json!({}));
            }
            if big(ui, "LODs for active").clicked() {
                if let Some(n) = self.active_name() {
                    let _ = self.run_cmd("generate_lods", json!({"name": n}));
                }
            }
        });
        ui.separator();
        self.rustudio_ui(ui);
        let remotes: Vec<String> = self.settings.remotes.iter().map(|r| r.name.clone()).collect();
        if !remotes.is_empty() {
            ui.small("Or send only the active mesh:");
            ui.horizontal_wrapped(|ui| {
                for (k, r) in remotes.iter().enumerate() {
                    if ui.button(format!("Active mesh → {r}")).clicked() {
                        self.send_to_studio(k);
                    }
                }
            });
        }
        if !self.remote_status.is_empty() {
            ui.label(&self.remote_status);
        }
        if !self.script_out.is_empty() {
            ui.add(egui::TextEdit::multiline(&mut self.script_out.as_str()).desired_rows(6).code_editor());
        }
    }

    /// Send the active mesh to remote server `k` (Rustudio's import_asset, or EditableMesh Luau on
    /// bridges that can only run code), in the background with retries.
    fn send_to_studio(&mut self, k: usize) {
        let Some(r) = self.settings.remotes.get(k).cloned() else { return };
        self.v4.rs_server = r.name;
        self.start_rustudio(true, false);
    }

    fn files_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut self.file_name);
        });
        ui.horizontal_wrapped(|ui| {
            if big(ui, "💾 Save .rblend").clicked() {
                let p = format!("{}.rblend", self.file_name);
                if self.run_cmd("export", json!({"format": "rblend", "path": p})).is_ok() {
                    self.doc.dirty = false;
                }
            }
            for f in ["glb", "gltf", "fbx", "obj", "usda"] {
                if big(ui, format!("Export .{f}")).clicked() {
                    let p = format!("{}.{f}", self.file_name);
                    let _ = self.run_cmd("export", json!({"format": f, "path": p}));
                }
            }
            if big(ui, "New scene").clicked() {
                self.checkpoint("new scene");
                self.doc.scene = Scene::startup();
            }
        });
        ui.separator();
        ui.label(RichText::new("Documents (Files app › On My iPhone › Rust Blender)").strong());
        let mut entries: Vec<(String, u64)> = std::fs::read_dir(&self.doc.docs_dir).map(|rd| rd.filter_map(|e| e.ok()).filter(|e| e.path().is_file()).map(|e| (e.file_name().to_string_lossy().to_string(), e.metadata().map(|m| m.len()).unwrap_or(0))).collect()).unwrap_or_default();
        entries.sort();
        for (n, size) in entries {
            ui.horizontal(|ui| {
                let ext = n.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                ui.label(format!("{n}  ({:.1} KB)", size as f64 / 1024.0));
                let action = match ext.as_str() {
                    "rblend" => Some("Open"),
                    "glb" | "gltf" | "obj" | "fbx" | "usda" | "usd" | "blend" => Some("Import"),
                    "png" | "jpg" | "jpeg" | "hdr" | "exr" => Some("Load image"),
                    "py" => Some("Load script"),
                    _ => None,
                };
                if let Some(a) = action {
                    if ui.button(a).clicked() {
                        if ext == "py" {
                            self.script = std::fs::read_to_string(self.doc.docs_dir.join(&n)).unwrap_or_default();
                            self.panel = Panel::Script;
                        } else {
                            let r = self.run_cmd("import", json!({"path": n}));
                            if ext == "rblend" && r.is_ok() {
                                self.file_name = n.trim_end_matches(".rblend").to_string();
                                self.doc.history = rb_core::project::History::new();
                            }
                        }
                    }
                }
            });
        }
    }

    fn script_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if big(ui, "▶ Run").clicked() {
                let code = self.script.clone();
                let r = self.py.run(&mut self.doc, &code);
                self.script_out = format!("{}{}", r.output, r.error.map(|e| format!("\n{e}")).unwrap_or_default());
                self.dirty = true;
            }
            if big(ui, "Save script.py").clicked() {
                let _ = std::fs::write(self.doc.docs_dir.join("script.py"), &self.script);
            }
            egui::ComboBox::from_id_salt("examples").selected_text("Examples").show_ui(ui, |ui| {
                for (n, code) in EXAMPLES {
                    if ui.button(*n).clicked() {
                        self.script = code.to_string();
                    }
                }
            });
        });
        ui.add(egui::TextEdit::multiline(&mut self.script).code_editor().desired_rows(12).desired_width(f32::INFINITY));
        ui.label("Output");
        ui.add(egui::TextEdit::multiline(&mut self.script_out.as_str()).code_editor().desired_rows(5).desired_width(f32::INFINITY));
        ui.separator();
        ui.label("Console");
        for l in self.console_hist.iter().rev().take(12).rev() {
            ui.monospace(l);
        }
        let resp = ui.add(egui::TextEdit::singleline(&mut self.console_line).hint_text(">>> rb.objects()").code_editor().desired_width(f32::INFINITY));
        if (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.button("Enter").clicked() {
            let line = std::mem::take(&mut self.console_line);
            if !line.trim().is_empty() {
                let r = self.py.console(&mut self.doc, &line);
                self.console_hist.push(format!(">>> {line}"));
                let out = format!("{}{}", r.output, r.error.unwrap_or_default());
                for l in out.lines() {
                    self.console_hist.push(l.to_string());
                }
                self.dirty = true;
            }
        }
    }

    fn ai_ui(&mut self, ui: &mut egui::Ui) {
        if self.settings.ai.api_key.is_empty() {
            ui.colored_label(Color32::YELLOW, "Add an OpenAI-compatible base URL + API key in Settings (e.g. OpenRouter or Groq free keys).");
        }
        for (user, t) in &self.ai_log {
            let (c, prefix) = if *user { (Color32::from_rgb(140, 200, 255), "You: ") } else if t.starts_with('→') || t.starts_with('←') { (Color32::GRAY, "") } else { (Color32::WHITE, "AI: ") };
            ui.colored_label(c, format!("{prefix}{t}"));
        }
        if self.ai_rx.is_some() {
            ui.spinner();
        }
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.ai_input).hint_text("e.g. make a low-poly tree and export it for Roblox").desired_width(ui.available_width() - 80.0));
            let send = (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) | ui.button("Send").clicked();
            if send {
                let t = std::mem::take(&mut self.ai_input);
                self.start_ai(t);
            }
        });
        if ui.button("Clear chat").clicked() {
            self.ai_log.clear();
            self.ai_history.clear();
        }
    }

    fn copy_text(&mut self, ui: &egui::Ui, text: String, what: &str) {
        ios::copy_text(&text);
        ui.ctx().copy_text(text);
        self.cloud_note = format!("{what} copied");
    }

    fn cloud_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Connect to cloud (one public MCP link for ChatGPT, Claude, Gemini, …)").strong());
        let mut restart = false;
        if ui.checkbox(&mut self.settings.cloud_enabled, "Connect to cloud").changed() {
            restart = true;
        }
        ui.horizontal(|ui| {
            ui.label("Relay");
            let r = ui.add(egui::TextEdit::singleline(&mut self.settings.cloud_relay).desired_width((ui.available_width() - 90.0).max(160.0)));
            if r.lost_focus() && r.changed() || r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                restart = true;
            }
            if self.settings.cloud_relay != rb_mcp::DEFAULT_RELAY && ui.small_button("Default").clicked() {
                self.settings.cloud_relay = rb_mcp::DEFAULT_RELAY.into();
                restart = true;
            }
        });
        if restart {
            self.save_settings();
            self.restart_cloud();
        }
        if !self.settings.cloud_enabled {
            ui.small("Turn this on and Rust Blender connects out to the relay, which gives you a private HTTPS link any cloud AI can use. Nothing is opened on your network.");
            return;
        }
        // status
        let (state, calls, log) = match self.cloud.as_ref().and_then(|c| c.status.lock().ok().map(|s| (s.state.clone(), s.calls, s.log.clone()))) {
            Some(x) => x,
            None => (CloudState::Connecting, 0, vec![]),
        };
        let mut reconnect = false;
        ui.horizontal_wrapped(|ui| match &state {
            CloudState::Online => {
                ui.colored_label(Color32::from_rgb(90, 210, 110), "Online");
                ui.small(format!("{calls} tool call(s) this session"));
            }
            CloudState::Connecting => {
                ui.colored_label(Color32::from_rgb(230, 190, 70), "Connecting…");
                ui.small("a sleeping relay can take up to a minute to wake");
            }
            CloudState::Retrying { at, error } => {
                let secs = at.saturating_duration_since(std::time::Instant::now()).as_secs();
                ui.colored_label(Color32::from_rgb(230, 90, 80), "Offline");
                ui.small(format!("{} · retry in {secs}s", rb_mcp::truncate(error, 80)));
                reconnect |= ui.small_button("Reconnect now").clicked();
            }
        });
        if reconnect {
            if let Some(c) = &self.cloud {
                c.reconnect_now();
            }
        }
        // link + copy + QR
        let cfg = self.cloud_config();
        let url = cfg.mcp_url();
        ui.label("Your MCP link (keep it private, it works like a password):");
        ui.add(egui::Label::new(RichText::new(&url).monospace()).wrap());
        ui.horizontal_wrapped(|ui| {
            if ui.button("Copy link").clicked() {
                self.copy_text(ui, url.clone(), "Link");
            }
            if ui.button("Copy SSE link").on_hover_text("for older clients that only speak HTTP+SSE").clicked() {
                self.copy_text(ui, cfg.sse_url(), "SSE link");
            }
            if self.cloud_note == "confirm_reset" {
                ui.label("Old link stops working.");
                if ui.button("Make new link").clicked() {
                    self.settings.cloud_pairing.clear();
                    self.settings.cloud_key.clear();
                    self.settings.cloud_secret.clear();
                    self.cloud_note = "New link made".into();
                    self.restart_cloud();
                }
                if ui.button("Cancel").clicked() {
                    self.cloud_note.clear();
                }
            } else if ui.button("New link…").clicked() {
                self.cloud_note = "confirm_reset".into();
            }
        });
        if !self.cloud_note.is_empty() && self.cloud_note != "confirm_reset" {
            ui.small(&self.cloud_note);
        }
        draw_qr(ui, &url, 200.0);
        // per-AI instructions
        ui.label(RichText::new("Add it to your AI").strong());
        const AIS: [&str; 5] = ["ChatGPT", "Claude", "Gemini CLI", "Claude Code", "Other"];
        ui.horizontal_wrapped(|ui| {
            for (k, n) in AIS.iter().enumerate() {
                ui.selectable_value(&mut self.cloud_ai, k, *n);
            }
        });
        let steps = match self.cloud_ai {
            0 => "ChatGPT (web, chatgpt.com): open Plugins in the sidebar › + › Add custom MCP server. Name it Rust Blender, paste the link under Connection, choose No authentication, tick \"I understand and want to continue\", then Create as a plugin. In a chat, type @ and pick Rust Blender. (Older accounts: Settings › Apps & Connectors › Advanced settings › Developer mode › Create.) OpenAI lists custom MCP servers for Business and Enterprise/Edu plans (check whether Add custom MCP server shows on Plus/Pro); the mobile app can't add them.".to_string(),
            1 => "Claude (claude.ai or Claude Desktop): Customize › Connectors › + Add › Add custom connector (or Custom › Web). Paste the link, Continue, set sign-in to No sign-in, then Add. Free plans get one custom connector.".to_string(),
            2 => format!("Gemini CLI: add to ~/.gemini/settings.json:\n{{ \"mcpServers\": {{ \"rustblender\": {{ \"httpUrl\": \"{url}\" }} }} }}"),
            3 => format!("Claude Code: claude mcp add --transport http rustblender {url}"),
            _ => "Any other AI or MCP client (Grok, Cursor, Hark, LM Studio, …): paste the link wherever it asks for a remote MCP server URL (Streamable HTTP, no auth). If it only speaks the older SSE transport, use Copy SSE link instead.".to_string(),
        };
        ui.add(egui::Label::new(RichText::new(steps).small()).wrap());
        ui.small("Keep Rust Blender open in the foreground while an AI works: iOS pauses apps in the background, and the link reconnects by itself when you come back.");
        for e in log.iter().rev().take(4) {
            ui.small(e);
        }
    }

    fn about_ui(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new(format!("About Rust Blender {} · Changelog", rb_core::VERSION)).id_salt("about").show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("changelog").max_height(320.0).show(ui, |ui| {
                for line in CHANGELOG.lines() {
                    let owned = strip_md_links(line.trim_end());
                    let l = owned.as_str();
                    if l.is_empty() || l.starts_with("<!--") || l.starts_with('[') {
                        continue;
                    }
                    if let Some(h) = l.strip_prefix("## ") {
                        ui.add_space(4.0);
                        ui.label(RichText::new(h).strong().size(17.0));
                    } else if let Some(h) = l.strip_prefix("### ") {
                        ui.label(RichText::new(h).strong());
                    } else if let Some(h) = l.strip_prefix("# ") {
                        ui.label(RichText::new(h).strong().size(19.0));
                    } else if let Some(b) = l.strip_prefix("- ") {
                        ui.add(egui::Label::new(RichText::new(format!("• {}", b.replace("**", "").replace('`', ""))).small()).wrap());
                    } else {
                        ui.add(egui::Label::new(RichText::new(l.replace("**", "").replace('`', "")).small()).wrap());
                    }
                }
            });
        });
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        self.connected_ais_ui(ui);
        ui.label(RichText::new("MCP server (this app as a tool server for AI agents)").strong());
        let mut restart = false;
        restart |= ui.checkbox(&mut self.settings.mcp_enabled, "Enabled").changed();
        ui.horizontal(|ui| {
            ui.label("Port");
            restart |= ui.add(egui::DragValue::new(&mut self.settings.mcp_port).range(1024..=65535)).changed();
            ui.label("Bearer token (optional)");
            restart |= ui.text_edit_singleline(&mut self.settings.mcp_token).lost_focus();
        });
        match &self.mcp {
            Some(s) => {
                let ip = rb_mcp::local_ip();
                ui.label(format!("Streamable HTTP endpoint: http://{ip}:{}/mcp  (also http://127.0.0.1:{}/mcp)", s.port, s.port));
                ui.small("Tools: list_objects, create_primitive, transform, edit_mesh, set_material, add_keyframe, run_python, export, screenshot, … Keep the app in the foreground while an agent works.");
                if let Ok(l) = s.log.lock() {
                    for e in l.iter().rev().take(5) {
                        ui.small(e);
                    }
                }
            }
            None => {
                ui.label(if self.mcp_error.is_empty() { "stopped".to_string() } else { format!("error: {}", self.mcp_error) });
            }
        }
        if restart {
            self.save_settings();
            self.restart_mcp();
        }
        ui.separator();
        self.cloud_ui(ui);
        ui.separator();
        ui.label(RichText::new("Remote MCP servers (used by AI chat and Send to Studio)").strong());
        let mut remove = None;
        let mut test = None;
        for (k, r) in self.settings.remotes.iter_mut().enumerate() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut r.enabled, "");
                    ui.text_edit_singleline(&mut r.name);
                    if ui.button("Test").clicked() {
                        test = Some(k);
                    }
                    if ui.button("✕").clicked() {
                        remove = Some(k);
                    }
                });
                ui.text_edit_singleline(&mut r.url);
                ui.add(egui::TextEdit::singleline(&mut r.token).password(true).hint_text("bearer token"));
            });
        }
        if let Some(k) = remove {
            self.settings.remotes.remove(k);
            self.save_settings();
        }
        if let Some(k) = test {
            let r = self.settings.remotes[k].clone();
            let mut c = rb_mcp::McpClient::new(&r.url, &r.token);
            self.remote_status = match c.list_tools() {
                Ok(t) => format!("{}: {} tools ({})", r.name, t.len(), t.iter().take(12).map(|x| x.name.clone()).collect::<Vec<_>>().join(", ")),
                Err(e) => format!("{}: {e}", r.name),
            };
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_remote.name).hint_text("name").desired_width(80.0));
            ui.add(egui::TextEdit::singleline(&mut self.new_remote.url).hint_text("https://…/mcp").desired_width(200.0));
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_remote.token).password(true).hint_text("token").desired_width(200.0));
            if ui.button("Add server").clicked() && !self.new_remote.url.is_empty() {
                let mut r = std::mem::take(&mut self.new_remote);
                if r.name.is_empty() {
                    r.name = format!("server{}", self.settings.remotes.len() + 1);
                }
                r.enabled = true;
                self.settings.remotes.push(r);
                self.new_remote.enabled = true;
                self.save_settings();
            }
        });
        if !self.remote_status.is_empty() {
            ui.label(&self.remote_status);
        }
        ui.separator();
        ui.label(RichText::new("AI chat (OpenAI-compatible)").strong());
        let mut ch = false;
        ui.horizontal(|ui| {
            ui.label("Base URL");
            ch |= ui.text_edit_singleline(&mut self.settings.ai.base_url).changed();
        });
        ui.horizontal(|ui| {
            ui.label("API key");
            ch |= ui.add(egui::TextEdit::singleline(&mut self.settings.ai.api_key).password(true)).changed();
        });
        ui.horizontal(|ui| {
            ui.label("Model");
            ch |= ui.text_edit_singleline(&mut self.settings.ai.model).changed();
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("OpenRouter preset").clicked() {
                self.settings.ai.base_url = "https://openrouter.ai/api/v1".into();
                self.settings.ai.model = "openrouter/free".into();
                ch = true;
            }
            if ui.button("Groq preset").clicked() {
                self.settings.ai.base_url = "https://api.groq.com/openai/v1".into();
                self.settings.ai.model = "openai/gpt-oss-120b".into();
                ch = true;
            }
        });
        ch |= ui.checkbox(&mut self.settings.autosave, "Autosave every minute (autosave.rblend)").changed();
        if ch {
            self.save_settings();
        }
        ui.separator();
        ui.small(format!("Rust Blender {} · Documents: {}", rb_core::VERSION, self.doc.docs_dir.display()));
        self.about_ui(ui);
    }
}

const CHANGELOG: &str = include_str!("../../CHANGELOG.md");

/// "[text](url)" -> "text" for showing markdown as plain labels.
fn strip_md_links(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let after = &rest[i + 1..];
        match (after.find("]("), after.find(']')) {
            (Some(j), Some(k)) if j == k => match after[j + 2..].find(')') {
                Some(e) => {
                    out.push_str(&rest[..i]);
                    out.push_str(&after[..j]);
                    rest = &after[j + 2 + e + 1..];
                }
                None => break,
            },
            _ => {
                out.push_str(&rest[..i + 1]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Draw `text` as a QR code (black on white, 2-module quiet zone).
fn draw_qr(ui: &mut egui::Ui, text: &str, size: f32) {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M) else {
        ui.small("(link too long for a QR code)");
        return;
    };
    let w = code.width();
    let colors = code.to_colors();
    let n = w + 4;
    let size = size.min(ui.available_width());
    let (rect, _) = ui.allocate_exact_size(EVec2::splat(size), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, Color32::WHITE);
    let cell = size / n as f32;
    for y in 0..w {
        for x in 0..w {
            if colors[y * w + x] == qrcode::Color::Dark {
                let min = rect.min + EVec2::new((x + 2) as f32 * cell, (y + 2) as f32 * cell);
                p.rect_filled(egui::Rect::from_min_size(min, EVec2::splat(cell + 0.5)), 0.0, Color32::BLACK);
            }
        }
    }
}

thread_local! {
    static PENDING: std::cell::RefCell<Vec<(u32, String, Option<u32>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Luau that rebuilds the mesh with EditableMesh in Roblox Studio (positions in studs, Y-up).
pub fn luau_editable_mesh(m: &rb_core::mesh::Mesh, world: Mat4, scale: f32, name: &str) -> String {
    let c = Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    let mut s = String::new();
    s.push_str("local AssetService = game:GetService(\"AssetService\")\nlocal em = AssetService:CreateEditableMesh()\nlocal V = {\n");
    for v in &m.verts {
        let p = c.transform_point3(world.transform_point3(*v)) * scale;
        s.push_str(&format!("{{{:.4},{:.4},{:.4}}},", p.x, p.y, p.z));
    }
    s.push_str("\n}\nlocal ids = {}\nfor i, p in ipairs(V) do ids[i] = em:AddVertex(Vector3.new(p[1], p[2], p[3])) end\nlocal T = {\n");
    for t in m.triangles() {
        s.push_str(&format!("{{{},{},{}}},", t[0] + 1, t[1] + 1, t[2] + 1));
    }
    s.push_str(&format!("\n}}\nfor _, t in ipairs(T) do em:AddTriangle(ids[t[1]], ids[t[2]], ids[t[3]]) end\nlocal part = AssetService:CreateMeshPartAsync(Content.fromObject(em))\npart.Name = {:?}\npart.Anchored = true\npart.Parent = workspace\nreturn \"inserted \" .. #T .. \" triangles\"\n", name));
    let _ = ek;
    s
}

const EXAMPLES: &[(&str, &str)] = &[
    ("Tower of cubes", "import rb\nfor i in range(4):\n    c = rb.add('cube', size=1, location=(0, 0, i * 1.1 + 0.5))\n    c.rotate(z=i * 15)\nprint(len(rb.objects()), 'objects')\n"),
    ("Animated bounce", "import rb\nb = rb.add('sphere', name='Ball', size=1)\nfor f, z in [(1, 3), (12, 0.5), (24, 3)]:\n    b.location = (0, 0, z)\n    b.key(f, channels=['location'])\nrb.frame(1)\n"),
    ("Extrude + subsurf", "import rb\nc = rb.add('cube', name='Blob')\nc.edit('select_faces', indices=[1])\nc.edit('extrude', distance=1.0)\nc.edit('scale', factor=0.5)\nc.modifier_add('subsurf', levels=2)\nc.edit('shade_smooth')\n"),
    ("Roblox export", "import rb\nrb.call('set_scene', units='studs')\nrig, body = rb.r15()\nprint(rb.call('validate_roblox'))\nprint(rb.export_roblox('MyCharacter', 'fbx'))\n"),
    ("Spiral of spheres", "import rb, math\nfor i in range(24):\n    a = i * 0.5\n    rb.add('ico_sphere', size=0.4, location=(math.cos(a) * 3, math.sin(a) * 3, i * 0.2))\n"),
];
