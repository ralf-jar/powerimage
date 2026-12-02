//! Texto con las fuentes instaladas (fc-list). Las letras se convierten en trazos vectoriales
//! (ab_glyph → tiny-skia), así el contorno, la negrita sintética y la sombra salen limpios.

use crate::doc::{Align, Kind, Object, TextStyle};
use ab_glyph::{Font, FontVec, OutlineCurve, PxScale, ScaleFont};
use eframe::egui::{Rect, Vec2};
use resvg::tiny_skia as sk;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Archivos de una familia por estilo.
#[derive(Default, Clone)]
pub struct Faces {
    regular: Option<String>,
    bold: Option<String>,
    italic: Option<String>,
    bold_italic: Option<String>,
}

/// Familias instaladas, en orden alfabético.
pub fn families() -> &'static Vec<(String, Faces)> {
    static LIST: OnceLock<Vec<(String, Faces)>> = OnceLock::new();
    LIST.get_or_init(|| {
        let out = std::process::Command::new("fc-list")
            .args(["--format", "%{family[0]}|%{style[0]}|%{file}\n"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        // (familia) → (puntaje, archivo) por cada uno de los 4 estilos.
        let mut best: HashMap<String, [(i32, String); 4]> = HashMap::new();
        for line in out.lines() {
            let mut it = line.splitn(3, '|');
            let (Some(fam), Some(style), Some(file)) = (it.next(), it.next(), it.next()) else {
                continue;
            };
            let lower_file = file.to_lowercase();
            if !(lower_file.ends_with(".ttf") || lower_file.ends_with(".otf")) {
                continue;
            }
            let st = style.to_lowercase();
            let italic = st.contains("italic") || st.contains("oblique");
            let bold = st.contains("bold") || st.contains("black") || st.contains("heavy");
            let slot = match (bold, italic) {
                (false, false) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (true, true) => 3,
            };
            // Lo más "normal" dentro de cada estilo gana (Bold antes que ExtraBold, etc.).
            let score = match st.as_str() {
                "regular" | "book" | "normal" | "roman" | "bold" | "italic" | "bold italic"
                | "oblique" | "bold oblique" => 10,
                "medium" | "medium italic" => 6,
                _ if st.contains("semi") || st.contains("demi") => 4,
                _ if st.contains("extra")
                    || st.contains("ultra")
                    || st.contains("light")
                    || st.contains("thin")
                    || st.contains("condensed") =>
                {
                    1
                }
                _ => 3,
            };
            let e = best
                .entry(fam.trim().to_string())
                .or_insert_with(|| std::array::from_fn(|_| (-1, String::new())));
            if score > e[slot].0 {
                e[slot] = (score, file.to_string());
            }
        }
        let mut v: Vec<_> = best
            .into_iter()
            .map(|(f, slots)| {
                let get = |i: usize| (slots[i].0 >= 0).then(|| slots[i].1.clone());
                (
                    f,
                    Faces {
                        regular: get(0),
                        bold: get(1),
                        italic: get(2),
                        bold_italic: get(3),
                    },
                )
            })
            .collect();
        v.sort_by_key(|(f, _)| f.to_lowercase());
        v
    })
}

pub fn default_family() -> String {
    let fams = families();
    for want in ["Adwaita Sans", "Noto Sans", "DejaVu Sans"] {
        if fams.iter().any(|(f, _)| f == want) {
            return want.into();
        }
    }
    fams.first().map(|(f, _)| f.clone()).unwrap_or_default()
}

fn load(path: &str) -> Option<Arc<FontVec>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<FontVec>>>>> = OnceLock::new();
    let mut c = CACHE.get_or_init(Default::default).lock().unwrap();
    if let Some(f) = c.get(path) {
        return f.clone();
    }
    let f = std::fs::read(path)
        .ok()
        .and_then(|b| FontVec::try_from_vec(b).ok())
        .map(Arc::new);
    c.insert(path.to_string(), f.clone());
    f
}

