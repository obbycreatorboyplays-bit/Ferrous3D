//! 0.3.0 UI: physics panel, geometry nodes + shader node canvases, graph editor, drivers,
//! grease pencil drawing, render/world settings. A child module of `app`, so it extends `RbApp`.
use super::*;
use crate::node_canvas::{self, CLink, CNode, CSock, CanvasAction, CanvasView};
use rb_core::anim::{Extrapolation, HandleType};
use rb_core::geonodes::{GVal, GeoNodeKind, GeoTree, MathOp, RandType, SockType, VecOp};
use rb_core::physics::{RbShape, RbType, SoftKind};

/// Graph editor view + selection.
#[derive(Default)]
pub struct GraphState {
    /// visible range: x0, x1 (frames), y0, y1 (values)
    pub range: Option<[f32; 4]>,
    /// (curve, key, part: 0 key, -1 left handle, 1 right handle)
    pub sel: Option<(usize, usize, i8)>,
    pub dragging: Option<(usize, usize, i8)>,
    pub hidden: Vec<bool>,
    pub obj: Option<u64>,
}

pub struct V3State {
    pub geo_view: CanvasView,
    pub shader_view: CanvasView,
    pub canvas_h: f32,
    pub graph: GraphState,
    pub gp_color: [f32; 4],
    pub gp_fill: bool,
    pub gp_fill_color: [f32; 4],
    pub gp_thickness: f32,
    pub gp_points: Vec<(Vec3, f32)>,
    pub pt_job: Option<Receiver<rb_core::render::Image>>,
    pub pt_started: f64,
    pub vp_shadows: bool,
    pub drv_channel: usize,
    pub drv_expr: String,
    pub drv_obj: Option<u64>,
    pub drv_var_ch: usize,
    pub geo_add: usize,
    pub sim_note: String,
}

impl Default for V3State {
    fn default() -> Self {
        V3State {
            geo_view: CanvasView::default(),
            shader_view: CanvasView::default(),
            canvas_h: 300.0,
            graph: GraphState::default(),
            gp_color: [0.05, 0.05, 0.05, 1.0],
            gp_fill: false,
            gp_fill_color: [0.2, 0.5, 1.0, 1.0],
            gp_thickness: 0.03,
            gp_points: vec![],
            pt_job: None,
            pt_started: 0.0,
            vp_shadows: true,
            drv_channel: 2,
            drv_expr: "var * 2".into(),
            drv_obj: None,
            drv_var_ch: 0,
            geo_add: 0,
            sim_note: String::new(),
        }
    }
}

const CH9: [(&str, Channel, u8); 9] = [
    ("Loc X", Channel::Location, 0),
    ("Loc Y", Channel::Location, 1),
    ("Loc Z", Channel::Location, 2),
    ("Rot X", Channel::Rotation, 0),
    ("Rot Y", Channel::Rotation, 1),
    ("Rot Z", Channel::Rotation, 2),
    ("Scale X", Channel::Scale, 0),
    ("Scale Y", Channel::Scale, 1),
    ("Scale Z", Channel::Scale, 2),
];

fn ch_str(c: Channel) -> &'static str {
    match c {
        Channel::Location => "location",
        Channel::Rotation => "rotation",
        Channel::Scale => "scale",
        Channel::ShapeKey(_) => "shape_key",
    }
}

fn sock_kind(t: SockType) -> &'static str {
    match t {
        SockType::Geometry => "geometry",
        SockType::Float => "float",
        SockType::Int => "int",
        SockType::Bool => "bool",
        SockType::Vector => "vector",
    }
}

fn header_color(k: &GeoNodeKind) -> Color32 {
    match k {
        GeoNodeKind::GroupInput | GeoNodeKind::GroupOutput => Color32::from_rgb(60, 60, 60),
        GeoNodeKind::MeshCube | GeoNodeKind::MeshUvSphere | GeoNodeKind::MeshIcoSphere | GeoNodeKind::MeshCylinder | GeoNodeKind::MeshCone | GeoNodeKind::MeshGrid | GeoNodeKind::MeshLine => Color32::from_rgb(0, 110, 95),
        GeoNodeKind::Math { .. } | GeoNodeKind::VectorMath { .. } | GeoNodeKind::CombineXyz | GeoNodeKind::SeparateXyz | GeoNodeKind::RandomValue { .. } => Color32::from_rgb(40, 70, 110),
        GeoNodeKind::Position | GeoNodeKind::Normal | GeoNodeKind::Index | GeoNodeKind::Value | GeoNodeKind::Vector => Color32::from_rgb(120, 50, 50),
        _ => Color32::from_rgb(20, 105, 70),
    }
}

/// Node types offered in the "Add node" menu (label, type name).
const GEO_ADD: [(&str, &str); 30] = [
    ("Cube", "MeshCube"),
    ("UV Sphere", "MeshUvSphere"),
    ("Ico Sphere", "MeshIcoSphere"),
    ("Cylinder", "MeshCylinder"),
    ("Cone", "MeshCone"),
    ("Grid", "MeshGrid"),
    ("Mesh Line", "MeshLine"),
    ("Transform", "Transform"),
    ("Set Position", "SetPosition"),
    ("Join Geometry", "JoinGeometry"),
    ("Instance on Points", "InstanceOnPoints"),
    ("Distribute Points on Faces", "DistributePointsOnFaces"),
    ("Realize Instances", "RealizeInstances"),
    ("Mesh to Points", "MeshToPoints"),
    ("Subdivide Mesh", "Subdivide"),
    ("Subdivision Surface", "SubdivisionSurface"),
    ("Extrude Mesh", "ExtrudeMesh"),
    ("Merge by Distance", "MergeByDistance"),
    ("Math", "Math"),
    ("Vector Math", "VectorMath"),
    ("Random Value", "RandomValue"),
    ("Random Vector", "RandomValue:vector"),
    ("Position", "Position"),
    ("Normal", "Normal"),
    ("Index", "Index"),
    ("Value", "Value"),
    ("Vector", "Vector"),
    ("Combine XYZ", "CombineXyz"),
    ("Separate XYZ", "SeparateXyz"),
    ("Group Output", "GroupOutput"),
];

fn gval_edit(ui: &mut egui::Ui, v: &mut GVal) -> bool {
    match v {
        GVal::F(x) => ui.add(egui::DragValue::new(x).speed(0.01)).changed(),
        GVal::I(x) => ui.add(egui::DragValue::new(x).speed(0.1)).changed(),
        GVal::B(x) => ui.checkbox(x, "").changed(),
        GVal::V(x) => vec3_edit(ui, x, 0.01),
    }
}

