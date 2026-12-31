//! 0.5.0 UI: the "FX / 0.5" panel (remesh, sculpt extras, fluids, hair, force fields, dynamic
//! paint, ocean, rendering passes / denoise / baking, compositor, constraints, animation tools,
//! new object types, modeling ops), new sculpt brushes in Sculpt mode, and settings for the new
//! modifiers. A child module of `app`, so it extends `RbApp`. Every button runs the same command
//! as the matching MCP tool.
use super::*;
use rb_core::v5;

pub struct V5State {
    pub brush5: Option<v5::sculpt5::Brush5>,
    pub symmetry: [bool; 3],
    pub automask: v5::sculpt5::Automask,
    pub stroke: Option<v5::sculpt5::StrokeState>,
    pub voxel: f32,
    pub fluid_res: i64,
    pub bake_size: i64,
    pub field_kind: usize,
    pub field_strength: f32,
    pub tex_kind: usize,
    pub tex_scale: f32,
    pub pose_name: String,
    pub constraint_kind: usize,
    pub constraint_target: String,
    pub hair_count: i64,
    pub status: String,
}

impl Default for V5State {
    fn default() -> Self {
        V5State {
            brush5: None,
            symmetry: [true, false, false],
            automask: Default::default(),
            stroke: None,
            voxel: 0.1,
            fluid_res: 32,
            bake_size: 512,
            field_kind: 0,
            field_strength: 5.0,
            tex_kind: 0,
            tex_scale: 5.0,
            pose_name: "Pose".into(),
            constraint_kind: 0,
            constraint_target: String::new(),
            hair_count: 300,
            status: String::new(),
        }
    }
}

const FIELDS: [&str; 5] = ["wind", "vortex", "turbulence", "force", "drag"];
const TEXTURES: [&str; 8] = ["noise", "voronoi", "voronoi_color", "checker", "wave", "rings", "gradient", "spherical"];
const CONSTRAINTS: [&str; 8] = ["child_of", "damped_track", "stretch_to", "copy_transforms", "limit_rotation", "limit_scale", "floor", "follow_path"];

impl RbApp {
    fn v5_run(&mut self, label: &str, cmd: &str, args: Value) {
        self.checkpoint(label);
        match self.run_cmd(cmd, args) {
            Ok(v) => {
                let s = v.to_string();
                self.v5.status = format!("{label}: {}", if s.len() > 160 { format!("{}…", &s[..160]) } else { s });
            }
            Err(e) => self.v5.status = format!("{label}: {e}"),
        }
    }

