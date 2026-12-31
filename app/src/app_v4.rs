//! 0.4.0 UI: one-tap Export to Rustudio, Connected AIs (list + badge), freehand knife,
//! snapping for rotate/scale and to edges. A child module of `app`, so it extends `RbApp`.
use super::*;
use rb_core::snapping::SnapTarget;
use std::sync::mpsc::Receiver;

pub enum RsEvent {
    Log(String),
    Done(Result<String, String>),
}

pub struct V4State {
    pub vp_ao: bool,
    pub vp_ao_strength: f32,
    pub knife_free: bool,
    pub knife_path: Vec<Pos2>,
    pub rs_selected_only: bool,
    pub rs_glb: bool,
    pub rs_fix: bool,
    pub rs_server: String,
    pub rs_job: Option<Receiver<RsEvent>>,
    pub rs_log: Vec<String>,
    pub rs_result: Option<Result<String, String>>,
    pub rs_last: Option<(bool, bool)>, // (active mesh only, file only) of the last run, for Retry
    pub rs_new_url: String,
    pub rs_new_token: String,
    pub rs_link: String,
}

impl Default for V4State {
    fn default() -> Self {
        V4State {
            vp_ao: true,
            vp_ao_strength: 1.5,
            knife_free: true,
            knife_path: vec![],
            rs_selected_only: false,
            rs_glb: false,
            rs_fix: true,
            rs_server: String::new(),
            rs_job: None,
            rs_log: vec![],
            rs_result: None,
            rs_last: None,
            rs_new_url: String::new(),
            rs_new_token: String::new(),
            rs_link: String::new(),
        }
    }
}

pub fn ago(s: u64) -> String {
    match s {
        0..=4 => "just now".into(),
        5..=59 => format!("{s} s ago"),
        60..=3599 => format!("{} min ago", s / 60),
        _ => format!("{} h ago", s / 3600),
    }
}

impl RbApp {
    // ---------------------------------------------------------------- tools with app-only steps

