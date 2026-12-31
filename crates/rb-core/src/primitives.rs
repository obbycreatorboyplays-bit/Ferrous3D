//! Primitive generators (Z-up, like Blender). All produce UVs.
use crate::mesh::{Face, Mesh};
use glam::{Vec2, Vec3};
use std::f32::consts::{PI, TAU};

pub fn cube(size: f32) -> Mesh {
    let h = size / 2.0;
    let mut m = Mesh::new();
    for z in [-h, h] {
        for y in [-h, h] {
            for x in [-h, h] {
                m.verts.push(Vec3::new(x, y, z));
            }
        }
    }
    // index = x + 2y + 4z
    let faces = [
        [0, 2, 3, 1], // bottom -z
        [4, 5, 7, 6], // top +z
        [0, 1, 5, 4], // -y
        [2, 6, 7, 3], // +y
        [0, 4, 6, 2], // -x
        [1, 3, 7, 5], // +x
    ];
    // cross layout uvs
    let cells = [(1.0, 0.0), (1.0, 2.0), (1.0, 1.0), (3.0, 1.0), (0.0, 1.0), (2.0, 1.0)];
    for (i, f) in faces.iter().enumerate() {
        let (cx, cy) = cells[i];
        let uv = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
            .iter()
            .map(|(u, v)| Vec2::new((cx + u) / 4.0, (cy + v) / 3.0))
            .collect();
        m.faces.push(Face::with_uv(f.to_vec(), uv));
    }
    m.fix_arrays();
    m
}

pub fn plane(size: f32) -> Mesh {
    grid(size, 1, 1)
}

pub fn grid(size: f32, nx: usize, ny: usize) -> Mesh {
    let mut m = Mesh::new();
    let h = size / 2.0;
    for j in 0..=ny {
        for i in 0..=nx {
            let (u, v) = (i as f32 / nx as f32, j as f32 / ny as f32);
            m.verts.push(Vec3::new(-h + u * size, -h + v * size, 0.0));
        }
    }
    let w = nx + 1;
    for j in 0..ny {
        for i in 0..nx {
            let a = (j * w + i) as u32;
            let idx = vec![a, a + 1, a + 1 + w as u32, a + w as u32];
            let uv = idx
                .iter()
                .map(|&k| Vec2::new((k as usize % w) as f32 / nx as f32, (k as usize / w) as f32 / ny as f32))
                .collect();
            m.faces.push(Face::with_uv(idx, uv));
        }
    }
    m.fix_arrays();
    m
}

pub fn uv_sphere(radius: f32, segments: usize, rings: usize) -> Mesh {
    let (seg, ring) = (segments.max(3), rings.max(2));
    let mut m = Mesh::new();
    m.verts.push(Vec3::new(0.0, 0.0, -radius));
    for r in 1..ring {
        let th = PI * r as f32 / ring as f32 - PI / 2.0;
        for s in 0..seg {
            let ph = TAU * s as f32 / seg as f32;
            m.verts.push(Vec3::new(th.cos() * ph.cos(), th.cos() * ph.sin(), th.sin()) * radius);
        }
    }
    m.verts.push(Vec3::new(0.0, 0.0, radius));
    let top = (m.verts.len() - 1) as u32;
    let vid = |r: usize, s: usize| (1 + (r - 1) * seg + (s % seg)) as u32;
    let uvp = |r: usize, s: usize| Vec2::new(s as f32 / seg as f32, r as f32 / ring as f32);
    for s in 0..seg {
        m.faces.push(Face::with_uv(
            vec![0, vid(1, s + 1), vid(1, s)],
            vec![Vec2::new((s as f32 + 0.5) / seg as f32, 0.0), uvp(1, s + 1), uvp(1, s)],
        ));
    }
    for r in 1..ring - 1 {
        for s in 0..seg {
            m.faces.push(Face::with_uv(
                vec![vid(r, s), vid(r, s + 1), vid(r + 1, s + 1), vid(r + 1, s)],
                vec![uvp(r, s), uvp(r, s + 1), uvp(r + 1, s + 1), uvp(r + 1, s)],
            ));
        }
    }
    for s in 0..seg {
        m.faces.push(Face::with_uv(
            vec![vid(ring - 1, s), vid(ring - 1, s + 1), top],
            vec![uvp(ring - 1, s), uvp(ring - 1, s + 1), Vec2::new((s as f32 + 0.5) / seg as f32, 1.0)],
        ));
    }
    m.set_smooth(true);
    m.fix_arrays();
    m
}