/// Fuente para el estilo pedido + si hay que simular negrita / itálica.
fn face(family: &str, bold: bool, italic: bool) -> Option<(Arc<FontVec>, bool, bool)> {
    let faces = families()
        .iter()
        .find(|(f, _)| f == family)
        .map(|(_, x)| x.clone())
        .unwrap_or_default();
    let tries: [(&Option<String>, bool, bool); 4] = match (bold, italic) {
        (false, false) => [
            (&faces.regular, false, false),
            (&faces.bold, false, false),
            (&faces.italic, false, false),
            (&faces.bold_italic, false, false),
        ],
        (true, false) => [
            (&faces.bold, false, false),
            (&faces.regular, true, false),
            (&faces.bold_italic, false, false),
            (&faces.italic, true, false),
        ],
        (false, true) => [
            (&faces.italic, false, false),
            (&faces.regular, false, true),
            (&faces.bold_italic, false, false),
            (&faces.bold, false, true),
        ],
        (true, true) => [
            (&faces.bold_italic, false, false),
            (&faces.bold, false, true),
            (&faces.italic, true, false),
            (&faces.regular, true, true),
        ],
    };
    tries
        .into_iter()
        .find_map(|(path, sb, si)| path.as_deref().and_then(load).map(|f| (f, sb, si)))
}

struct Layout {
    path: Option<sk::Path>,
    w: f32,
    h: f32,
}

/// Arma el texto como un solo trazo vectorial, con la esquina de arriba-izquierda en (ox, oy).
fn layout(
    f: &FontVec,
    text: &str,
    size: f32,
    style: &TextStyle,
    synth_italic: bool,
    ox: f32,
    oy: f32,
) -> Layout {
    let scale = PxScale::from(size);
    let sf = f.as_scaled(scale);
    let (hs, vs) = (sf.h_scale_factor(), sf.v_scale_factor());
    let line_h = (sf.height() + sf.line_gap()) * style.line.max(0.1);
    let letter = style.letter;
    let lines: Vec<&str> = text.split('\n').collect();
    let widths: Vec<f32> = lines
        .iter()
        .map(|line| {
            let mut x = 0.0;
            let mut prev = None;
            for ch in line.chars() {
                let id = f.glyph_id(ch);
                if let Some(p) = prev {
                    x += sf.kern(p, id);
                }
                x += sf.h_advance(id) + letter;
                prev = Some(id);
            }
            if prev.is_some() {
                x -= letter; // sin espacio después de la última letra
            }
            x
        })
        .collect();
    let w = widths.iter().cloned().fold(0.0, f32::max).ceil();
    let h = ((lines.len() - 1) as f32 * line_h + sf.height() + sf.line_gap()).ceil();
    let skew = if synth_italic { 0.21 } else { 0.0 };
    let mut pb = sk::PathBuilder::new();
    for (i, line) in lines.iter().enumerate() {
        let free = w - widths[i];
        let mut x = ox
            + match style.align {
                Align::Left => 0.0,
                Align::Center => free / 2.0,
                Align::Right => free,
            };
        let base = oy + sf.ascent() + i as f32 * line_h;
        let mut prev = None;
        for ch in line.chars() {
            let id = f.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            if let Some(outline) = f.outline(id) {
                let pt = |p: ab_glyph::Point| {
                    let (px, py) = (x + p.x * hs, base - p.y * vs);
                    (px + (base - py) * skew, py)
                };
                let mut last: Option<ab_glyph::Point> = None;
                for c in &outline.curves {
                    let start = match c {
                        OutlineCurve::Line(a, _)
                        | OutlineCurve::Quad(a, _, _)
                        | OutlineCurve::Cubic(a, _, _, _) => *a,
                    };
                    if last.is_none_or(|l| {
                        (l.x - start.x).abs() > 1e-3 || (l.y - start.y).abs() > 1e-3
                    }) {
                        if last.is_some() {
                            pb.close();
                        }
                        let (sx, sy) = pt(start);
                        pb.move_to(sx, sy);
                    }
                    match c {
                        OutlineCurve::Line(_, b) => {
                            let (bx, by) = pt(*b);
                            pb.line_to(bx, by);
                            last = Some(*b);
                        }
                        OutlineCurve::Quad(_, c1, b) => {
                            let ((cx, cy), (bx, by)) = (pt(*c1), pt(*b));
                            pb.quad_to(cx, cy, bx, by);
                            last = Some(*b);
                        }
                        OutlineCurve::Cubic(_, c1, c2, b) => {
                            let ((c1x, c1y), (c2x, c2y), (bx, by)) = (pt(*c1), pt(*c2), pt(*b));
                            pb.cubic_to(c1x, c1y, c2x, c2y, bx, by);
                            last = Some(*b);
                        }
                    }
                }
                if last.is_some() {
                    pb.close();
                }
            }
            x += sf.h_advance(id) + letter;
            prev = Some(id);
        }
    }
    Layout {
        path: pb.finish(),
        w,
        h,
    }
}

