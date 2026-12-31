//! 0.5.0 compositor: a node graph over float (linear) image buffers that runs after a render.
//! Nodes: Render Layers (Image, Alpha, Depth, Normal, AO, Emission, Albedo + a Denoised image),
//! Image (a scene image), Blur (separable Gaussian), Glare (bloom: threshold, blur, add),
//! Color Balance (lift / gamma / gain), Curves-lite (black / white point + gamma per channel),
//! Exposure, Mix (mix / add / multiply / screen / subtract), Alpha Over, Denoise, Cryptomatte
//! (matte by object name), Viewer and Composite. Heavy filters run in parallel.
use super::render5::Passes;
use glam::{Vec3, Vec4};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MixKind {
    Mix,
    Add,
    Multiply,
    Screen,
    Subtract,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum CompKind {
    RenderLayers,
    Image { image: usize },
    Blur { size: f32 },
    Glare { threshold: f32, size: f32, strength: f32 },
    ColorBalance { lift: [f32; 3], gamma: [f32; 3], gain: [f32; 3] },
    Curves { black: [f32; 3], white: [f32; 3], gamma: f32 },
    Exposure { stops: f32 },
    Mix { mode: MixKind, fac: f32 },
    AlphaOver { fac: f32 },
    Denoise,
    Cryptomatte { objects: Vec<String> },
    Viewer,
    Composite,
}

impl CompKind {
    pub fn title(&self) -> &'static str {
        match self {
            CompKind::RenderLayers => "Render Layers",
            CompKind::Image { .. } => "Image",
            CompKind::Blur { .. } => "Blur",
            CompKind::Glare { .. } => "Glare",
            CompKind::ColorBalance { .. } => "Color Balance",
            CompKind::Curves { .. } => "RGB Curves",
            CompKind::Exposure { .. } => "Exposure",
            CompKind::Mix { .. } => "Mix",
            CompKind::AlphaOver { .. } => "Alpha Over",
            CompKind::Denoise => "Denoise",
            CompKind::Cryptomatte { .. } => "Cryptomatte",
            CompKind::Viewer => "Viewer",
            CompKind::Composite => "Composite",
        }
    }
    pub fn inputs(&self) -> &'static [&'static str] {
        match self {
            CompKind::RenderLayers | CompKind::Image { .. } => &[],
            CompKind::Mix { .. } => &["A", "B"],
            CompKind::AlphaOver { .. } => &["Background", "Foreground"],
            CompKind::Cryptomatte { .. } => &["Image"],
            _ => &["Image"],
        }
    }
    pub fn outputs(&self) -> &'static [&'static str] {
        match self {
            CompKind::RenderLayers => &["Image", "Alpha", "Depth", "Normal", "AO", "Emission", "Albedo", "Denoised"],
            CompKind::Cryptomatte { .. } => &["Image", "Matte"],
            CompKind::Viewer | CompKind::Composite => &[],
            _ => &["Image"],
        }
    }
    pub fn parse(s: &str) -> Option<CompKind> {
        Some(match s.to_ascii_lowercase().replace(['_', ' '], "").as_str() {
            "renderlayers" | "render" => CompKind::RenderLayers,
            "image" => CompKind::Image { image: 0 },
            "blur" => CompKind::Blur { size: 4.0 },
            "glare" | "bloom" => CompKind::Glare { threshold: 1.0, size: 8.0, strength: 0.5 },
            "colorbalance" => CompKind::ColorBalance { lift: [0.0; 3], gamma: [1.0; 3], gain: [1.0; 3] },
            "curves" | "rgbcurves" => CompKind::Curves { black: [0.0; 3], white: [1.0; 3], gamma: 1.0 },
            "exposure" => CompKind::Exposure { stops: 0.0 },
            "mix" => CompKind::Mix { mode: MixKind::Mix, fac: 0.5 },
            "alphaover" => CompKind::AlphaOver { fac: 1.0 },
            "denoise" => CompKind::Denoise,
            "cryptomatte" | "matte" => CompKind::Cryptomatte { objects: vec![] },
            "viewer" => CompKind::Viewer,
            "composite" | "output" => CompKind::Composite,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CompNode {
    pub id: u32,
    pub kind: CompKind,
    pub pos: [f32; 2],
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CompLink {
    pub from: u32,
    pub from_socket: String,
    pub to: u32,
    pub to_socket: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CompTree {
    pub enabled: bool,
    pub nodes: Vec<CompNode>,
    pub links: Vec<CompLink>,
    pub next_id: u32,
}

impl Default for CompTree {
    fn default() -> Self {
        let mut t = CompTree { enabled: true, nodes: vec![], links: vec![], next_id: 0 };
        let rl = t.add(CompKind::RenderLayers, [0.0, 0.0]);
        let c = t.add(CompKind::Composite, [400.0, 0.0]);
        t.link(rl, "Image", c, "Image").ok();
        t
    }
}

impl CompTree {
    pub fn add(&mut self, kind: CompKind, pos: [f32; 2]) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(CompNode { id, kind, pos });
        id
    }
    pub fn node(&self, id: u32) -> Option<&CompNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn remove(&mut self, id: u32) {
        self.nodes.retain(|n| n.id != id);
        self.links.retain(|l| l.from != id && l.to != id);
    }
    pub fn link(&mut self, from: u32, from_socket: &str, to: u32, to_socket: &str) -> Result<(), String> {
        let fo = self.node(from).ok_or("no such node")?.kind.outputs().iter().find(|s| s.eq_ignore_ascii_case(from_socket)).ok_or_else(|| format!("node {from} has no output '{from_socket}'"))?.to_string();
        let ti = self.node(to).ok_or("no such node")?.kind.inputs().iter().find(|s| s.eq_ignore_ascii_case(to_socket)).ok_or_else(|| format!("node {to} has no input '{to_socket}'"))?.to_string();
        if from == to || self.depends(from, to) {
            return Err("link would create a cycle".into());
        }
        self.links.retain(|l| !(l.to == to && l.to_socket == ti));
        self.links.push(CompLink { from, from_socket: fo, to, to_socket: ti });
        Ok(())
    }
    fn depends(&self, a: u32, b: u32) -> bool {
        let mut st = vec![a];
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = st.pop() {
            if n == b {
                return true;
            }
            if seen.insert(n) {
                st.extend(self.links.iter().filter(|l| l.to == n).map(|l| l.from));
            }
        }
        false
    }
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "enabled": self.enabled,
            "nodes": self.nodes.iter().map(|n| serde_json::json!({"id": n.id, "type": n.kind.title(), "settings": serde_json::to_value(&n.kind).unwrap_or_default(), "inputs": n.kind.inputs(), "outputs": n.kind.outputs()})).collect::<Vec<_>>(),
            "links": self.links.iter().map(|l| serde_json::json!({"from": l.from, "from_socket": l.from_socket, "to": l.to, "to_socket": l.to_socket})).collect::<Vec<_>>(),
        })
    }
}

/// Linear RGBA float buffer.
#[derive(Clone, Debug)]
pub struct Buf {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Vec4>,
}

impl Buf {
    fn map(&self, f: impl Fn(Vec4) -> Vec4 + Sync) -> Buf {
        Buf { w: self.w, h: self.h, px: self.px.par_iter().map(|p| f(*p)).collect() }
    }
    fn blank(w: usize, h: usize) -> Buf {
        Buf { w, h, px: vec![Vec4::new(0.0, 0.0, 0.0, 1.0); w * h] }
    }
    fn get(&self, x: i64, y: i64) -> Vec4 {
        let xx = x.clamp(0, self.w as i64 - 1) as usize;
        let yy = y.clamp(0, self.h as i64 - 1) as usize;
        self.px[yy * self.w + xx]
    }
}

/// Separable Gaussian blur with sigma ≈ size/2 (pixels).
pub fn blur(b: &Buf, size: f32) -> Buf {
    let sigma = (size * 0.5).max(0.3);
    let r = (sigma * 3.0).ceil() as i64;
    let k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let ks: f32 = k.iter().sum();
    let (w, h) = (b.w, b.h);
    let tmp: Vec<Vec4> = (0..w * h).into_par_iter().map(|i| {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        (-r..=r).zip(&k).map(|(d, kk)| b.get(x + d, y) * *kk).sum::<Vec4>() / ks
    }).collect();
    let t = Buf { w, h, px: tmp };
    let out: Vec<Vec4> = (0..w * h).into_par_iter().map(|i| {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        (-r..=r).zip(&k).map(|(d, kk)| t.get(x, y + d) * *kk).sum::<Vec4>() / ks
    }).collect();
    Buf { w, h, px: out }
}

struct Ctx<'a> {
    tree: &'a CompTree,
    passes: &'a Passes,
    images: &'a [crate::scene::ImageTex],
    depth: usize,
}