/// Cone/cylinder family: r1 bottom radius, r2 top radius (0 = apex).
pub fn cone(r1: f32, r2: f32, depth: f32, segments: usize) -> Mesh {
    let seg = segments.max(3);
    let mut m = Mesh::new();
    let h = depth / 2.0;
    for s in 0..seg {
        let a = TAU * s as f32 / seg as f32;
        m.verts.push(Vec3::new(a.cos() * r1, a.sin() * r1, -h));
    }
    let apex = r2 <= 1e-6;
    if apex {
        m.verts.push(Vec3::new(0.0, 0.0, h));
    } else {
        for s in 0..seg {
            let a = TAU * s as f32 / seg as f32;
            m.verts.push(Vec3::new(a.cos() * r2, a.sin() * r2, h));
        }
    }
    let n = seg as u32;
    for s in 0..n {
        let s1 = (s + 1) % n;
        let (u0, u1) = (s as f32 / seg as f32, (s + 1) as f32 / seg as f32);
        if apex {
            m.faces.push(Face::with_uv(
                vec![s, s1, n],
                vec![Vec2::new(u0, 0.5), Vec2::new(u1, 0.5), Vec2::new((u0 + u1) / 2.0, 1.0)],
            ));
        } else {
            m.faces.push(Face::with_uv(
                vec![s, s1, n + s1, n + s],
                vec![Vec2::new(u0, 0.5), Vec2::new(u1, 0.5), Vec2::new(u1, 1.0), Vec2::new(u0, 1.0)],
            ));
        }
    }
    let cap_uv = |s: u32, flip: f32| {
        let a = TAU * s as f32 / seg as f32;
        Vec2::new(0.25 + 0.24 * a.cos() * flip, 0.25 + 0.24 * a.sin())
    };
    // bottom cap (facing -z): reverse order
    let bot: Vec<u32> = (0..n).rev().collect();
    let buv = bot.iter().map(|&s| cap_uv(s, 1.0)).collect();
    m.faces.push(Face::with_uv(bot, buv));
    if !apex {
        let top: Vec<u32> = (0..n).map(|s| n + s).collect();
        let tuv = (0..n).map(|s| cap_uv(s, 1.0) + Vec2::new(0.5, 0.0)).collect();
        m.faces.push(Face::with_uv(top, tuv));
    }
    m.auto_smooth = 30.0;
    for f in m.faces.iter_mut() {
        f.smooth = true;
    }
    m.fix_arrays();
    m
}

pub fn cylinder(radius: f32, depth: f32, segments: usize) -> Mesh {
    cone(radius, radius, depth, segments)
}

pub fn torus(major: f32, minor: f32, seg_major: usize, seg_minor: usize) -> Mesh {
    let (a, b) = (seg_major.max(3), seg_minor.max(3));
    let mut m = Mesh::new();
    for i in 0..a {
        let u = TAU * i as f32 / a as f32;
        for j in 0..b {
            let v = TAU * j as f32 / b as f32;
            let r = major + minor * v.cos();
            m.verts.push(Vec3::new(r * u.cos(), r * u.sin(), minor * v.sin()));
        }
    }
    let id = |i: usize, j: usize| ((i % a) * b + (j % b)) as u32;
    for i in 0..a {
        for j in 0..b {
            let uv = |ii: usize, jj: usize| Vec2::new(ii as f32 / a as f32, jj as f32 / b as f32);
            m.faces.push(Face::with_uv(
                vec![id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1)],
                vec![uv(i, j), uv(i + 1, j), uv(i + 1, j + 1), uv(i, j + 1)],
            ));
        }
    }
    m.set_smooth(true);
    m.fix_arrays();
    m
}

pub fn ico_sphere(radius: f32, subdiv: usize) -> Mesh {
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let v = [
        (-1.0, t, 0.0), (1.0, t, 0.0), (-1.0, -t, 0.0), (1.0, -t, 0.0),
        (0.0, -1.0, t), (0.0, 1.0, t), (0.0, -1.0, -t), (0.0, 1.0, -t),
        (t, 0.0, -1.0), (t, 0.0, 1.0), (-t, 0.0, -1.0), (-t, 0.0, 1.0),
    ];
    let f: [[u32; 3]; 20] = [
        [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
        [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
    ];
    let mut m = Mesh::from_polys(
        v.iter().map(|&(x, y, z)| Vec3::new(x, y, z).normalize() * radius).collect(),
        f.iter().map(|x| x.to_vec()).collect(),
    );
    for _ in 0..subdiv {
        m.select_all(true);
        crate::ops::subdivide(&mut m, 1);
        for p in m.verts.iter_mut() {
            *p = p.normalize() * radius;
        }
    }
    crate::uv::sphere_project(&mut m, false);
    m.select_all(false);
    m.set_smooth(true);
    m
}

