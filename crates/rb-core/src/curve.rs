//! Bezier curve objects and text objects -> meshes.
use crate::mesh::{Face, Mesh};
use crate::scene::{Curve, CurvePoint, TextObj};
use glam::{Vec2, Vec3};
use std::f32::consts::TAU;

pub fn bezier(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    let u = 1.0 - t;
    p0 * (u * u * u) + p1 * (3.0 * u * u * t) + p2 * (3.0 * u * t * t) + p3 * (t * t * t)
}

/// Auto handles (Catmull-Rom-like), as Blender's "Auto" handle type.
pub fn auto_handles(c: &mut Curve) {
    let n = c.points.len();
    for i in 0..n {
        let prev = if i == 0 { if c.closed { c.points[n - 1].co } else { c.points[0].co } } else { c.points[i - 1].co };
        let next = if i + 1 == n { if c.closed { c.points[0].co } else { c.points[n - 1].co } } else { c.points[i + 1].co };
        let d = (next - prev) / 6.0;
        let co = c.points[i].co;
        c.points[i].handle_l = co - d;
        c.points[i].handle_r = co + d;
    }
}

pub fn new_curve(points: &[Vec3], closed: bool) -> Curve {
    let mut c = Curve {
        points: points.iter().map(|&p| CurvePoint { co: p, handle_l: p, handle_r: p, radius: 1.0 }).collect(),
        closed,
        resolution: 12,
        bevel_depth: 0.0,
        bevel_resolution: 4,
        extrude: 0.0,
        fill: false,
    };
    auto_handles(&mut c);
    c
}

pub fn sample(c: &Curve) -> (Vec<Vec3>, Vec<f32>) {
    let n = c.points.len();
    let mut pts = Vec::new();
    let mut rad = Vec::new();
    if n < 2 {
        return (c.points.iter().map(|p| p.co).collect(), vec![1.0; n]);
    }
    let segs = if c.closed { n } else { n - 1 };
    let res = c.resolution.max(1);
    for s in 0..segs {
        let (a, b) = (&c.points[s], &c.points[(s + 1) % n]);
        for k in 0..res {
            let t = k as f32 / res as f32;
            pts.push(bezier(a.co, a.handle_r, b.handle_l, b.co, t));
            rad.push(a.radius + (b.radius - a.radius) * t);
        }
    }
    if !c.closed {
        pts.push(c.points[n - 1].co);
        rad.push(c.points[n - 1].radius);
    }
    (pts, rad)
}

pub fn curve_to_mesh(c: &Curve) -> Mesh {
    let (pts, rad) = sample(c);
    let n = pts.len();
    let mut m = Mesh::new();
    if n < 2 {
        return m;
    }
    let closed = c.closed;
    if c.bevel_depth <= 0.0 && c.fill && closed {
        // flat filled shape (+ optional extrude)
        let ring: Vec<Vec3> = pts.clone();
        let depth = c.extrude;
        let base: Vec<u32> = ring.iter().map(|p| m.new_vert(*p + Vec3::Z * depth, None)).collect();
        let uv = ring.iter().map(|p| Vec2::new(p.x, p.y)).collect::<Vec<_>>();
        m.faces.push(Face::with_uv(base.clone(), uv.clone()));
        if depth > 0.0 {
            let bot: Vec<u32> = ring.iter().map(|p| m.new_vert(*p - Vec3::Z * depth, None)).collect();
            let mut rb = bot.clone();
            rb.reverse();
            let mut ruv = uv.clone();
            ruv.reverse();
            m.faces.push(Face::with_uv(rb, ruv));
            for i in 0..n {
                let j = (i + 1) % n;
                m.faces.push(Face::new(vec![bot[i], bot[j], base[j], base[i]]));
            }
        }
        m.fix_arrays();
        if crate::mesh::poly_normal(&ring).z < 0.0 {
            m.flip_normals(false);
        }
        return m;
    }
    let radius = if c.bevel_depth > 0.0 { c.bevel_depth } else { 0.0 };
    // parallel transport frames
    let tangent = |i: usize| -> Vec3 {
        let a = if i == 0 { if closed { pts[n - 1] } else { pts[0] } } else { pts[i - 1] };
        let b = if i + 1 == n { if closed { pts[0] } else { pts[n - 1] } } else { pts[i + 1] };
        (b - a).normalize_or(Vec3::X)
    };
    let mut normals = Vec::with_capacity(n);
    let t0 = tangent(0);
    let mut nrm = if t0.cross(Vec3::Z).length_squared() > 1e-4 { t0.cross(Vec3::Z).cross(t0).normalize() } else { Vec3::X };
    for i in 0..n {
        let t = tangent(i);
        nrm = (nrm - t * nrm.dot(t)).normalize_or(t.any_orthogonal_vector());
        normals.push(nrm);
    }
    if radius > 0.0 {
        let k = c.bevel_resolution.max(1) * 2 + 4;
        for i in 0..n {
            let t = tangent(i);
            let nn = normals[i];
            let bn = t.cross(nn);
            for j in 0..k {
                let a = TAU * j as f32 / k as f32;
                m.verts.push(pts[i] + (nn * a.cos() + bn * a.sin()) * radius * rad[i]);
            }
        }
        let rows = if closed { n } else { n - 1 };
        for i in 0..rows {
            let i2 = (i + 1) % n;
            for j in 0..k {
                let j2 = (j + 1) % k;
                let id = |a: usize, b: usize| (a * k + b) as u32;
                let uv = |a: usize, b: usize| Vec2::new(a as f32 / n as f32, b as f32 / k as f32);
                let mut f = Face::with_uv(vec![id(i, j), id(i, j2), id(i2, j2), id(i2, j)], vec![uv(i, j), uv(i, j + 1), uv(i + 1, j + 1), uv(i + 1, j)]);
                f.smooth = true;
                m.faces.push(f);
            }
        }
        if !closed {
            m.faces.push(Face::new((0..k as u32).rev().collect()));
            let last = ((n - 1) * k) as u32;
            m.faces.push(Face::new((0..k as u32).map(|j| last + j).collect()));
        }
    } else {
        // ribbon of height `extrude` (or thin strip)
        let h = if c.extrude > 0.0 { c.extrude } else { 0.01 };
        for i in 0..n {
            m.verts.push(pts[i] - Vec3::Z * h);
            m.verts.push(pts[i] + Vec3::Z * h);
        }
        let rows = if closed { n } else { n - 1 };
        for i in 0..rows {
            let i2 = (i + 1) % n;
            let (a, b, cc, d) = ((2 * i) as u32, (2 * i2) as u32, (2 * i2 + 1) as u32, (2 * i + 1) as u32);
            m.faces.push(Face::with_uv(vec![a, b, cc, d], vec![Vec2::new(i as f32 / n as f32, 0.0), Vec2::new((i + 1) as f32 / n as f32, 0.0), Vec2::new((i + 1) as f32 / n as f32, 1.0), Vec2::new(i as f32 / n as f32, 1.0)]));
        }
    }
    m.fix_arrays();
    m
}