impl<'a> Ctx<'a> {
    fn input(&mut self, node: u32, socket: &str) -> Result<Option<Buf>, String> {
        let Some(l) = self.tree.links.iter().find(|l| l.to == node && l.to_socket == socket) else { return Ok(None) };
        let (f, fs) = (l.from, l.from_socket.clone());
        self.output(f, &fs).map(Some)
    }
    fn output(&mut self, id: u32, socket: &str) -> Result<Buf, String> {
        self.depth += 1;
        if self.depth > 128 {
            return Err("compositor graph too deep".into());
        }
        let n = self.tree.node(id).ok_or("missing node")?;
        let p = self.passes;
        let (w, h) = (p.width as usize, p.height as usize);
        let from_v3 = |v: &[Vec3], a: &[f32]| Buf { w, h, px: v.iter().zip(a).map(|(c, a)| c.extend(*a)).collect() };
        let gray = |v: &[f32]| Buf { w, h, px: v.iter().map(|x| Vec4::new(*x, *x, *x, 1.0)).collect() };
        let ones = vec![1.0; w * h];
        let r = match &n.kind {
            CompKind::RenderLayers => match socket {
                "Alpha" => gray(&p.alpha),
                "Depth" => gray(&p.depth.iter().map(|d| if d.is_finite() { *d } else { 1e4 }).collect::<Vec<_>>()),
                "Normal" => from_v3(&p.normal, &ones),
                "AO" => gray(&p.ao),
                "Emission" => from_v3(&p.emission, &ones),
                "Albedo" => from_v3(&p.albedo, &ones),
                "Denoised" => from_v3(&super::render5::denoise(p, 5), &p.alpha),
                _ => from_v3(&p.combined, &p.alpha),
            },
            CompKind::Image { image } => {
                let im = self.images.get(*image).ok_or("image node: no such image")?;
                Buf {
                    w,
                    h,
                    px: (0..w * h)
                        .map(|i| {
                            let (x, y) = (i % w, i / w);
                            let c = im.sample_linear((x as f32 + 0.5) / w as f32, 1.0 - (y as f32 + 0.5) / h as f32);
                            let a = im.sample((x as f32 + 0.5) / w as f32, 1.0 - (y as f32 + 0.5) / h as f32)[3];
                            Vec4::new(c[0], c[1], c[2], a)
                        })
                        .collect(),
                }
            }
            kind => {
                let kind = kind.clone();
                let main = self.input(id, kind.inputs().first().copied().unwrap_or("Image"))?.unwrap_or_else(|| Buf::blank(w, h));
                match kind {
                    CompKind::Blur { size } => blur(&main, size),
                    CompKind::Glare { threshold, size, strength } => {
                        let bright = main.map(|c| {
                            let l = c.truncate().max_element();
                            if l > threshold { (c.truncate() * ((l - threshold) / l.max(1e-6))).extend(0.0) } else { Vec4::ZERO }
                        });
                        let mut acc = Buf { w, h, px: vec![Vec4::ZERO; w * h] };
                        let mut s = size.max(1.0);
                        for _ in 0..3 {
                            let b = blur(&bright, s);
                            acc.px.par_iter_mut().zip(&b.px).for_each(|(a, x)| *a += *x);
                            s *= 2.5;
                        }
                        Buf { w, h, px: main.px.iter().zip(&acc.px).map(|(m, g)| *m + (g.truncate() * strength / 3.0).extend(0.0)).collect() }
                    }
                    CompKind::ColorBalance { lift, gamma, gain } => main.map(|c| {
                        let mut o = c;
                        for k in 0..3 {
                            let v = (c[k] * gain[k] + lift[k] * (1.0 - c[k])).max(0.0);
                            o[k] = v.powf(1.0 / gamma[k].max(1e-3));
                        }
                        o
                    }),
                    CompKind::Curves { black, white, gamma } => main.map(|c| {
                        let mut o = c;
                        for k in 0..3 {
                            let t = ((c[k] - black[k]) / (white[k] - black[k]).max(1e-4)).max(0.0);
                            o[k] = t.powf(1.0 / gamma.max(1e-3));
                        }
                        o
                    }),
                    CompKind::Exposure { stops } => {
                        let m = 2f32.powf(stops);
                        main.map(|c| (c.truncate() * m).extend(c.w))
                    }
                    CompKind::Mix { mode, fac } => {
                        let b = self.input(id, "B")?.unwrap_or_else(|| Buf::blank(w, h));
                        Buf {
                            w,
                            h,
                            px: main.px.iter().zip(&b.px).map(|(a, b)| {
                                let (x, y) = (a.truncate(), b.truncate());
                                let r = match mode {
                                    MixKind::Mix => y,
                                    MixKind::Add => x + y,
                                    MixKind::Multiply => x * y,
                                    MixKind::Screen => Vec3::ONE - (Vec3::ONE - x) * (Vec3::ONE - y),
                                    MixKind::Subtract => x - y,
                                };
                                x.lerp(r, fac.clamp(0.0, 1.0)).extend(a.w)
                            }).collect(),
                        }
                    }
                    CompKind::AlphaOver { fac } => {
                        let fg = self.input(id, "Foreground")?.unwrap_or_else(|| Buf { w, h, px: vec![Vec4::ZERO; w * h] });
                        Buf { w, h, px: main.px.iter().zip(&fg.px).map(|(bg, f)| {
                            let a = (f.w * fac).clamp(0.0, 1.0);
                            (bg.truncate() * (1.0 - a) + f.truncate() * a).extend((bg.w + a * (1.0 - bg.w)).min(1.0))
                        }).collect() }
                    }
                    CompKind::Denoise => {
                        let mut pp = p.clone();
                        pp.combined = main.px.iter().map(|c| c.truncate()).collect();
                        let d = super::render5::denoise(&pp, 5);
                        Buf { w, h, px: d.iter().zip(&main.px).map(|(c, m)| c.extend(m.w)).collect() }
                    }
                    CompKind::Cryptomatte { objects } => {
                        let ids: Vec<u32> = p.object_names.iter().enumerate().filter(|(_, n)| objects.contains(n)).map(|(i, _)| i as u32 + 1).collect();
                        let matte: Vec<f32> = p.object.iter().map(|o| if ids.contains(o) { 1.0 } else { 0.0 }).collect();
                        if socket == "Matte" {
                            gray(&matte)
                        } else {
                            Buf { w, h, px: main.px.iter().zip(&matte).map(|(c, m)| (c.truncate() * *m).extend(*m)).collect() }
                        }
                    }
                    CompKind::Viewer | CompKind::Composite => main,
                    CompKind::RenderLayers | CompKind::Image { .. } => unreachable!(),
                }
            }
        };
        self.depth -= 1;
        Ok(r)
    }
}

/// Run the tree: returns the Composite result (and the Viewer's, when there is one).
pub fn run(tree: &CompTree, passes: &Passes, images: &[crate::scene::ImageTex]) -> Result<(Buf, Option<Buf>), String> {
    let comp = tree.nodes.iter().find(|n| n.kind == CompKind::Composite).ok_or("the compositor has no Composite node")?;
    let mut c = Ctx { tree, passes, images, depth: 0 };
    let out = c.output(comp.id, "Image")?;
    let viewer = match tree.nodes.iter().find(|n| n.kind == CompKind::Viewer) {
        Some(v) => Some(c.output(v.id, "Image")?),
        None => None,
    };
    Ok((out, viewer))
}

pub fn to_image(b: &Buf) -> crate::render::Image {
    let px: Vec<Vec3> = b.px.iter().map(|p| p.truncate()).collect();
    let a: Vec<f32> = b.px.iter().map(|p| p.w).collect();
    super::render5::to_image(&px, &a, b.w as u32, b.h as u32)
}
