//! Documento: lienzo + objetos editables. Todo se rasteriza con tiny-skia, igual en pantalla y al exportar.

use eframe::egui::{Pos2, Rect, Vec2};
use resvg::tiny_skia as sk;
use std::sync::Arc;

pub type Rgba = [u8; 4];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Line,
    Arrow,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shadow {
    pub color: Rgba,
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
    pub align: Align,
    /// Color y grosor del contorno (por fuera de la letra).
    pub outline: Option<(Rgba, f32)>,
    pub shadow: Option<Shadow>,
    /// Espacio extra entre letras, en pixeles.
    pub letter: f32,
    /// Interlineado: 1 = el de la fuente.
    pub line: f32,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            bold: false,
            italic: false,
            align: Align::Left,
            outline: None,
            shadow: None,
            letter: 0.0,
            line: 1.0,
        }
    }
}

/// Un trazo del pincel.
#[derive(Clone)]
pub struct StrokePath {
    pub points: Vec<Pos2>,
    pub width: f32,
}

#[derive(Clone)]
pub enum Kind {
    Image {
        src: Arc<image::RgbaImage>,
        rect: Rect,
    },
    /// Capa de pincel: todos los trazos de un color (hasta que se pide una capa nueva).
    Stroke {
        paths: Vec<StrokePath>,
        color: Rgba,
    },
    /// Pincel de copia: pinta con lo que hay `offset` más allá (composición congelada en `source`).
    Clone {
        points: Vec<Pos2>,
        width: f32,
        /// 0 = orilla muy suave, 1 = orilla dura.
        hardness: f32,
        offset: Vec2,
        source: Arc<sk::Pixmap>,
    },
    Shape {
        shape: ShapeKind,
        a: Pos2,
        b: Pos2,
        stroke: Rgba,
        width: f32,
        fill: Option<Rgba>,
        radius: f32,
    },
    Text {
        text: String,
        family: String,
        size: f32,
        color: Rgba,
        pos: Pos2,
        style: TextStyle,
    },
}

/// Ajustes no destructivos: se aplican al dibujar, la imagen original no cambia.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Filters {
    /// -100..100
    pub brightness: f32,
    /// -100..100
    pub contrast: f32,
    /// Radio en pixeles del lienzo.
    pub blur: f32,
    pub grayscale: bool,
    pub invert: bool,
    /// 0..1
    pub opacity: f32,
    /// -100..100
    pub saturation: f32,
    /// -100 (frío, azul) .. 100 (cálido, naranja)
    pub temperature: f32,
    /// 0..100
    pub sharpness: f32,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 0.0,
            blur: 0.0,
            grayscale: false,
            invert: false,
            opacity: 1.0,
            saturation: 0.0,
            temperature: 0.0,
            sharpness: 0.0,
        }
    }
}

impl Filters {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    /// Lo de todo el documento encima de lo propio del objeto.
    pub fn combine(&self, other: &Filters) -> Filters {
        Filters {
            brightness: (self.brightness + other.brightness).clamp(-100.0, 100.0),
            contrast: (self.contrast + other.contrast).clamp(-100.0, 100.0),
            blur: (self.blur.powi(2) + other.blur.powi(2)).sqrt(),
            grayscale: self.grayscale || other.grayscale,
            invert: self.invert != other.invert,
            opacity: self.opacity * other.opacity,
            saturation: (self.saturation + other.saturation).clamp(-100.0, 100.0),
            temperature: (self.temperature + other.temperature).clamp(-100.0, 100.0),
            sharpness: (self.sharpness + other.sharpness).clamp(0.0, 100.0),
        }
    }

    /// Ajuste por color (sin desenfoque), sobre valores sin premultiplicar.
    pub fn color(&self, c: [u8; 3]) -> [u8; 3] {
        let cv = self.contrast * 2.55;
        let k = (259.0 * (cv + 255.0)) / (255.0 * (259.0 - cv));
        let b = self.brightness * 2.55;
        let mut v = [c[0] as f32, c[1] as f32, c[2] as f32];
        // Temperatura: más rojo y menos azul (cálido) o al revés.
        let t = self.temperature * 0.45;
        v[0] += t;
        v[2] -= t;
        for x in &mut v {
            *x = k * (*x + b - 128.0) + 128.0;
        }
        let l = 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
        let sat = if self.grayscale { 0.0 } else { 1.0 + self.saturation / 100.0 };
        for x in &mut v {
            *x = l + (*x - l) * sat;
            if self.invert {
                *x = 255.0 - x.clamp(0.0, 255.0);
            }
        }
        [
            v[0].clamp(0.0, 255.0) as u8,
            v[1].clamp(0.0, 255.0) as u8,
            v[2].clamp(0.0, 255.0) as u8,
        ]
    }

