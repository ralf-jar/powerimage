//! PDF de una página con la imagen a su tamaño físico (pixeles ÷ ppp), para imprimir sin escalar,
//! y lo contrario: un PDF de una página convertido en imagen a ese mismo tamaño.

use std::io::Write;

fn deflate(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

/// Tamaño en puntos PDF (1/72 de pulgada) de `px` pixeles a `dpi` pixeles por pulgada.
pub fn points(px: u32, dpi: f32) -> f32 {
    px as f32 / dpi.max(1.0) * 72.0
}

/// Lado máximo del lienzo (el mismo tope que en la tarjeta Lienzo).
const MAX_SIDE: f32 = 16384.0;

pub fn is_pdf(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// Dibuja la única página de un PDF sobre blanco, a `dpi` pixeles por pulgada.
pub fn read(path: &std::path::Path, dpi: f32) -> Result<image::RgbaImage, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    // Un PDF dañado no debe tumbar el programa con el trabajo abierto.
    std::panic::catch_unwind(|| render(data, dpi)).unwrap_or_else(|_| Err("el PDF está dañado o no es compatible".into()))
}

fn render(data: Vec<u8>, dpi: f32) -> Result<image::RgbaImage, String> {
    use hayro::hayro_syntax::{LoadPdfError, Pdf};
    let pdf = Pdf::new(data).map_err(|e| match e {
        LoadPdfError::Decryption(_) => "el PDF está protegido con contraseña".to_string(),
        LoadPdfError::Invalid => "no es un PDF válido".to_string(),
    })?;
    let pages = pdf.pages();
    if pages.len() != 1 {
        return Err(format!("tiene {} páginas y solo se abren PDF de una", pages.len()));
    }
    let page = &pages[0];
    let (wpt, hpt) = page.render_dimensions();
    let px = |pt: f32| (pt / 72.0 * dpi).round().max(1.0);
    let (w, h) = (px(wpt), px(hpt));
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("a {dpi:.0} ppp mediría {w:.0}×{h:.0} px; baja la resolución en la tarjeta Lienzo"));
    }
    // hayro trunca el tamaño: el pelito extra evita perder un pixel por redondeo.
    let settings = hayro::PixmapSettings {
        x_scale: (w + 0.05) / wpt,
        y_scale: (h + 0.05) / hpt,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
    };
    let pix = hayro::render(page, &hayro::RenderCache::new(), &Default::default(), &Default::default(), &settings);
    let (w, h) = (pix.width() as u32, pix.height() as u32);
    image::RgbaImage::from_raw(w, h, pix.data_as_u8_slice().to_vec()).ok_or_else(|| "no se pudo dibujar la página".into())
}

pub fn write(path: &std::path::Path, img: &image::RgbaImage, dpi: f32) -> std::io::Result<()> {
    let (w, h) = img.dimensions();
    let (wpt, hpt) = (points(w, dpi), points(h, dpi));
    let rgb: Vec<u8> = img.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let has_alpha = img.pixels().any(|p| p[3] < 255);
    let alpha: Vec<u8> = img.pixels().map(|p| p[3]).collect();

    let content = format!("q {wpt:.3} 0 0 {hpt:.3} 0 0 cm /Im0 Do Q");
    let image = deflate(&rgb);
    let smask_ref = if has_alpha { " /SMask 6 0 R" } else { "" };

    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {wpt:.3} {hpt:.3}] \
             /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"
        )
        .into_bytes(),
        stream(
            &format!(
                "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /Filter /FlateDecode{smask_ref} /Length {} >>",
                image.len()
            ),
            &image,
        ),
        stream(&format!("<< /Length {} >>", content.len()), content.as_bytes()),
    ];
    if has_alpha {
        let mask = deflate(&alpha);
        objs.push(stream(
            &format!(
                "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>",
                mask.len()
            ),
            &mask,
        ));
    }

    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = vec![];
    for (i, body) in objs.iter().enumerate() {
        offsets.push(out.len());
        write!(out, "{} 0 obj\n", i + 1)?;
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1)?;
    for o in offsets {
        write!(out, "{o:010} 00000 n \n")?;
    }
    write!(out, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1)?;

    // Archivo temporal + rename: nunca queda a medias.
    let tmp = path.with_extension("pdf.tmp");
    std::fs::write(&tmp, out)?;
    std::fs::rename(tmp, path)
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut v = dict.as_bytes().to_vec();
    v.extend_from_slice(b"\nstream\n");
    v.extend_from_slice(data);
    v.extend_from_slice(b"\nendstream");
    v
}
