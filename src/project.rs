//! Proyecto editable (.powerimage): el documento con sus capas tal cual, para seguir editándolo.
//!
//! `POWERIMG` + versión (u32) + largo del JSON (u32) + JSON + imágenes en PNG, una tras otra.
//! El JSON describe lienzo y objetos; las imágenes se citan por su número en `blobs` (largos).

use crate::doc::{Clip, Doc, Kind, Object, StrokePath};
use crate::marks::{self, f, get_pos, pos};
use eframe::egui::{Pos2, Rect, Vec2};
use image::codecs::png;
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use resvg::tiny_skia as sk;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

pub const EXT: &str = "powerimage";
const MAGIC: &[u8; 8] = b"POWERIMG";
const VERSION: u32 = 1;
const MAX_SIDE: u64 = 16384;

pub fn is_project(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXT))
}

/// Imágenes del proyecto; las capas duplicadas comparten pixeles y se guardan una vez.
#[derive(Default)]
struct Blobs {
    data: Vec<Vec<u8>>,
    seen: HashMap<usize, usize>,
}

impl Blobs {
    fn add(&mut self, key: usize, pixels: &[u8], w: u32, h: u32) -> Result<usize, String> {
        if let Some(i) = self.seen.get(&key) {
            return Ok(*i);
        }
        let mut out = vec![];
        png::PngEncoder::new_with_quality(&mut out, png::CompressionType::Fast, png::FilterType::Adaptive)
            .write_image(pixels, w, h, ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())?;
        self.data.push(out);
        self.seen.insert(key, self.data.len() - 1);
        Ok(self.data.len() - 1)
    }
}

fn points(p: &[Pos2]) -> Value {
    json!(p.iter().map(|p| pos(*p)).collect::<Vec<_>>())
}

fn get_points(v: &Value) -> Option<Vec<Pos2>> {
    v.as_array()?.iter().map(get_pos).collect::<Option<Vec<_>>>().filter(|p| !p.is_empty())
}

fn object_json(o: &Object, blobs: &mut Blobs) -> Result<Value, String> {
    let kind = match &o.kind {
        Kind::Image { src, rect } => json!({
            "type": "image",
            "image": blobs.add(Arc::as_ptr(src) as usize, src.as_raw(), src.width(), src.height())?,
            "min": pos(rect.min), "max": pos(rect.max),
        }),
        Kind::Stroke { paths, color } => json!({
            "type": "stroke", "color": marks::rgba(*color),
            "paths": paths.iter().map(|p| json!({ "width": p.width, "points": points(&p.points) })).collect::<Vec<_>>(),
        }),
        // Los pixeles van premultiplicados, como los usa tiny-skia: así regresan idénticos.
        Kind::Clone { points: p, width, hardness, offset, source } => json!({
            "type": "clone",
            "image": blobs.add(Arc::as_ptr(source) as usize, source.data(), source.width(), source.height())?,
            "points": points(p), "width": width, "hardness": hardness, "offset": [offset.x, offset.y],
        }),
        Kind::Shape { .. } | Kind::Text { .. } => marks::to_json(o).ok_or("objeto no compatible")?["kind"].take(),
    };
    let mut v = marks::common_json(o);
    v["kind"] = kind;
    v["locked"] = json!(o.locked);
    v["clip"] = match o.clip {
        Clip::None => Value::Null,
        Clip::Rounded(r) => json!({ "rounded": r }),
        Clip::Ellipse => json!("ellipse"),
    };
    Ok(v)
}

pub fn encode(doc: &Doc, canvas_manual: bool) -> Result<Vec<u8>, String> {
    let mut blobs = Blobs::default();
    let objects = doc.objects.iter().map(|o| object_json(o, &mut blobs)).collect::<Result<Vec<_>, _>>()?;
    let head = json!({
        "w": doc.w, "h": doc.h, "canvas_manual": canvas_manual,
        "background": doc.background.map(marks::rgba),
        "filters": marks::filters_json(&doc.filters),
        "objects": objects,
        "blobs": blobs.data.iter().map(Vec::len).collect::<Vec<_>>(),
    })
    .to_string();
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(head.len() as u32).to_le_bytes());
    out.extend_from_slice(head.as_bytes());
    blobs.data.iter().for_each(|b| out.extend_from_slice(b));
    Ok(out)
}