// 5x7 bitmap font: each glyph is 7 rows, low 5 bits, MSB = left column.
fn glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x0C, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        _ => [0; 7],
    }
}

/// Extruded block text (built-in 5x7 font), centered at origin on the XY plane facing +Z... standing up: X right, Z up.
pub fn text_to_mesh(t: &TextObj) -> Mesh {
    let px = t.size / 7.0;
    let depth = t.extrude.max(0.0);
    let mut cells: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
    let mut cx = 0i32;
    let mut row = 0i32;
    let mut max_x = 0;
    for ch in t.body.chars() {
        if ch == '\n' {
            row += 1;
            cx = 0;
            continue;
        }
        let g = glyph(ch);
        for (r, bits) in g.iter().enumerate() {
            for c in 0..5 {
                if bits & (0x10 >> c) != 0 {
                    cells.insert((cx + c, -(row * 9) - r as i32));
                }
            }
        }
        cx += 5 + (t.spacing.max(0.0).round() as i32).max(1);
        max_x = max_x.max(cx);
    }
    let mut m = Mesh::new();
    let off = Vec3::new(-(max_x as f32) * px / 2.0, 0.0, 0.0);
    let d = if depth > 0.0 { depth } else { px * 0.2 };
    let has = |x: i32, y: i32| cells.contains(&(x, y));
    let mut sorted: Vec<_> = cells.iter().copied().collect();
    sorted.sort();
    for (x, y) in sorted {
        let p = |dx: f32, dy: f32, dz: f32| off + Vec3::new((x as f32 + dx) * px, dz, (y as f32 + dy) * px + 6.0 * px);
        let mut quad = |a: Vec3, b: Vec3, c: Vec3, e: Vec3| {
            let ids: Vec<u32> = [a, b, c, e].iter().map(|v| m.new_vert(*v, None)).collect();
            let uv = [a, b, c, e].iter().map(|v| Vec2::new(v.x / t.size.max(1e-3), v.z / t.size.max(1e-3))).collect();
            m.faces.push(Face::with_uv(ids, uv));
        };
        let (y0, y1) = (-d / 2.0, d / 2.0);
        // front (-Y) and back (+Y)
        quad(p(0., 0., y0), p(1., 0., y0), p(1., 1., y0), p(0., 1., y0));
        quad(p(0., 0., y1), p(0., 1., y1), p(1., 1., y1), p(1., 0., y1));
        if !has(x - 1, y) {
            quad(p(0., 0., y0), p(0., 1., y0), p(0., 1., y1), p(0., 0., y1));
        }
        if !has(x + 1, y) {
            quad(p(1., 0., y0), p(1., 0., y1), p(1., 1., y1), p(1., 1., y0));
        }
        if !has(x, y - 1) {
            quad(p(0., 0., y0), p(0., 0., y1), p(1., 0., y1), p(1., 0., y0));
        }
        if !has(x, y + 1) {
            quad(p(0., 1., y0), p(1., 1., y0), p(1., 1., y1), p(0., 1., y1));
        }
    }
    m.fix_arrays();
    crate::ops::remove_doubles(&mut m, px * 1e-3);
    m.select_all(false);
    m
}
