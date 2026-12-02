//! PDF de una página con la imagen a su tamaño físico (pixeles ÷ ppp), para imprimir sin escalar.

use std::io::Write;

fn deflate(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

/// Tamaño en puntos PDF (1/72 de pulgada) de `px` pixeles a `dpi` pixeles por pulgada.
pub fn points(px: u32, dpi: f32) -> f32 {
    px as f32 / dpi.max(1.0) * 72.0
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