    /// `scale` = pixeles del pixmap por pixel del lienzo (para el radio del desenfoque).
    pub fn apply(&self, pix: &mut sk::Pixmap, scale: f32) {
        if self.is_identity() {
            return;
        }
        if self.blur > 0.0 {
            blur(pix, self.blur * scale);
        }
        if self.opacity < 1.0 {
            let k = self.opacity.clamp(0.0, 1.0);
            for v in pix.data_mut() {
                *v = (*v as f32 * k).round() as u8;
            }
        }
        if self.sharpness > 0.0 {
            sharpen(pix, self.sharpness / 100.0 * 1.5, scale.max(1.0));
        }
        let color_only = Filters {
            blur: 0.0,
            opacity: 1.0,
            sharpness: 0.0,
            ..*self
        };
        if color_only.is_identity() {
            return;
        }
        // Sin saturación ni grises cada canal es independiente: tabla por canal.
        let mixes = self.grayscale || self.saturation != 0.0;
        let mut lut = [[0u8; 256]; 3];
        if !mixes {
            for i in 0..256 {
                let v = i as u8;
                lut[0][i] = self.color([v, 0, 0])[0];
                lut[1][i] = self.color([0, v, 0])[1];
                lut[2][i] = self.color([0, 0, v])[2];
            }
        }
        for p in pix.pixels_mut() {
            let a = p.alpha();
            if a == 0 {
                continue;
            }
            let c = p.demultiply();
            let rgb = if mixes {
                self.color([c.red(), c.green(), c.blue()])
            } else {
                [lut[0][c.red() as usize], lut[1][c.green() as usize], lut[2][c.blue() as usize]]
            };
            let pm = |v: u8| ((v as u16 * a as u16 + 127) / 255) as u8;
            if let Some(n) =
                sk::PremultipliedColorU8::from_rgba(pm(rgb[0]), pm(rgb[1]), pm(rgb[2]), a)
            {
                *p = n;
            }
        }
    }
}

/// Nitidez (máscara de enfoque): realza la diferencia con una copia desenfocada.
fn sharpen(pix: &mut sk::Pixmap, amount: f32, radius: f32) {
    let mut soft = pix.clone();
    blur(&mut soft, radius);
    for (p, b) in pix.data_mut().chunks_mut(4).zip(soft.data().chunks(4)) {
        let a = p[3] as f32;
        for c in 0..3 {
            let v = p[c] as f32 + amount * (p[c] as f32 - b[c] as f32);
            p[c] = v.clamp(0.0, a) as u8;
        }
    }
}

/// Desenfoque de caja (3 pasadas ≈ gaussiano) sobre pixeles premultiplicados; la orilla se repite.
pub fn blur(pix: &mut sk::Pixmap, radius: f32) {
    let r = radius.round() as i32;
    if r < 1 {
        return;
    }
    let (w, h) = (pix.width() as i32, pix.height() as i32);
    let data = pix.data_mut();
    let mut tmp = vec![0u8; data.len()];
    for _ in 0..3 {
        for (horizontal, src_is_data) in [(true, true), (false, false)] {
            let (src, dst): (&[u8], &mut [u8]) = if src_is_data {
                (&*data, &mut tmp[..])
            } else {
                (&tmp[..], &mut *data)
            };
            let (outer, inner) = if horizontal { (h, w) } else { (w, h) };
            let idx = |o: i32, i: i32| -> usize {
                if horizontal {
                    ((o * w + i) * 4) as usize
                } else {
                    ((i * w + o) * 4) as usize
                }
            };
            let n = (2 * r + 1) as u32;
            for o in 0..outer {
                let mut acc = [0u32; 4];
                for i in -r..=r {
                    let k = idx(o, i.clamp(0, inner - 1));
                    for c in 0..4 {
                        acc[c] += src[k + c] as u32;
                    }
                }
                for i in 0..inner {
                    let k = idx(o, i);
                    for c in 0..4 {
                        dst[k + c] = (acc[c] / n) as u8;
                    }
                    let add = idx(o, (i + r + 1).min(inner - 1));
                    let sub = idx(o, (i - r).max(0));
                    for c in 0..4 {
                        acc[c] = acc[c] + src[add + c] as u32 - src[sub + c] as u32;
                    }
                }
            }
        }
    }
}

/// Borde y sombra de imágenes y formas (el texto tiene los suyos en `TextStyle`).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Effects {
    /// Color y grosor del borde (solo imágenes; sigue la forma de recorte).
    pub border: Option<(Rgba, f32)>,
    pub shadow: Option<Shadow>,
}

impl Effects {
    pub fn is_none(&self) -> bool {
        self.border.is_none() && self.shadow.is_none()
    }

    /// Cuánto se sale el efecto alrededor del objeto, en pixeles del lienzo.
    pub fn pad(&self) -> f32 {
        let b = self.border.map(|(_, w)| w / 2.0).unwrap_or(0.0);
        let s = self.shadow.map(|s| s.blur * 2.0 + s.dx.abs().max(s.dy.abs()) + 1.0).unwrap_or(0.0);
        b + s + 1.0
    }
}

/// Forma en la que se recorta una imagen.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Clip {
    #[default]
    None,
    /// Radio de las esquinas en pixeles del lienzo.
    Rounded(f32),
    Ellipse,
}

#[derive(Clone)]
pub struct Object {
    pub id: u64,
    /// Sube cada vez que cambia lo que hay que rasterizar.
    pub rev: u64,
    pub kind: Kind,
    pub filters: Filters,
    pub clip: Clip,
    /// Giro en grados alrededor del centro de `bounds()` (como en PowerPoint).
    pub rotation: f32,
    pub effects: Effects,
    /// Bloqueada: no se mueve ni se escala desde el lienzo y los clics la atraviesan.
    pub locked: bool,
}

#[derive(Clone)]
pub struct Doc {
    /// Cambia con cada lienzo nuevo; las versiones de deshacer conservan el suyo.
    pub uid: u64,
    pub w: u32,
    pub h: u32,
    pub objects: Vec<Object>,
    /// None = transparente.
    pub background: Option<Rgba>,
    /// Filtros de toda la composición.
    pub filters: Filters,
}

