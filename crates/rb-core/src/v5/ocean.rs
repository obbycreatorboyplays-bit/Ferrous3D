//! Ocean modifier (0.5.0): Tessendorf FFT ocean. A Phillips spectrum is animated in frequency
//! space and turned into heights and horizontal "choppy" displacement with an inverse 2D FFT
//! (radix-2, rows/columns in parallel with rayon). The surface tiles seamlessly.
use crate::mesh::{Face, Mesh};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OceanSettings {
    /// Patch size in metres.
    pub size: f32,
    /// Grid resolution exponent: N = 2^resolution (4..=9).
    pub resolution: u32,
    /// Wind speed (m/s); larger = bigger, longer waves.
    pub wind_speed: f32,
    /// Wind direction (radians, 0 = +X).
    pub wind_dir: f32,
    /// Height scale.
    pub wave_scale: f32,
    /// Horizontal displacement factor (0 = smooth rolling waves).
    pub choppiness: f32,
    /// Smallest wave length to keep (m).
    pub smallest_wave: f32,
    pub seed: u32,
    /// Time in seconds (set from the frame by the modifier).
    #[serde(default)]
    pub time: f32,
    #[serde(default = "one")]
    pub time_scale: f32,
}
fn one() -> f32 {
    1.0
}

impl Default for OceanSettings {
    fn default() -> Self {
        OceanSettings { size: 20.0, resolution: 6, wind_speed: 8.0, wind_dir: 0.0, wave_scale: 1.0, choppiness: 1.0, smallest_wave: 0.05, seed: 1, time: 0.0, time_scale: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct C {
    re: f32,
    im: f32,
}
impl C {
    fn new(re: f32, im: f32) -> C {
        C { re, im }
    }
    fn mul(self, o: C) -> C {
        C::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
    fn add(self, o: C) -> C {
        C::new(self.re + o.re, self.im + o.im)
    }
    fn sub(self, o: C) -> C {
        C::new(self.re - o.re, self.im - o.im)
    }
    fn conj(self) -> C {
        C::new(self.re, -self.im)
    }
    fn scale(self, s: f32) -> C {
        C::new(self.re * s, self.im * s)
    }
    fn expi(a: f32) -> C {
        C::new(a.cos(), a.sin())
    }
}

/// In-place radix-2 FFT (inverse when `inv`), length must be a power of two.
fn fft(a: &mut [C], inv: bool) {
    let n = a.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            a.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = 2.0 * std::f32::consts::PI / len as f32 * if inv { 1.0 } else { -1.0 };
        let wl = C::expi(ang);
        for i in (0..n).step_by(len) {
            let mut w = C::new(1.0, 0.0);
            for k in 0..len / 2 {
                let u = a[i + k];
                let v = a[i + k + len / 2].mul(w);
                a[i + k] = u.add(v);
                a[i + k + len / 2] = u.sub(v);
                w = w.mul(wl);
            }
        }
        len <<= 1;
    }
}

fn fft2_inverse(data: &mut [C], n: usize) {
    data.par_chunks_mut(n).for_each(|row| fft(row, true));
    // columns: transpose, rows, transpose back
    let mut t = vec![C::default(); n * n];
    for y in 0..n {
        for x in 0..n {
            t[x * n + y] = data[y * n + x];
        }
    }
    t.par_chunks_mut(n).for_each(|row| fft(row, true));
    for y in 0..n {
        for x in 0..n {
            data[y * n + x] = t[x * n + y];
        }
    }
}

fn gauss(seed: u32, i: u32, k: u32) -> f32 {
    // Box–Muller from two hashes
    let u1 = super::geom::hash01(seed, i, k * 2).max(1e-7);
    let u2 = super::geom::hash01(seed, i, k * 2 + 1);
    (-2.0 * u1.ln()).sqrt() * (2.0 * std::f32::consts::PI * u2).cos()
}

/// Heights (z) and horizontal displacement (x, y) for an N×N grid at time `s.time`.
pub fn ocean_displacement(s: &OceanSettings) -> (usize, Vec<Vec3>) {
    let n = 1usize << s.resolution.clamp(4, 9);
    let g = 9.81f32;
    let l = s.size.max(0.1);
    let wind = Vec2::new(s.wind_dir.cos(), s.wind_dir.sin());
    let lw = s.wind_speed.max(0.1).powi(2) / g;
    let small = s.smallest_wave.max(1e-4);
    let amp = 1e-3 * s.wave_scale.max(0.0);
    let half = n as i32 / 2;
    let kvec = |m: i32, nn: i32| Vec2::new(2.0 * std::f32::consts::PI * nn as f32 / l, 2.0 * std::f32::consts::PI * m as f32 / l);
    let phillips = |k: Vec2| -> f32 {
        let kl = k.length();
        if kl < 1e-6 {
            return 0.0;
        }
        let kd = (k / kl).dot(wind);
        amp * (-1.0 / (kl * lw).powi(2)).exp() / kl.powi(4) * kd * kd * (-(kl * small).powi(2)).exp()
    };
    let h0 = |m: i32, nn: i32| -> C {
        let k = kvec(m, nn);
        let p = phillips(k).sqrt() * std::f32::consts::FRAC_1_SQRT_2;
        let id = ((m + half) as u32) * 4099 + (nn + half) as u32;
        C::new(gauss(s.seed, id, 0) * p, gauss(s.seed, id, 1) * p)
    };
    let t = s.time;
    let mut hz = vec![C::default(); n * n];
    let mut dx = vec![C::default(); n * n];
    let mut dy = vec![C::default(); n * n];
    let rows: Vec<(Vec<C>, Vec<C>, Vec<C>)> = (0..n)
        .into_par_iter()
        .map(|y| {
            let m = y as i32 - half;
            let mut rz = vec![C::default(); n];
            let mut rx = vec![C::default(); n];
            let mut ry = vec![C::default(); n];
            for x in 0..n {
                let nn = x as i32 - half;
                let k = kvec(m, nn);
                let w = (g * k.length()).sqrt();
                let ht = h0(m, nn).mul(C::expi(w * t)).add(h0(-m, -nn).conj().mul(C::expi(-w * t)));
                rz[x] = ht;
                let kl = k.length();
                if kl > 1e-6 {
                    // D = -i k/|k| h
                    rx[x] = C::new(ht.im * k.x / kl, -ht.re * k.x / kl);
                    ry[x] = C::new(ht.im * k.y / kl, -ht.re * k.y / kl);
                }
            }
            (rz, rx, ry)
        })
        .collect();
    for (y, (rz, rx, ry)) in rows.into_iter().enumerate() {
        hz[y * n..(y + 1) * n].copy_from_slice(&rz);
        dx[y * n..(y + 1) * n].copy_from_slice(&rx);
        dy[y * n..(y + 1) * n].copy_from_slice(&ry);
    }
    fft2_inverse(&mut hz, n);
    fft2_inverse(&mut dx, n);
    fft2_inverse(&mut dy, n);
    let out: Vec<Vec3> = (0..n * n)
        .map(|i| {
            let (y, x) = (i / n, i % n);
            // shift for the centred spectrum
            let sign = if (x + y) % 2 == 0 { 1.0 } else { -1.0 };
            Vec3::new(-dx[i].re * sign * s.choppiness, -dy[i].re * sign * s.choppiness, hz[i].re * sign)
        })
        .collect();
    let _ = C::scale;
    (n, out)
}

/// The displaced ocean surface as a grid mesh (size × size, centred, with UVs).
pub fn ocean_mesh(s: &OceanSettings) -> Mesh {
    let (n, d) = ocean_displacement(s);
    let mut m = Mesh::new();
    let l = s.size.max(0.1);
    for y in 0..=n {
        for x in 0..=n {
            let dd = d[(y % n) * n + (x % n)];
            m.verts.push(Vec3::new(x as f32 / n as f32 * l - l * 0.5, y as f32 / n as f32 * l - l * 0.5, 0.0) + dd);
        }
    }
    let w = (n + 1) as u32;
    for y in 0..n as u32 {
        for x in 0..n as u32 {
            let a = y * w + x;
            let uv = |i: u32, j: u32| Vec2::new(i as f32 / n as f32, j as f32 / n as f32);
            let mut f = Face::with_uv(vec![a, a + 1, a + w + 1, a + w], vec![uv(x, y), uv(x + 1, y), uv(x + 1, y + 1), uv(x, y + 1)]);
            f.smooth = true;
            m.faces.push(f);
        }
    }
    m.auto_smooth = 180.0;
    m.fix_arrays();
    m
}