pub fn measure(o: &Object) -> (f32, f32) {
    let Kind::Text {
        text,
        family,
        size,
        style,
        ..
    } = &o.kind
    else {
        return (0.0, 0.0);
    };
    match face(family, style.bold, style.italic) {
        Some((f, _, si)) => {
            let l = layout(&f, text, *size, style, si, 0.0, 0.0);
            (l.w, l.h)
        }
        None => (text.len() as f32 * size * 0.5, *size * 1.2),
    }
}

fn paint(c: [u8; 4]) -> sk::Paint<'static> {
    let mut p = sk::Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

fn stroke(width: f32) -> sk::Stroke {
    sk::Stroke {
        width,
        line_join: sk::LineJoin::Round,
        line_cap: sk::LineCap::Round,
        ..Default::default()
    }
}

pub fn render(o: &Object) -> Option<(sk::Pixmap, Rect)> {
    let Kind::Text {
        text,
        family,
        size,
        color,
        pos,
        style,
    } = &o.kind
    else {
        return None;
    };
    let (f, synth_bold, synth_italic) = face(family, style.bold, style.italic)?;
    let bold_w = if synth_bold { size * 0.045 } else { 0.0 };
    let outline_w = style.outline.map(|(_, w)| w).unwrap_or(0.0);
    let sh = style.shadow;
    let reach = size * 0.35 + bold_w + outline_w + sh.map(|s| s.blur * 2.0 + 2.0).unwrap_or(0.0);
    let (sdx, sdy) = sh.map(|s| (s.dx, s.dy)).unwrap_or((0.0, 0.0));
    let pad_l = (reach + (-sdx).max(0.0)).ceil();
    let pad_t = (reach + (-sdy).max(0.0)).ceil();
    let pad_r = (reach + sdx.max(0.0) + if synth_italic { size * 0.25 } else { 0.0 }).ceil();
    let pad_b = (reach + sdy.max(0.0)).ceil();
    let l = layout(&f, text, *size, style, synth_italic, pad_l, pad_t);
    let (pw, ph) = (
        (l.w + pad_l + pad_r).max(1.0) as u32,
        (l.h + pad_t + pad_b).max(1.0) as u32,
    );
    let mut pix = sk::Pixmap::new(pw, ph)?;
    let id = sk::Transform::identity();
    if let Some(path) = &l.path {
        if let Some(s) = sh {
            // La sombra tiene la silueta completa (letra + contorno).
            let mut shadow = sk::Pixmap::new(pw, ph)?;
            let p = paint(s.color);
            shadow.fill_path(path, &p, sk::FillRule::Winding, id, None);
            let extra = 2.0 * outline_w + bold_w;
            if extra > 0.0 {
                shadow.stroke_path(path, &p, &stroke(extra), id, None);
            }
            crate::doc::blur(&mut shadow, s.blur);
            pix.draw_pixmap(
                s.dx.round() as i32,
                s.dy.round() as i32,
                shadow.as_ref(),
                &sk::PixmapPaint::default(),
                id,
                None,
            );
        }
        if let Some((oc, w)) = style.outline {
            // El trazo va centrado en la orilla: el doble de ancho deja `w` por fuera.
            pix.stroke_path(path, &paint(oc), &stroke(2.0 * w + bold_w), id, None);
        }
        pix.fill_path(path, &paint(*color), sk::FillRule::Winding, id, None);
        if bold_w > 0.0 {
            pix.stroke_path(path, &paint(*color), &stroke(bold_w), id, None);
        }
    }
    let origin = *pos - Vec2::new(pad_l, pad_t);
    Some((
        pix,
        Rect::from_min_size(origin, Vec2::new(pw as f32, ph as f32)),
    ))
}