impl Default for Doc {
    fn default() -> Self {
        Self {
            uid: next_id(),
            w: 100,
            h: 100,
            objects: vec![],
            background: None,
            filters: Filters::default(),
        }
    }
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

impl Object {
    pub fn new(kind: Kind) -> Self {
        Self { id: next_id(), rev: 1, kind, filters: Filters::default(), clip: Clip::None, rotation: 0.0, effects: Effects::default(), locked: false }
    }

    pub fn duplicate(&self) -> Self {
        Self { id: next_id(), rev: 1, kind: self.kind.clone(), filters: self.filters, clip: self.clip, rotation: self.rotation, effects: self.effects, locked: false }
    }

    pub fn touch(&mut self) {
        self.rev += 1;
    }

    pub fn is_image(&self) -> bool {
        matches!(self.kind, Kind::Image { .. })
    }

    /// Rectángulo "lógico" (el que se mueve y escala con las manijas).
    pub fn bounds(&self) -> Rect {
        match &self.kind {
            Kind::Image { rect, .. } => *rect,
            Kind::Stroke { paths, .. } => Rect::from_points(&paths.iter().flat_map(|p| p.points.iter().copied()).collect::<Vec<_>>()),
            Kind::Clone { points, .. } => Rect::from_points(points),
            Kind::Shape { a, b, .. } => Rect::from_two_pos(*a, *b),
            Kind::Text { .. } => {
                let (w, h) = crate::text::measure(self);
                let Kind::Text { pos, .. } = &self.kind else {
                    unreachable!()
                };
                Rect::from_min_size(*pos, Vec2::new(w.max(1.0), h.max(1.0)))
            }
        }
    }

    /// Lo que ocupa al dibujarse (incluye el grosor del trazo).
    pub fn paint_bounds(&self) -> Rect {
        let pad = match &self.kind {
            Kind::Stroke { paths, .. } => paths.iter().map(|p| p.width).fold(0.0, f32::max) / 2.0 + 1.0,
            Kind::Clone { width, .. } => width / 2.0 + 2.0,
            Kind::Shape { width, shape, .. } => {
                width / 2.0
                    + 1.0
                    + if *shape == ShapeKind::Arrow {
                        width * 3.0 + 8.0
                    } else {
                        0.0
                    }
            }
            _ => 0.0,
        };
        let fx = if self.effects.is_none() || matches!(self.kind, Kind::Text { .. }) { 0.0 } else { self.effects.pad() };
        let b = self.bounds().expand(pad + fx);
        if self.rotation == 0.0 {
            return b;
        }
        rotated_aabb(b, self.bounds().center(), self.rotation)
    }

    /// Lleva un punto del lienzo al marco del objeto sin girar.
    pub fn to_local(&self, p: Pos2) -> Pos2 {
        if self.rotation == 0.0 {
            return p;
        }
        rotate_point(p, self.bounds().center(), -self.rotation)
    }

    /// Mueve/escala de `from` a `to` (mismo mapeo lineal para todos los tipos).
    pub fn transform(&mut self, from: Rect, to: Rect) {
        let sx = if from.width() > 0.0 {
            to.width() / from.width()
        } else {
            1.0
        };
        let sy = if from.height() > 0.0 {
            to.height() / from.height()
        } else {
            1.0
        };
        let map = |p: Pos2| {
            Pos2::new(
                to.min.x + (p.x - from.min.x) * sx,
                to.min.y + (p.y - from.min.y) * sy,
            )
        };
        match &mut self.kind {
            Kind::Image { rect, .. } => {
                *rect = Rect::from_two_pos(map(rect.min), map(rect.max));
                if self.rotation != 0.0 || !self.effects.is_none() {
                    self.touch(); // girada o con efectos, su textura depende del tamaño
                }
                return; // sin giro la textura no cambia, solo dónde se dibuja
            }
            Kind::Stroke { paths, .. } => paths.iter_mut().flat_map(|p| p.points.iter_mut()).for_each(|p| *p = map(*p)),
            Kind::Clone { points, offset, .. } => {
                points.iter_mut().for_each(|p| *p = map(*p));
                // Al solo moverla, lo copiado se queda igual.
                if (sx - 1.0).abs() < 1e-4 && (sy - 1.0).abs() < 1e-4 {
                    *offset -= to.min - from.min;
                }
            }
            Kind::Shape { a, b, .. } => {
                *a = map(*a);
                *b = map(*b);
            }
            Kind::Text {
                pos, size, style, ..
            } => {
                *pos = map(*pos);
                let old = *size;
                *size = (*size * sy).clamp(4.0, 1000.0);
                let k = *size / old;
                style.letter *= k;
                if let Some((_, w)) = &mut style.outline {
                    *w *= k;
                }
                if let Some(sh) = &mut style.shadow {
                    sh.dx *= k;
                    sh.dy *= k;
                    sh.blur *= k;
                }
            }
        }
        self.touch();
    }

    pub fn translate(&mut self, d: Vec2) {
        let b = self.bounds();
        self.transform(b, b.translate(d));
    }

    pub fn hit(&self, p: Pos2, tol: f32) -> bool {
        let p = self.to_local(p);
        match &self.kind {
            Kind::Stroke { paths, .. } => paths.iter().any(|sp| polyline_hit(&sp.points, sp.width / 2.0 + tol, p)),
            Kind::Clone { points, width, .. } => polyline_hit(points, width / 2.0 + tol, p),
            Kind::Shape {
                shape: ShapeKind::Line | ShapeKind::Arrow,
                a,
                b,
                width,
                ..
            } => dist_to_segment(p, *a, *b) <= width / 2.0 + tol,
            _ => self.bounds().expand(tol).contains(p),
        }
    }

