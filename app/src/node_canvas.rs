//! Touch node canvas (0.3.0), shared by the shader node editor and the geometry nodes editor.
//!
//! One finger: drag a node's header to move it, drag from an output socket to an input socket to
//! link, drag a linked input away to unlink (or re-link it elsewhere), tap a node to select it,
//! drag the background to pan. Two fingers: pinch to zoom, drag to pan. Mouse wheel zooms.
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

#[derive(Clone)]
pub struct CSock {
    pub name: String,
    pub color: Color32,
    pub linked: bool,
}

#[derive(Clone)]
pub struct CNode {
    pub id: u32,
    pub title: String,
    pub pos: [f32; 2],
    pub inputs: Vec<CSock>,
    pub outputs: Vec<CSock>,
    pub header: Color32,
}

#[derive(Clone, Copy)]
pub struct CLink {
    pub from: u32,
    pub from_out: usize,
    pub to: u32,
    pub to_in: usize,
}

pub enum CanvasAction {
    Move(u32, [f32; 2]),
    Link { from: u32, from_out: usize, to: u32, to_in: usize },
    Unlink { to: u32, to_in: usize },
    Select(Option<u32>),
}

#[derive(Clone, Copy)]
enum Drag {
    Pan,
    Node { id: u32, grab: Vec2 },
    Wire { from: u32, from_out: usize },
}

#[derive(Clone)]
pub struct CanvasView {
    pub pan: Vec2,
    pub zoom: f32,
    pub selected: Option<u32>,
    drag: Option<Drag>,
    pub fitted: bool,
}

impl Default for CanvasView {
    fn default() -> Self {
        CanvasView { pan: Vec2::ZERO, zoom: 0.8, selected: None, drag: None, fitted: false }
    }
}

const W: f32 = 150.0;
const HEAD: f32 = 24.0;
const ROW: f32 = 22.0;

fn node_size(n: &CNode) -> Vec2 {
    Vec2::new(W, HEAD + ROW * (n.inputs.len() + n.outputs.len()) as f32 + 8.0)
}

impl CanvasView {
    fn to_screen(&self, rect: Rect, p: [f32; 2]) -> Pos2 {
        rect.min + self.pan + Vec2::new(p[0], p[1]) * self.zoom
    }
    fn to_canvas(&self, rect: Rect, p: Pos2) -> [f32; 2] {
        let v = (p - rect.min - self.pan) / self.zoom;
        [v.x, v.y]
    }
    fn out_pos(&self, rect: Rect, n: &CNode, k: usize) -> Pos2 {
        self.to_screen(rect, [n.pos[0] + W, n.pos[1] + HEAD + ROW * (k as f32 + 0.5)])
    }
    fn in_pos(&self, rect: Rect, n: &CNode, k: usize) -> Pos2 {
        self.to_screen(rect, [n.pos[0], n.pos[1] + HEAD + ROW * ((n.outputs.len() + k) as f32 + 0.5)])
    }
    /// Frame all nodes in the canvas.
    pub fn fit(&mut self, rect: Rect, nodes: &[CNode]) {
        if nodes.is_empty() {
            return;
        }
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for n in nodes {
            let p = Vec2::new(n.pos[0], n.pos[1]);
            lo = lo.min(p);
            hi = hi.max(p + node_size(n));
        }
        let span = (hi - lo).max(Vec2::splat(50.0));
        self.zoom = ((rect.width() - 20.0) / span.x).min((rect.height() - 20.0) / span.y).clamp(0.25, 1.5);
        self.pan = Vec2::new(10.0, 10.0) - lo * self.zoom + (rect.size() - 20.0 * Vec2::splat(1.0) - span * self.zoom) * 0.5;
        self.fitted = true;
    }
}

fn bezier(p: &egui::Painter, a: Pos2, b: Pos2, col: Color32, w: f32) {
    let dx = ((b.x - a.x).abs() * 0.5).max(30.0);
    let pts = [a, a + Vec2::new(dx, 0.0), b - Vec2::new(dx, 0.0), b];
    p.add(egui::epaint::CubicBezierShape::from_points_stroke(pts, false, Color32::TRANSPARENT, Stroke::new(w, col)));
}