fn read_object(v: &Value, images: &[Arc<RgbaImage>]) -> Option<Object> {
    let k = &v["kind"];
    let image = || images.get(k["image"].as_u64()? as usize);
    let mut o = match k["type"].as_str()? {
        "image" => {
            let rect = Rect::from_min_max(get_pos(&k["min"])?, get_pos(&k["max"])?);
            Object::new(Kind::Image { src: image()?.clone(), rect })
        }
        "stroke" => {
            let paths = k["paths"].as_array()?.iter().map(|p| Some(StrokePath { points: get_points(&p["points"])?, width: f(p, "width", 1.0) }));
            Object::new(Kind::Stroke { paths: paths.collect::<Option<Vec<_>>>()?, color: marks::get_rgba(&k["color"])? })
        }
        "clone" => {
            let img = image()?;
            let mut data = img.as_raw().clone();
            // tiny-skia exige que ningún color pase de su alfa.
            for p in data.chunks_exact_mut(4) {
                (0..3).for_each(|c| p[c] = p[c].min(p[3]));
            }
            let source = sk::Pixmap::from_vec(data, sk::IntSize::from_wh(img.width(), img.height())?)?;
            Object::new(Kind::Clone {
                points: get_points(&k["points"])?,
                width: f(k, "width", 1.0),
                hardness: f(k, "hardness", 1.0),
                offset: Vec2::new(k["offset"][0].as_f64()? as f32, k["offset"][1].as_f64()? as f32),
                source: Arc::new(source),
            })
        }
        _ => marks::object_from_json(v)?,
    };
    marks::read_common(v, &mut o);
    o.locked = v["locked"].as_bool().unwrap_or(false);
    o.clip = match &v["clip"] {
        Value::String(s) if s == "ellipse" => Clip::Ellipse,
        c => c["rounded"].as_f64().map_or(Clip::None, |r| Clip::Rounded(r as f32)),
    };
    Some(o)
}