    /// New sculpt brushes / symmetry / auto-masking in the Sculpt toolbar.
    pub(super) fn sculpt5_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        egui::ComboBox::from_id_salt("brush5").selected_text(self.v5.brush5.map(|b| format!("{b:?}")).unwrap_or("0.4 brushes".into())).show_ui(ui, |ui| {
            if ui.selectable_label(self.v5.brush5.is_none(), "0.4 brushes").clicked() {
                self.v5.brush5 = None;
            }
            for n in v5::sculpt5::Brush5::NAMES {
                let b = v5::sculpt5::Brush5::parse(n).unwrap();
                if ui.selectable_label(self.v5.brush5 == Some(b), format!("{b:?}")).clicked() {
                    self.v5.brush5 = Some(b);
                }
            }
        });
        for (i, l) in ["X", "Y", "Z"].iter().enumerate() {
            if toggle_btn(ui, self.v5.symmetry[i], &format!("Sym {l}")).clicked() {
                self.v5.symmetry[i] = !self.v5.symmetry[i];
            }
        }
        if toggle_btn(ui, self.v5.automask.topology, "Auto: topology").clicked() {
            self.v5.automask.topology = !self.v5.automask.topology;
        }
        if toggle_btn(ui, self.v5.automask.face_set, "Auto: face set").clicked() {
            self.v5.automask.face_set = !self.v5.automask.face_set;
        }
    }

    /// One dab with a 0.5.0 brush. Returns false when the 0.4 brushes are in use.
    pub(super) fn sculpt5_dab(&mut self, id: u64, center: Vec3, delta: Vec3, view_dir: Vec3, starting: bool) -> bool {
        let Some(b) = self.v5.brush5 else { return false };
        let o = v5::sculpt5::SculptOpts { brush: b, radius: self.brush_radius, strength: self.brush_strength, invert: self.extend, symmetry: self.v5.symmetry, automask: self.v5.automask, use_mask: true, layer_height: 0.3, view_dir };
        let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.mesh_mut()) else { return true };
        if starting || self.v5.stroke.as_ref().map(|s| s.start_pos.len() != m.verts.len()).unwrap_or(true) {
            self.v5.stroke = Some(v5::sculpt5::StrokeState::new(m));
        }
        let st = self.v5.stroke.as_mut().unwrap();
        v5::sculpt5::dab(m, center, delta, &o, st);
        true
    }

    /// Settings of the 0.5.0 modifiers in the modifier stack.
    pub(super) fn modifier5_ui(ui: &mut egui::Ui, m: &mut Modifier, names: &HashMap<u64, String>) -> bool {
        let mut c = false;
        match m {
            Modifier::Remesh { voxel, blocks, smooth } => {
                c |= ui.add(egui::Slider::new(voxel, 0.01..=1.0).logarithmic(true).text("voxel size")).changed();
                c |= ui.checkbox(blocks, "Blocks").changed();
                c |= ui.add(egui::Slider::new(smooth, 0..=10).text("smooth")).changed();
            }
            Modifier::Shrinkwrap { target, offset, project } => {
                ui.label(format!("onto {}", names.get(target).cloned().unwrap_or("?".into())));
                c |= ui.add(egui::Slider::new(offset, -0.5..=0.5).text("offset")).changed();
                c |= ui.checkbox(project, "Project along normals").changed();
            }
            Modifier::Displace { strength, mid, axis, .. } => {
                c |= ui.add(egui::Slider::new(strength, -2.0..=2.0).text("strength")).changed();
                c |= ui.add(egui::Slider::new(mid, 0.0..=1.0).text("midlevel")).changed();
                ui.horizontal(|ui| {
                    for (k, l) in ["Normal", "X", "Y", "Z"].iter().enumerate() {
                        c |= ui.selectable_value(axis, k as u8, *l).changed();
                    }
                });
            }
            Modifier::Lattice { object } => {
                ui.label(format!("lattice {}", names.get(object).cloned().unwrap_or("?".into())));
            }
            Modifier::Screw { angle_deg, steps, axis, offset } => {
                c |= ui.add(egui::Slider::new(angle_deg, 0.0..=720.0).text("angle")).changed();
                c |= ui.add(egui::Slider::new(steps, 2..=128).text("steps")).changed();
                c |= ui.add(egui::Slider::new(offset, -5.0..=5.0).text("screw")).changed();
                ui.horizontal(|ui| {
                    for (k, l) in ["X", "Y", "Z"].iter().enumerate() {
                        c |= ui.selectable_value(axis, k as u8, *l).changed();
                    }
                });
            }
            Modifier::Wireframe { thickness } => c |= ui.add(egui::Slider::new(thickness, 0.001..=0.5).text("thickness")).changed(),
            Modifier::DataTransfer { object, colors, uvs } => {
                ui.label(format!("from {}", names.get(object).cloned().unwrap_or("?".into())));
                c |= ui.checkbox(colors, "Vertex colors").changed();
                c |= ui.checkbox(uvs, "UVs").changed();
            }
            Modifier::Ocean { settings } => {
                c |= ui.add(egui::Slider::new(&mut settings.size, 1.0..=200.0).text("size")).changed();
                c |= ui.add(egui::Slider::new(&mut settings.resolution, 4..=8).text("resolution (2^n)")).changed();
                c |= ui.add(egui::Slider::new(&mut settings.wind_speed, 0.5..=40.0).text("wind")).changed();
                c |= ui.add(egui::Slider::new(&mut settings.wave_scale, 0.0..=5.0).text("wave scale")).changed();
                c |= ui.add(egui::Slider::new(&mut settings.choppiness, 0.0..=3.0).text("choppiness")).changed();
                c |= ui.add(egui::Slider::new(&mut settings.time_scale, 0.0..=4.0).text("speed")).changed();
            }
            _ => {}
        }
        c
    }

    /// The 0.5.0 panel.
    pub(super) fn v5_ui(&mut self, ui: &mut egui::Ui) {
        let name = self.active_name();
        if !self.v5.status.is_empty() {
            ui.label(RichText::new(&self.v5.status).small());
        }
        let n = name.clone().unwrap_or_default();
        egui::CollapsingHeader::new("Remesh & sculpt").default_open(true).show(ui, |ui| {
            ui.add(egui::Slider::new(&mut self.v5.voxel, 0.01..=1.0).logarithmic(true).text("voxel size"));
            ui.horizontal_wrapped(|ui| {
                let vx = self.v5.voxel;
                if big(ui, "Voxel remesh").clicked() {
                    self.v5_run("remesh", "remesh", json!({"name": n, "voxel_size": vx}));
                }
                if ui.button("+ Remesh modifier").clicked() {
                    self.v5_run("remesh", "remesh", json!({"name": n, "voxel_size": vx, "modifier": true}));
                }
            });
            ui.label("Mask");
            ui.horizontal_wrapped(|ui| {
                for op in ["clear", "invert", "grow", "shrink", "smooth", "cavity", "from_selection"] {
                    if ui.button(op).clicked() {
                        self.v5_run("mask", "sculpt_tools", json!({"name": n, "action": "mask", "op": op}));
                    }
                }
            });
            ui.label("Face sets");
            ui.horizontal_wrapped(|ui| {
                for op in ["normals", "loose_parts", "from_mask", "clear"] {
                    if ui.button(op).clicked() {
                        self.v5_run("face sets", "sculpt_tools", json!({"name": n, "action": "face_set", "op": op}));
                    }
                }
            });
            ui.label("Filters");
            ui.horizontal_wrapped(|ui| {
                for op in ["smooth", "inflate", "randomize", "sphere"] {
                    if ui.button(op).clicked() {
                        self.v5_run("filter", "sculpt_tools", json!({"name": n, "action": "filter", "op": op, "strength": 0.3}));
                    }
                }
            });
            ui.label("Multires");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Add 2 levels").clicked() {
                    self.v5_run("multires", "sculpt_tools", json!({"name": n, "action": "multires", "op": "add", "levels": 2}));
                }
                for l in 0..=2 {
                    if ui.button(format!("Show {l}")).clicked() {
                        self.v5_run("multires", "sculpt_tools", json!({"name": n, "action": "multires", "op": "level", "level": l}));
                    }
                }
                if ui.button("Apply").clicked() {
                    self.v5_run("multires", "sculpt_tools", json!({"name": n, "action": "multires", "op": "apply"}));
                }
            });
        });
        egui::CollapsingHeader::new("Fluids, hair & fields").show(ui, |ui| {
            ui.add(egui::Slider::new(&mut self.v5.fluid_res, 8..=96).text("fluid resolution"));
            let res = self.v5.fluid_res;
            ui.horizontal_wrapped(|ui| {
                if ui.button("Smoke domain").clicked() {
                    self.v5_run("fluid", "fluid", json!({"name": n, "action": "domain", "kind": "smoke", "resolution": res}));
                }
                if ui.button("Liquid domain").clicked() {
                    self.v5_run("fluid", "fluid", json!({"name": n, "action": "domain", "kind": "liquid", "resolution": res}));
                }
                for (l, t) in [("Smoke flow", "smoke"), ("Fire flow", "fire"), ("Liquid flow", "liquid")] {
                    if ui.button(l).clicked() {
                        let mode = if t == "liquid" { "geometry" } else { "inflow" };
                        self.v5_run("fluid", "fluid", json!({"name": n, "action": "flow", "flow_type": t, "mode": mode}));
                    }
                }
                if ui.button("Obstacle").clicked() {
                    self.v5_run("fluid", "fluid", json!({"name": n, "action": "effector"}));
                }
                if big(ui, "Bake fluid").clicked() {
                    self.v5_run("bake fluid", "fluid", json!({"name": n, "action": "bake"}));
                }
                if ui.button("Export liquid OBJs").clicked() {
                    self.v5_run("export", "fluid", json!({"name": n, "action": "export_sequence", "path_prefix": format!("{n}_liquid")}));
                }
            });
            ui.add(egui::Slider::new(&mut self.v5.hair_count, 10..=5000).text("hair guides"));
            let hc = self.v5.hair_count;
            ui.horizontal_wrapped(|ui| {
                if ui.button("Add hair").clicked() {
                    self.v5_run("hair", "hair", json!({"name": n, "action": "add", "count": hc}));
                }
                if ui.button("Comb +X").clicked() {
                    let c = self.doc.scene.cursor;
                    self.v5_run("comb", "hair", json!({"name": n, "action": "comb", "center": c.to_array(), "radius": 1.0, "direction": [1, 0, 0]}));
                }
                if ui.button("Bake hair dynamics").clicked() {
                    self.v5_run("hair", "hair", json!({"name": n, "action": "bake"}));
                }
                if ui.button("Free hair cache").clicked() {
                    self.v5_run("hair", "hair", json!({"name": n, "action": "free"}));
                }
            });
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("field").selected_text(FIELDS[self.v5.field_kind]).show_ui(ui, |ui| {
                    for (i, f) in FIELDS.iter().enumerate() {
                        ui.selectable_value(&mut self.v5.field_kind, i, *f);
                    }
                });
                ui.add(egui::Slider::new(&mut self.v5.field_strength, -20.0..=20.0).text("strength"));
                if ui.button("Add field at cursor").clicked() {
                    let c = self.doc.scene.cursor;
                    let k = FIELDS[self.v5.field_kind];
                    let st = self.v5.field_strength;
                    self.v5_run("field", "force_field", json!({"action": "add", "name": format!("Field_{k}"), "type": k, "strength": st, "location": c.to_array()}));
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Paint canvas").clicked() {
                    self.v5_run("paint", "dynamic_paint", json!({"name": n, "action": "canvas"}));
                }
                if ui.button("Paint brush").clicked() {
                    self.v5_run("paint", "dynamic_paint", json!({"name": n, "action": "brush"}));
                }
                if ui.button("Bake paint").clicked() {
                    self.v5_run("paint", "dynamic_paint", json!({"name": n, "action": "bake"}));
                }
                if ui.button("+ Ocean modifier").clicked() {
                    self.v5_run("ocean", "add_modifier", json!({"name": n, "type": "ocean"}));
                }
            });
        });
        egui::CollapsingHeader::new("Shading & render").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("tex").selected_text(TEXTURES[self.v5.tex_kind]).show_ui(ui, |ui| {
                    for (i, f) in TEXTURES.iter().enumerate() {
                        ui.selectable_value(&mut self.v5.tex_kind, i, *f);
                    }
                });
                ui.add(egui::Slider::new(&mut self.v5.tex_scale, 0.2..=40.0).logarithmic(true).text("scale"));
                if ui.button("Procedural base color").clicked() {
                    let (k, sc) = (TEXTURES[self.v5.tex_kind], self.v5.tex_scale);
                    self.v5_run("texture", "procedural_texture", json!({"name": n, "type": k, "scale": sc, "bake_size": 512}));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (l, args) in [("Glass", json!({"transmission": 1.0, "ior": 1.45})), ("Car paint (coat)", json!({"coat": 1.0, "coat_roughness": 0.05})), ("Velvet (sheen)", json!({"sheen": 1.0})), ("Skin (subsurface)", json!({"subsurface": 0.6})), ("Brushed (aniso)", json!({"anisotropy": 0.8})), ("Fog volume", json!({"transmission": 1.0, "ior": 1.0, "volume_density": 1.5}))] {
                    if ui.button(l).clicked() {
                        let mut a = args.clone();
                        a["name"] = json!(n);
                        self.v5_run("principled", "principled", a);
                    }
                }
            });
            ui.checkbox(&mut self.doc.scene.render.denoise, "Denoise path-traced renders");
            ui.add(egui::Slider::new(&mut self.v5.bake_size, 64..=2048).text("bake size"));
            let bs = self.v5.bake_size;
            ui.horizontal_wrapped(|ui| {
                for t in ["ao", "normal", "curvature", "combined", "diffuse"] {
                    if ui.button(format!("Bake {t}")).clicked() {
                        self.v5_run("bake", "bake_texture", json!({"name": n, "type": t, "size": bs, "samples": 32, "path": format!("{n}_{t}.png")}));
                    }
                }
            });
            if big(ui, "Render passes (Files)").clicked() {
                let f = format!("{}_passes", self.file_name);
                self.v5_run("passes", "render_passes", json!({"path_prefix": f, "width": 640, "height": 480, "samples": 32, "denoise": true}));
            }
            ui.label("Compositor (runs after renders)");
            ui.horizontal_wrapped(|ui| {
                for p in ["bloom", "denoise", "grade"] {
                    if ui.button(p).clicked() {
                        self.v5_run("compositor", "compositor", json!({"action": "preset", "preset": p}));
                    }
                }
                if ui.button("Off").clicked() {
                    self.v5_run("compositor", "compositor", json!({"action": "disable"}));
                }
                if ui.button("Render composite").clicked() {
                    self.v5_run("compositor", "compositor", json!({"action": "render", "path": "composite.png", "width": 640, "height": 480}));
                }
            });
        });
        egui::CollapsingHeader::new("Rigging & animation").show(ui, |ui| {
            let others: Vec<String> = self.doc.scene.objects.iter().map(|o| o.name.clone()).filter(|x| Some(x) != name.as_ref()).collect();
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("c5").selected_text(CONSTRAINTS[self.v5.constraint_kind]).show_ui(ui, |ui| {
                    for (i, f) in CONSTRAINTS.iter().enumerate() {
                        ui.selectable_value(&mut self.v5.constraint_kind, i, *f);
                    }
                });
                egui::ComboBox::from_id_salt("c5t").selected_text(if self.v5.constraint_target.is_empty() { "target" } else { &self.v5.constraint_target }).show_ui(ui, |ui| {
                    for o in &others {
                        ui.selectable_value(&mut self.v5.constraint_target, o.clone(), o);
                    }
                });
                if ui.button("Add constraint").clicked() {
                    let mut a = json!({"name": n, "type": CONSTRAINTS[self.v5.constraint_kind]});
                    if !self.v5.constraint_target.is_empty() {
                        a["target"] = json!(self.v5.constraint_target);
                    }
                    self.v5_run("constraint", "add_constraint", a);
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (l, t) in [("F-mod: noise", "noise"), ("F-mod: cycles", "cycles"), ("F-mod: stepped", "stepped")] {
                    if ui.button(l).clicked() {
                        for c in 0..3 {
                            self.v5_run("fcurve modifier", "fcurve_modifier", json!({"name": n, "action": "add", "curve": c, "type": t, "strength": 0.2}));
                        }
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.v5.pose_name).desired_width(90.0));
                let p = self.v5.pose_name.clone();
                if ui.button("Save pose").clicked() {
                    self.v5_run("pose", "pose_library", json!({"name": n, "action": "save", "pose": p}));
                }
                if ui.button("Apply pose").clicked() {
                    let f = self.doc.scene.frame;
                    self.v5_run("pose", "pose_library", json!({"name": n, "action": "apply", "pose": p, "key_frame": f}));
                }
                for m in ["replace", "add", "multiply"] {
                    if ui.button(format!("Strip 0: {m}")).clicked() {
                        self.v5_run("nla", "nla_blend", json!({"name": n, "strip": 0, "mode": m}));
                    }
                }
            });
            if ui.button("Motion path (status)").clicked() {
                self.v5_run("motion path", "motion_path", json!({"name": n, "step": 5}));
            }
            // dope sheet summary
            let ds = rb_core::v5::anim5::dope_sheet(&self.doc.scene);
            for row in ds.as_array().cloned().unwrap_or_default().iter().take(12) {
                ui.label(RichText::new(format!("◆ {}: keys at {}", row["object"].as_str().unwrap_or(""), row["summary"])).small());
            }
        });
        egui::CollapsingHeader::new("Add & modeling").show(ui, |ui| {
            let c = self.doc.scene.cursor.to_array();
            ui.horizontal_wrapped(|ui| {
                if ui.button("Metaball").clicked() {
                    self.v5_run("metaball", "metaball", json!({"action": "add", "location": c}));
                }
                if ui.button("+ ball").clicked() {
                    self.v5_run("metaball", "metaball", json!({"action": "add_element", "name": n, "co": [0.9, 0, 0], "radius": 0.8}));
                }
                if ui.button("NURBS curve").clicked() {
                    self.v5_run("nurbs", "nurbs", json!({"action": "add_curve", "bevel": 0.05}));
                }
                if ui.button("NURBS surface").clicked() {
                    self.v5_run("nurbs", "nurbs", json!({"action": "add_surface"}));
                }
                if ui.button("Point cloud from mesh").clicked() {
                    self.v5_run("points", "point_cloud", json!({"action": "from_mesh", "name": format!("{n}_points"), "source": n}));
                }
                if ui.button("Lattice → bind").clicked() {
                    let ln = format!("{n}_Lattice");
                    self.v5_run("lattice", "lattice", json!({"action": "add", "name": ln, "resolution": [3, 3, 3], "scale": [3, 3, 3], "location": c}));
                    self.v5_run("lattice", "lattice", json!({"action": "bind", "name": ln, "target": n}));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for m in ["selected", "loose", "material"] {
                    if ui.button(format!("Separate {m}")).clicked() {
                        self.v5_run("separate", "separate", json!({"name": n, "mode": m}));
                    }
                }
                if ui.button("Pack UVs (rotate)").clicked() {
                    self.v5_run("uv pack", "uv_pack", json!({"name": n, "rotate": true}));
                }
                if ui.button("Pack UVs into 4 UDIMs").clicked() {
                    self.v5_run("uv pack", "uv_pack", json!({"name": n, "rotate": true, "tiles": 4}));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (l, op, p) in [("Edge slide", "edge_slide", json!({"factor": 0.5})), ("Dissolve edges", "dissolve", json!({"mode": "edges"})), ("Dissolve verts", "dissolve", json!({"mode": "verts"})), ("Dissolve faces", "dissolve", json!({"mode": "faces"})), ("Grid fill", "grid_fill", json!({})), ("Rip", "rip", json!({"direction": [1, 0, 0]}))] {
                    if ui.button(l).clicked() {
                        self.v5_run(l, "edit_mesh", json!({"name": n, "op": op, "params": p}));
                    }
                }
            });
        });
    }
}
