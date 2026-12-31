//! 0.5.0 shading data: Principled BSDF extras (stored on every material, all optional in files),
//! procedural textures (Noise, Voronoi, Gradient, Checker, Wave, Magic-free) with a Color Ramp,
//! evaluated per shading point by the path tracer, and baked to image textures for the viewport
//! and export.
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

fn d_ior() -> f32 {
    1.5
}
fn d_one() -> f32 {
    1.0
}
fn d_sss_col() -> [f32; 3] {
    [0.8, 0.2, 0.1]
}
fn d_white() -> [f32; 3] {
    [1.0; 3]
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PrincipledExt {
    /// Subsurface weight (approximated: wrapped, tinted diffuse + forward translucency).
    #[serde(default)]
    pub subsurface: f32,
    #[serde(default = "d_sss_col")]
    pub subsurface_color: [f32; 3],
    #[serde(default)]
    pub sheen: f32,
    #[serde(default = "d_white")]
    pub sheen_tint: [f32; 3],
    #[serde(default)]
    pub coat: f32,
    #[serde(default)]
    pub coat_roughness: f32,
    /// -1..1, stretches the specular lobe along the surface tangent (direct light).
    #[serde(default)]
    pub anisotropy: f32,
    #[serde(default)]
    pub transmission: f32,
    #[serde(default = "d_ior")]
    pub ior: f32,
    /// Homogeneous participating medium inside the mesh (density 0 = none).
    #[serde(default)]
    pub volume_density: f32,
    #[serde(default = "d_white")]
    pub volume_color: [f32; 3],
    /// Fraction of extinction that is absorption (rest scatters).
    #[serde(default)]
    pub volume_absorption: f32,
    /// Procedural base color (overrides Base Color and its image).
    #[serde(default)]
    pub proc_base: Option<ProcTex>,
    /// Procedural roughness (the texture's luminance).
    #[serde(default)]
    pub proc_roughness: Option<ProcTex>,
    /// Emission strength multiplier when evaluating volumes etc.
    #[serde(default = "d_one")]
    pub volume_emission: f32,
}

impl Default for PrincipledExt {
    fn default() -> Self {
        PrincipledExt {
            subsurface: 0.0,
            subsurface_color: d_sss_col(),
            sheen: 0.0,
            sheen_tint: [1.0; 3],
            coat: 0.0,
            coat_roughness: 0.03,
            anisotropy: 0.0,
            transmission: 0.0,
            ior: 1.5,
            volume_density: 0.0,
            volume_color: [1.0; 3],
            volume_absorption: 0.0,
            proc_base: None,
            proc_roughness: None,
            volume_emission: 1.0,
        }
    }
}

impl PrincipledExt {
    pub fn is_default(&self) -> bool {
        *self == PrincipledExt::default()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum TexCoord {
    /// Object-space position (Blender "Object").
    #[default]
    Object,
    /// Bounding-box normalized position (Blender "Generated", approximated by object space / 2 + 0.5).
    Generated,
    Uv,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum TexKind {
    Noise { scale: f32, detail: f32, roughness: f32, distortion: f32 },
    /// F1 distance or random cell color.
    Voronoi { scale: f32, randomness: f32, output_color: bool },
    Gradient { kind: GradientKind },
    Checker { scale: f32, color1: [f32; 3], color2: [f32; 3] },
    Wave { scale: f32, distortion: f32, detail: f32, rings: bool, saw: bool },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum GradientKind {
    Linear,
    Quadratic,
    Spherical,
    Radial,
    Diagonal,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RampStop {
    pub pos: f32,
    pub color: [f32; 4],
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ProcTex {
    pub kind: TexKind,
    #[serde(default)]
    pub coord: TexCoord,
    /// Color ramp applied to the scalar output (empty = grayscale / the texture's own color).
    #[serde(default)]
    pub ramp: Vec<RampStop>,
    /// Constant ramp interpolation instead of linear.
    #[serde(default)]
    pub ramp_constant: bool,
}

impl ProcTex {
    pub fn parse(kind: &str, scale: f32) -> Option<ProcTex> {
        let k = match kind.to_ascii_lowercase().replace(['_', ' '], "").as_str() {
            "noise" => TexKind::Noise { scale, detail: 2.0, roughness: 0.5, distortion: 0.0 },
            "voronoi" => TexKind::Voronoi { scale, randomness: 1.0, output_color: false },
            "voronoicolor" | "cells" => TexKind::Voronoi { scale, randomness: 1.0, output_color: true },
            "gradient" | "linear" => TexKind::Gradient { kind: GradientKind::Linear },
            "spherical" => TexKind::Gradient { kind: GradientKind::Spherical },
            "radial" => TexKind::Gradient { kind: GradientKind::Radial },
            "checker" => TexKind::Checker { scale, color1: [0.8; 3], color2: [0.2; 3] },
            "wave" | "bands" => TexKind::Wave { scale, distortion: 0.0, detail: 2.0, rings: false, saw: false },
            "rings" => TexKind::Wave { scale, distortion: 0.0, detail: 2.0, rings: true, saw: false },
            _ => return None,
        };
        Some(ProcTex { kind: k, coord: TexCoord::Object, ramp: vec![], ramp_constant: false })
    }

    /// Color at an object-space point / uv.
    pub fn eval(&self, p_obj: Vec3, uv: Vec2) -> [f32; 4] {
        let p = match self.coord {
            TexCoord::Object => p_obj,
            TexCoord::Generated => p_obj * 0.5 + Vec3::splat(0.5),
            TexCoord::Uv => Vec3::new(uv.x, uv.y, 0.0),
        };
        let (fac, col) = match &self.kind {
            TexKind::Noise { scale, detail, roughness, distortion } => {
                let mut q = p * *scale;
                if *distortion != 0.0 {
                    q += Vec3::new(perlin(q + Vec3::splat(13.5)), perlin(q + Vec3::splat(-7.1)), perlin(q + Vec3::splat(3.3))) * *distortion;
                }
                let f = fbm(q, *detail, *roughness) * 0.5 + 0.5;
                let c = [fbm(q + Vec3::splat(17.0), *detail, *roughness) * 0.5 + 0.5, f, fbm(q + Vec3::splat(-31.0), *detail, *roughness) * 0.5 + 0.5];
                (f, Some(c))
            }
            TexKind::Voronoi { scale, randomness, output_color } => {
                let (d, cell) = voronoi(p * *scale, *randomness);
                let c = [cell_hash(cell, 1), cell_hash(cell, 2), cell_hash(cell, 3)];
                if *output_color { (cell_hash(cell, 1), Some(c)) } else { (d, None) }
            }
            TexKind::Gradient { kind } => {
                let f = match kind {
                    GradientKind::Linear => p.x,
                    GradientKind::Quadratic => p.x.max(0.0).powi(2),
                    GradientKind::Diagonal => (p.x + p.y) * 0.5,
                    GradientKind::Spherical => (1.0 - p.length()).max(0.0),
                    GradientKind::Radial => p.y.atan2(p.x) / (2.0 * std::f32::consts::PI) + 0.5,
                };
                (f.clamp(0.0, 1.0), None)
            }
            TexKind::Checker { scale, color1, color2 } => {
                let q = (p * *scale + Vec3::splat(1e-4)).floor();
                let odd = ((q.x + q.y + q.z) as i64).rem_euclid(2) == 1;
                (if odd { 1.0 } else { 0.0 }, Some(if odd { *color1 } else { *color2 }))
            }
            TexKind::Wave { scale, distortion, detail, rings, saw } => {
                let q = p * *scale;
                let mut n = if *rings { q.length() * 20.0 } else { (q.x + q.y + q.z) * 10.0 };
                if *distortion != 0.0 {
                    n += *distortion * fbm(q, *detail, 0.5);
                }
                let f = if *saw { n / (2.0 * std::f32::consts::PI) - (n / (2.0 * std::f32::consts::PI)).floor() } else { 0.5 + 0.5 * (n - std::f32::consts::FRAC_PI_2).sin() };
                (f, None)
            }
        };
        if !self.ramp.is_empty() {
            return ramp_eval(&self.ramp, fac, self.ramp_constant);
        }
        match col {
            Some(c) => [c[0], c[1], c[2], 1.0],
            None => [fac, fac, fac, 1.0],
        }
    }

    /// Scalar (luminance) at a point.
    pub fn value(&self, p: Vec3, uv: Vec2) -> f32 {
        let c = self.eval(p, uv);
        c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
    }
}

pub fn ramp_eval(stops: &[RampStop], t: f32, constant: bool) -> [f32; 4] {
    let mut s: Vec<&RampStop> = stops.iter().collect();
    s.sort_by(|a, b| a.pos.partial_cmp(&b.pos).unwrap_or(std::cmp::Ordering::Equal));
    if t <= s[0].pos {
        return s[0].color;
    }
    for w in s.windows(2) {
        if t <= w[1].pos {
            if constant {
                return w[0].color;
            }
            let k = ((t - w[0].pos) / (w[1].pos - w[0].pos).max(1e-6)).clamp(0.0, 1.0);
            return std::array::from_fn(|i| w[0].color[i] + (w[1].color[i] - w[0].color[i]) * k);
        }
    }
    s.last().unwrap().color
}

// ---------------------------------------------------------------- noise functions

#[inline]
fn hash3i(x: i32, y: i32, z: i32, s: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f) ^ s.wrapping_mul(0x9E37_79B9);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    h
}

#[inline]
fn grad(h: u32, x: f32, y: f32, z: f32) -> f32 {
    match h % 12 {
        0 => x + y,
        1 => -x + y,
        2 => x - y,
        3 => -x - y,
        4 => x + z,
        5 => -x + z,
        6 => x - z,
        7 => -x - z,
        8 => y + z,
        9 => -y + z,
        10 => y - z,
        _ => -y - z,
    }
}

/// Gradient (Perlin) noise in about [-1, 1].
pub fn perlin(p: Vec3) -> f32 {
    let f = p.floor();
    let (xi, yi, zi) = (f.x as i32, f.y as i32, f.z as i32);
    let r = p - f;
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v, w) = (fade(r.x), fade(r.y), fade(r.z));
    let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let g = |dx: i32, dy: i32, dz: i32| grad(hash3i(xi + dx, yi + dy, zi + dz, 0), r.x - dx as f32, r.y - dy as f32, r.z - dz as f32);
    let x00 = l(g(0, 0, 0), g(1, 0, 0), u);
    let x10 = l(g(0, 1, 0), g(1, 1, 0), u);
    let x01 = l(g(0, 0, 1), g(1, 0, 1), u);
    let x11 = l(g(0, 1, 1), g(1, 1, 1), u);
    l(l(x00, x10, v), l(x01, x11, v), w) * 0.97
}

/// Fractal Brownian motion: `detail` octaves (fractional allowed), gain `roughness`.
pub fn fbm(p: Vec3, detail: f32, roughness: f32) -> f32 {
    let oct = detail.clamp(0.0, 15.0);
    let n = oct.floor() as usize;
    let (mut sum, mut amp, mut freq, mut norm) = (0.0, 1.0, 1.0, 0.0);
    for _ in 0..=n {
        sum += perlin(p * freq) * amp;
        norm += amp;
        amp *= roughness.clamp(0.0, 1.0);
        freq *= 2.0;
    }
    let frac = oct - n as f32;
    if frac > 0.0 {
        let extra = perlin(p * freq) * amp;
        sum += extra * frac;
        norm += amp * frac;
    }
    sum / norm.max(1e-6)
}

fn cell_hash(c: [i32; 3], k: u32) -> f32 {
    (hash3i(c[0], c[1], c[2], k) >> 8) as f32 / (1u32 << 24) as f32
}

/// Voronoi F1: (distance to the nearest feature point, its cell).
pub fn voronoi(p: Vec3, randomness: f32) -> (f32, [i32; 3]) {
    let f = p.floor();
    let mut best = f32::MAX;
    let mut cell = [0; 3];
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let c = [f.x as i32 + dx, f.y as i32 + dy, f.z as i32 + dz];
                let jitter = Vec3::new(cell_hash(c, 11), cell_hash(c, 12), cell_hash(c, 13)) * randomness.clamp(0.0, 1.0);
                let fp = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) + jitter;
                let d = fp.distance(p);
                if d < best {
                    best = d;
                    cell = c;
                }
            }
        }
    }
    (best.min(1.0), cell)
}

/// Rasterize a procedural texture over a mesh's UV layout into an image (for the viewport/export).
pub fn bake_proc_to_image(m: &crate::mesh::Mesh, tex: &ProcTex, size: u32, name: &str) -> crate::scene::ImageTex {
    let size = size.clamp(8, 4096);
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let mut filled = vec![false; (size * size) as usize];
    for f in &m.faces {
        let pts: Vec<Vec3> = f.v.iter().map(|&i| m.verts[i as usize]).collect();
        for t in crate::mesh::triangulate(&pts) {
            let uv = [f.uv[t[0]], f.uv[t[1]], f.uv[t[2]]];
            let p = [pts[t[0]], pts[t[1]], pts[t[2]]];
            raster_uv_tri(uv, size, |x, y, b| {
                let pos = p[0] * b.x + p[1] * b.y + p[2] * b.z;
                let u = uv[0] * b.x + uv[1] * b.y + uv[2] * b.z;
                let c = tex.eval(pos, u);
                let k = ((y * size + x) * 4) as usize;
                for i in 0..3 {
                    buf[k + i] = (lin_to_srgb(c[i]) * 255.0).round() as u8;
                }
                buf[k + 3] = 255;
                filled[(y * size + x) as usize] = true;
            });
        }
    }
    dilate(&mut buf, &mut filled, size, 4);
    crate::scene::ImageTex::from_rgba(name, size, size, buf)
}

pub fn lin_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// Call `f(x, y, barycentric)` for each texel center inside a UV triangle (v flipped to image rows).
pub fn raster_uv_tri(uv: [Vec2; 3], size: u32, mut f: impl FnMut(u32, u32, Vec3)) {
    let s = size as f32;
    let p: Vec<Vec2> = uv.iter().map(|u| Vec2::new(u.x.rem_euclid(1.0001) * s, (1.0 - u.y).clamp(0.0, 1.0) * s)).collect();
    let p: Vec<Vec2> = uv.iter().enumerate().map(|(i, u)| if u.x >= 0.0 && u.x <= 1.0 { Vec2::new(u.x * s, (1.0 - u.y) * s) } else { p[i] }).collect();
    let area = (p[1] - p[0]).perp_dot(p[2] - p[0]);
    if area.abs() < 1e-9 {
        return;
    }
    let lo = p[0].min(p[1]).min(p[2]).floor().max(Vec2::ZERO);
    let hi = p[0].max(p[1]).max(p[2]).ceil().min(Vec2::splat(s - 1.0));
    for y in lo.y as u32..=hi.y as u32 {
        for x in lo.x as u32..=hi.x as u32 {
            let c = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w0 = (p[1] - c).perp_dot(p[2] - c) / area;
            let w1 = (p[2] - c).perp_dot(p[0] - c) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                f(x, y, Vec3::new(w0, w1, w2));
            }
        }
    }
}

/// Grow filled texels into empty ones (padding against seams).
pub fn dilate(buf: &mut [u8], filled: &mut [bool], size: u32, steps: usize) {
    let n = size as i64;
    for _ in 0..steps {
        let snap = filled.to_vec();
        let src = buf.to_vec();
        for y in 0..n {
            for x in 0..n {
                let i = (y * n + x) as usize;
                if snap[i] {
                    continue;
                }
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let (xx, yy) = (x + dx, y + dy);
                    if xx < 0 || yy < 0 || xx >= n || yy >= n {
                        continue;
                    }
                    let j = (yy * n + xx) as usize;
                    if snap[j] {
                        buf[i * 4..i * 4 + 4].copy_from_slice(&src[j * 4..j * 4 + 4]);
                        filled[i] = true;
                        break;
                    }
                }
            }
        }
    }
}