/// Documento y si el tamaño del lienzo lo fijó el usuario.
pub fn decode(data: &[u8]) -> Result<(Doc, bool), String> {
    const BAD: &str = "el proyecto está dañado";
    let rest = data.strip_prefix(MAGIC).ok_or("no es un proyecto de PowerImage")?;
    let (version, rest) = rest.split_first_chunk::<4>().ok_or(BAD)?;
    if u32::from_le_bytes(*version) > VERSION {
        return Err("lo guardó una versión más nueva de PowerImage".into());
    }
    let (len, rest) = rest.split_first_chunk::<4>().ok_or(BAD)?;
    let (head, mut rest) = rest.split_at_checked(u32::from_le_bytes(*len) as usize).ok_or(BAD)?;
    let v: Value = serde_json::from_slice(head).map_err(|_| BAD)?;
    let mut images = vec![];
    for len in v["blobs"].as_array().ok_or(BAD)? {
        let (blob, next) = rest.split_at_checked(len.as_u64().ok_or(BAD)? as usize).ok_or(BAD)?;
        let img = image::load_from_memory_with_format(blob, image::ImageFormat::Png).map_err(|_| BAD)?;
        images.push(Arc::new(img.into_rgba8()));
        rest = next;
    }
    let side = |k: &str| v[k].as_u64().filter(|s| (1..=MAX_SIDE).contains(s)).map(|s| s as u32).ok_or(BAD);
    let doc = Doc {
        w: side("w")?,
        h: side("h")?,
        objects: v["objects"].as_array().ok_or(BAD)?.iter().map(|o| read_object(o, &images)).collect::<Option<Vec<_>>>().ok_or(BAD)?,
        background: marks::get_rgba(&v["background"]),
        filters: marks::get_filters(&v["filters"]),
        ..Default::default()
    };
    Ok((doc, v["canvas_manual"].as_bool().unwrap_or(false)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Align, Effects, Filters, Shadow, ShapeKind, TextStyle};

    fn full_doc() -> Doc {
        let src = Arc::new(RgbaImage::from_fn(60, 40, |x, y| image::Rgba([x as u8 * 4, y as u8 * 6, 90, if x < 5 { 0 } else { 200 }])));
        let mut doc = Doc { w: 200, h: 150, background: Some([10, 20, 30, 255]), ..Default::default() };
        doc.filters.contrast = 12.5;
        let mut img = Object::new(Kind::Image { src: src.clone(), rect: Rect::from_min_size(Pos2::new(10.5, 20.0), Vec2::new(90.0, 60.0)) });
        img.rotation = -33.71;
        img.clip = Clip::Rounded(8.0);
        img.filters = Filters { brightness: 20.0, sharpness: 30.0, ..Default::default() };
        img.effects = Effects { border: Some(([255, 0, 0, 255], 3.0)), shadow: Some(Shadow { color: [0, 0, 0, 180], dx: 4.0, dy: 5.0, blur: 3.0 }) };
        img.locked = true;
        let mut twin = img.duplicate();
        twin.clip = Clip::Ellipse;
        twin.translate(Vec2::new(60.0, 30.0));
        doc.objects = vec![
            img,
            twin,
            Object::new(Kind::Stroke {
                paths: vec![StrokePath { points: vec![Pos2::new(5.0, 5.0), Pos2::new(80.25, 60.0)], width: 6.0 }],
                color: [0, 255, 0, 128],
            }),
            Object::new(Kind::Shape { shape: ShapeKind::Arrow, a: Pos2::new(20.0, 140.0), b: Pos2::new(150.0, 100.0), stroke: [255, 255, 0, 255], width: 4.0, fill: None, radius: 0.0 }),
            Object::new(Kind::Text {
                text: "Hola «ñ»\n2".into(),
                family: crate::text::default_family(),
                size: 24.0,
                color: [255, 255, 255, 255],
                pos: Pos2::new(90.0, 10.0),
                style: TextStyle { bold: true, align: Align::Center, outline: Some(([0, 0, 0, 255], 2.0)), letter: 1.5, ..Default::default() },
            }),
        ];
        let source = Arc::new(doc.export_pixmap_raw());
        doc.objects.push(Object::new(Kind::Clone { points: vec![Pos2::new(150.0, 120.0), Pos2::new(170.0, 125.0)], width: 20.0, hardness: 0.4, offset: Vec2::new(-90.0, -70.0), source }));
        doc
    }

    #[test]
    fn project_round_trip_is_identical() {
        let doc = full_doc();
        let data = encode(&doc, true).unwrap();
        let (back, manual) = decode(&data).unwrap();
        assert!(manual);
        assert_eq!(back.objects.len(), 6);
        assert!(back.objects[0].locked && back.objects[0].clip == Clip::Rounded(8.0) && back.objects[1].clip == Clip::Ellipse);
        assert!(matches!(&back.objects[4].kind, Kind::Text { text, .. } if text == "Hola «ñ»\n2"), "el texto sigue siendo texto");
        assert!(back.export() == doc.export(), "se ve distinto al reabrirlo");
        // Las capas que comparten imagen la siguen compartiendo.
        let src = |i: usize| match &back.objects[i].kind {
            Kind::Image { src, .. } => src.clone(),
            _ => panic!(),
        };
        assert!(Arc::ptr_eq(&src(0), &src(1)));
    }

    #[test]
    fn damaged_projects_are_rejected() {
        let data = encode(&full_doc(), false).unwrap();
        assert!(decode(b"hola").is_err());
        for cut in [9, 14, 60, data.len() / 2, data.len() - 1] {
            assert!(decode(&data[..cut]).is_err(), "cortado en {cut}");
        }
        let mut newer = data.clone();
        newer[8] = 2;
        assert!(decode(&newer).err().unwrap().contains("más nueva"));
    }
}
