//! Copia de la imagen que no pasa de un peso máximo: se reduce solo lo necesario.

use image::codecs::{jpeg::JpegEncoder, png};
use image::{ExtendedColorType, ImageEncoder, RgbImage, RgbaImage, imageops};
use std::path::Path;

/// Calidades de JPEG que se prueban a tamaño completo antes de quitar pixeles.
const JPEG_QUALITY: [u8; 3] = [92, 86, 80];
/// Con esto del máximo ya aprovechado no vale la pena seguir buscando.
const GOOD_ENOUGH: f64 = 0.96;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Png,
    Jpeg,
}

impl Format {
    pub fn from_path(p: &Path) -> Option<Self> {
        match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }
}

pub struct Fitted {
    pub bytes: Vec<u8>,
    pub w: u32,
    pub h: u32,
}

fn encode(img: &RgbaImage, format: Format, quality: u8) -> Result<Vec<u8>, String> {
    let (w, h) = img.dimensions();
    let mut out = vec![];
    let opaque = is_opaque(img);
    match format {
        Format::Png => {
            let enc = png::PngEncoder::new_with_quality(&mut out, png::CompressionType::Best, png::FilterType::Adaptive);
            if opaque {
                enc.write_image(&over_white(img), w, h, ExtendedColorType::Rgb8)
            } else {
                enc.write_image(img, w, h, ExtendedColorType::Rgba8)
            }
        }
        Format::Jpeg => JpegEncoder::new_with_quality(&mut out, quality).write_image(&over_white(img), w, h, ExtendedColorType::Rgb8),
    }
    .map_err(|e| e.to_string())?;
    Ok(out)
}

fn is_opaque(img: &RgbaImage) -> bool {
    img.pixels().all(|p| p[3] == 255)
}

/// Sin transparencia (JPEG no la tiene): lo transparente queda blanco.
fn over_white(img: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = p[3] as u32;
        image::Rgb([0, 1, 2].map(|i| ((p[i] as u32 * a + 255 * (255 - a) + 127) / 255) as u8))
    })
}

/// Reduce con el color multiplicado por el alfa: si no, las orillas transparentes salen oscuras.
fn shrink(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if is_opaque(img) {
        return imageops::resize(img, w, h, imageops::FilterType::Lanczos3);
    }
    let mut pre = image::Rgba32FImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y).0.map(|v| v as f32 / 255.0);
        image::Rgba([p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]])
    });
    pre = imageops::resize(&pre, w, h, imageops::FilterType::Lanczos3);
    RgbaImage::from_fn(w, h, |x, y| {
        let p = pre.get_pixel(x, y).0;
        let a = p[3].clamp(0.0, 1.0);
        let c = |v: f32| if a > 0.0 { ((v / a).clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 };
        image::Rgba([c(p[0]), c(p[1]), c(p[2]), (a * 255.0).round() as u8])
    })
}

/// PNG si cabe completo o si hay transparencia que conservar; si no, JPEG (conserva más pixeles).
pub fn suggest(img: &RgbaImage, max: usize) -> Format {
    if !is_opaque(img) || encode(img, Format::Png, 0).is_ok_and(|b| b.len() <= max) {
        Format::Png
    } else {
        Format::Jpeg
    }
}

/// La versión más grande de `img` que pesa `max` bytes o menos.
pub fn fit(img: &RgbaImage, format: Format, max: usize) -> Result<Fitted, String> {
    let (w, h) = img.dimensions();
    let qualities: &[u8] = if format == Format::Jpeg { &JPEG_QUALITY } else { &[0] };
    let mut size = 0;
    for &q in qualities {
        let bytes = encode(img, format, q)?;
        if bytes.len() <= max {
            return Ok(Fitted { bytes, w, h });
        }
        size = bytes.len();
    }
    let quality = qualities[qualities.len() - 1];

    // Se busca sobre el lado mayor: `lo` cabe (0 = todavía nada), `hi` no cabe.
    let long = w.max(h);
    let (mut lo, mut hi, mut at) = (0, long, long);
    let mut best: Option<Fitted> = None;
    for step in 0.. {
        if hi - lo <= 1 || (step >= 12 && best.is_some()) {
            break;
        }
        // El peso crece más o menos con el área; si la estimación no converge, a la mitad.
        let guess = (at as f64 * (max as f64 * 0.98 / size as f64).sqrt()) as u32;
        at = if step < 5 { guess } else { lo + (hi - lo) / 2 }.clamp(lo + 1, hi - 1);
        let side = |v: u32| ((v as f64 * at as f64 / long as f64).round() as u32).max(1);
        let (nw, nh) = (side(w), side(h));
        let bytes = encode(&shrink(img, nw, nh), format, quality)?;
        size = bytes.len();
        if size <= max {
            lo = at;
            best = Some(Fitted { bytes, w: nw, h: nh });
            if size as f64 >= max as f64 * GOOD_ENOUGH {
                break;
            }
        } else {
            hi = at;
        }
    }
    best.ok_or_else(|| "ese peso es demasiado chico para esta imagen".into())
}

pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    // Archivo temporal + rename: nunca queda a medias.
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Degradado con ruido: pesa como una foto.
    fn photo(w: u32, h: u32, alpha: bool) -> RgbaImage {
        let mut n = 7u32;
        RgbaImage::from_fn(w, h, |x, y| {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            let k = (n >> 28) as u8;
            let a = if alpha && x < w / 2 { 0 } else { 255 };
            image::Rgba([(x * 200 / w) as u8 + k, (y * 200 / h) as u8 + k, 90 + k, a])
        })
    }

    #[test]
    fn fits_under_limit_using_most_of_it() {
        let img = photo(900, 600, false);
        for (format, max) in [(Format::Png, 200_000), (Format::Jpeg, 30_000)] {
            let f = fit(&img, format, max).unwrap();
            assert!(f.bytes.len() <= max && f.bytes.len() > max * 8 / 10, "{format:?}: {} de {max}", f.bytes.len());
            assert!(f.w < 900 && (f.w as f32 / f.h as f32 - 1.5).abs() < 0.02, "{}×{}", f.w, f.h);
            let back = image::load_from_memory(&f.bytes).unwrap();
            assert_eq!((back.width(), back.height()), (f.w, f.h));
        }
    }

    #[test]
    fn small_image_keeps_its_size() {
        let f = fit(&photo(60, 40, false), Format::Png, 500_000).unwrap();
        assert_eq!((f.w, f.h), (60, 40));
        assert!(fit(&photo(60, 40, false), Format::Png, 10).is_err());
    }

    #[test]
    fn transparency_is_kept_and_format_suggested() {
        let img = photo(600, 400, true);
        assert_eq!(suggest(&img, 1000), Format::Png);
        assert_eq!(suggest(&photo(600, 400, false), 1000), Format::Jpeg);
        assert_eq!(suggest(&photo(60, 40, false), 500_000), Format::Png);
        let f = fit(&img, Format::Png, 60_000).unwrap();
        let back = image::load_from_memory(&f.bytes).unwrap().to_rgba8();
        assert_eq!(back.get_pixel(2, 2)[3], 0);
        assert_eq!(back.get_pixel(f.w - 2, 2)[3], 255);
    }
}
