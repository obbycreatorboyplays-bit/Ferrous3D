//! High dynamic range images (0.4.0): Radiance `.hdr` (RGBE) and OpenEXR `.exr` panoramas.
//!
//! An HDR image keeps an 8-bit sRGB preview in `ImageTex::rgba` (for the viewport, UV editor and
//! exporters) and its full linear radiance in `ImageTex::hdr_rgbe`, stored as Radiance RGBE
//! (4 bytes per pixel, the same encoding `.hdr` files use), which the renderers sample.

/// Is this file an HDR format we keep in float (by content, falling back to the extension)?
pub fn is_hdr(bytes: &[u8], ext: &str) -> bool {
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Hdr) | Ok(image::ImageFormat::OpenExr) => true,
        Ok(_) => false,
        Err(_) => matches!(ext.to_ascii_lowercase().as_str(), "hdr" | "exr"),
    }
}

/// Decode `.hdr` / `.exr` (or any image) to linear RGB floats.
pub fn decode_linear(bytes: &[u8]) -> anyhow::Result<(u32, u32, Vec<f32>)> {
    let img = image::load_from_memory(bytes)?;
    let hdr = matches!(image::guess_format(bytes), Ok(image::ImageFormat::Hdr) | Ok(image::ImageFormat::OpenExr));
    let rgb = img.to_rgb32f();
    let (w, h) = (rgb.width(), rgb.height());
    let mut px = rgb.into_raw();
    if !hdr {
        // 8-bit images are sRGB-encoded
        for v in px.iter_mut() {
            *v = srgb_to_lin(*v);
        }
    }
    Ok((w, h, px))
}

pub fn srgb_to_lin(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
pub fn lin_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// Encode one linear RGB value as Radiance RGBE.
pub fn to_rgbe(c: [f32; 3]) -> [u8; 4] {
    let m = c[0].max(c[1]).max(c[2]);
    if !(m > 1e-32) || !m.is_finite() {
        return [0, 0, 0, 0];
    }
    let e = m.log2().floor() as i32 + 1;
    let scale = 256.0 / 2f32.powi(e);
    let q = |x: f32| ((x.max(0.0) * scale).min(255.0)) as u8;
    [q(c[0]), q(c[1]), q(c[2]), (e + 128).clamp(0, 255) as u8]
}

pub fn from_rgbe(p: [u8; 4]) -> [f32; 3] {
    if p[3] == 0 {
        return [0.0; 3];
    }
    let f = 2f32.powi(p[3] as i32 - 128 - 8);
    [(p[0] as f32 + 0.5) * f, (p[1] as f32 + 0.5) * f, (p[2] as f32 + 0.5) * f]
}

pub fn encode_rgbe(px: &[f32]) -> Vec<u8> {
    px.chunks(3).flat_map(|c| to_rgbe([c[0], c[1], c[2]])).collect()
}

/// 8-bit sRGB preview of linear radiance (Reinhard on luminance, like the renderers' tone map).
pub fn preview_rgba(px: &[f32]) -> Vec<u8> {
    px.chunks(3)
        .flat_map(|c| {
            let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let k = if l > 0.0 { (l / (1.0 + l)) / l } else { 1.0 };
            [(lin_to_srgb(c[0] * k) * 255.0 + 0.5) as u8, (lin_to_srgb(c[1] * k) * 255.0 + 0.5) as u8, (lin_to_srgb(c[2] * k) * 255.0 + 0.5) as u8, 255]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rgbe_round_trip() {
        for c in [[0.5f32, 0.25, 0.125], [12.0, 3.0, 0.01], [1500.0, 900.0, 40.0], [0.0, 0.0, 0.0]] {
            let d = from_rgbe(to_rgbe(c));
            for k in 0..3 {
                let tol = c[0].max(c[1]).max(c[2]) / 100.0 + 1e-6;
                assert!((d[k] - c[k]).abs() <= tol, "{c:?} -> {d:?}");
            }
        }
    }
}