    /// Rasteriza el objeto: pixmap (premultiplicado) + rectángulo del lienzo que cubre.
    /// Rasteriza con los filtros del objeto más los de todo el documento.
    pub fn render(&self, global: &Filters) -> Option<(sk::Pixmap, Rect)> {
        let (mut pix, rect) = self.render_raw()?;
        let scale = pix.width() as f32 / rect.width().max(1e-3);
        if self.is_image() && self.clip != Clip::None {
            apply_clip(&mut pix, self.clip, scale);
        }
        let f = global.combine(&self.filters);
        f.apply(&mut pix, scale);
        let (pix, rect) = if self.effects.is_none() || matches!(self.kind, Kind::Text { .. }) {
            (pix, rect)
        } else {
            let clip = if self.is_image() { self.clip } else { Clip::None };
            apply_effects(&pix, rect, scale, &self.effects, clip, self.is_image())?
        };
        if self.rotation != 0.0 {
            return rotate_pixmap(&pix, rect, self.bounds().center(), self.rotation);
        }
        Some((pix, rect))
    }

    /// Rasteriza sin filtros.
    pub fn render_raw(&self) -> Option<(sk::Pixmap, Rect)> {
        match &self.kind {
            Kind::Image { src, rect } => Some((image_to_pixmap(src)?, *rect)),
            Kind::Text { .. } => crate::text::render(self),
            Kind::Clone { points, width, hardness, offset, source } => {
                let area = self.paint_bounds();
                let a = snapped(area);
                let (mut content, tf) = canvas_for(area)?;
                // Lo de `offset` más allá cae debajo del trazo.
                content.draw_pixmap(
                    0,
                    0,
                    source.as_ref().as_ref(),
                    &sk::PixmapPaint { quality: sk::FilterQuality::Bilinear, ..Default::default() },
                    sk::Transform::from_translate(-a.min.x - offset.x, -a.min.y - offset.y),
                    None,
                );
                let (mut mask, _) = canvas_for(area)?;
                let mut pb = sk::PathBuilder::new();
                pb.move_to(points[0].x, points[0].y);
                if points.len() == 1 {
                    pb.line_to(points[0].x + 0.01, points[0].y);
                }
                for p in &points[1..] {
                    pb.line_to(p.x, p.y);
                }
                let path = pb.finish()?;
                let soft = width * (1.0 - hardness.clamp(0.0, 1.0)) * 0.5;
                mask.stroke_path(&path, &paint([255, 255, 255, 255]), &round_stroke((width - soft).max(1.0)), tf, None);
                blur(&mut mask, soft * 0.5);
                for (c, m) in content.data_mut().chunks_mut(4).zip(mask.data().chunks(4)) {
                    let k = m[3] as u16;
                    for v in c {
                        *v = ((*v as u16 * k + 127) / 255) as u8;
                    }
                }
                Some((content, a))
            }
            Kind::Stroke { paths, color } => {
                let area = self.paint_bounds();
                let (mut pix, tf) = canvas_for(area)?;
                for sp in paths.iter().filter(|sp| !sp.points.is_empty()) {
                    let pts = &sp.points;
                    let mut pb = sk::PathBuilder::new();
                    pb.move_to(pts[0].x, pts[0].y);
                    if pts.len() == 1 {
                        pb.line_to(pts[0].x + 0.01, pts[0].y);
                    }
                    for p in &pts[1..] {
                        pb.line_to(p.x, p.y);
                    }
                    if let Some(path) = pb.finish() {
                        pix.stroke_path(&path, &paint(*color), &round_stroke(sp.width), tf, None);
                    }
                }
                Some((pix, snapped(area)))
            }
            Kind::Shape {
                shape,
                a,
                b,
                stroke,
                width,
                fill,
                radius,
            } => {
                let area = self.paint_bounds();
                let (mut pix, tf) = canvas_for(area)?;
                let r = Rect::from_two_pos(*a, *b);
                let path = match shape {
                    ShapeKind::Rect => rounded_rect(r, *radius),
                    ShapeKind::Ellipse => sk::Rect::from_xywh(
                        r.min.x,
                        r.min.y,
                        r.width().max(0.5),
                        r.height().max(0.5),
                    )
                    .map(sk::PathBuilder::from_oval)?,
                    ShapeKind::Line | ShapeKind::Arrow => {
                        let mut pb = sk::PathBuilder::new();
                        pb.move_to(a.x, a.y);
                        pb.line_to(b.x, b.y);
                        pb.finish()
                    }
                }?;
                let closed = !matches!(shape, ShapeKind::Line | ShapeKind::Arrow);
                if let (Some(f), true) = (fill, closed) {
                    pix.fill_path(&path, &paint(*f), sk::FillRule::Winding, tf, None);
                }
                if *width > 0.0 && stroke[3] > 0 {
                    let mut st = round_stroke(*width);
                    if *shape == ShapeKind::Rect && *radius <= 0.0 {
                        st.line_join = sk::LineJoin::Miter;
                    }
                    pix.stroke_path(&path, &paint(*stroke), &st, tf, None);
                }
                if *shape == ShapeKind::Arrow && a.distance(*b) > 0.5 {
                    let dir = (*b - *a).normalized();
                    let len = (width * 3.0 + 8.0).min(a.distance(*b));
                    let n = Vec2::new(-dir.y, dir.x);
                    let base = *b - dir * len;
                    if let Some(head) = polygon(&[
                        *b + dir * (width * 0.5),
                        base + n * len * 0.55,
                        base - n * len * 0.55,
                    ]) {
                        pix.fill_path(&head, &paint(*stroke), sk::FillRule::Winding, tf, None);
                    }
                }
                Some((pix, snapped(area)))
            }
        }
    }
}

/// Borde (solo imágenes, sobre la orilla de su forma) y sombra detrás de la silueta.
fn apply_effects(pix: &sk::Pixmap, rect: Rect, scale: f32, fx: &Effects, clip: Clip, image: bool) -> Option<(sk::Pixmap, Rect)> {
    let pad = (fx.pad() * scale).ceil();
    let (w, h) = (pix.width() as f32 + 2.0 * pad, pix.height() as f32 + 2.0 * pad);
    let mut body = sk::Pixmap::new(w as u32, h as u32)?;
    body.draw_pixmap(pad as i32, pad as i32, pix.as_ref(), &sk::PixmapPaint::default(), sk::Transform::identity(), None);
    if let (Some((color, bw)), true) = (fx.border, image) {
        let r = Rect::from_min_size(Pos2::new(pad, pad), Vec2::new(pix.width() as f32, pix.height() as f32));
        let path = match clip {
            Clip::None => rounded_rect(r, 0.0),
            Clip::Rounded(radius) => rounded_rect(r, radius * scale),
            Clip::Ellipse => sk::Rect::from_xywh(r.min.x, r.min.y, r.width(), r.height()).and_then(sk::PathBuilder::from_oval),
        };
        if let Some(path) = path {
            let mut st = round_stroke(bw * scale);
            if clip == Clip::None {
                st.line_join = sk::LineJoin::Miter;
            }
            body.stroke_path(&path, &paint(color), &st, sk::Transform::identity(), None);
        }
    }
    let out = match fx.shadow {
        None => body,
        Some(sh) => {
            // Silueta del objeto (con borde) pintada del color de la sombra y desenfocada.
            let mut shadow = body.clone();
            let ca = sh.color[3] as u16;
            for p in shadow.data_mut().chunks_mut(4) {
                let a = (p[3] as u16 * ca / 255) as u8;
                let pm = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
                p[0] = pm(sh.color[0]);
                p[1] = pm(sh.color[1]);
                p[2] = pm(sh.color[2]);
                p[3] = a;
            }
            blur(&mut shadow, sh.blur * scale);
            let mut out = sk::Pixmap::new(w as u32, h as u32)?;
            out.draw_pixmap((sh.dx * scale).round() as i32, (sh.dy * scale).round() as i32, shadow.as_ref(), &sk::PixmapPaint::default(), sk::Transform::identity(), None);
            out.draw_pixmap(0, 0, body.as_ref(), &sk::PixmapPaint::default(), sk::Transform::identity(), None);
            out
        }
    };
    let p = pad / scale;
    Some((out, rect.expand(p)))
}

pub fn rotate_point(p: Pos2, c: Pos2, deg: f32) -> Pos2 {
    let (s, co) = deg.to_radians().sin_cos();
    let d = p - c;
    c + Vec2::new(d.x * co - d.y * s, d.x * s + d.y * co)
}

/// Rectángulo alineado que contiene a `r` girado `deg` grados alrededor de `c`.
pub fn rotated_aabb(r: Rect, c: Pos2, deg: f32) -> Rect {
    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(|p| rotate_point(p, c, deg));
    Rect::from_points(&pts)
}

/// Gira un objeto ya rasterizado. `rect` es lo que cubre sin girar; `c`, el centro del giro.
fn rotate_pixmap(pix: &sk::Pixmap, rect: Rect, c: Pos2, deg: f32) -> Option<(sk::Pixmap, Rect)> {
    // Pixeles del pixmap por unidad del lienzo (las imágenes vienen a su resolución original).
    let s = pix.width() as f32 / rect.width().max(1e-3);
    let out_rect = rotated_aabb(rect, c, deg);
    let (w, h) = ((out_rect.width() * s).ceil().max(1.0) as u32, (out_rect.height() * s).ceil().max(1.0) as u32);
    let mut out = sk::Pixmap::new(w, h)?;
    // Pixmap → lienzo (sin girar) → girar en `c` → pixmap de salida.
    let t = sk::Transform::from_translate(rect.min.x * s, rect.min.y * s)
        .post_rotate_at(deg, c.x * s, c.y * s)
        .post_translate(-out_rect.min.x * s, -out_rect.min.y * s);
    out.draw_pixmap(0, 0, pix.as_ref(), &sk::PixmapPaint { quality: sk::FilterQuality::Bicubic, ..Default::default() }, t, None);
    Some((out, Rect::from_min_size(out_rect.min, Vec2::new(w as f32 / s, h as f32 / s))))
}

fn polyline_hit(points: &[Pos2], r: f32, p: Pos2) -> bool {
    points.windows(2).any(|w| dist_to_segment(p, w[0], w[1]) <= r) || points.first().is_some_and(|q| q.distance(p) <= r)
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 {
        ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

fn snapped(r: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(r.min.x.floor(), r.min.y.floor()),
        Pos2::new(r.max.x.ceil(), r.max.y.ceil()),
    )
}

fn canvas_for(area: Rect) -> Option<(sk::Pixmap, sk::Transform)> {
    let a = snapped(area);
    let w = (a.width() as u32).clamp(1, 16384);
    let h = (a.height() as u32).clamp(1, 16384);
    Some((
        sk::Pixmap::new(w, h)?,
        sk::Transform::from_translate(-a.min.x, -a.min.y),
    ))
}

fn paint(c: Rgba) -> sk::Paint<'static> {
    let mut p = sk::Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

fn round_stroke(width: f32) -> sk::Stroke {
    sk::Stroke {
        width: width.max(0.1),
        line_cap: sk::LineCap::Round,
        line_join: sk::LineJoin::Round,
        ..Default::default()
    }
}

fn polygon(pts: &[Pos2]) -> Option<sk::Path> {
    let mut pb = sk::PathBuilder::new();
    pb.move_to(pts[0].x, pts[0].y);
    for p in &pts[1..] {
        pb.line_to(p.x, p.y);
    }
    pb.close();
    pb.finish()
}

fn rounded_rect(r: Rect, radius: f32) -> Option<sk::Path> {
    let rad = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    if rad <= 0.0 {
        return sk::Rect::from_xywh(r.min.x, r.min.y, r.width().max(0.5), r.height().max(0.5))
            .map(sk::PathBuilder::from_rect);
    }
    let k = 0.5523 * rad;
    let (x0, y0, x1, y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
    let mut pb = sk::PathBuilder::new();
    pb.move_to(x0 + rad, y0);
    pb.line_to(x1 - rad, y0);
    pb.cubic_to(x1 - rad + k, y0, x1, y0 + rad - k, x1, y0 + rad);
    pb.line_to(x1, y1 - rad);
    pb.cubic_to(x1, y1 - rad + k, x1 - rad + k, y1, x1 - rad, y1);
    pb.line_to(x0 + rad, y1);
    pb.cubic_to(x0 + rad - k, y1, x0, y1 - rad + k, x0, y1 - rad);
    pb.line_to(x0, y0 + rad);
    pb.cubic_to(x0, y0 + rad - k, x0 + rad - k, y0, x0 + rad, y0);
    pb.close();
    pb.finish()
}

/// Deja visible solo lo que cae dentro de la forma (esquinas redondeadas o elipse).
fn apply_clip(pix: &mut sk::Pixmap, clip: Clip, scale: f32) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
    let path = match clip {
        Clip::None => return,
        Clip::Rounded(radius) => rounded_rect(r, radius * scale),
        Clip::Ellipse => sk::Rect::from_xywh(0.0, 0.0, w, h).and_then(sk::PathBuilder::from_oval),
    };
    let (Some(path), Some(mut mask)) = (path, sk::Mask::new(pix.width(), pix.height())) else {
        return;
    };
    mask.fill_path(
        &path,
        sk::FillRule::Winding,
        true,
        sk::Transform::identity(),
    );
    for (p, m) in pix.data_mut().chunks_mut(4).zip(mask.data()) {
        if *m == 255 {
            continue;
        }
        for v in p {
            *v = ((*v as u16 * *m as u16 + 127) / 255) as u8;
        }
    }
}

pub fn image_to_pixmap(img: &image::RgbaImage) -> Option<sk::Pixmap> {
    let mut data = img.as_raw().clone();
    for px in data.chunks_mut(4) {
        let a = px[3] as u16;
        for c in &mut px[..3] {
            *c = ((*c as u16 * a + 127) / 255) as u8;
        }
    }
    sk::Pixmap::from_vec(data, sk::IntSize::from_wh(img.width(), img.height())?)
}

pub fn pixmap_to_image(pix: &sk::Pixmap) -> image::RgbaImage {
    let mut out = image::RgbaImage::new(pix.width(), pix.height());
    for (o, p) in out.pixels_mut().zip(pix.pixels()) {
        let c = p.demultiply();
        *o = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    out
}

impl Doc {
    /// Composición con los filtros propios de cada objeto pero sin los de todo el documento
    /// (el trazo de copia los recibe al dibujarse).
    pub fn export_pixmap_raw(&self) -> sk::Pixmap {
        let mut canvas = sk::Pixmap::new(self.w.max(1), self.h.max(1)).unwrap();
        if let Some(bg) = self.background {
            canvas.fill(sk::Color::from_rgba8(bg[0], bg[1], bg[2], bg[3]));
        }
        let none = Filters::default();
        for o in &self.objects {
            let Some((pix, rect)) = o.render(&none) else { continue };
            let sx = rect.width() / pix.width() as f32;
            let sy = rect.height() / pix.height() as f32;
            canvas.draw_pixmap(
                0,
                0,
                pix.as_ref(),
                &sk::PixmapPaint { quality: sk::FilterQuality::Bicubic, ..Default::default() },
                sk::Transform::from_row(sx, 0.0, 0.0, sy, rect.min.x, rect.min.y),
                None,
            );
        }
        canvas
    }

    pub fn export(&self) -> image::RgbaImage {
        let mut canvas = sk::Pixmap::new(self.w.max(1), self.h.max(1)).unwrap();
        if let Some(bg) = self.background_color() {
            canvas.fill(sk::Color::from_rgba8(bg[0], bg[1], bg[2], bg[3]));
        }
        for o in &self.objects {
            let Some((pix, rect)) = o.render(&self.filters) else {
                continue;
            };
            let sx = rect.width() / pix.width() as f32;
            let sy = rect.height() / pix.height() as f32;
            let quality = if (sx - 1.0).abs() < 1e-3 && (sy - 1.0).abs() < 1e-3 {
                sk::FilterQuality::Nearest
            } else {
                sk::FilterQuality::Bicubic
            };
            canvas.draw_pixmap(
                0,
                0,
                pix.as_ref(),
                &sk::PixmapPaint {
                    quality,
                    ..Default::default()
                },
                sk::Transform::from_row(sx, 0.0, 0.0, sy, rect.min.x, rect.min.y),
                None,
            );
        }
        pixmap_to_image(&canvas)
    }

    /// Un solo objeto como imagen, al tamaño en que se ve y sin orillas transparentes.
    #[cfg(test)]
    pub fn export_object(&self, o: &Object) -> Option<image::RgbaImage> {
        self.export_objects(&[o])
    }

    /// Varios objetos juntos (en su orden de capas), sin orillas transparentes.
    pub fn export_objects(&self, objs: &[&Object]) -> Option<image::RgbaImage> {
        // En el orden de capas del documento (los que no están en él, al final).
        let pos = |o: &&Object| {
            self.objects
                .iter()
                .position(|d| d.id == o.id)
                .unwrap_or(usize::MAX)
        };
        let mut ordered: Vec<&Object> = objs.to_vec();
        ordered.sort_by_key(pos);
        let rendered: Vec<(sk::Pixmap, Rect)> = ordered
            .iter()
            .filter_map(|o| o.render(&self.filters))
            .collect();
        let area = rendered.iter().map(|(_, r)| *r).reduce(|a, b| a.union(b))?;
        let origin = Pos2::new(area.min.x.floor(), area.min.y.floor());
        let (w, h) = (
            (area.max.x.ceil() - origin.x).max(1.0) as u32,
            (area.max.y.ceil() - origin.y).max(1.0) as u32,
        );
        let mut out = sk::Pixmap::new(w, h)?;
        for (pix, rect) in &rendered {
            let (sx, sy) = (
                rect.width() / pix.width() as f32,
                rect.height() / pix.height() as f32,
            );
            let quality = if (sx - 1.0).abs() < 1e-3 && (sy - 1.0).abs() < 1e-3 {
                sk::FilterQuality::Nearest
            } else {
                sk::FilterQuality::Bicubic
            };
            out.draw_pixmap(
                0,
                0,
                pix.as_ref(),
                &sk::PixmapPaint {
                    quality,
                    ..Default::default()
                },
                sk::Transform::from_row(
                    sx,
                    0.0,
                    0.0,
                    sy,
                    rect.min.x - origin.x,
                    rect.min.y - origin.y,
                ),
                None,
            );
        }
        let img = pixmap_to_image(&out);
        // Recorta lo totalmente transparente alrededor.
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (x, y, p) in img.enumerate_pixels() {
            if p.0[3] > 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
        if x1 < x0 {
            return None;
        }
        Some(image::imageops::crop_imm(&img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image())
    }

    /// Color de fondo con los filtros de color del documento aplicados.
    pub fn background_color(&self) -> Option<Rgba> {
        self.background.map(|c| {
            let rgb = self.filters.color([c[0], c[1], c[2]]);
            [rgb[0], rgb[1], rgb[2], c[3]]
        })
    }

    pub fn content_bounds(&self) -> Option<Rect> {
        self.objects
            .iter()
            .map(|o| o.paint_bounds())
            .reduce(|a, b| a.union(b))
    }

    /// Cambia el tamaño del lienzo; `shift` mueve todo el contenido (crecer hacia la izquierda/arriba).
    pub fn resize_canvas(&mut self, w: u32, h: u32, shift: Vec2) {
        self.w = w.clamp(1, 16384);
        self.h = h.clamp(1, 16384);
        if shift != Vec2::ZERO {
            for o in &mut self.objects {
                o.translate(shift);
            }
        }
    }
}

/// Quita el fondo: inunda desde los bordes los pixeles parecidos al color de fondo
/// (el más común en el borde) y suaviza la orilla.
pub fn remove_background(img: &image::RgbaImage, tolerance: f32) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    let (wu, hu) = (w as usize, h as usize);
    let px = |x: usize, y: usize| img.get_pixel(x as u32, y as u32).0;
    let mut counts: std::collections::HashMap<[u8; 3], usize> = Default::default();
    let mut border = vec![];
    for x in 0..wu {
        border.push((x, 0));
        border.push((x, hu - 1));
    }
    for y in 0..hu {
        border.push((0, y));
        border.push((wu - 1, y));
    }
    for &(x, y) in &border {
        let c = px(x, y);
        if c[3] > 20 {
            *counts.entry([c[0] >> 3, c[1] >> 3, c[2] >> 3]).or_default() += 1;
        }
    }
    let Some((q, _)) = counts.into_iter().max_by_key(|(_, n)| *n) else {
        return img.clone();
    };
    // Promedio real de los pixeles del borde de ese grupo.
    let (mut sum, mut n) = ([0f32; 3], 0f32);
    for &(x, y) in &border {
        let c = px(x, y);
        if [c[0] >> 3, c[1] >> 3, c[2] >> 3] == q {
            for k in 0..3 {
                sum[k] += c[k] as f32;
            }
            n += 1.0;
        }
    }
    erase_similar(
        img,
        [sum[0] / n, sum[1] / n, sum[2] / n],
        tolerance,
        Some(border),
    )
}

/// Quita la zona del color que hay en (x, y): solo la zona conectada, o ese color en toda la imagen.
pub fn remove_region(
    img: &image::RgbaImage,
    x: u32,
    y: u32,
    tolerance: f32,
    everywhere: bool,
) -> image::RgbaImage {
    let c = img.get_pixel(x, y).0;
    if c[3] < 20 {
        return img.clone();
    }
    let reference = [c[0] as f32, c[1] as f32, c[2] as f32];
    let seeds = (!everywhere).then(|| vec![(x as usize, y as usize)]);
    erase_similar(img, reference, tolerance, seeds)
}

/// Vuelve transparentes los pixeles parecidos a `reference`. Con `seeds`, solo los conectados
/// a esos puntos; sin ellos, todos. La orilla queda semitransparente para que no se vea dentada.
fn erase_similar(
    img: &image::RgbaImage,
    reference: [f32; 3],
    tolerance: f32,
    seeds: Option<Vec<(usize, usize)>>,
) -> image::RgbaImage {
    let (wu, hu) = (img.width() as usize, img.height() as usize);
    let px = |x: usize, y: usize| img.get_pixel(x as u32, y as u32).0;
    let dist = |c: Rgba| -> f32 {
        if c[3] < 20 {
            return 0.0;
        }
        ((c[0] as f32 - reference[0]).powi(2)
            + (c[1] as f32 - reference[1]).powi(2)
            + (c[2] as f32 - reference[2]).powi(2))
        .sqrt()
    };
    let tol = tolerance.max(1.0);
    let mut removed = vec![false; wu * hu];
    match seeds {
        Some(seeds) => {
            let mut stack: Vec<(usize, usize)> = seeds
                .into_iter()
                .filter(|&(x, y)| dist(px(x, y)) <= tol)
                .collect();
            while let Some((x, y)) = stack.pop() {
                let i = y * wu + x;
                if removed[i] || dist(px(x, y)) > tol {
                    continue;
                }
                removed[i] = true;
                if x > 0 {
                    stack.push((x - 1, y));
                }
                if y > 0 {
                    stack.push((x, y - 1));
                }
                if x + 1 < wu {
                    stack.push((x + 1, y));
                }
                if y + 1 < hu {
                    stack.push((x, y + 1));
                }
            }
        }
        None => {
            for y in 0..hu {
                for x in 0..wu {
                    let c = px(x, y);
                    removed[y * wu + x] = c[3] >= 20 && dist(c) <= tol;
                }
            }
        }
    }
    let mut out = img.clone();
    for y in 0..hu {
        for x in 0..wu {
            let i = y * wu + x;
            let p = out.get_pixel_mut(x as u32, y as u32);
            if removed[i] {
                p.0[3] = 0;
                continue;
            }
            let near = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)]
                .iter()
                .any(|(dx, dy)| {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    nx >= 0
                        && ny >= 0
                        && (nx as usize) < wu
                        && (ny as usize) < hu
                        && removed[ny as usize * wu + nx as usize]
                });
            if near {
                let d = dist(p.0);
                let t = ((d - tol) / (tol * 1.5)).clamp(0.0, 1.0);
                p.0[3] = (p.0[3] as f32 * (0.35 + 0.65 * t)) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn export_everything() {
        let out = std::env::var("OUT").unwrap_or_default();
        if out.is_empty() {
            return;
        }
        // Imagen con fondo blanco y un círculo rojo, para quitarle el fondo.
        let mut img = image::RgbaImage::from_pixel(120, 120, image::Rgba([250, 250, 248, 255]));
        for (x, y, p) in img.enumerate_pixels_mut() {
            let d = ((x as f32 - 60.0).powi(2) + (y as f32 - 60.0).powi(2)).sqrt();
            if d < 40.0 {
                *p = image::Rgba([200, 40, 40, 255]);
            }
        }
        let clean = remove_background(&img, 40.0);
        assert_eq!(clean.get_pixel(2, 2).0[3], 0);
        assert_eq!(clean.get_pixel(60, 60).0[3], 255);
        let mut d = Doc {
            w: 400,
            h: 260,
            ..Default::default()
        };
        d.objects.push(Object::new(Kind::Image {
            src: std::sync::Arc::new(clean),
            rect: Rect::from_min_size(pos2(10.0, 10.0), Vec2::splat(180.0)),
        }));
        for (i, s) in [ShapeKind::Rect, ShapeKind::Ellipse]
            .into_iter()
            .enumerate()
        {
            let x = 200.0 + i as f32 * 48.0;
            d.objects.push(Object::new(Kind::Shape {
                shape: s,
                a: pos2(x, 20.0),
                b: pos2(x + 40.0, 70.0),
                stroke: [255, 255, 255, 255],
                width: 3.0,
                fill: Some([60, 140, 220, 255]),
                radius: 8.0,
            }));
        }
        d.objects.push(Object::new(Kind::Shape {
            shape: ShapeKind::Arrow,
            a: pos2(210.0, 110.0),
            b: pos2(380.0, 90.0),
            stroke: [255, 200, 0, 255],
            width: 5.0,
            fill: None,
            radius: 0.0,
        }));
        d.objects.push(Object::new(Kind::Stroke {
            paths: vec![StrokePath {
                points: (0..40).map(|i| pos2(200.0 + i as f32 * 4.5, 140.0 + (i as f32 * 0.4).sin() * 15.0)).collect(),
                width: 6.0,
            }],
            color: [80, 220, 120, 255],
        }));
        d.objects.push(Object::new(Kind::Text {
            text: "Hola ñandú\nsegunda línea".into(),
            family: crate::text::default_family(),
            size: 28.0,
            color: [255, 255, 255, 255],
            pos: pos2(200.0, 170.0),
            style: TextStyle {
                bold: true,
                italic: true,
                align: Align::Center,
                outline: Some(([20, 20, 20, 255], 3.0)),
                shadow: Some(Shadow {
                    color: [0, 0, 0, 200],
                    dx: 4.0,
                    dy: 4.0,
                    blur: 3.0,
                }),
                ..Default::default()
            },
        }));
        let mut big = d.clone();
        big.resize_canvas(440, 300, Vec2::new(40.0, 40.0));
        big.export().save(&out).unwrap();
    }
}