/// Draw the canvas and return the user's actions.
pub fn canvas(ui: &mut egui::Ui, height: f32, nodes: &[CNode], links: &[CLink], view: &mut CanvasView) -> Vec<CanvasAction> {
    let mut out = vec![];
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click_and_drag());
    if !view.fitted {
        view.fit(rect, nodes);
    }
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 6.0, Color32::from_gray(30));
    // grid
    let step = 40.0 * view.zoom;
    if step > 8.0 {
        let off = Vec2::new(view.pan.x.rem_euclid(step), view.pan.y.rem_euclid(step));
        let mut x = rect.left() + off.x;
        while x < rect.right() {
            p.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0, Color32::from_gray(36)));
            x += step;
        }
        let mut y = rect.top() + off.y;
        while y < rect.bottom() {
            p.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(1.0, Color32::from_gray(36)));
            y += step;
        }
    }
    // zoom / pan gestures
    let ctx = ui.ctx().clone();
    let mut gesturing = false;
    if let Some(mt) = ctx.multi_touch() {
        if resp.contains_pointer() || resp.dragged() {
            gesturing = true;
            if let Some(c) = resp.hover_pos().or(resp.interact_pointer_pos()) {
                let before = view.to_canvas(rect, c);
                view.zoom = (view.zoom * mt.zoom_delta).clamp(0.2, 3.0);
                let after = view.to_screen(rect, before);
                view.pan += c - after;
            }
            view.pan += mt.translation_delta;
            view.drag = None;
        }
    }
    if resp.hovered() && !gesturing {
        let scroll = ctx.input(|i| i.raw_scroll_delta);
        if scroll.y != 0.0 {
            if let Some(c) = resp.hover_pos() {
                let before = view.to_canvas(rect, c);
                view.zoom = (view.zoom * (scroll.y * 0.003).exp()).clamp(0.2, 3.0);
                let after = view.to_screen(rect, before);
                view.pan += c - after;
            }
        }
    }
    let hit_r = 16.0f32.max(9.0 * view.zoom);
    let vs = view.clone();
    let find_out = |pos: Pos2| -> Option<(u32, usize)> {
        for n in nodes.iter().rev() {
            for k in 0..n.outputs.len() {
                if vs.out_pos(rect, n, k).distance(pos) <= hit_r {
                    return Some((n.id, k));
                }
            }
        }
        None
    };
    let find_in = |pos: Pos2| -> Option<(u32, usize)> {
        let mut best: Option<(f32, u32, usize)> = None;
        for n in nodes.iter() {
            for k in 0..n.inputs.len() {
                let d = vs.in_pos(rect, n, k).distance(pos);
                if d <= hit_r * 1.4 && best.map(|b| d < b.0).unwrap_or(true) {
                    best = Some((d, n.id, k));
                }
            }
        }
        best.map(|b| (b.1, b.2))
    };
    let find_node = |pos: Pos2| -> Option<&CNode> {
        nodes.iter().rev().find(|n| Rect::from_min_size(vs.to_screen(rect, n.pos), node_size(n) * vs.zoom).contains(pos))
    };
    if !gesturing {
        if resp.drag_started() {
            if let Some(pos) = resp.interact_pointer_pos() {
                view.drag = Some(if let Some((id, k)) = find_out(pos) {
                    Drag::Wire { from: id, from_out: k }
                } else if let Some((id, k)) = find_in(pos).filter(|(id, k)| nodes.iter().any(|n| n.id == *id && n.inputs[*k].linked)) {
                    // pull an existing link off its input and carry it
                    match links.iter().find(|l| l.to == id && l.to_in == k) {
                        Some(l) => {
                            out.push(CanvasAction::Unlink { to: id, to_in: k });
                            Drag::Wire { from: l.from, from_out: l.from_out }
                        }
                        None => Drag::Pan,
                    }
                } else if let Some(n) = find_node(pos) {
                    let origin = view.to_screen(rect, n.pos);
                    out.push(CanvasAction::Select(Some(n.id)));
                    view.selected = Some(n.id);
                    Drag::Node { id: n.id, grab: pos - origin }
                } else {
                    Drag::Pan
                });
            }
        }
        if resp.dragged() {
            match view.drag {
                Some(Drag::Pan) => view.pan += resp.drag_delta(),
                Some(Drag::Node { id, grab }) => {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        out.push(CanvasAction::Move(id, view.to_canvas(rect, pos - grab)));
                    }
                }
                _ => {}
            }
        }
        if resp.drag_stopped() {
            if let (Some(Drag::Wire { from, from_out }), Some(pos)) = (view.drag, resp.interact_pointer_pos()) {
                if let Some((to, to_in)) = find_in(pos) {
                    if to != from {
                        out.push(CanvasAction::Link { from, from_out, to, to_in });
                    }
                }
            }
            view.drag = None;
        }
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let sel = find_node(pos).map(|n| n.id);
                view.selected = sel;
                out.push(CanvasAction::Select(sel));
            }
        }
    }
    // links
    for l in links {
        let (Some(a), Some(b)) = (nodes.iter().find(|n| n.id == l.from), nodes.iter().find(|n| n.id == l.to)) else { continue };
        if l.from_out >= a.outputs.len() || l.to_in >= b.inputs.len() {
            continue;
        }
        let col = a.outputs[l.from_out].color;
        bezier(&p, view.out_pos(rect, a, l.from_out), view.in_pos(rect, b, l.to_in), col, 2.5);
    }
    // nodes
    let font = egui::FontId::proportional((12.0 * view.zoom).clamp(7.0, 18.0));
    for n in nodes {
        let r = Rect::from_min_size(view.to_screen(rect, n.pos), node_size(n) * view.zoom);
        if !r.intersects(rect) {
            continue;
        }
        let sel = view.selected == Some(n.id);
        p.rect_filled(r, 6.0 * view.zoom, Color32::from_gray(58));
        let head = Rect::from_min_size(r.min, Vec2::new(r.width(), HEAD * view.zoom));
        p.rect_filled(head, 6.0 * view.zoom, n.header);
        p.rect_stroke(r, 6.0 * view.zoom, Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { Color32::from_rgb(255, 170, 60) } else { Color32::from_gray(20) }), egui::StrokeKind::Outside);
        p.text(head.left_center() + Vec2::new(6.0 * view.zoom, 0.0), egui::Align2::LEFT_CENTER, &n.title, font.clone(), Color32::WHITE);
        let sr = (5.5 * view.zoom).max(3.5);
        for (k, s) in n.outputs.iter().enumerate() {
            let sp = view.out_pos(rect, n, k);
            p.circle_filled(sp, sr, s.color);
            p.circle_stroke(sp, sr, Stroke::new(1.0, Color32::BLACK));
            p.text(sp - Vec2::new(10.0 * view.zoom, 0.0), egui::Align2::RIGHT_CENTER, &s.name, font.clone(), Color32::from_gray(220));
        }
        for (k, s) in n.inputs.iter().enumerate() {
            let sp = view.in_pos(rect, n, k);
            p.circle_filled(sp, sr, if s.linked { s.color } else { s.color.gamma_multiply(0.55) });
            p.circle_stroke(sp, sr, Stroke::new(1.0, Color32::BLACK));
            p.text(sp + Vec2::new(10.0 * view.zoom, 0.0), egui::Align2::LEFT_CENTER, &s.name, font.clone(), Color32::from_gray(if s.linked { 235 } else { 175 }));
        }
    }
    // wire being dragged
    if let (Some(Drag::Wire { from, from_out }), Some(pos)) = (view.drag, resp.interact_pointer_pos()) {
        if let Some(a) = nodes.iter().find(|n| n.id == from) {
            bezier(&p, view.out_pos(rect, a, from_out), pos, Color32::WHITE, 2.0);
        }
    }
    p.text(rect.right_bottom() - Vec2::new(6.0, 6.0), egui::Align2::RIGHT_BOTTOM, "pinch: zoom · drag background: pan · drag socket → socket: link", egui::FontId::proportional(10.0), Color32::from_gray(120));
    out
}

pub fn sock_color(kind: &str) -> Color32 {
    match kind {
        "geometry" => Color32::from_rgb(0, 214, 163),
        "vector" => Color32::from_rgb(99, 99, 199),
        "float" => Color32::from_rgb(160, 160, 160),
        "int" => Color32::from_rgb(53, 132, 76),
        "bool" => Color32::from_rgb(204, 166, 214),
        "color" => Color32::from_rgb(199, 199, 41),
        "shader" => Color32::from_rgb(99, 199, 99),
        _ => Color32::GRAY,
    }
}