impl RbApp {
    // ------------------------------------------------------------------ physics panel
    pub(super) fn physics_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(id) = self.active_id() {
            let name = self.active_name().unwrap_or_default();
            let is_mesh = self.doc.scene.object(id).map(|o| matches!(o.data, ObjectData::Mesh(_) | ObjectData::Curve(_) | ObjectData::Text(_))).unwrap_or(false);
            if is_mesh {
                ui.label(RichText::new(format!("Physics: {name}")).strong());
                let (rb, sb, col) = {
                    let o = self.doc.scene.object(id).unwrap();
                    (o.rigid_body.clone(), o.softbody.clone(), o.collision.clone())
                };
                // rigid body
                egui::CollapsingHeader::new("Rigid body").default_open(rb.is_some()).show(ui, |ui| match rb {
                    None => {
                        ui.horizontal(|ui| {
                            if big(ui, "+ Active").clicked() {
                                let _ = self.run_cmd("rigid_body", json!({"name": name, "action": "add", "type": "active"}));
                            }
                            if big(ui, "+ Passive").clicked() {
                                let _ = self.run_cmd("rigid_body", json!({"name": name, "action": "add", "type": "passive", "shape": "mesh"}));
                            }
                        });
                    }
                    Some(mut r) => {
                        let mut ch = false;
                        ui.horizontal(|ui| {
                            ch |= ui.selectable_value(&mut r.kind, RbType::Active, "Active").changed();
                            ch |= ui.selectable_value(&mut r.kind, RbType::Passive, "Passive").changed();
                        });
                        ui.horizontal(|ui| {
                            ui.label("Shape");
                            for (s, l) in [(RbShape::Box, "Box"), (RbShape::Sphere, "Sphere"), (RbShape::Convex, "Convex hull"), (RbShape::Mesh, "Mesh")] {
                                ch |= ui.selectable_value(&mut r.shape, s, l).changed();
                            }
                        });
                        ch |= ui.add(egui::Slider::new(&mut r.mass, 0.01..=1000.0).logarithmic(true).text("mass kg")).changed();
                        ch |= ui.add(egui::Slider::new(&mut r.friction, 0.0..=1.5).text("friction")).changed();
                        ch |= ui.add(egui::Slider::new(&mut r.restitution, 0.0..=1.0).text("bounciness")).changed();
                        ch |= ui.add(egui::Slider::new(&mut r.linear_damping, 0.0..=1.0).text("damping")).changed();
                        ch |= ui.add(egui::Slider::new(&mut r.angular_damping, 0.0..=1.0).text("rotation damping")).changed();
                        if r.kind == RbType::Passive {
                            ch |= ui.checkbox(&mut r.kinematic, "Animated (follows its keyframes)").changed();
                        } else {
                            ui.label("start velocity");
                            ch |= vec3_edit(ui, &mut r.initial_velocity, 0.05);
                        }
                        if ch {
                            self.checkpoint("rigid body");
                            let o = self.doc.scene.object_mut(id).unwrap();
                            o.rigid_body = Some(r);
                            o.xf_cache = None;
                        }
                        if ui.button("Remove rigid body").clicked() {
                            let _ = self.run_cmd("rigid_body", json!({"name": name, "action": "remove"}));
                        }
                    }
                });
                // cloth / soft body
                egui::CollapsingHeader::new("Cloth / soft body").default_open(sb.is_some()).show(ui, |ui| match sb {
                    None => {
                        ui.horizontal(|ui| {
                            if big(ui, "+ Cloth").clicked() {
                                let _ = self.run_cmd("cloth", json!({"name": name, "action": "add"}));
                            }
                            if big(ui, "+ Soft body").clicked() {
                                let _ = self.run_cmd("soft_body", json!({"name": name, "action": "add"}));
                            }
                        });
                    }
                    Some(mut c) => {
                        let mut ch = false;
                        ui.label(if c.kind == SoftKind::Cloth { "Cloth (mass-spring)" } else { "Soft body (springs + shape matching)" });
                        ch |= ui.add(egui::Slider::new(&mut c.mass, 0.01..=5.0).text("vertex mass")).changed();
                        ch |= ui.add(egui::Slider::new(&mut c.stiffness, 0.0..=1.0).text("stiffness")).changed();
                        ch |= ui.add(egui::Slider::new(&mut c.shear, 0.0..=1.0).text("shear")).changed();
                        ch |= ui.add(egui::Slider::new(&mut c.bending, 0.0..=1.0).text("bending")).changed();
                        ch |= ui.add(egui::Slider::new(&mut c.damping, 0.0..=1.0).text("damping")).changed();
                        if c.kind == SoftKind::SoftBody {
                            ch |= ui.add(egui::Slider::new(&mut c.goal, 0.0..=1.0).text("goal (keep shape)")).changed();
                            ch |= ui.add(egui::Slider::new(&mut c.pressure, 0.0..=1.0).text("pressure")).changed();
                        }
                        ch |= ui.add(egui::Slider::new(&mut c.iterations, 1..=30).text("quality")).changed();
                        ch |= ui.add(egui::Slider::new(&mut c.collision_distance, 0.001..=0.2).text("collision distance")).changed();
                        ui.label(format!("{} pinned vertices", c.pinned.len()));
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Pin selected verts").clicked() {
                                let _ = self.run_cmd(if c.kind == SoftKind::Cloth { "cloth" } else { "soft_body" }, json!({"name": name, "action": "set", "pin": "selected"}));
                            }
                            if ui.button("Pin top row").clicked() {
                                let _ = self.run_cmd(if c.kind == SoftKind::Cloth { "cloth" } else { "soft_body" }, json!({"name": name, "action": "set", "pin": "top"}));
                            }
                            if ui.button("Unpin all").clicked() {
                                let _ = self.run_cmd(if c.kind == SoftKind::Cloth { "cloth" } else { "soft_body" }, json!({"name": name, "action": "set", "pin": "none"}));
                            }
                        });
                        if ch {
                            self.checkpoint("cloth");
                            let o = self.doc.scene.object_mut(id).unwrap();
                            o.softbody = Some(c.clone());
                            o.sim_cache = None;
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Apply current frame").clicked() {
                                let f = self.doc.scene.frame;
                                let _ = self.run_cmd("physics", json!({"action": "apply_soft", "name": name, "frame": f}));
                            }
                            if ui.button("Remove").clicked() {
                                let _ = self.run_cmd(if c.kind == SoftKind::Cloth { "cloth" } else { "soft_body" }, json!({"name": name, "action": "remove"}));
                            }
                        });
                    }
                });
                egui::CollapsingHeader::new("Collision (for cloth / soft bodies)").default_open(col.is_some()).show(ui, |ui| match col {
                    None => {
                        if ui.button("+ Collision").clicked() {
                            let _ = self.run_cmd("collision", json!({"name": name, "action": "add"}));
                        }
                    }
                    Some(mut c) => {
                        let mut ch = false;
                        ui.horizontal(|ui| {
                            for (s, l) in [(RbShape::Mesh, "Mesh"), (RbShape::Box, "Box"), (RbShape::Sphere, "Sphere"), (RbShape::Convex, "Convex")] {
                                ch |= ui.selectable_value(&mut c.shape, s, l).changed();
                            }
                        });
                        ch |= ui.add(egui::Slider::new(&mut c.thickness, 0.0..=0.2).text("thickness")).changed();
                        ch |= ui.add(egui::Slider::new(&mut c.friction, 0.0..=1.0).text("friction")).changed();
                        if ch {
                            self.checkpoint("collision");
                            self.doc.scene.object_mut(id).unwrap().collision = Some(c);
                        }
                        if ui.button("Remove collision").clicked() {
                            let _ = self.run_cmd("collision", json!({"name": name, "action": "remove"}));
                        }
                    }
                });
            } else {
                ui.label("Select a mesh object to give it physics.");
            }
        }
        ui.separator();
        ui.label(RichText::new("Scene simulation").strong());
        let before = self.doc.scene.clone();
        let mut ch = false;
        {
            let sc = &mut self.doc.scene;
            ui.horizontal(|ui| {
                ch |= ui.add(egui::DragValue::new(&mut sc.frame_start).prefix("start ")).changed();
                ch |= ui.add(egui::DragValue::new(&mut sc.frame_end).prefix("end ")).changed();
            });
            ch |= ui.add(egui::Slider::new(&mut sc.physics.gravity.z, -30.0..=0.0).text("gravity Z")).changed();
            ch |= ui.add(egui::Slider::new(&mut sc.physics.substeps, 1..=40).text("substeps / frame")).changed();
            ch |= ui.add(egui::Slider::new(&mut sc.physics.iterations, 1..=40).text("solver iterations")).changed();
        }
        if ch {
            self.doc.history.push("physics settings", &before);
        }
        ui.horizontal_wrapped(|ui| {
            if big(ui, "▶ Simulate").clicked() {
                let t0 = std::time::Instant::now();
                match self.run_cmd("physics", json!({"action": "simulate"})) {
                    Ok(v) => self.v3.sim_note = format!("Simulated {} rigid, {} cloth/soft over {} frames in {:.1}s", v["rigid_bodies"], v["soft_bodies"], v["frames"], t0.elapsed().as_secs_f32()),
                    Err(e) => self.v3.sim_note = e,
                }
                self.playing = false;
            }
            if big(ui, "Bake to keyframes").clicked() {
                match self.run_cmd("physics", json!({"action": "bake_keyframes"})) {
                    Ok(v) => self.v3.sim_note = format!("Baked {} keys (rigid bodies now plain animation)", v["keys"]),
                    Err(e) => self.v3.sim_note = e,
                }
            }
            if ui.button("Free cache").clicked() {
                let _ = self.run_cmd("physics", json!({"action": "free"}));
                self.v3.sim_note = "Cache cleared".into();
            }
        });
        if !self.v3.sim_note.is_empty() {
            ui.small(&self.v3.sim_note);
        }
        ui.small("Simulate stores the result per frame; scrub or play the timeline to watch it. Rigid bodies collide with each other; cloth and soft bodies collide with objects that have Collision.");
    }

    // ------------------------------------------------------------------ geometry nodes editor
    pub(super) fn geonodes_editor(&mut self, ui: &mut egui::Ui, id: u64, k: usize) {
        let Some(Modifier::GeometryNodes { tree }) = self.doc.scene.object(id).and_then(|o| o.modifiers.get(k)).map(|m| m.kind.clone()) else { return };
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Geometry Nodes").strong());
            if ui.small_button("Fit").clicked() {
                self.v3.geo_view.fitted = false;
            }
            ui.add(egui::Slider::new(&mut self.v3.canvas_h, 180.0..=900.0).show_value(false).text("height"));
        });
        let nodes: Vec<CNode> = tree
            .nodes
            .iter()
            .map(|n| CNode {
                id: n.id,
                title: n.kind.title(),
                pos: n.pos,
                header: header_color(&n.kind),
                inputs: n.kind.inputs().iter().map(|s| CSock { name: s.name.to_string(), color: node_canvas::sock_color(sock_kind(s.ty)), linked: tree.links.iter().any(|l| l.to == n.id && l.to_socket == s.name) }).collect(),
                outputs: n.kind.outputs().iter().map(|(nm, t)| CSock { name: nm.to_string(), color: node_canvas::sock_color(sock_kind(*t)), linked: false }).collect(),
            })
            .collect();
        let links: Vec<CLink> = tree
            .links
            .iter()
            .filter_map(|l| {
                let a = tree.node(l.from)?;
                let b = tree.node(l.to)?;
                Some(CLink { from: l.from, from_out: a.kind.outputs().iter().position(|o| o.0 == l.from_socket)?, to: l.to, to_in: b.kind.inputs().iter().position(|s| s.name == l.to_socket)? })
            })
            .collect();
        let acts = node_canvas::canvas(ui, self.v3.canvas_h, &nodes, &links, &mut self.v3.geo_view);
        let mut new_tree = tree.clone();
        let mut changed = false;
        let mut moved = false;
        for a in acts {
            match a {
                CanvasAction::Move(n, p) => {
                    if let Some(nd) = new_tree.node_mut(n) {
                        nd.pos = p;
                        moved = true;
                    }
                }
                CanvasAction::Link { from, from_out, to, to_in } => {
                    let fs = new_tree.node(from).and_then(|n| n.kind.outputs().get(from_out).map(|o| o.0.to_string())).unwrap_or_default();
                    let ts = new_tree.node(to).and_then(|n| n.kind.inputs().get(to_in).map(|s| s.name.to_string())).unwrap_or_default();
                    match new_tree.link(from, &fs, to, &ts) {
                        Ok(()) => changed = true,
                        Err(e) => self.status = e,
                    }
                }
                CanvasAction::Unlink { to, to_in } => {
                    let ts = new_tree.node(to).and_then(|n| n.kind.inputs().get(to_in).map(|s| s.name.to_string())).unwrap_or_default();
                    new_tree.unlink(to, &ts);
                    changed = true;
                }
                CanvasAction::Select(_) => {}
            }
        }
        // add node
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("geo_add").selected_text(GEO_ADD[self.v3.geo_add.min(GEO_ADD.len() - 1)].0).show_ui(ui, |ui| {
                for (i, (l, _)) in GEO_ADD.iter().enumerate() {
                    ui.selectable_value(&mut self.v3.geo_add, i, *l);
                }
            });
            if ui.button("＋ Add node").clicked() {
                let (_, t) = GEO_ADD[self.v3.geo_add.min(GEO_ADD.len() - 1)];
                let (tn, op) = t.split_once(':').map(|(a, b)| (a, Some(b))).unwrap_or((t, None));
                if let Some(kind) = GeoNodeKind::parse(tn, op) {
                    // place it in the middle of what's visible
                    let c = [(-self.v3.geo_view.pan.x + 150.0) / self.v3.geo_view.zoom, (-self.v3.geo_view.pan.y + 80.0) / self.v3.geo_view.zoom];
                    let nid = new_tree.add(kind, c);
                    self.v3.geo_view.selected = Some(nid);
                    changed = true;
                }
            }
            for p in ["scatter", "wave", "array_line"] {
                if ui.small_button(format!("preset: {p}")).clicked() {
                    if let Some(t) = rb_core::geonodes::preset(p) {
                        new_tree = t;
                        self.v3.geo_view.fitted = false;
                        changed = true;
                    }
                }
            }
        });
        // selected node properties
        if let Some(sel) = self.v3.geo_view.selected {
            if let Some(n) = new_tree.node(sel).cloned() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(n.kind.title()).strong());
                        if !matches!(n.kind, GeoNodeKind::GroupOutput) && ui.small_button("✕ Delete").clicked() {
                            new_tree.remove(sel);
                            self.v3.geo_view.selected = None;
                            changed = true;
                        }
                    });
                    let mut kind = n.kind.clone();
                    let mut kch = false;
                    match &mut kind {
                        GeoNodeKind::Math { op } => {
                            egui::ComboBox::from_id_salt("mathop").selected_text(format!("{op:?}")).show_ui(ui, |ui| {
                                for o in MathOp::ALL {
                                    kch |= ui.selectable_value(op, o, format!("{o:?}")).changed();
                                }
                            });
                        }
                        GeoNodeKind::VectorMath { op } => {
                            egui::ComboBox::from_id_salt("vecop").selected_text(format!("{op:?}")).show_ui(ui, |ui| {
                                for o in VecOp::ALL {
                                    kch |= ui.selectable_value(op, o, format!("{o:?}")).changed();
                                }
                            });
                        }
                        GeoNodeKind::RandomValue { data } => {
                            ui.horizontal(|ui| {
                                for d in [RandType::Float, RandType::Vector, RandType::Int, RandType::Bool] {
                                    kch |= ui.selectable_value(data, d, format!("{d:?}")).changed();
                                }
                            });
                        }
                        _ => {}
                    }
                    if kch {
                        if let Some(nd) = new_tree.node_mut(sel) {
                            nd.kind = kind;
                            nd.values.clear();
                        }
                        new_tree.links.retain(|l| !(l.to == sel && !new_tree.nodes.iter().any(|x| x.id == sel)));
                        changed = true;
                    }
                    if let Some(nd) = new_tree.node(sel).cloned() {
                        for spec in nd.kind.inputs() {
                            if spec.ty == SockType::Geometry || new_tree.links.iter().any(|l| l.to == sel && l.to_socket == spec.name) {
                                continue;
                            }
                            let Some(mut v) = nd.value(spec.name) else {
                                ui.small(format!("{}: implicit (from the geometry)", spec.name));
                                continue;
                            };
                            ui.horizontal(|ui| {
                                ui.label(spec.name);
                                if gval_edit(ui, &mut v) {
                                    if let Some(x) = new_tree.node_mut(sel) {
                                        x.values.insert(spec.name.to_string(), v);
                                    }
                                    changed = true;
                                }
                            });
                        }
                    }
                });
            }
        }
        if changed || moved {
            if changed {
                self.checkpoint("geometry nodes");
            }
            if let Some(m) = self.doc.scene.object_mut(id).and_then(|o| o.modifiers.get_mut(k)) {
                m.kind = Modifier::GeometryNodes { tree: new_tree.clone() };
            }
            self.dirty = true;
        }
        // result / errors
        if changed {
            let o = self.doc.scene.object(id).unwrap();
            if let Some(base) = rb_core::eval::base_mesh(&o.data) {
                let input = rb_core::modifiers::apply_stack(&base, &o.modifiers[..k], &Default::default());
                self.status = match rb_core::geonodes::inspect(&new_tree, &input) {
                    Ok(v) => format!("Geometry nodes: {} verts, {} faces, {} instances", v["verts"], v["faces"], v["instances"]),
                    Err(e) => format!("Geometry nodes: {e}"),
                };
            }
        }
        let _ = GeoTree::default;
    }

    /// Interactive canvas for a material's shader nodes (replaces the static preview).
    pub(super) fn shader_canvas(&mut self, ui: &mut egui::Ui, mi: usize) {
        let Some(tree) = self.doc.scene.materials.get(mi).and_then(|m| m.nodes.clone()) else { return };
        let nodes: Vec<CNode> = tree
            .nodes
            .iter()
            .map(|n| CNode {
                id: n.id,
                title: n.kind.title().to_string(),
                pos: n.pos,
                header: match n.kind {
                    NodeKind::Output => Color32::from_rgb(110, 40, 40),
                    NodeKind::Principled { .. } | NodeKind::Emission { .. } => Color32::from_rgb(40, 100, 60),
                    NodeKind::ImageTexture { .. } => Color32::from_rgb(110, 80, 30),
                    _ => Color32::from_rgb(60, 60, 90),
                },
                inputs: n.kind.inputs().iter().map(|s| CSock { name: s.to_string(), color: node_canvas::sock_color(if *s == "Surface" { "shader" } else { "color" }), linked: tree.links.iter().any(|l| l.to == n.id && l.to_socket == *s) }).collect(),
                outputs: if matches!(n.kind, NodeKind::Output) { vec![] } else { vec![CSock { name: if matches!(n.kind, NodeKind::Principled { .. } | NodeKind::Emission { .. }) { "BSDF".into() } else { "Out".into() }, color: node_canvas::sock_color(if matches!(n.kind, NodeKind::Principled { .. } | NodeKind::Emission { .. }) { "shader" } else { "color" }), linked: false }] },
            })
            .collect();
        let links: Vec<CLink> = tree
            .links
            .iter()
            .filter_map(|l| {
                let b = tree.nodes.iter().find(|n| n.id == l.to)?;
                Some(CLink { from: l.from, from_out: 0, to: l.to, to_in: b.kind.inputs().iter().position(|s| *s == l.to_socket)? })
            })
            .collect();
        let acts = node_canvas::canvas(ui, 260.0, &nodes, &links, &mut self.v3.shader_view);
        if acts.is_empty() {
            return;
        }
        let before = self.doc.scene.clone();
        let mut changed = false;
        let t = self.doc.scene.materials[mi].nodes.as_mut().unwrap();
        for a in acts {
            match a {
                CanvasAction::Move(n, p) => {
                    if let Some(nd) = t.nodes.iter_mut().find(|x| x.id == n) {
                        nd.pos = p;
                    }
                }
                CanvasAction::Link { from, to, to_in, .. } => {
                    if let Some(s) = t.nodes.iter().find(|x| x.id == to).and_then(|n| n.kind.inputs().get(to_in).copied()) {
                        t.link(from, to, s);
                        changed = true;
                    }
                }
                CanvasAction::Unlink { to, to_in } => {
                    if let Some(s) = t.nodes.iter().find(|x| x.id == to).and_then(|n| n.kind.inputs().get(to_in).copied()) {
                        t.unlink(to, s);
                        changed = true;
                    }
                }
                CanvasAction::Select(_) => {}
            }
        }
        if changed {
            self.doc.history.push("shader nodes", &before);
            self.dirty = true;
        }
    }

    // ------------------------------------------------------------------ graph editor
    pub(super) fn graph_editor(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.active_id() else { return };
        let Some(ai) = self.doc.scene.object(id).and_then(|o| o.anim.action) else {
            ui.small("Graph editor: insert keyframes first.");
            return;
        };
        if self.v3.graph.obj != Some(id) {
            self.v3.graph = GraphState { obj: Some(id), ..Default::default() };
        }
        let curves = self.doc.scene.actions[ai].curves.clone();
        let g = &mut self.v3.graph;
        g.hidden.resize(curves.len(), false);
        ui.label(RichText::new("Graph editor").strong());
        ui.horizontal_wrapped(|ui| {
            for (k, c) in curves.iter().enumerate() {
                let axis = ["X", "Y", "Z"][(c.index as usize).min(2)];
                let label = match (&c.bone, c.channel) {
                    (Some(b), ch) => format!("{b}.{} {axis}", ch_str(ch)),
                    (None, Channel::ShapeKey(s)) => format!("shape {s}"),
                    (None, ch) => format!("{} {axis}", ch_str(ch)),
                };
                let mut vis = !g.hidden[k];
                if ui.checkbox(&mut vis, RichText::new(label).color(curve_color(c.index, c.channel))).changed() {
                    g.hidden[k] = !vis;
                }
            }
        });
        let fit = |curves: &[rb_core::anim::FCurve], hidden: &[bool]| -> [f32; 4] {
            let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
            for (k, c) in curves.iter().enumerate() {
                if hidden.get(k).copied().unwrap_or(false) {
                    continue;
                }
                for (j, key) in c.keys.iter().enumerate() {
                    let (l, r) = c.handles(j);
                    x0 = x0.min(key.frame);
                    x1 = x1.max(key.frame);
                    for v in [key.value, l[1], r[1]] {
                        y0 = y0.min(v);
                        y1 = y1.max(v);
                    }
                }
            }
            if x0 > x1 {
                return [0.0, 100.0, -1.0, 1.0];
            }
            let (dx, dy) = ((x1 - x0).max(10.0), (y1 - y0).max(0.5));
            [x0 - dx * 0.08, x1 + dx * 0.08, y0 - dy * 0.12, y1 + dy * 0.12]
        };
        ui.horizontal(|ui| {
            if ui.button("Fit").clicked() || g.range.is_none() {
                g.range = Some(fit(&curves, &g.hidden));
            }
            for (l, zx, zy) in [("X−", 1.25, 1.0), ("X+", 0.8, 1.0), ("Y−", 1.0, 1.25), ("Y+", 1.0, 0.8)] {
                if ui.small_button(l).clicked() {
                    if let Some(r) = g.range.as_mut() {
                        let (cx, cy) = ((r[0] + r[1]) * 0.5, (r[2] + r[3]) * 0.5);
                        let (hx, hy) = ((r[1] - r[0]) * 0.5 * zx, (r[3] - r[2]) * 0.5 * zy);
                        *r = [cx - hx, cx + hx, cy - hy, cy + hy];
                    }
                }
            }
        });
        let mut range = g.range.unwrap_or([0.0, 100.0, -1.0, 1.0]);
        let (rect, resp) = ui.allocate_exact_size(EVec2::new(ui.available_width(), 260.0), Sense::click_and_drag());
        let to_s = |f: f32, v: f32, r: &[f32; 4]| Pos2::new(rect.left() + (f - r[0]) / (r[1] - r[0]) * rect.width(), rect.bottom() - (v - r[2]) / (r[3] - r[2]) * rect.height());
        let to_c = |p: Pos2, r: &[f32; 4]| [r[0] + (p.x - rect.left()) / rect.width() * (r[1] - r[0]), r[2] + (rect.bottom() - p.y) / rect.height() * (r[3] - r[2])];
        // gestures
        if let Some(mt) = ui.ctx().multi_touch() {
            if resp.contains_pointer() || resp.dragged() {
                let z = mt.zoom_delta.max(0.01);
                let (cx, cy) = ((range[0] + range[1]) * 0.5, (range[2] + range[3]) * 0.5);
                let (hx, hy) = ((range[1] - range[0]) * 0.5 / z, (range[3] - range[2]) * 0.5 / z);
                let dx = -mt.translation_delta.x / rect.width() * (hx * 2.0);
                let dy = mt.translation_delta.y / rect.height() * (hy * 2.0);
                range = [cx - hx + dx, cx + hx + dx, cy - hy + dy, cy + hy + dy];
                g.dragging = None;
            }
        }
        let mut edits: Vec<(usize, usize, i8, [f32; 2])> = vec![];
        if resp.drag_started() {
            if let Some(p) = resp.interact_pointer_pos() {
                let mut hit: Option<(usize, usize, i8, f32)> = None;
                for (k, c) in curves.iter().enumerate() {
                    if g.hidden[k] {
                        continue;
                    }
                    for (j, key) in c.keys.iter().enumerate() {
                        let mut cands = vec![(0i8, [key.frame, key.value])];
                        if g.sel.map(|s| s.0 == k && s.1 == j).unwrap_or(false) {
                            let (l, r) = c.handles(j);
                            cands.push((-1, l));
                            cands.push((1, r));
                        }
                        for (part, q) in cands {
                            let d = to_s(q[0], q[1], &range).distance(p);
                            if d < 22.0 && hit.map(|h| d < h.3).unwrap_or(true) {
                                hit = Some((k, j, part, d));
                            }
                        }
                    }
                }
                if let Some((k, j, part, _)) = hit {
                    g.dragging = Some((k, j, part));
                    g.sel = Some((k, j, part));
                    edits.push((usize::MAX, 0, 0, [0.0; 2])); // checkpoint marker
                } else {
                    g.dragging = None;
                }
            }
        }
        if resp.dragged() {
            match (g.dragging, resp.interact_pointer_pos()) {
                (Some((k, j, part)), Some(p)) => edits.push((k, j, part, to_c(p, &range))),
                (None, _) if ui.ctx().multi_touch().is_none() => {
                    let d = resp.drag_delta();
                    let dx = -d.x / rect.width() * (range[1] - range[0]);
                    let dy = d.y / rect.height() * (range[3] - range[2]);
                    range = [range[0] + dx, range[1] + dx, range[2] + dy, range[3] + dy];
                }
                _ => {}
            }
        }
        if resp.drag_stopped() {
            g.dragging = None;
        }
        if resp.clicked() {
            g.sel = None;
            if let Some(p) = resp.interact_pointer_pos() {
                for (k, c) in curves.iter().enumerate() {
                    if g.hidden[k] {
                        continue;
                    }
                    for (j, key) in c.keys.iter().enumerate() {
                        if to_s(key.frame, key.value, &range).distance(p) < 22.0 {
                            g.sel = Some((k, j, 0));
                        }
                    }
                }
            }
        }
        g.range = Some(range);
        // draw
        let pt = ui.painter_at(rect);
        pt.rect_filled(rect, 4.0, Color32::from_gray(26));
        let fstep = nice_step((range[1] - range[0]) / 8.0);
        let mut f = (range[0] / fstep).ceil() * fstep;
        while f < range[1] {
            let x = to_s(f, 0.0, &range).x;
            pt.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0, Color32::from_gray(38)));
            pt.text(Pos2::new(x + 2.0, rect.bottom() - 2.0), egui::Align2::LEFT_BOTTOM, format!("{f:.0}"), egui::FontId::proportional(10.0), Color32::from_gray(130));
            f += fstep;
        }
        let vstep = nice_step((range[3] - range[2]) / 5.0);
        let mut v = (range[2] / vstep).ceil() * vstep;
        while v < range[3] {
            let y = to_s(0.0, v, &range).y;
            pt.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(1.0, Color32::from_gray(38)));
            pt.text(Pos2::new(rect.left() + 2.0, y - 1.0), egui::Align2::LEFT_BOTTOM, format!("{v:.2}"), egui::FontId::proportional(10.0), Color32::from_gray(130));
            v += vstep;
        }
        let cf = to_s(self.doc.scene.frame, 0.0, &range).x;
        pt.line_segment([Pos2::new(cf, rect.top()), Pos2::new(cf, rect.bottom())], Stroke::new(1.5, Color32::from_rgb(70, 120, 230)));
        for (k, c) in curves.iter().enumerate() {
            if g.hidden[k] || c.keys.is_empty() {
                continue;
            }
            let col = curve_color(c.index, c.channel);
            let n = 160;
            let pts: Vec<Pos2> = (0..=n).map(|i| {
                let fr = range[0] + (range[1] - range[0]) * i as f32 / n as f32;
                to_s(fr, c.eval(fr), &range)
            }).collect();
            pt.add(egui::Shape::line(pts, Stroke::new(1.6, col)));
            for (j, key) in c.keys.iter().enumerate() {
                let sp = to_s(key.frame, key.value, &range);
                let selected = g.sel.map(|s| s.0 == k && s.1 == j).unwrap_or(false);
                if selected {
                    let (l, r) = c.handles(j);
                    for h in [l, r] {
                        let hp = to_s(h[0], h[1], &range);
                        pt.line_segment([sp, hp], Stroke::new(1.0, Color32::from_gray(200)));
                        pt.circle_filled(hp, 4.5, Color32::from_rgb(255, 200, 120));
                    }
                }
                pt.circle_filled(sp, if selected { 6.0 } else { 4.5 }, if selected { Color32::WHITE } else { Color32::BLACK });
                pt.circle_stroke(sp, if selected { 6.0 } else { 4.5 }, Stroke::new(1.0, col));
            }
        }
        // apply drags
        let snap = self.snap;
        if !edits.is_empty() {
            if edits.iter().any(|e| e.0 == usize::MAX) {
                self.checkpoint("graph edit");
            }
            let act = &mut self.doc.scene.actions[ai];
            for (k, j, part, p) in edits.into_iter().filter(|e| e.0 != usize::MAX) {
                let Some(c) = act.curves.get_mut(k) else { continue };
                if j >= c.keys.len() {
                    continue;
                }
                if part == 0 {
                    let fr = if snap { p[0].round() } else { (p[0] * 10.0).round() / 10.0 };
                    let nj = c.move_key(j, fr, p[1]);
                    self.v3.graph.sel = Some((k, nj, 0));
                    self.v3.graph.dragging = Some((k, nj, 0));
                } else {
                    c.set_handle(j, if part < 0 { 0 } else { 1 }, p);
                }
            }
            let f = self.doc.scene.frame;
            rb_core::anim::evaluate(&mut self.doc.scene, f);
            self.dirty = true;
        }
        // selected key properties
        if let Some((k, j, _)) = self.v3.graph.sel {
            let mut del = false;
            let mut changed = false;
            let before = self.doc.scene.clone();
            if let Some(c) = self.doc.scene.actions[ai].curves.get_mut(k) {
                if j < c.keys.len() {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        let mut fr = c.keys[j].frame;
                        let mut val = c.keys[j].value;
                        ui.horizontal(|ui| {
                            let a = ui.add(egui::DragValue::new(&mut fr).speed(0.1).prefix("frame ")).changed();
                            let b = ui.add(egui::DragValue::new(&mut val).speed(0.01).prefix("value ")).changed();
                            if a || b {
                                let nj = c.move_key(j, fr, val);
                                self.v3.graph.sel = Some((k, nj, 0));
                                changed = true;
                            }
                        });
                        let j = self.v3.graph.sel.map(|s| s.1).unwrap_or(j).min(c.keys.len() - 1);
                        ui.horizontal(|ui| {
                            for (i, l) in [(Interp::Constant, "Constant"), (Interp::Linear, "Linear"), (Interp::Bezier, "Bezier")] {
                                changed |= ui.selectable_value(&mut c.keys[j].interp, i, l).changed();
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Handles");
                            for (h, l) in [(HandleType::AutoClamped, "Auto clamped"), (HandleType::Auto, "Auto"), (HandleType::Vector, "Vector"), (HandleType::Aligned, "Aligned"), (HandleType::Free, "Free")] {
                                if ui.selectable_label(c.keys[j].handle_type == h, l).clicked() {
                                    if matches!(h, HandleType::Aligned | HandleType::Free) {
                                        let (lh, rh) = c.handles(j);
                                        c.keys[j].left = Some(lh);
                                        c.keys[j].right = Some(rh);
                                    }
                                    c.keys[j].handle_type = h;
                                    changed = true;
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Extrapolation");
                            for (e, l) in [(Extrapolation::Constant, "Constant"), (Extrapolation::Linear, "Linear"), (Extrapolation::Cyclic, "Cyclic")] {
                                changed |= ui.selectable_value(&mut c.extrapolation, e, l).changed();
                            }
                            del = ui.button("Delete key").clicked();
                        });
                    });
                }
            }
            if del {
                let keys = &mut self.doc.scene.actions[ai].curves[k].keys;
                let jj = j.min(keys.len().saturating_sub(1));
                if !keys.is_empty() {
                    keys.remove(jj);
                }
                self.v3.graph.sel = None;
                changed = true;
            }
            if changed {
                self.doc.history.push("graph edit", &before);
                let f = self.doc.scene.frame;
                rb_core::anim::evaluate(&mut self.doc.scene, f);
                self.dirty = true;
            }
        }
        ui.small("Drag keys (and the handles of the selected key), pinch to zoom, drag the background to pan. Snap rounds frames.");
    }

    // ------------------------------------------------------------------ drivers
    pub(super) fn drivers_ui(&mut self, ui: &mut egui::Ui, id: u64) {
        egui::CollapsingHeader::new("Drivers").default_open(self.doc.scene.object(id).map(|o| !o.drivers.is_empty()).unwrap_or(false)).show(ui, |ui| {
            let before = self.doc.scene.clone();
            let mut changed = false;
            let mut remove = None;
            let ev = rb_core::eval::evaluate(&self.doc.scene, None, false);
            let errs: Vec<Option<String>> = ev.scene.object(id).map(|o| o.drivers.iter().map(|d| d.error.clone()).collect()).unwrap_or_default();
            if let Some(o) = self.doc.scene.object_mut(id) {
                for (k, d) in o.drivers.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut d.enabled, "").changed();
                        let lbl = CH9.iter().find(|c| c.1 == d.channel && c.2 == d.index).map(|c| c.0).unwrap_or("shape key");
                        ui.label(lbl);
                        changed |= ui.text_edit_singleline(&mut d.expression).lost_focus();
                        if ui.small_button("✕").clicked() {
                            remove = Some(k);
                        }
                    });
                    if let Some(Some(e)) = errs.get(k) {
                        ui.colored_label(Color32::from_rgb(255, 120, 100), e);
                    }
                }
            }
            if let Some(k) = remove {
                self.doc.scene.object_mut(id).unwrap().drivers.remove(k);
                changed = true;
            }
            if changed {
                self.doc.history.push("driver", &before);
                self.dirty = true;
            }
            ui.separator();
            let others: Vec<(u64, String)> = self.doc.scene.objects.iter().filter(|o| o.id != id).map(|o| (o.id, o.name.clone())).collect();
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("drv_ch").selected_text(CH9[self.v3.drv_channel].0).show_ui(ui, |ui| {
                    for (i, c) in CH9.iter().enumerate() {
                        ui.selectable_value(&mut self.v3.drv_channel, i, c.0);
                    }
                });
                ui.label("=");
                ui.text_edit_singleline(&mut self.v3.drv_expr);
            });
            ui.horizontal(|ui| {
                ui.label("var =");
                egui::ComboBox::from_id_salt("drv_obj").selected_text(self.v3.drv_obj.and_then(|o| others.iter().find(|x| x.0 == o)).map(|x| x.1.clone()).unwrap_or("(no variable)".into())).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.v3.drv_obj, None, "(no variable)");
                    for (oid, n) in &others {
                        ui.selectable_value(&mut self.v3.drv_obj, Some(*oid), n);
                    }
                });
                egui::ComboBox::from_id_salt("drv_vch").selected_text(CH9[self.v3.drv_var_ch].0).show_ui(ui, |ui| {
                    for (i, c) in CH9.iter().enumerate() {
                        ui.selectable_value(&mut self.v3.drv_var_ch, i, c.0);
                    }
                });
            });
            if ui.button("＋ Add driver").clicked() {
                let name = self.doc.scene.object(id).map(|o| o.name.clone()).unwrap_or_default();
                let (_, ch, ix) = CH9[self.v3.drv_channel];
                let mut vars = vec![];
                if let Some(o) = self.v3.drv_obj.and_then(|o| self.doc.scene.object(o)) {
                    let (_, vch, vix) = CH9[self.v3.drv_var_ch];
                    vars.push(json!({"name": "var", "object": o.name, "channel": ch_str(vch), "index": vix}));
                }
                let expr = self.v3.drv_expr.clone();
                let _ = self.run_cmd("driver", json!({"name": name, "action": "add", "channel": ch_str(ch), "index": ix, "expression": expr, "variables": vars}));
            }
            ui.small("Python expressions (math functions, `frame`, `var`). Rotation is in radians.");
        });
    }

    // ------------------------------------------------------------------ grease pencil
    pub(super) fn gpencil_ui(&mut self, ui: &mut egui::Ui, id: u64) {
        let name = self.doc.scene.object(id).map(|o| o.name.clone()).unwrap_or_default();
        let before = self.doc.scene.clone();
        let mut changed = false;
        let mut add_layer = false;
        let frame = self.doc.scene.frame.round() as i32;
        let mut undo_stroke = false;
        let mut key_copy = false;
        if let Some(ObjectData::GreasePencil(g)) = self.doc.scene.object_mut(id).map(|o| &mut o.data) {
            ui.separator();
            ui.label(RichText::new(format!("Grease pencil · {} strokes", g.stroke_count())).strong());
            let mut act = g.active_layer;
            for (k, l) in g.layers.iter_mut().enumerate().rev() {
                ui.horizontal(|ui| {
                    if ui.radio(act == k, "").clicked() {
                        act = k;
                    }
                    changed |= ui.text_edit_singleline(&mut l.name).lost_focus();
                    changed |= ui.checkbox(&mut l.visible, "👁").changed();
                    changed |= ui.checkbox(&mut l.locked, "🔒").changed();
                    changed |= ui.add(egui::Slider::new(&mut l.opacity, 0.0..=1.0).show_value(false)).changed();
                });
            }
            if act != g.active_layer {
                g.active_layer = act;
                changed = true;
            }
            ui.horizontal(|ui| {
                add_layer = ui.button("+ Layer").clicked();
                undo_stroke = ui.button("Erase last stroke").clicked();
                key_copy = ui.button("New drawing key here").clicked();
            });
        }
        ui.horizontal(|ui| {
            ui.label("Ink");
            ui.color_edit_button_rgba_unmultiplied(&mut self.v3.gp_color);
            ui.add(egui::Slider::new(&mut self.v3.gp_thickness, 0.002..=0.3).logarithmic(true).text("width"));
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.v3.gp_fill, "Fill closed strokes");
            if self.v3.gp_fill {
                ui.color_edit_button_rgba_unmultiplied(&mut self.v3.gp_fill_color);
            }
        });
        ui.small("Pick the ✏ Draw tool and draw in the viewport. Strokes land on a plane through the 3D cursor facing the view, at the current frame.");
        if add_layer {
            let _ = self.run_cmd("grease_pencil", json!({"action": "layer_add", "name": name, "layer": "Layer"}));
        }
        if undo_stroke || key_copy {
            self.checkpoint("grease pencil");
            if let Some(ObjectData::GreasePencil(g)) = self.doc.scene.object_mut(id).map(|o| &mut o.data) {
                let k = g.active_layer.min(g.layers.len().saturating_sub(1));
                if let Some(l) = g.layers.get_mut(k) {
                    if undo_stroke {
                        if let Some(f) = l.frames.iter_mut().filter(|f| f.frame <= frame).max_by_key(|f| f.frame) {
                            f.strokes.pop();
                        }
                    } else {
                        l.frame_mut(frame, true);
                    }
                }
            }
            self.dirty = true;
        }
        if changed {
            self.doc.history.push("grease pencil", &before);
            self.dirty = true;
        }
    }

    /// Viewport ray onto the drawing plane (through the 3D cursor, facing the camera).
    pub(super) fn gp_point(&self, p: Vec2, size: Vec2) -> Option<Vec3> {
        let (o, d) = self.cam.ray(p, size);
        let n = (self.cam.eye() - self.cam.target).normalize_or(Vec3::Z);
        let c = self.doc.scene.cursor;
        let den = d.dot(n);
        if den.abs() < 1e-6 {
            return None;
        }
        let t = (c - o).dot(n) / den;
        (t > 0.0).then(|| o + d * t)
    }

    pub(super) fn gp_finish_stroke(&mut self) {
        let pts = std::mem::take(&mut self.v3.gp_points);
        let Some(id) = self.active_id() else { return };
        if pts.len() < 2 {
            return;
        }
        let inv = self.doc.scene.world_matrix(id).inverse();
        let raw: Vec<rb_core::gpencil::GpPoint> = pts.iter().map(|(p, pr)| rb_core::gpencil::GpPoint { co: inv.transform_point3(*p), pressure: *pr }).collect();
        let min_d = (self.cam.dist * 0.004).max(1e-4);
        let mut s = rb_core::gpencil::simplify_path(&raw, min_d, 2);
        // taper the ends a little, like a pen
        let n = s.len();
        for (i, p) in s.iter_mut().enumerate() {
            let t = (i.min(n - 1 - i) as f32 / 3.0).min(1.0);
            p.pressure *= 0.35 + 0.65 * t;
        }
        let name = self.active_name().unwrap_or_default();
        let closed = n > 3 && s[0].co.distance(s[n - 1].co) < min_d * 8.0;
        let mut a = json!({"action": "stroke", "name": name, "points": s.iter().map(|p| vec![p.co.x, p.co.y, p.co.z, p.pressure]).collect::<Vec<_>>(), "color": self.v3.gp_color, "thickness": self.v3.gp_thickness});
        if self.v3.gp_fill && closed {
            a["cyclic"] = json!(true);
            a["fill"] = json!(self.v3.gp_fill_color);
        }
        let _ = self.run_cmd("grease_pencil", a);
    }

    pub(super) fn is_gp_active(&self) -> bool {
        matches!(self.doc.scene.active_object().map(|o| &o.data), Some(ObjectData::GreasePencil(_)))
    }

    // ------------------------------------------------------------------ render + world
    pub(super) fn render_settings_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let before = self.doc.scene.clone();
        let mut ch = false;
        let images: Vec<String> = self.doc.scene.images.iter().map(|i| i.name.clone()).collect();
        {
            let sc = &mut self.doc.scene;
            ui.label(RichText::new("World").strong());
            ch |= ui.add(egui::Slider::new(&mut sc.world.strength, 0.0..=5.0).text("strength")).changed();
            egui::ComboBox::from_label("HDRI / panorama").selected_text(sc.world.hdri.and_then(|i| images.get(i).cloned()).unwrap_or("(world color)".into())).show_ui(ui, |ui| {
                if ui.button("(world color)").clicked() {
                    sc.world.hdri = None;
                    ch = true;
                }
                for (k, n) in images.iter().enumerate() {
                    if ui.button(n).clicked() {
                        sc.world.hdri = Some(k);
                        ch = true;
                    }
                }
            });
            if sc.world.hdri.is_some() {
                ch |= ui.add(egui::Slider::new(&mut sc.world.rotation_deg, -180.0..=180.0).text("rotation °")).changed();
                ch |= ui.checkbox(&mut sc.world.show_background, "Show as background").changed();
            }
            ui.small("Use an equirectangular PNG/JPG (2:1) imported in Files.");
            ui.separator();
            ui.label(RichText::new("Render engine").strong());
            let r = &mut sc.render;
            ui.horizontal(|ui| {
                ch |= ui.selectable_value(&mut r.engine, rb_core::render::Engine::Raster, "Raster (fast)").changed();
                ch |= ui.selectable_value(&mut r.engine, rb_core::render::Engine::PathTrace, "Path tracer").changed();
            });
            if r.engine == rb_core::render::Engine::PathTrace {
                ch |= ui.add(egui::Slider::new(&mut r.samples, 1..=512).logarithmic(true).text("samples")).changed();
                ch |= ui.add(egui::Slider::new(&mut r.bounces, 0..=12).text("bounces")).changed();
            } else {
                ch |= ui.checkbox(&mut r.shadows, "Shadows").changed();
                ui.horizontal(|ui| {
                    ch |= ui.checkbox(&mut r.ao, "Ambient occlusion").changed();
                    if r.ao {
                        ch |= ui.add(egui::DragValue::new(&mut r.ao_distance).speed(0.02).range(0.01..=20.0).prefix("dist ")).changed();
                        ch |= ui.add(egui::DragValue::new(&mut r.ao_samples).range(1..=64).prefix("samples ")).changed();
                    }
                });
                ch |= ui.add(egui::Slider::new(&mut r.aa, 1..=3).text("anti-aliasing")).changed();
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut self.v3.vp_shadows, "Viewport shadows (up to 4 lights)").changed() {
                self.dirty = true;
            }
            if ui.checkbox(&mut self.v4.vp_ao, "Viewport ambient occlusion").changed() {
                self.dirty = true;
            }
            if self.v4.vp_ao {
                ui.add(egui::Slider::new(&mut self.v4.vp_ao_strength, 0.5..=4.0).text("AO strength"));
            }
        });
        if ch {
            self.doc.history.push("render settings", &before);
            self.dirty = true;
        }
        // background path-trace job
        if let Some(rx) = &self.v3.pt_job {
            match rx.try_recv() {
                Ok(img) => {
                    let _ = std::fs::write(self.doc.docs_dir.join("render.png"), img.to_png());
                    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba);
                    self.render_tex = Some(ctx.load_texture("render", ci, Default::default()));
                    self.status = format!("Path traced render.png in {:.1}s", ctx.input(|i| i.time) - self.v3.pt_started);
                    self.v3.pt_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("Path tracing… {:.0}s", ctx.input(|i| i.time) - self.v3.pt_started));
                    });
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                }
                Err(_) => self.v3.pt_job = None,
            }
        }
    }

    /// Path tracing runs on a background thread so the UI stays responsive.
    pub(super) fn start_path_trace(&mut self, ctx: &egui::Context, viewport_angle: bool) {
        let scene = self.doc.scene.clone();
        let view = if viewport_angle { Some(self.cam.view()) } else { None };
        let fov = self.cam.fov_deg;
        let (tx, rx) = channel();
        let c2 = ctx.clone();
        std::thread::spawn(move || {
            let img = rb_core::render::render(&scene, &rb_core::render::RenderSettings { width: 640, height: 480, view, fov_y_deg: fov, frame: None, ..Default::default() });
            let _ = tx.send(img);
            c2.request_repaint();
        });
        self.v3.pt_job = Some(rx);
        self.v3.pt_started = ctx.input(|i| i.time);
    }

    /// Light view-projections for viewport shadows (one per light, up to 4).
    pub(super) fn shadow_matrices(&self) -> Vec<Option<Mat4>> {
        if !self.v3.vp_shadows {
            return vec![];
        }
        viewport::shadow_matrices_for(&self.doc.scene)
    }
}

fn curve_color(index: u8, ch: Channel) -> Color32 {
    let base = match index {
        0 => Color32::from_rgb(235, 80, 90),
        1 => Color32::from_rgb(120, 210, 70),
        _ => Color32::from_rgb(80, 140, 245),
    };
    match ch {
        Channel::Rotation => base.gamma_multiply(0.8),
        Channel::Scale => base.gamma_multiply(0.6),
        Channel::ShapeKey(_) => Color32::from_rgb(220, 180, 60),
        _ => base,
    }
}

fn nice_step(x: f32) -> f32 {
    let x = x.max(1e-6);
    let p = 10f32.powf(x.log10().floor());
    let m = x / p;
    p * if m < 1.5 { 1.0 } else if m < 3.5 { 2.0 } else if m < 7.5 { 5.0 } else { 10.0 }
}
