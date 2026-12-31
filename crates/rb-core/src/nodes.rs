//! Basic shader node trees, compiled down to Principled BSDF material values.
use crate::scene::Material;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MixMode {
    Mix,
    Multiply,
    Add,
    Subtract,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MathOp {
    Add,
    Multiply,
    Subtract,
    Power,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum NodeKind {
    Output,
    Principled { base_color: [f32; 4], metallic: f32, roughness: f32, emission: [f32; 3], emission_strength: f32 },
    Emission { color: [f32; 3], strength: f32 },
    Rgb { color: [f32; 4] },
    Value { value: f32 },
    ImageTexture { image: Option<usize> },
    MixRgb { mode: MixMode, fac: f32, a: [f32; 4], b: [f32; 4] },
    Math { op: MathOp, a: f32, b: f32 },
    NormalMap { strength: f32 },
    /// 0.5.0 procedural texture (Noise, Voronoi, Gradient, Checker, Wave) with its color ramp.
    ProcTexture { tex: crate::v5::shade::ProcTex },
    /// 0.5.0 Color Ramp: remaps a procedural texture's value (folded into the texture).
    ColorRamp { stops: Vec<crate::v5::shade::RampStop>, constant: bool },
}

impl NodeKind {
    pub fn title(&self) -> &'static str {
        match self {
            NodeKind::Output => "Material Output",
            NodeKind::Principled { .. } => "Principled BSDF",
            NodeKind::Emission { .. } => "Emission",
            NodeKind::Rgb { .. } => "RGB",
            NodeKind::Value { .. } => "Value",
            NodeKind::ImageTexture { .. } => "Image Texture",
            NodeKind::MixRgb { .. } => "Mix Color",
            NodeKind::Math { .. } => "Math",
            NodeKind::NormalMap { .. } => "Normal Map",
            NodeKind::ProcTexture { .. } => "Procedural Texture",
            NodeKind::ColorRamp { .. } => "Color Ramp",
        }
    }
    /// Input socket names.
    pub fn inputs(&self) -> &'static [&'static str] {
        match self {
            NodeKind::Output => &["Surface"],
            NodeKind::Principled { .. } => &["Base Color", "Metallic", "Roughness", "Emission", "Emission Strength", "Normal"],
            NodeKind::Emission { .. } => &["Color", "Strength"],
            NodeKind::MixRgb { .. } => &["Fac", "A", "B"],
            NodeKind::Math { .. } => &["A", "B"],
            NodeKind::NormalMap { .. } => &["Color"],
            NodeKind::ColorRamp { .. } => &["Fac"],
            _ => &[],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Node {
    pub id: u32,
    pub kind: NodeKind,
    pub pos: [f32; 2],
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Link {
    pub from: u32,
    pub to: u32,
    pub to_socket: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct NodeTree {
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    pub next_id: u32,
}

/// Value flowing through a socket.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Color([f32; 4], Option<usize>),
    Float(f32),
    Shader(Box<Material>),
    Normal(Option<usize>, f32),
    /// 0.5.0: a procedural texture (evaluated per shading point by the path tracer).
    Proc(crate::v5::shade::ProcTex),
}

impl Val {
    fn color(&self) -> ([f32; 4], Option<usize>) {
        match self {
            Val::Color(c, t) => (*c, *t),
            Val::Float(f) => ([*f, *f, *f, 1.0], None),
            _ => ([1.0; 4], None),
        }
    }
    fn float(&self) -> f32 {
        match self {
            Val::Float(f) => *f,
            Val::Color(c, _) => (c[0] + c[1] + c[2]) / 3.0,
            _ => 0.0,
        }
    }
}

impl NodeTree {
    /// Default tree: Principled -> Output, mirroring the given material.
    pub fn default_for(m: &Material) -> Self {
        let mut t = NodeTree::default();
        let p = t.add(NodeKind::Principled { base_color: m.base_color, metallic: m.metallic, roughness: m.roughness, emission: m.emission, emission_strength: m.emission_strength }, [0.0, 0.0]);
        let o = t.add(NodeKind::Output, [300.0, 0.0]);
        t.link(p, o, "Surface");
        if let Some(img) = m.base_color_tex {
            let i = t.add(NodeKind::ImageTexture { image: Some(img) }, [-300.0, 0.0]);
            t.link(i, p, "Base Color");
        }
        t
    }
    pub fn add(&mut self, kind: NodeKind, pos: [f32; 2]) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(Node { id, kind, pos });
        id
    }
    pub fn link(&mut self, from: u32, to: u32, socket: &str) {
        self.links.retain(|l| !(l.to == to && l.to_socket == socket));
        self.links.push(Link { from, to, to_socket: socket.into() });
    }
    pub fn unlink(&mut self, to: u32, socket: &str) {
        self.links.retain(|l| !(l.to == to && l.to_socket == socket));
    }
    pub fn remove(&mut self, id: u32) {
        self.nodes.retain(|n| n.id != id);
        self.links.retain(|l| l.from != id && l.to != id);
    }
    fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
    fn input(&self, id: u32, socket: &str, depth: usize) -> Option<Val> {
        let l = self.links.iter().find(|l| l.to == id && l.to_socket == socket)?;
        self.eval(l.from, depth + 1)
    }

    pub fn eval(&self, id: u32, depth: usize) -> Option<Val> {
        if depth > 32 {
            return None;
        }
        let n = self.node(id)?;
        Some(match &n.kind {
            NodeKind::Output => return self.input(id, "Surface", depth),
            NodeKind::Rgb { color } => Val::Color(*color, None),
            NodeKind::Value { value } => Val::Float(*value),
            NodeKind::ImageTexture { image } => Val::Color([1.0; 4], *image),
            NodeKind::Math { op, a, b } => {
                let a = self.input(id, "A", depth).map(|v| v.float()).unwrap_or(*a);
                let b = self.input(id, "B", depth).map(|v| v.float()).unwrap_or(*b);
                Val::Float(match op {
                    MathOp::Add => a + b,
                    MathOp::Multiply => a * b,
                    MathOp::Subtract => a - b,
                    MathOp::Power => a.powf(b),
                })
            }
            NodeKind::MixRgb { mode, fac, a, b } => {
                let f = self.input(id, "Fac", depth).map(|v| v.float()).unwrap_or(*fac).clamp(0.0, 1.0);
                let (ca, ta) = self.input(id, "A", depth).map(|v| v.color()).unwrap_or((*a, None));
                let (cb, tb) = self.input(id, "B", depth).map(|v| v.color()).unwrap_or((*b, None));
                let out: [f32; 4] = std::array::from_fn(|k| {
                    let r = match mode {
                        MixMode::Mix => cb[k],
                        MixMode::Multiply => ca[k] * cb[k],
                        MixMode::Add => ca[k] + cb[k],
                        MixMode::Subtract => ca[k] - cb[k],
                    };
                    ca[k] + (r - ca[k]) * f
                });
                // a texture survives as the base texture tinted by the folded factor
                Val::Color(out, ta.or(tb))
            }
            NodeKind::ProcTexture { tex } => Val::Proc(tex.clone()),
            NodeKind::ColorRamp { stops, constant } => match self.input(id, "Fac", depth) {
                Some(Val::Proc(mut t)) => {
                    t.ramp = stops.clone();
                    t.ramp_constant = *constant;
                    Val::Proc(t)
                }
                Some(v) => {
                    let f = v.float();
                    if stops.is_empty() { Val::Float(f) } else { Val::Color(crate::v5::shade::ramp_eval(stops, f, *constant), None) }
                }
                None => Val::Color(stops.first().map(|s| s.color).unwrap_or([0.0, 0.0, 0.0, 1.0]), None),
            },
            NodeKind::NormalMap { strength } => {
                let tex = self.input(id, "Color", depth).and_then(|v| v.color().1);
                Val::Normal(tex, *strength)
            }
            NodeKind::Emission { color, strength } => {
                let (c, tex) = self.input(id, "Color", depth).map(|v| v.color()).unwrap_or(([color[0], color[1], color[2], 1.0], None));
                let s = self.input(id, "Strength", depth).map(|v| v.float()).unwrap_or(*strength);
                Val::Shader(Box::new(Material {
                    base_color: [0.0, 0.0, 0.0, 1.0],
                    emission: [c[0], c[1], c[2]],
                    emission_strength: s,
                    emission_tex: tex,
                    roughness: 1.0,
                    ..Default::default()
                }))
            }
            NodeKind::Principled { base_color, metallic, roughness, emission, emission_strength } => {
                let bc_in = self.input(id, "Base Color", depth);
                let proc_base = match &bc_in { Some(Val::Proc(t)) => Some(t.clone()), _ => None };
                let proc_rough = match self.input(id, "Roughness", depth) { Some(Val::Proc(t)) => Some(t), _ => None };
                let (bc, btex) = bc_in.map(|v| v.color()).unwrap_or((*base_color, None));
                let met = self.input(id, "Metallic", depth).map(|v| v.float()).unwrap_or(*metallic);
                let rough = self.input(id, "Roughness", depth).map(|v| v.float()).unwrap_or(*roughness);
                let (em, etex) = self.input(id, "Emission", depth).map(|v| v.color()).unwrap_or(([emission[0], emission[1], emission[2], 1.0], None));
                let es = self.input(id, "Emission Strength", depth).map(|v| v.float()).unwrap_or(*emission_strength);
                let (ntex, ns) = match self.input(id, "Normal", depth) {
                    Some(Val::Normal(t, s)) => (t, s),
                    _ => (None, 1.0),
                };
                Val::Shader(Box::new(Material {
                    base_color: bc,
                    base_color_tex: btex,
                    metallic: met.clamp(0.0, 1.0),
                    roughness: rough.clamp(0.0, 1.0),
                    emission: [em[0], em[1], em[2]],
                    emission_tex: etex,
                    emission_strength: es,
                    normal_tex: ntex,
                    normal_strength: ns,
                    ext: crate::v5::shade::PrincipledExt { proc_base, proc_roughness: proc_rough, ..Default::default() },
                    ..Default::default()
                }))
            }
        })
    }

    /// Compile to flat material values (keeps name and flags of `base`).
    pub fn compile(&self, base: &Material) -> Material {
        let out = self.nodes.iter().find(|n| matches!(n.kind, NodeKind::Output));
        let mut m = match out.and_then(|o| self.eval(o.id, 0)) {
            Some(Val::Shader(s)) => *s,
            Some(Val::Color(c, t)) => Material { base_color: [0.0, 0.0, 0.0, 1.0], emission: [c[0], c[1], c[2]], emission_tex: t, ..Default::default() },
            _ => Material { base_color: [1.0, 0.0, 1.0, 1.0], ..Default::default() },
        };
        m.name = base.name.clone();
        m.double_sided = base.double_sided;
        // 0.5.0: keep the material's Principled extras; procedural links from the graph win
        let (pb, pr) = (m.ext.proc_base.take(), m.ext.proc_roughness.take());
        m.ext = base.ext.clone();
        if pb.is_some() {
            m.ext.proc_base = pb;
        }
        if pr.is_some() {
            m.ext.proc_roughness = pr;
        }
        m.nodes = None;
        m
    }
}

/// Material values to use for display/export (node tree compiled if present).
pub fn resolved(m: &Material) -> Material {
    match &m.nodes {
        Some(t) => t.compile(m),
        None => m.clone(),
    }
}
