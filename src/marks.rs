//! Formatos de figura y de texto guardados en la tarjeta de marca de agua. Solo el formato:
//! el texto se guarda como una muestra ("Aa") y la figura con un tamaño fijo, para la miniatura.

use crate::doc::{Align, Effects, Filters, Kind, Object, Rgba, Shadow, ShapeKind, TextStyle};
use eframe::egui::Pos2;
use serde_json::{json, Value};

pub fn can_save(o: &Object) -> bool {
    matches!(o.kind, Kind::Shape { .. } | Kind::Text { .. })
}

/// Copia del objeto sin su contenido: texto de muestra, tamaño de figura fijo y sin giro.
pub fn as_format(o: &Object) -> Object {
    let mut m = o.duplicate();
    m.rotation = 0.0;
    match &mut m.kind {
        Kind::Text { text, pos, .. } => {
            *text = "Aa".into();
            *pos = Pos2::ZERO;
        }
        Kind::Shape { shape, a, b, .. } => {
            (*a, *b) = match shape {
                ShapeKind::Line | ShapeKind::Arrow => (Pos2::new(0.0, 40.0), Pos2::new(120.0, 40.0)),
                _ => (Pos2::ZERO, Pos2::new(120.0, 80.0)),
            };
        }
        _ => {}
    }
    m
}

pub fn rgba(c: Rgba) -> Value {
    json!(c)
}

pub fn get_rgba(v: &Value) -> Option<Rgba> {
    let a = v.as_array()?;
    if a.len() != 4 {
        return None;
    }
    let mut c = [0u8; 4];
    for (i, x) in a.iter().enumerate() {
        c[i] = x.as_u64()?.min(255) as u8;
    }
    Some(c)
}

pub fn pos(p: Pos2) -> Value {
    json!([p.x, p.y])
}

pub fn get_pos(v: &Value) -> Option<Pos2> {
    Some(Pos2::new(v[0].as_f64()? as f32, v[1].as_f64()? as f32))
}

pub fn f(v: &Value, k: &str, d: f32) -> f32 {
    v[k].as_f64().map(|x| x as f32).unwrap_or(d)
}

pub fn shadow(s: &Option<Shadow>) -> Value {
    s.map(|s| json!({ "color": rgba(s.color), "dx": s.dx, "dy": s.dy, "blur": s.blur })).unwrap_or(Value::Null)
}

pub fn get_shadow(v: &Value) -> Option<Shadow> {
    Some(Shadow { color: get_rgba(&v["color"])?, dx: f(v, "dx", 0.0), dy: f(v, "dy", 0.0), blur: f(v, "blur", 0.0) })
}

pub fn line(l: &Option<(Rgba, f32)>) -> Value {
    l.map(|(c, w)| json!({ "color": rgba(c), "width": w })).unwrap_or(Value::Null)
}

pub fn get_line(v: &Value) -> Option<(Rgba, f32)> {
    Some((get_rgba(&v["color"])?, f(v, "width", 1.0)))
}

pub fn to_json(o: &Object) -> Option<Value> {
    let kind = match &o.kind {
        Kind::Shape { shape, a, b, stroke, width, fill, radius } => json!({
            "type": "shape",
            "shape": match shape { ShapeKind::Rect => "rect", ShapeKind::Ellipse => "ellipse", ShapeKind::Line => "line", ShapeKind::Arrow => "arrow" },
            "a": pos(*a), "b": pos(*b),
            "stroke": rgba(*stroke), "width": width,
            "fill": fill.map(rgba), "radius": radius,
        }),
        Kind::Text { text, family, size, color, pos: p, style } => json!({
            "type": "text", "text": text,
            "family": family, "size": size, "color": rgba(*color), "pos": pos(*p),
            "bold": style.bold, "italic": style.italic,
            "align": match style.align { Align::Left => "left", Align::Center => "center", Align::Right => "right" },
            "outline": line(&style.outline), "shadow": shadow(&style.shadow),
            "letter": style.letter, "line": style.line,
        }),
        _ => return None,
    };
    let mut v = common_json(o);
    v["kind"] = kind;
    Some(v)
}

pub fn filters_json(fl: &Filters) -> Value {
    json!({
        "brightness": fl.brightness, "contrast": fl.contrast, "blur": fl.blur,
        "grayscale": fl.grayscale, "invert": fl.invert, "opacity": fl.opacity,
        "saturation": fl.saturation, "temperature": fl.temperature, "sharpness": fl.sharpness,
    })
}

/// Lo que comparten todos los objetos (sin `kind`).
pub fn common_json(o: &Object) -> Value {
    json!({
        "rotation": o.rotation,
        "border": line(&o.effects.border),
        "shadow": shadow(&o.effects.shadow),
        "filters": filters_json(&o.filters),
    })
}

pub fn from_json(v: &Value) -> Option<Object> {
    Some(as_format(&object_from_json(v)?))
}

/// Figura o texto completos, con su contenido, posición y giro.
pub fn object_from_json(v: &Value) -> Option<Object> {
    let k = &v["kind"];
    let kind = match k["type"].as_str()? {
        "shape" => Kind::Shape {
            shape: match k["shape"].as_str()? {
                "rect" => ShapeKind::Rect,
                "ellipse" => ShapeKind::Ellipse,
                "line" => ShapeKind::Line,
                "arrow" => ShapeKind::Arrow,
                _ => return None,
            },
            a: get_pos(&k["a"])?,
            b: get_pos(&k["b"])?,
            stroke: get_rgba(&k["stroke"])?,
            width: f(k, "width", 4.0),
            fill: get_rgba(&k["fill"]),
            radius: f(k, "radius", 0.0),
        },
        "text" => Kind::Text {
            text: k["text"].as_str().unwrap_or("Aa").to_string(),
            family: k["family"].as_str().unwrap_or_default().to_string(),
            size: f(k, "size", 48.0),
            color: get_rgba(&k["color"])?,
            pos: get_pos(&k["pos"])?,
            style: TextStyle {
                bold: k["bold"].as_bool().unwrap_or(false),
                italic: k["italic"].as_bool().unwrap_or(false),
                align: match k["align"].as_str() {
                    Some("center") => Align::Center,
                    Some("right") => Align::Right,
                    _ => Align::Left,
                },
                outline: get_line(&k["outline"]),
                shadow: get_shadow(&k["shadow"]),
                letter: f(k, "letter", 0.0),
                line: f(k, "line", 1.0),
            },
        },
        _ => return None,
    };
    let mut o = Object::new(kind);
    read_common(v, &mut o);
    Some(o)
}

pub fn read_common(v: &Value, o: &mut Object) {
    o.rotation = f(v, "rotation", 0.0);
    o.effects = Effects { border: get_line(&v["border"]), shadow: get_shadow(&v["shadow"]) };
    o.filters = get_filters(&v["filters"]);
}

pub fn get_filters(fv: &Value) -> Filters {
    let d = Filters::default();
    Filters {
        brightness: f(fv, "brightness", d.brightness),
        contrast: f(fv, "contrast", d.contrast),
        blur: f(fv, "blur", d.blur),
        grayscale: fv["grayscale"].as_bool().unwrap_or(d.grayscale),
        invert: fv["invert"].as_bool().unwrap_or(d.invert),
        opacity: f(fv, "opacity", d.opacity),
        saturation: f(fv, "saturation", d.saturation),
        temperature: f(fv, "temperature", d.temperature),
        sharpness: f(fv, "sharpness", d.sharpness),
    }
}