    /// Run a tool for MCP / cloud / AI chat. `export_rustudio` with `send` or `upload` also talks to
    /// the network here (the core command only writes the file).
    pub(super) fn exec_tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        let mut out = rb_script::execute(&mut self.py, &mut self.doc, name, args)?;
        if name != "export_rustudio" {
            return Ok(out);
        }
        let path = out["path"].as_str().unwrap_or("").to_string();
        let file = out["file"].as_str().unwrap_or("model.fbx").to_string();
        if let Some(send) = args.get("send").and_then(|x| x.as_str()) {
            let servers = self.settings.remotes.clone();
            let Some(server) = rb_mcp::rustudio::choose_server(&servers, Some(send).filter(|s| !s.is_empty() && *s != "auto").or(None)).cloned() else {
                return Err(format!("no remote MCP server named {send:?} (add your Rustudio window in Settings › Remote MCP servers)"));
            };
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            let mut log = vec![];
            match rb_mcp::rustudio::send_file(&server, &file, &bytes, None, &mut |l| log.push(l)) {
                Ok(r) => out["sent"] = json!({"server": server.name, "tool": r.tool, "result": r.message, "attempts": r.attempts}),
                Err(e) => return Err(format!("exported {path} but sending failed: {e}")),
            }
        }
        if args.get("upload").and_then(|x| x.as_bool()).unwrap_or(false) {
            if !self.settings.cloud_enabled {
                return Err("upload needs Settings › MCP › Connect to cloud turned on".into());
            }
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            let url = rb_mcp::cloud::upload_temp(&self.cloud_config(), &file, &bytes).map_err(|e| format!("upload failed: {e}"))?;
            out["url"] = json!(url);
            out["url_expires_in_s"] = json!(900);
        }
        if out.get("sent").is_some() {
            if let Some(o) = out.as_object_mut() {
                o.remove("rustudio_call");
            }
        }
        Ok(out)
    }

    pub(super) fn pump_v4(&mut self) {
        if let Some(rx) = &self.v4.rs_job {
            let mut done = false;
            while let Ok(e) = rx.try_recv() {
                match e {
                    RsEvent::Log(s) => {
                        self.v4.rs_log.push(s);
                        if self.v4.rs_log.len() > 8 {
                            self.v4.rs_log.remove(0);
                        }
                    }
                    RsEvent::Done(r) => {
                        self.status = match &r {
                            Ok(m) => format!("Rustudio: {m}"),
                            Err(e) => format!("Rustudio: {}", rb_mcp::truncate(e, 80)),
                        };
                        self.v4.rs_result = Some(r);
                        done = true;
                    }
                }
            }
            if done {
                self.v4.rs_job = None;
            }
        }
    }

    // ---------------------------------------------------------------- Export to Rustudio

    fn rs_server(&self) -> Option<RemoteServer> {
        let name = Some(self.v4.rs_server.as_str()).filter(|s| !s.is_empty());
        rb_mcp::rustudio::choose_server(&self.settings.remotes, name).or_else(|| rb_mcp::rustudio::choose_server(&self.settings.remotes, None)).cloned()
    }

    /// Export (on this thread: it reads the scene) and send (on a worker, with retries).
    pub(super) fn start_rustudio(&mut self, active_only: bool, file_only: bool) {
        if self.v4.rs_job.is_some() {
            return;
        }
        self.v4.rs_log.clear();
        self.v4.rs_result = None;
        self.v4.rs_last = Some((active_only, file_only));
        let mut scene = self.doc.scene.clone();
        let mut luau = None;
        let selected_only = if active_only {
            let Some(id) = self.active_id() else {
                self.v4.rs_result = Some(Err("Select a mesh first.".into()));
                return;
            };
            scene.selected = vec![id];
            // Luau fallback for bridges without an import tool (small meshes only)
            let ev = rb_core::eval::evaluate(&self.doc.scene, None, true);
            if let (Some(m), Some(w)) = (ev.get(id).and_then(|e| e.mesh.clone()), ev.world.get(&id)) {
                if m.tri_count() <= 5000 {
                    luau = Some(luau_editable_mesh(&m, *w, rb_core::roblox::to_studs(&self.doc.scene), &self.active_name().unwrap_or("Mesh".into())));
                }
            }
            true
        } else {
            self.v4.rs_selected_only && !scene.selected.is_empty()
        };
        let name = if active_only || selected_only { self.active_name().unwrap_or_else(|| self.file_name.clone()) } else { self.file_name.clone() };
        let opts = rb_core::roblox::RustudioOpts {
            selected_only,
            format: if self.v4.rs_glb { rb_core::roblox::RobloxFormat::Glb } else { rb_core::roblox::RobloxFormat::Fbx },
            fix: self.v4.rs_fix,
            name,
            ..Default::default()
        };
        let pkg = match rb_core::roblox::export_rustudio(&scene, &opts) {
            Ok(p) => p,
            Err(e) => {
                self.v4.rs_result = Some(Err(format!("Export failed: {e}")));
                return;
            }
        };
        if !pkg.report.ok || pkg.bytes.is_empty() {
            self.v4.rs_result = Some(Err(format!("Not exported: {}", pkg.report.errors.join("; "))));
            return;
        }
        for f in &pkg.fixes {
            self.v4.rs_log.push(format!("fixed: {f}"));
        }
        // keep a copy in Documents (Files app) either way
        let (stem, ext) = pkg.file_name.rsplit_once('.').unwrap_or((&pkg.file_name, "fbx"));
        let saved = self.doc.docs_dir.join(format!("{stem}_rustudio.{ext}"));
        let _ = std::fs::write(&saved, &pkg.bytes);
        self.v4.rs_log.push(format!("{} · {:.1} MB · {:.1} × {:.1} × {:.1} studs{}{}", pkg.file_name, pkg.bytes.len() as f64 / 1e6, pkg.size_studs[0], pkg.size_studs[1], pkg.size_studs[2], if pkg.rigged { " · rig" } else { "" }, if pkg.animated { " · animated" } else { "" }));
        if file_only {
            self.v4.rs_result = Some(Ok(format!("saved {} to Files (On My iPhone › Rust Blender)", saved.file_name().and_then(|x| x.to_str()).unwrap_or(""))));
            return;
        }
        let Some(server) = self.rs_server() else {
            self.v4.rs_result = Some(Err("Add your Rustudio window first: in Rustudio open the MCP panel, copy its URL and token, and paste them below.".into()));
            return;
        };
        let (tx, rx) = channel();
        self.v4.rs_job = Some(rx);
        let file = pkg.file_name.clone();
        let bytes = pkg.bytes;
        std::thread::spawn(move || {
            let tx2 = tx.clone();
            let r = rb_mcp::rustudio::send_file(&server, &file, &bytes, luau, &mut |l| {
                let _ = tx2.send(RsEvent::Log(l));
            });
            let _ = tx.send(RsEvent::Done(r.map(|r| format!("{} → {} ({})", file, server.name, r.message))));
        });
    }

    fn start_rustudio_link(&mut self) {
        let scene = self.doc.scene.clone();
        let opts = rb_core::roblox::RustudioOpts { selected_only: self.v4.rs_selected_only && !scene.selected.is_empty(), format: if self.v4.rs_glb { rb_core::roblox::RobloxFormat::Glb } else { rb_core::roblox::RobloxFormat::Fbx }, fix: self.v4.rs_fix, name: self.file_name.clone(), ..Default::default() };
        match rb_core::roblox::export_rustudio(&scene, &opts) {
            Ok(p) if p.report.ok && !p.bytes.is_empty() => match rb_mcp::cloud::upload_temp(&self.cloud_config(), &p.file_name, &p.bytes) {
                Ok(url) => {
                    self.v4.rs_link = url.clone();
                    ios::copy_text(&url);
                    self.v4.rs_result = Some(Ok("link copied (works for 15 minutes)".into()));
                }
                Err(e) => self.v4.rs_result = Some(Err(format!("Upload failed: {e}"))),
            },
            Ok(p) => self.v4.rs_result = Some(Err(format!("Not exported: {}", p.report.errors.join("; ")))),
            Err(e) => self.v4.rs_result = Some(Err(e.to_string())),
        }
    }

    pub(super) fn rustudio_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Export to Rustudio").strong().size(16.0));
        ui.small("One tap: checks and fixes a copy of your scene for Roblox (20,000 triangles per mesh, textures up to 1024 px, names Roblox keeps), writes one file in studs with bones, skin, animation and textures inside, and imports it into the place open in Rustudio.");
        let has_server = !self.settings.remotes.is_empty();
        if has_server {
            let names: Vec<String> = self.settings.remotes.iter().map(|r| r.name.clone()).collect();
            let cur = self.rs_server().map(|s| s.name).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label("Send to");
                egui::ComboBox::from_id_salt("rs_target").selected_text(&cur).show_ui(ui, |ui| {
                    for n in &names {
                        if ui.selectable_label(*n == cur, n).clicked() {
                            self.v4.rs_server = n.clone();
                        }
                    }
                });
            });
        } else {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label("Connect your Rustudio window (once):");
                ui.small("In Rustudio (web.rustudio.org or the app) open the MCP panel and copy the server URL and token.");
                ui.add(egui::TextEdit::singleline(&mut self.v4.rs_new_url).hint_text("https://web.rustudio.org/__mcp/…").desired_width(f32::INFINITY));
                ui.add(egui::TextEdit::singleline(&mut self.v4.rs_new_token).password(true).hint_text("token").desired_width(f32::INFINITY));
                if ui.add_enabled(self.v4.rs_new_url.starts_with("http"), egui::Button::new("Add Rustudio")).clicked() {
                    self.settings.remotes.push(RemoteServer { name: "Rustudio".into(), url: self.v4.rs_new_url.trim().into(), token: self.v4.rs_new_token.trim().into(), enabled: true });
                    self.save_settings();
                    self.v4.rs_new_url.clear();
                    self.v4.rs_new_token.clear();
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.v4.rs_selected_only, "Selected only");
            ui.checkbox(&mut self.v4.rs_fix, "Fix limits");
            ui.selectable_value(&mut self.v4.rs_glb, false, "FBX");
            ui.selectable_value(&mut self.v4.rs_glb, true, "GLB");
        });
        let busy = self.v4.rs_job.is_some();
        ui.horizontal_wrapped(|ui| {
            let b = egui::Button::new(RichText::new(if busy { "⏳ Sending…" } else { "⇪ Export to Rustudio" }).size(17.0).strong()).fill(Color32::from_rgb(40, 110, 200)).min_size(egui::vec2(200.0, 44.0));
            if ui.add_enabled(!busy, b).clicked() {
                self.start_rustudio(false, false);
            }
            if ui.add_enabled(!busy, egui::Button::new("Save file only").min_size(egui::vec2(0.0, 44.0))).clicked() {
                self.start_rustudio(false, true);
            }
            if self.settings.cloud_enabled && ui.add_enabled(!busy, egui::Button::new("Copy download link").min_size(egui::vec2(0.0, 44.0))).on_hover_text("Puts the file on your cloud relay for 15 minutes").clicked() {
                self.start_rustudio_link();
            }
        });
        for l in &self.v4.rs_log {
            ui.small(l);
        }
        match &self.v4.rs_result {
            Some(Ok(m)) => {
                ui.colored_label(Color32::from_rgb(90, 200, 110), format!("✔ {m}"));
            }
            Some(Err(e)) => {
                let e = e.clone();
                ui.colored_label(Color32::from_rgb(240, 110, 90), format!("✖ {e}"));
                if let Some((a, f)) = self.v4.rs_last {
                    if !busy && big(ui, "↻ Retry").clicked() {
                        self.start_rustudio(a, f);
                    }
                }
            }
            None => {}
        }
        if !self.v4.rs_link.is_empty() {
            ui.small(&self.v4.rs_link);
        }
    }

    // ---------------------------------------------------------------- Connected AIs

    pub(super) fn ai_badge(&mut self, ui: &mut egui::Ui) {
        if self.mcp.is_none() && self.cloud.is_none() {
            return;
        }
        let list = rb_mcp::clients::list();
        let active = list.iter().filter(|c| c.active()).count();
        let (txt, col) = if list.is_empty() { ("🤖 0".to_string(), Color32::from_gray(130)) } else { (format!("🤖 {}", list.len()), if active > 0 { Color32::from_rgb(90, 210, 120) } else { Color32::from_rgb(200, 190, 120) }) };
        let tip = if list.is_empty() { "No AI connected".to_string() } else { list.iter().map(|c| format!("{} ({})", c.label, if c.via == "cloud" { "cloud" } else { "Wi-Fi" })).collect::<Vec<_>>().join(", ") };
        if ui.add(egui::Button::new(RichText::new(txt).color(col).strong()).min_size(egui::vec2(44.0, 36.0))).on_hover_text(format!("Connected AIs: {tip}")).clicked() {
            self.panel = Panel::Settings;
            self.show_panel = true;
        }
    }

    pub(super) fn connected_ais_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Connected AIs").strong());
        let list = rb_mcp::clients::list();
        if list.is_empty() {
            ui.small("No AI is connected right now. Paste your cloud link (below) or the local URL into ChatGPT, Claude, Gemini, Grok, Hark or another MCP client; it shows up here when it connects.");
        }
        for c in &list {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let dot = if c.active() { Color32::from_rgb(90, 210, 120) } else { Color32::from_gray(140) };
                    ui.label(RichText::new("●").color(dot));
                    ui.label(RichText::new(&c.label).strong());
                    if !c.version.is_empty() {
                        ui.small(format!("v{}", c.version.trim_start_matches('v')));
                    }
                    if !c.name.is_empty() && c.name != c.label {
                        ui.small(format!("({})", c.name));
                    }
                });
                let via = if c.via == "cloud" { "Cloud link" } else { "Local network" };
                let tr = if c.transport == "sse" { "SSE" } else { "HTTP" };
                ui.small(format!("{via} · {tr} · connected {} · {}", ago(rb_mcp::clients::now().saturating_sub(c.first_seen)), if c.active() { "active now".to_string() } else { format!("last seen {}", ago(c.idle_s())) }));
                if c.calls > 0 {
                    ui.small(format!("{} tool call{} · last: {}", c.calls, if c.calls == 1 { "" } else { "s" }, c.last_tool));
                }
            });
        }
        if let Some(link) = &self.cloud {
            if let Ok(s) = link.status.lock() {
                if s.state == CloudState::Online && !s.relay_version.is_empty() && s.relay_version.as_str() < "0.4" {
                    ui.small(format!("The relay ({}) is older than 0.4.0 and doesn't report cloud clients yet; only local-network clients are listed.", s.relay_version));
                }
            }
        }
        ui.separator();
    }

    // ---------------------------------------------------------------- freehand knife

    pub(super) fn knife_path_cut(&mut self, path: &[Vec2], size: Vec2) {
        let Some(id) = self.active_id() else { return };
        let Some(name) = self.active_name() else { return };
        let mut pts: Vec<Vec2> = vec![];
        for p in path {
            if pts.last().map(|l| l.distance(*p) > 8.0).unwrap_or(true) {
                pts.push(*p);
            }
        }
        if pts.len() < 2 {
            return;
        }
        let inv = self.doc.scene.world_matrix(id).inverse();
        let local: Vec<[f32; 3]> = pts.iter().map(|p| {
            let (o, d) = self.cam.ray(*p, size);
            inv.transform_point3(o + d * self.cam.dist).to_array()
        }).collect();
        let mut params = json!({"points": local});
        if self.cam.ortho {
            let (_, d) = self.cam.ray(size * 0.5, size);
            params["view_dir"] = json!(inv.transform_vector3(d).normalize_or(Vec3::NEG_Z).to_array());
        } else {
            params["eye"] = json!(inv.transform_point3(self.cam.eye()).to_array());
        }
        let _ = self.run_cmd("edit_mesh", json!({"name": name, "op": "knife_path", "params": params}));
    }

    // ---------------------------------------------------------------- snapping

    pub(super) fn snap_kind(&self) -> SnapTarget {
        SnapTarget::from_index(self.snap_target)
    }

    /// Meshes to snap to (world matrix + mesh), from the scene as it was when the drag started:
    /// other visible objects, plus the edited mesh's unselected part.
    pub(super) fn snap_meshes(&self, before: &Scene, id: u64) -> Vec<(Mat4, rb_core::mesh::Mesh)> {
        let edit = self.mode == Mode::Edit;
        let moving: Vec<u64> = if edit { vec![] } else if before.selected.contains(&id) { before.selected.clone() } else { vec![id] };
        let ev = rb_core::eval::evaluate(before, None, true);
        let mut out = vec![];
        for eo in &ev.objects {
            if moving.contains(&eo.id) || !before.object(eo.id).map(|o| o.visible).unwrap_or(false) {
                continue;
            }
            if edit && eo.id == id {
                if self.snap_kind() == SnapTarget::Face {
                    continue;
                }
                if let Some(m) = before.object(id).and_then(|o| o.mesh()) {
                    let mut c = m.clone();
                    let sel = c.sel.clone();
                    c.remove_verts_where(|i| sel.get(i).copied().unwrap_or(false));
                    out.push((eo.world, c));
                }
                continue;
            }
            if let Some(m) = &eo.mesh {
                out.push((eo.world, m.clone()));
            }
        }
        out
    }
}
