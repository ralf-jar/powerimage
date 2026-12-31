mod browser;
mod clip;
mod doc;
mod fit_size;
mod icons;
mod marks;
mod pdf;
mod project;
mod settings;
mod text;
mod theme;

use doc::{Align, Clip, Doc, Effects, Filters, Kind, Object, Rgba, Shadow, ShapeKind, StrokePath, TextStyle};
use eframe::egui::emath::GuiRounding as _;
use eframe::egui::{self, Color32, Key, Pos2, Rect, Sense, Stroke, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Select,
    Brush,
    Clone,
    Shape(ShapeKind),
    Text,
    Crop,
}

enum Drag {
    Draw {
        id: u64,
        /// Forma que había bajo el puntero al empezar (un clic sobre ella la selecciona).
        over: Option<u64>,
    },
    Move {
        ids: Vec<u64>,
        /// Dónde se dio el clic, en pantalla: el movimiento sale de cuánto se movió el mouse,
        /// así un cambio de la vista (el área del lienzo se corre) no mueve el objeto.
        start: Pos2,
        /// Desplazamiento ya aplicado (con el imán de las guías).
        applied: Vec2,
        /// Caja visible de lo que se mueve al empezar.
        orig: Rect,
    },
    Rotate {
        id: u64,
        center: Pos2,
        start: f32,
        orig: f32,
    },
    /// Recuadro de selección (arrastrar en vacío o con Shift).
    Marquee {
        start: Pos2,
        add: bool,
    },
    /// Alt + manija de una imagen: recorte rápido.
    QuickCrop {
        id: u64,
        handle: usize,
        snapshot: Object,
    },
    ScaleGroup {
        handle: usize,
        orig: Rect,
        snapshots: Vec<Object>,
    },
    Scale {
        id: u64,
        handle: usize,
        orig: Rect,
        snapshot: Object,
    },
    Canvas {
        ex: i32,
        ey: i32,
        start: Pos2,
        orig: Doc,
        last_w: u32,
        last_h: u32,
    },
    CropHandle {
        handle: usize,
    },
    CropMove {
        last: Pos2,
    },
    Pan,
}

const HANDLES: [(f32, f32); 8] = [
    (0.0, 0.0),
    (0.5, 0.0),
    (1.0, 0.0),
    (1.0, 0.5),
    (1.0, 1.0),
    (0.5, 1.0),
    (0.0, 1.0),
    (0.0, 0.5),
];

type DialogDone = Box<dyn FnOnce(&mut App) + Send>;

const IMAGE_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];
/// Lo que acepta Abrir: imágenes, PDF de una página y proyectos.
const OPEN_EXTS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "pdf", project::EXT];

fn px_to_cm(px: u32, dpi: f32) -> f32 {
    px as f32 / dpi.max(1.0) * 2.54
}

fn cm_to_px(cm: f32, dpi: f32) -> u32 {
    (cm / 2.54 * dpi).round().clamp(1.0, 16384.0) as u32
}

fn c32(c: Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

fn rgba(c: Color32) -> Rgba {
    c.to_srgba_unmultiplied()
}

/// Formato copiado con la brocha (como en PowerPoint): todo menos el contenido y el giro.
#[derive(Clone)]
struct Format {
    filters: Filters,
    effects: Effects,
    clip: Option<Clip>,
    kind: KindFormat,
}

#[derive(Clone)]
enum KindFormat {
    None,
    Stroke { color: Rgba, width: f32 },
    Shape { stroke: Rgba, width: f32, fill: Option<Rgba>, radius: f32 },
    Text { family: String, size: f32, color: Rgba, style: TextStyle },
}

impl Format {
    fn from(o: &Object) -> Self {
        let kind = match &o.kind {
            Kind::Stroke { color, paths } => KindFormat::Stroke { color: *color, width: paths.last().map(|p| p.width).unwrap_or(6.0) },
            Kind::Shape { stroke, width, fill, radius, .. } => KindFormat::Shape { stroke: *stroke, width: *width, fill: *fill, radius: *radius },
            Kind::Text { family, size, color, style, .. } => KindFormat::Text { family: family.clone(), size: *size, color: *color, style: *style },
            _ => KindFormat::None,
        };
        Self { filters: o.filters, effects: o.effects, clip: o.is_image().then_some(o.clip), kind }
    }

    /// Pega lo que aplique al tipo de `o` (filtros siempre; lo demás si son del mismo tipo).
    fn apply(&self, o: &mut Object) {
        o.filters = self.filters;
        if !matches!(o.kind, Kind::Text { .. }) {
            o.effects = self.effects;
        }
        if let (Some(c), true) = (self.clip, o.is_image()) {
            o.clip = c;
        }
        match (&self.kind, &mut o.kind) {
            (KindFormat::Stroke { color: c, width: w }, Kind::Stroke { color, paths }) => {
                *color = *c;
                paths.iter_mut().for_each(|p| p.width = *w);
            }
            (KindFormat::Shape { stroke: s, width: w, fill: f, radius: r }, Kind::Shape { stroke, width, fill, radius, .. }) => {
                (*stroke, *width, *fill, *radius) = (*s, *w, *f, *r);
            }
            (KindFormat::Text { family: fa, size: sz, color: c, style: st }, Kind::Text { family, size, color, style, .. }) => {
                (*family, *size, *color, *style) = (fa.clone(), *sz, *c, *st);
            }
            _ => {}
        }
        o.touch();
    }
}

/// Cuentagotas compartido por todos los selectores de color.
#[derive(Default)]
struct Picker {
    /// Qué selector lo pidió.
    active: Option<&'static str>,
    result: Option<(&'static str, Color32)>,
    /// Composición congelada al activarlo, para leer colores al pasar el mouse.
    image: Option<image::RgbaImage>,
}

struct App {
    doc: Doc,
    path: Option<PathBuf>,
    /// Lienzo (`Doc::uid`) al que pertenece `path`.
    path_doc: u64,
    dirty: bool,
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    snap_key: Option<&'static str>,

    tool: Tool,
    selected: Option<u64>,
    drag: Option<Drag>,

    brush_color: Color32,
    brush_width: f32,
    stroke_color: Color32,
    stroke_width: f32,
    fill_on: bool,
    fill_color: Color32,
    radius: f32,
    text_family: String,
    text_size: f32,
    text_color: Color32,
    text_style: TextStyle,
    show_objects: bool,
    show_filters: bool,
    erase_pick: bool,
    clone_src: Option<Pos2>,
    clone_offset: Option<Vec2>,
    clone_width: f32,
    clone_hardness: f32,
    list_drag: Option<u64>,
    /// Guías de alineación visibles mientras se mueve algo: (vertical, coordenada en el lienzo).
    guides: Vec<(bool, f32)>,
    alt_down: bool,
    marquee: Option<Rect>,
    align_to_canvas: bool,
    dist_gap: f32,
    /// Brocha de formato activa (clic en otro objeto lo pega).
    format_brush: Option<Format>,
    /// El próximo trazo del pincel empieza una capa propia.
    brush_new_layer: bool,
    /// Selección múltiple (Ctrl+clic); vacía o de 2+ objetos.
    group: Vec<u64>,
    picker: Picker,
    erase_everywhere: bool,
    bg_pick: Color32,
    bg_tolerance: f32,
    font_filter: String,
    focus_text: bool,

    zoom: f32,
    pan: Vec2,
    fit_pending: bool,
    /// El usuario fijó el tamaño del lienzo: la primera imagen se acomoda en él en vez de definirlo.
    canvas_manual: bool,
    view_rect: Rect,

    tex: HashMap<u64, (u64, egui::TextureHandle, Rect)>,
    checker: Option<egui::TextureHandle>,
    pasting: Option<mpsc::Receiver<Result<Vec<image::RgbaImage>, String>>>,
    /// Lo último copiado con Ctrl+C: los objetos tal cual y la imagen que se mandó al portapapeles.
    /// Si al pegar el portapapeles sigue teniendo esa imagen, se pegan los objetos (texto editable, etc.).
    obj_clip: Option<(Vec<Object>, image::RgbaImage)>,
    /// Diálogo de archivos abierto en otro hilo: al elegir, manda lo que hay que hacer con el resultado.
    dialog: Option<mpsc::Receiver<DialogDone>>,
    /// Escalado con IA en curso: objeto + resultado.
    upscaling: Option<(u64, mpsc::Receiver<Result<image::RgbaImage, String>>)>,
    upscale_factor: f32,
    settings: settings::Settings,
    show_watermarks: bool,
    /// Modo visor: al abrir una imagen directamente, solo la barra de arriba (Editar + zoom).
    viewer: bool,
    browser: browser::Browser,
    ctx_slot: std::sync::Arc<std::sync::Mutex<Option<egui::Context>>>,
    wm_thumbs: HashMap<PathBuf, egui::TextureHandle>,
    mark_thumbs: HashMap<u64, egui::TextureHandle>,
    /// Qué mostraba el panel derecho en el cuadro anterior (ver `panels`).
    side_key: (Option<u64>, usize, Option<Tool>),
    status: String,
    last_press: (f64, Pos2),
    crop: Option<Rect>,
    now: f64,

    theme: theme::Palette,
    watcher: theme::Watcher,
    icons: Option<icons::Icons>,
}

impl App {
    fn new(path: Option<PathBuf>) -> Self {
        let ctx_slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let mut app = Self {
            doc: Doc::default(),
            path: None,
            path_doc: 0,
            dirty: false,
            undo: vec![],
            redo: vec![],
            snap_key: None,
            tool: Tool::Select,
            selected: None,
            drag: None,
            brush_color: Color32::from_rgb(230, 60, 60),
            brush_width: 6.0,
            stroke_color: Color32::from_rgb(230, 60, 60),
            stroke_width: 4.0,
            fill_on: false,
            fill_color: Color32::from_rgb(255, 210, 80),
            radius: 0.0,
            text_family: text::default_family(),
            text_size: 32.0,
            text_color: Color32::WHITE,
            text_style: TextStyle::default(),
            show_objects: false,
            show_filters: false,
            erase_pick: false,
            clone_src: None,
            clone_offset: None,
            clone_width: 30.0,
            clone_hardness: 0.6,
            list_drag: None,
            guides: vec![],
            alt_down: false,
            marquee: None,
            align_to_canvas: false,
            dist_gap: 20.0,
            format_brush: None,
            brush_new_layer: false,
            group: vec![],
            picker: Picker::default(),
            erase_everywhere: false,
            bg_pick: Color32::WHITE,
            bg_tolerance: 20.0,
            font_filter: String::new(),
            focus_text: false,
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit_pending: true,
            canvas_manual: false,
            view_rect: Rect::NOTHING,
            tex: HashMap::new(),
            checker: None,
            pasting: None,
            obj_clip: None,
            dialog: None,
            upscaling: None,
            upscale_factor: 1.5,
            settings: settings::Settings::load(),
            show_watermarks: false,
            viewer: false,
            browser: browser::Browser::new(ctx_slot.clone()),
            ctx_slot,
            wm_thumbs: HashMap::new(),
            mark_thumbs: HashMap::new(),
            side_key: (None, 0, None),
            last_press: (0.0, Pos2::ZERO),
            crop: None,
            now: 0.0,
            status: "Ctrl+V pega una imagen: la primera define el lienzo, las siguientes se acomodan dentro".into(),
            theme: Default::default(),
            watcher: theme::Watcher::new(),
            icons: None,
        };
        if let Some(p) = path {
            app.open_path(p);
        }
        app
    }

    // ---------- historial ----------

    fn snapshot(&mut self) {
        self.undo.push(self.doc.clone());
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
        self.snap_key = None;
    }

    /// Un solo paso de deshacer para una edición continua (arrastrar un slider, escribir).
    fn snapshot_once(&mut self, key: &'static str) {
        if self.snap_key != Some(key) {
            self.snapshot();
            self.snap_key = Some(key);
        }
    }

    fn undo(&mut self) {
        if let Some(d) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.doc, d));
            self.after_history();
        }
    }

    fn redo(&mut self) {
        if let Some(d) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.doc, d));
            self.after_history();
        }
    }

    fn after_history(&mut self) {
        self.snap_key = None;
        self.dirty = true;
        // Las revisiones pueden repetirse entre versiones: se rearman todas las texturas.
        self.tex.clear();
        // Deshacer regresó a un lienzo anterior: Guardar no debe pisar el archivo del otro.
        if self.doc.uid != self.path_doc {
            self.path = None;
        }
        if self.selected.is_some_and(|id| self.obj(id).is_none()) {
            self.selected = None;
        }
    }

    // ---------- objetos ----------

    fn obj(&self, id: u64) -> Option<&Object> {
        self.doc.objects.iter().find(|o| o.id == id)
    }

    fn obj_mut(&mut self, id: u64) -> Option<&mut Object> {
        self.doc.objects.iter_mut().find(|o| o.id == id)
    }

    fn hit_at(&self, p: Pos2) -> Option<u64> {
        let tol = 4.0 / self.zoom;
        self.doc
            .objects
            .iter()
            .rev()
            .find(|o| !o.locked && o.hit(p, tol))
            .map(|o| o.id)
    }

    /// Cambiar a una herramienta de dibujo suelta lo seleccionado, para dibujar encima sin agarrarlo.
    fn set_tool(&mut self, t: Tool) {
        self.erase_pick = false;
        if t != Tool::Select {
            self.group.clear();
        }
        if t == Tool::Crop {
            if self.selected.is_none() {
                self.selected = self
                    .doc
                    .objects
                    .iter()
                    .rev()
                    .find(|o| o.is_image())
                    .map(|o| o.id);
            }
        } else if t != Tool::Select {
            self.selected = None;
        }
        self.tool = t;
        if t == Tool::Crop {
            self.reset_crop();
        } else {
            self.crop = None;
        }
    }

    /// El recuadro de recorte arranca del tamaño completo del objeto elegido. Va en el marco del
    /// objeto sin girar (como `bounds`); en pantalla se dibuja girado con él.
    fn reset_crop(&mut self) {
        self.crop = self.selected_obj().map(|o| o.bounds());
    }

    /// Tamaño de un pixel de la imagen original en el lienzo (1 para lo que no es imagen).
    fn source_px(&self) -> Vec2 {
        match self.selected_obj().map(|o| &o.kind) {
            Some(Kind::Image { src, rect }) => Vec2::new(
                rect.width() / src.width() as f32,
                rect.height() / src.height() as f32,
            ),
            _ => Vec2::splat(1.0),
        }
    }

    /// Giro del recuadro de recorte en pantalla: centro y ángulo del objeto elegido.
    fn crop_turn(&self) -> (Pos2, f32) {
        self.selected_obj().map_or((Pos2::ZERO, 0.0), |o| (self.to_screen(o.bounds().center()), o.rotation))
    }

    /// Punto del lienzo en el marco sin girar del objeto elegido.
    fn crop_local(&self, p: Pos2) -> Pos2 {
        self.selected_obj().map_or(p, |o| o.to_local(p))
    }

    /// Manijas del recorte en pantalla, sin girar (ver `crop_turn`).
    fn crop_handle_rects(&self) -> Vec<(usize, Rect)> {
        let Some(c) = self.crop else { return vec![] };
        let s = self.rect_to_screen(c);
        HANDLES
            .iter()
            .enumerate()
            .map(|(i, (fx, fy))| {
                let size = if i % 2 == 0 {
                    Vec2::splat(14.0)
                } else if *fx == 0.5 {
                    Vec2::new(22.0, 10.0)
                } else {
                    Vec2::new(10.0, 22.0)
                };
                (
                    i,
                    Rect::from_center_size(
                        Pos2::new(s.min.x + s.width() * fx, s.min.y + s.height() * fy),
                        size,
                    ),
                )
            })
            .collect()
    }

    fn select(&mut self, id: u64) {
        if self.selected != Some(id) {
            self.erase_pick = false;
        }
        self.selected = Some(id);
        self.tool = Tool::Select;
        self.drag = None;
    }

    fn selected_obj(&self) -> Option<&Object> {
        self.selected.and_then(|id| self.obj(id))
    }

    fn is_group(&self) -> bool {
        self.group.len() > 1
    }

    /// Lo seleccionado: el grupo completo o el objeto suelto.
    fn sel_ids(&self) -> Vec<u64> {
        if self.is_group() {
            self.group.clone()
        } else {
            self.selected.into_iter().collect()
        }
    }

    fn group_bounds(&self) -> Option<Rect> {
        self.sel_ids()
            .iter()
            .filter_map(|id| self.obj(*id))
            .map(|o| o.bounds())
            .reduce(|a, b| a.union(b))
    }

    /// Mantiene el grupo coherente: sin objetos borrados y con el seleccionado adentro.
    fn sync_group(&mut self) {
        let alive: Vec<u64> = self
            .group
            .iter()
            .copied()
            .filter(|id| self.obj(*id).is_some())
            .collect();
        self.group = alive;
        if self.group.len() < 2 || !self.selected.is_some_and(|s| self.group.contains(&s)) {
            self.group.clear();
        }
    }

    /// Ctrl+clic: agrega o quita un objeto de la selección.
    fn toggle_in_selection(&mut self, id: u64) {
        let mut set = self.sel_ids();
        if let Some(i) = set.iter().position(|x| *x == id) {
            set.remove(i);
        } else {
            set.push(id);
        }
        self.selected = set.last().copied();
        self.group = if set.len() > 1 { set } else { vec![] };
        self.tool = Tool::Select;
        self.erase_pick = false;
    }

    fn delete_selected(&mut self) {
        let ids = self.sel_ids();
        if !ids.is_empty() {
            self.snapshot();
            self.doc.objects.retain(|o| !ids.contains(&o.id));
            self.selected = None;
            self.group.clear();
        }
    }

    fn paste_format_to_selection(&mut self) {
        let Some(f) = self.format_brush.clone() else { return };
        let ids = self.sel_ids();
        if ids.is_empty() {
            return;
        }
        self.snapshot();
        for id in ids {
            if let Some(o) = self.obj_mut(id) {
                f.apply(o);
            }
        }
    }

    /// Caja visible de un objeto (con giro, la que lo contiene).
    fn visual_box(o: &Object) -> Rect {
        let b = o.bounds();
        if o.rotation == 0.0 { b } else { doc::rotated_aabb(b, b.center(), o.rotation) }
    }

    fn start_move(&self, ids: Vec<u64>, p: Pos2) -> Drag {
        let ids: Vec<u64> = ids.into_iter().filter(|id| self.obj(*id).is_some_and(|o| !o.locked)).collect();
        let orig = ids.iter().filter_map(|id| self.obj(*id)).map(Self::visual_box).reduce(|a, b| a.union(b)).unwrap_or(Rect::NOTHING);
        Drag::Move { ids, start: self.to_screen(p), applied: Vec2::ZERO, orig }
    }

    /// Imán de alineación (como en PowerPoint): orillas y centro de `b` contra los del lienzo y
    /// los de los demás objetos. Devuelve el ajuste y las guías que hay que mostrar.
    fn snap_box(&self, b: Rect, moving: &[u64]) -> (Vec2, Vec<(bool, f32)>) {
        let thr = 6.0 / self.zoom;
        let (w, h) = (self.doc.w as f32, self.doc.h as f32);
        let mut xs = vec![0.0, w / 2.0, w];
        let mut ys = vec![0.0, h / 2.0, h];
        for o in self.doc.objects.iter().filter(|o| !moving.contains(&o.id)) {
            let r = Self::visual_box(o);
            xs.extend([r.min.x, r.center().x, r.max.x]);
            ys.extend([r.min.y, r.center().y, r.max.y]);
        }
        let best = |mine: [f32; 3], targets: &[f32]| -> Option<(f32, f32)> {
            let mut best: Option<(f32, f32)> = None;
            for m in mine {
                for t in targets {
                    let d = t - m;
                    if d.abs() <= thr && best.is_none_or(|(bd, _)| d.abs() < bd.abs()) {
                        best = Some((d, *t));
                    }
                }
            }
            best
        };
        let mut adj = Vec2::ZERO;
        let mut guides = vec![];
        if let Some((d, _)) = best([b.min.x, b.center().x, b.max.x], &xs) {
            adj.x = d;
        }
        if let Some((d, _)) = best([b.min.y, b.center().y, b.max.y], &ys) {
            adj.y = d;
        }
        // Todas las líneas que coinciden después del ajuste (puede ser más de una).
        let s = b.translate(adj);
        for m in [s.min.x, s.center().x, s.max.x] {
            if xs.iter().any(|t| (t - m).abs() < 0.01) {
                guides.push((true, m));
            }
        }
        for m in [s.min.y, s.center().y, s.max.y] {
            if ys.iter().any(|t| (t - m).abs() < 0.01) {
                guides.push((false, m));
            }
        }
        (adj, guides)
    }

    /// Alinea lo seleccionado: 0 izq., 1 centro, 2 der., 3 arriba, 4 en medio, 5 abajo.
    /// Respecto a la caja de la selección o al lienzo (`align_to_canvas`).
    fn align(&mut self, op: u8) {
        let ids: Vec<u64> = self.sel_ids().into_iter().filter(|id| self.obj(*id).is_some_and(|o| !o.locked)).collect();
        let boxes: Vec<(u64, Rect)> = ids.iter().filter_map(|id| self.obj(*id)).map(|o| (o.id, Self::visual_box(o))).collect();
        if boxes.is_empty() {
            return;
        }
        let r = if self.align_to_canvas {
            Rect::from_min_size(Pos2::ZERO, Vec2::new(self.doc.w as f32, self.doc.h as f32))
        } else {
            boxes.iter().map(|(_, b)| *b).reduce(|a, b| a.union(b)).unwrap()
        };
        self.snapshot();
        for (id, b) in boxes {
            let d = match op {
                0 => Vec2::new(r.min.x - b.min.x, 0.0),
                1 => Vec2::new(r.center().x - b.center().x, 0.0),
                2 => Vec2::new(r.max.x - b.max.x, 0.0),
                3 => Vec2::new(0.0, r.min.y - b.min.y),
                4 => Vec2::new(0.0, r.center().y - b.center().y),
                _ => Vec2::new(0.0, r.max.y - b.max.y),
            };
            if let Some(o) = self.obj_mut(id) {
                o.translate(d);
            }
        }
    }

    /// Reparte lo seleccionado en horizontal o vertical. `gap = None`: espacios iguales entre el
    /// primero y el último (no se mueven); `Some(px)`: ese espacio fijo, a partir del primero.
    fn distribute(&mut self, horizontal: bool, gap: Option<f32>) {
        let mut boxes: Vec<(u64, Rect)> = self.sel_ids().iter().filter_map(|id| self.obj(*id)).filter(|o| !o.locked).map(|o| (o.id, Self::visual_box(o))).collect();
        if boxes.len() < 2 || (gap.is_none() && boxes.len() < 3) {
            return;
        }
        let key = |b: &Rect| if horizontal { b.center().x } else { b.center().y };
        boxes.sort_by(|a, b| key(&a.1).total_cmp(&key(&b.1)));
        let span = |b: &Rect| if horizontal { (b.min.x, b.max.x) } else { (b.min.y, b.max.y) };
        let lo = span(&boxes[0].1).0;
        let total: f32 = boxes.iter().map(|(_, b)| span(b).1 - span(b).0).sum();
        let last = span(&boxes[boxes.len() - 1].1).1;
        let g = gap.unwrap_or((last - lo - total) / (boxes.len() - 1) as f32);
        self.snapshot();
        let mut cursor = lo;
        for (id, b) in boxes {
            let (start, end) = span(&b);
            let d = cursor - start;
            let v = if horizontal { Vec2::new(d, 0.0) } else { Vec2::new(0.0, d) };
            if let Some(o) = self.obj_mut(id) {
                o.translate(v);
            }
            cursor += end - start + g;
        }
    }

    fn toggle_lock(&mut self, id: u64) {
        self.snapshot();
        if let Some(o) = self.obj_mut(id) {
            o.locked = !o.locked;
            let locked = o.locked;
            self.status = if locked { "Capa bloqueada: los clics la atraviesan (desbloquéala desde Objetos)".into() } else { "Capa desbloqueada".into() };
        }
    }

    /// Sube (+1, hacia el frente) o baja (-1) una capa.
    fn move_layer(&mut self, id: u64, d: i32) {
        let Some(i) = self.doc.objects.iter().position(|o| o.id == id) else {
            return;
        };
        let j = i as i32 + d;
        if j < 0 || j as usize >= self.doc.objects.len() {
            return;
        }
        self.snapshot();
        self.doc.objects.swap(i, j as usize);
    }

    fn reorder(&mut self, front: bool) {
        let Some(id) = self.selected else { return };
        let Some(i) = self.doc.objects.iter().position(|o| o.id == id) else {
            return;
        };
        self.snapshot();
        let o = self.doc.objects.remove(i);
        if front {
            self.doc.objects.push(o);
        } else {
            self.doc.objects.insert(0, o);
        }
    }

    fn add_image(&mut self, img: image::RgbaImage) {
        let (iw, ih) = img.dimensions();
        self.snapshot();
        let empty = self.doc.objects.is_empty();
        let first = empty && !self.canvas_manual;
        let (cw, ch) = if first {
            (iw as f32, ih as f32)
        } else {
            (self.doc.w as f32, self.doc.h as f32)
        };
        // La primera imagen define el lienzo; las siguientes son capas que se encogen
        // (parejo, sin deformar) hasta caber en él.
        let scale = if first {
            1.0
        } else {
            (cw / iw as f32).min(ch / ih as f32).min(1.0)
        };
        let size = Vec2::new(iw as f32 * scale, ih as f32 * scale);
        if first {
            self.doc.w = iw;
            self.doc.h = ih;
            self.fit_pending = true;
        }
        let min = Pos2::new(((cw - size.x) / 2.0).round(), ((ch - size.y) / 2.0).round());
        let o = Object::new(Kind::Image {
            src: std::sync::Arc::new(img),
            rect: Rect::from_min_size(min, size),
        });
        self.selected = Some(o.id);
        self.doc.objects.push(o);
        self.tool = Tool::Select;
        self.crop = None;
        self.status = if first {
            format!("Imagen de {iw}×{ih} px · el lienzo toma su tamaño")
        } else if empty {
            format!("Imagen de {iw}×{ih} px acomodada en el lienzo de {}×{} px", self.doc.w, self.doc.h)
        } else if scale < 1.0 {
            format!(
                "Capa de {iw}×{ih} px reducida al {:.0} % para caber en el lienzo",
                scale * 100.0
            )
        } else {
            format!("Capa de {iw}×{ih} px")
        };
    }

    fn new_doc(&mut self) {
        self.snapshot();
        self.doc = Doc::default();
        self.canvas_manual = false;
        self.selected = None;
        self.path = None;
        self.fit_pending = true;
        self.tex.clear();
    }

    /// Un PDF de una página se vuelve un lienzo nuevo con el tamaño de la página (lo que hubiera
    /// se recupera con deshacer). Sin ruta: guardar pregunta dónde, para no pisar el original.
    fn open_pdf(&mut self, p: &std::path::Path) {
        let dpi = self.settings.dpi;
        let img = match pdf::read(p, dpi) {
            Ok(img) => img,
            Err(e) => {
                self.status = format!("No se pudo abrir {}: {e}", p.display());
                return;
            }
        };
        let was_empty = self.doc.objects.is_empty();
        let (w, h) = img.dimensions();
        self.new_doc();
        let o = Object::new(Kind::Image {
            src: std::sync::Arc::new(img),
            rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32)),
        });
        self.doc.w = w;
        self.doc.h = h;
        self.selected = Some(o.id);
        self.doc.objects.push(o);
        self.tool = Tool::Select;
        self.crop = None;
        // El formato es el del PDF aunque después se borre la página y se pegue otra cosa.
        self.canvas_manual = true;
        if was_empty {
            self.undo.clear();
            self.dirty = false;
        }
        self.status = format!("PDF de {:.2} × {:.2} cm a {dpi:.0} ppp ({w}×{h} px)", px_to_cm(w, dpi), px_to_cm(h, dpi));
    }

    /// Un proyecto reemplaza el lienzo (lo que hubiera se recupera con deshacer) y Guardar lo actualiza.
    fn open_project(&mut self, p: PathBuf) {
        let (doc, manual) = match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|d| project::decode(&d)) {
            Ok(r) => r,
            Err(e) => {
                self.status = format!("No se pudo abrir {}: {e}", p.display());
                return;
            }
        };
        let was_empty = self.doc.objects.is_empty();
        self.new_doc();
        self.doc = doc;
        self.canvas_manual = manual;
        self.group.clear();
        self.tool = Tool::Select;
        self.crop = None;
        self.viewer = false;
        if was_empty {
            self.undo.clear();
        }
        self.status = format!("Proyecto de {}×{} px con {} capas", self.doc.w, self.doc.h, self.doc.objects.len());
        self.set_path(p);
    }

    /// El archivo en el que guarda Ctrl+S, ya igual al lienzo.
    fn set_path(&mut self, p: PathBuf) {
        self.path = Some(p);
        self.path_doc = self.doc.uid;
        self.dirty = false;
    }

    fn open_path(&mut self, p: PathBuf) {
        if project::is_project(&p) {
            return self.open_project(p);
        }
        if pdf::is_pdf(&p) {
            return self.open_pdf(&p);
        }
        match image::open(&p) {
            Ok(img) => {
                let was_empty = self.doc.objects.is_empty();
                self.add_image(img.to_rgba8());
                if was_empty {
                    self.set_path(p.with_extension("png"));
                    self.undo.clear();
                }
            }
            Err(e) => self.status = format!("No se pudo abrir {}: {e}", p.display()),
        }
    }

    fn start_paste(&mut self, ctx: &egui::Context) {
        if self.pasting.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(clip::paste_images());
            ctx.request_repaint();
        });
        self.pasting = Some(rx);
        self.status = "Pegando…".into();
    }

    /// Abre un diálogo de archivos sin congelar la ventana: `ask` corre en otro hilo (si corriera
    /// en este, la ventana dejaría de responder y Hyprland avisaría que la app no responde) y
    /// `done` se aplica en el siguiente cuadro. Un solo diálogo a la vez.
    fn run_dialog<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        ask: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        if self.dialog.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = ask();
            let _ = tx.send(Box::new(move |app: &mut App| done(app, r)) as DialogDone);
            ctx.request_repaint();
        });
        self.dialog = Some(rx);
    }

    fn poll_dialog(&mut self) {
        let Some(rx) = &self.dialog else { return };
        match rx.try_recv() {
            Ok(done) => {
                self.dialog = None;
                done(self);
            }
            Err(mpsc::TryRecvError::Disconnected) => self.dialog = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn pick_files(ctx: &egui::Context, app: &mut App, filter: &'static str, exts: &'static [&'static str], done: impl FnOnce(&mut App, Vec<PathBuf>) + Send + 'static) {
        app.run_dialog(
            ctx,
            move || {
                pollster::block_on(rfd::AsyncFileDialog::new().add_filter(filter, exts).pick_files())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|h| h.path().to_path_buf())
                    .collect()
            },
            done,
        );
    }

    fn poll_paste(&mut self) {
        let Some(rx) = &self.pasting else { return };
        let Ok(res) = rx.try_recv() else { return };
        self.pasting = None;
        match res {
            Ok(imgs) => {
                if let ([img], Some((objs, copied))) = (imgs.as_slice(), &self.obj_clip) {
                    if img.dimensions() == copied.dimensions() && img.as_raw() == copied.as_raw() {
                        let objs = objs.clone();
                        self.paste_objects(&objs);
                        return;
                    }
                }
                imgs.into_iter().for_each(|i| self.add_image(i))
            }
            Err(e) => self.status = e,
        }
    }

    /// Pega copias de los objetos 10 px más allá; cada pegado siguiente avanza otros 10.
    fn paste_objects(&mut self, objs: &[Object]) {
        if objs.is_empty() {
            return;
        }
        self.snapshot();
        let mut ids = vec![];
        for o in objs {
            let mut o = o.duplicate();
            o.translate(Vec2::splat(10.0));
            ids.push(o.id);
            self.doc.objects.push(o);
        }
        if let Some((clip, _)) = &mut self.obj_clip {
            clip.iter_mut().for_each(|o| o.translate(Vec2::splat(10.0)));
        }
        self.selected = ids.last().copied();
        self.group = if ids.len() > 1 { ids } else { vec![] };
        self.tool = Tool::Select;
        self.status = "Pegado".into();
    }

    /// Copia la imagen completa.
    /// Escala la imagen elegida con Real-ESRGAN (el mismo programa y modelo que la acción
    /// "Escalar imagen con IA" de Thunar): siempre x4 y, si se pidió menos, reducida.
    fn start_upscale(&mut self, ctx: &egui::Context) {
        if self.upscaling.is_some() {
            return;
        }
        let Some((id, src)) = self.selected_obj().and_then(|o| match &o.kind {
            Kind::Image { src, .. } => Some((o.id, src.clone())),
            _ => None,
        }) else {
            return;
        };
        let factor = self.upscale_factor;
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<image::RgbaImage, String> {
                let dir = std::env::temp_dir().join(format!("powerimage-upscale-{}-{id}", std::process::id()));
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let (inp, out) = (dir.join("in.png"), dir.join("x4.png"));
                src.save(&inp).map_err(|e| e.to_string())?;
                let status = std::process::Command::new("realesrgan-ncnn-vulkan")
                    .arg("-i")
                    .arg(&inp)
                    .arg("-o")
                    .arg(&out)
                    .args(["-n", "realesrgan-x4plus"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map_err(|_| "Falta realesrgan-ncnn-vulkan".to_string())?;
                let result = if status.success() { image::open(&out).map(|i| i.to_rgba8()).map_err(|e| e.to_string()) } else { Err("Real-ESRGAN falló".into()) };
                let _ = std::fs::remove_dir_all(&dir);
                let x4 = result?;
                Ok(if factor < 4.0 {
                    let scaled = |v: u32| (v as f32 * factor).round() as u32;
                    image::imageops::resize(&x4, scaled(src.width()), scaled(src.height()), image::imageops::FilterType::Lanczos3)
                } else {
                    x4
                })
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
        self.upscaling = Some((id, rx));
        self.status = format!("Escalando x{factor} con IA…");
    }

    fn poll_upscale(&mut self) {
        let Some((id, rx)) = &self.upscaling else { return };
        let Ok(res) = rx.try_recv() else { return };
        let id = *id;
        self.upscaling = None;
        match res {
            Ok(img) => {
                let (w, h) = img.dimensions();
                if self.obj(id).is_some() {
                    self.snapshot();
                    if let Some(o) = self.obj_mut(id) {
                        if let Kind::Image { src, .. } = &mut o.kind {
                            *src = std::sync::Arc::new(img);
                        }
                        o.touch();
                    }
                    self.status = format!("Escalada a {w}×{h} px («Tamaño original» la muestra completa)");
                }
            }
            Err(e) => self.status = e,
        }
    }

    fn copy(&mut self) {
        self.obj_clip = None;
        let img = self.doc.export();
        self.status = match clip::copy_image(&img) {
            Ok(()) => format!("Imagen de {}×{} copiada", img.width(), img.height()),
            Err(e) => e,
        };
    }

    /// Ctrl+C: solo el objeto elegido; sin selección, todo.
    fn copy_shortcut(&mut self) {
        if let (true, Some(p)) = (self.browser.focus, self.browser.selected.clone()) {
            self.obj_clip = None;
            self.status = match image::open(&p) {
                Ok(img) => match clip::copy_image(&img.to_rgba8()) {
                    Ok(()) => format!("Copiada: {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                    Err(e) => e,
                },
                Err(e) => format!("No se pudo abrir: {e}"),
            };
            return;
        }
        let objs: Vec<&Object> = self
            .sel_ids()
            .iter()
            .filter_map(|id| self.obj(*id))
            .collect();
        let Some(img) = (!objs.is_empty())
            .then(|| self.doc.export_objects(&objs))
            .flatten()
        else {
            self.copy();
            return;
        };
        let objs: Vec<Object> = objs.into_iter().cloned().collect();
        let res = clip::copy_image(&img);
        self.obj_clip = res.is_ok().then(|| (objs, img.clone()));
        self.status = match res {
            Ok(()) => format!(
                "Objeto de {}×{} copiado (el botón de arriba copia todo)",
                img.width(),
                img.height()
            ),
            Err(e) => e,
        };
    }

    fn save_to(&mut self, p: PathBuf) {
        let pdf = pdf::is_pdf(&p);
        let to_project = project::is_project(&p);
        let res = if to_project {
            project::encode(&self.doc, self.canvas_manual).and_then(|b| fit_size::write(&p, &b))
        } else if pdf {
            pdf::write(&p, &self.doc.export(), self.settings.dpi).map_err(|e| e.to_string())
        } else {
            self.doc.export().save(&p).map_err(|e| e.to_string())
        };
        match res {
            Ok(()) => {
                // Sacar una imagen de un proyecto no lo reemplaza: Ctrl+S sigue guardando las capas.
                if !to_project && self.path.as_deref().is_some_and(project::is_project) {
                    self.status = format!("Exportado: {} (Ctrl+S sigue guardando el proyecto)", p.display());
                    return;
                }
                self.status = format!("Guardado: {}", p.display());
                self.set_path(p);
            }
            Err(e) => self.status = format!("No se pudo guardar: {e}"),
        }
    }

    fn save(&mut self, ctx: &egui::Context, ask: bool) {
        if let (Some(p), false) = (self.path.clone(), ask) {
            self.save_to(p);
            return;
        }
        self.run_dialog(
            ctx,
            || {
                let dir = user_dir("PICTURES");
                let mut d = rfd::AsyncFileDialog::new()
                    .add_filter("PNG", &["png"])
                    .add_filter("PDF (tamaño de impresión)", &["pdf"])
                    .set_file_name("imagen.png");
                if let Some(dir) = dir {
                    d = d.set_directory(dir);
                }
                pollster::block_on(d.save_file()).map(|h| h.path().to_path_buf())
            },
            |app, p| {
                if let Some(mut p) = p {
                    if p.extension().is_none() {
                        p.set_extension("png");
                    }
                    app.save_to(p);
                }
            },
        );
    }

    /// Guarda junto al original con otro nombre y sigue trabajando en la copia: el original ya no
    /// se toca. Sin archivo abierto no hay original, así que pregunta dónde.
    fn save_copy(&mut self, ctx: &egui::Context) {
        match self.path.as_deref().map(copy_name) {
            Some(p) => self.save_to(p),
            None => self.save(ctx, true),
        }
    }

    /// Proyecto editable (.powerimage) con todas las capas. Desde ahí Ctrl+S guarda el proyecto.
    fn save_project(&mut self, ctx: &egui::Context) {
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "proyecto".into());
        let dir = self.path.as_ref().and_then(|p| p.parent()).filter(|d| d.is_dir()).map(|d| d.to_path_buf()).or_else(|| user_dir("PICTURES"));
        self.run_dialog(
            ctx,
            move || {
                let mut d = rfd::AsyncFileDialog::new()
                    .add_filter("Proyecto de PowerImage", &[project::EXT])
                    .set_file_name(format!("{name}.{}", project::EXT));
                if let Some(dir) = dir {
                    d = d.set_directory(dir);
                }
                pollster::block_on(d.save_file()).map(|h| h.path().to_path_buf())
            },
            |app, p| {
                let Some(mut p) = p else { return };
                if !project::is_project(&p) {
                    let mut name = p.into_os_string();
                    name.push(format!(".{}", project::EXT));
                    p = name.into();
                }
                app.save_to(p);
            },
        );
    }

    /// Copia PNG o JPEG que no pasa del peso máximo, reducida solo lo necesario. No cambia el lienzo
    /// ni el archivo abierto. Todo corre en el hilo del diálogo: codificar varias veces tarda.
    fn save_under_limit(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() {
            return;
        }
        let kb = self.settings.max_kb;
        let max = kb as usize * 1000;
        let img = self.doc.export();
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "imagen".into());
        let dir = self.path.as_ref().and_then(|p| p.parent()).filter(|d| d.is_dir()).map(|d| d.to_path_buf()).or_else(|| user_dir("PICTURES"));
        self.status = format!("Preparando copia de máximo {kb} KB…");
        self.run_dialog(
            ctx,
            move || -> Option<Result<String, String>> {
                let format = fit_size::suggest(&img, max);
                let filters = [("PNG", &["png"][..]), ("JPEG", &["jpg", "jpeg"][..])];
                let mut d = rfd::AsyncFileDialog::new().set_file_name(format!("{stem}-{kb}kb.{}", format.ext()));
                // Primero el formato sugerido: es el que queda elegido en el diálogo.
                let first = (format == fit_size::Format::Jpeg) as usize;
                for (name, exts) in [filters[first], filters[1 - first]] {
                    d = d.add_filter(name, exts);
                }
                if let Some(dir) = dir {
                    d = d.set_directory(dir);
                }
                let mut p = pollster::block_on(d.save_file())?.path().to_path_buf();
                let format = fit_size::Format::from_path(&p).unwrap_or_else(|| {
                    let mut name = p.as_os_str().to_owned();
                    name.push(format!(".{}", format.ext()));
                    p = name.into();
                    format
                });
                Some(fit_size::fit(&img, format, max).and_then(|f| {
                    fit_size::write(&p, &f.bytes)?;
                    let kb = f.bytes.len().div_ceil(1000);
                    Ok(format!("Copia de {}×{} px y {kb} KB: {}", f.w, f.h, p.display()))
                }))
            },
            |app, res| {
                app.status = match res {
                    Some(Ok(s)) => s,
                    Some(Err(e)) => format!("No se pudo guardar la copia: {e}"),
                    None => String::new(),
                }
            },
        );
    }

    /// PDF al tamaño de impresión de la tarjeta Lienzo (siempre .pdf, sin depender del nombre).
    fn export_pdf(&mut self, ctx: &egui::Context) {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| format!("{}.pdf", s.to_string_lossy()))
            .unwrap_or_else(|| "imagen.pdf".into());
        self.run_dialog(
            ctx,
            move || {
                let dir = user_dir("DOCUMENTS");
                let mut d = rfd::AsyncFileDialog::new().add_filter("PDF", &["pdf"]).set_file_name(name);
                if let Some(dir) = dir {
                    d = d.set_directory(dir);
                }
                pollster::block_on(d.save_file()).map(|h| h.path().to_path_buf())
            },
            |app, p| {
                let Some(p) = p.map(|p| p.with_extension("pdf")) else { return };
                let (w, h) = (px_to_cm(app.doc.w, app.settings.dpi), px_to_cm(app.doc.h, app.settings.dpi));
                app.status = match pdf::write(&p, &app.doc.export(), app.settings.dpi) {
                    Ok(()) => format!("PDF de {w:.2} × {h:.2} cm: {}", p.display()),
                    Err(e) => format!("No se pudo exportar el PDF: {e}"),
                };
            },
        );
    }

    fn remove_background(&mut self) {
        let Some(id) = self.selected else { return };
        let tol = self.bg_tolerance;
        let Some(Kind::Image { src, .. }) = self.obj(id).map(|o| o.kind.clone()) else {
            return;
        };
        self.snapshot();
        let out = doc::remove_background(&src, tol);
        if let Some(o) = self.obj_mut(id) {
            if let Kind::Image { src, .. } = &mut o.kind {
                *src = std::sync::Arc::new(out);
            }
            o.touch();
        }
        self.status =
            "Fondo quitado (si quedó de más o de menos, deshaz y mueve la tolerancia)".into();
    }

    /// Recorta el objeto elegido al recuadro. Formas y texto se vuelven imagen.
    /// Recorta `src` (mostrada en `rect`) al recuadro `c` del lienzo, en pixeles originales.
    /// Devuelve la imagen nueva y dónde va, o None si no queda nada o no cambia.
    fn crop_pixels(src: &image::RgbaImage, rect: Rect, c: Rect) -> Option<(image::RgbaImage, Rect)> {
        let (sx, sy) = (src.width() as f32 / rect.width(), src.height() as f32 / rect.height());
        let fx = |v: f32| ((v - rect.min.x) * sx).round().clamp(0.0, src.width() as f32) as u32;
        let fy = |v: f32| ((v - rect.min.y) * sy).round().clamp(0.0, src.height() as f32) as u32;
        let (x0, y0, x1, y1) = (fx(c.min.x), fy(c.min.y), fx(c.max.x), fy(c.max.y));
        if x1 <= x0 || y1 <= y0 || (x0, y0, x1, y1) == (0, 0, src.width(), src.height()) {
            return None;
        }
        let cropped = image::imageops::crop_imm(src, x0, y0, x1 - x0, y1 - y0).to_image();
        let new_rect = Rect::from_min_max(
            Pos2::new(rect.min.x + x0 as f32 / sx, rect.min.y + y0 as f32 / sy),
            Pos2::new(rect.min.x + x1 as f32 / sx, rect.min.y + y1 as f32 / sy),
        );
        Some((cropped, new_rect))
    }

    fn apply_crop(&mut self) {
        let (Some(c), Some(id)) = (self.crop.take(), self.selected) else {
            return;
        };
        let Some(o) = self.obj(id).cloned() else {
            return;
        };
        let (src, rect) = match &o.kind {
            Kind::Image { src, rect } => (src.clone(), *rect),
            _ => match o.render_raw() {
                Some((pix, r)) => (std::sync::Arc::new(doc::pixmap_to_image(&pix)), r),
                None => return,
            },
        };
        // Recuadro en pixeles de la imagen original.
        let (sx, sy) = (
            src.width() as f32 / rect.width(),
            src.height() as f32 / rect.height(),
        );
        let x0 = ((c.min.x - rect.min.x) * sx)
            .round()
            .clamp(0.0, src.width() as f32) as u32;
        let y0 = ((c.min.y - rect.min.y) * sy)
            .round()
            .clamp(0.0, src.height() as f32) as u32;
        let x1 = ((c.max.x - rect.min.x) * sx)
            .round()
            .clamp(0.0, src.width() as f32) as u32;
        let y1 = ((c.max.y - rect.min.y) * sy)
            .round()
            .clamp(0.0, src.height() as f32) as u32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        if (x0, y0, x1, y1) == (0, 0, src.width(), src.height()) && o.is_image() {
            self.tool = Tool::Select;
            return;
        }
        let cropped = image::imageops::crop_imm(src.as_ref(), x0, y0, x1 - x0, y1 - y0).to_image();
        let new_rect = Rect::from_min_max(
            Pos2::new(rect.min.x + x0 as f32 / sx, rect.min.y + y0 as f32 / sy),
            Pos2::new(rect.min.x + x1 as f32 / sx, rect.min.y + y1 as f32 / sy),
        );
        // Ahora gira alrededor de su nuevo centro: se corre para que lo que queda no se mueva.
        let center = new_rect.center();
        let new_rect = new_rect.translate(doc::rotate_point(center, o.bounds().center(), o.rotation) - center);
        self.snapshot();
        if let Some(o) = self.obj_mut(id) {
            o.kind = Kind::Image {
                src: std::sync::Arc::new(cropped),
                rect: new_rect,
            };
            o.touch();
        }
        self.tool = Tool::Select;
        self.status = format!("Recortado a {}×{} px", x1 - x0, y1 - y0);
    }

    /// Recuadro entre dos puntos, dentro del objeto que se recorta (para las pruebas).
    #[cfg(test)]
    fn crop_rect(&self, a: Pos2, b: Pos2) -> Rect {
        let Some(bounds) = self.selected_obj().map(|o| o.bounds()) else {
            return Rect::NOTHING;
        };
        let cl = |p: Pos2| {
            Pos2::new(
                p.x.clamp(bounds.min.x, bounds.max.x),
                p.y.clamp(bounds.min.y, bounds.max.y),
            )
        };
        Rect::from_two_pos(cl(a), cl(b))
    }

    fn fit_canvas_to_content(&mut self) {
        let Some(b) = self.doc.content_bounds() else {
            return;
        };
        self.snapshot();
        let (x0, y0) = (b.min.x.floor(), b.min.y.floor());
        let w = (b.max.x.ceil() - x0) as u32;
        let h = (b.max.y.ceil() - y0) as u32;
        self.doc.resize_canvas(w, h, Vec2::new(-x0, -y0));
        self.fit_pending = true;
    }

    // ---------- vista ----------

    fn origin(&self) -> Pos2 {
        self.view_rect.center() + self.pan
            - Vec2::new(self.doc.w as f32, self.doc.h as f32) * self.zoom / 2.0
    }

    fn to_screen(&self, p: Pos2) -> Pos2 {
        self.origin() + p.to_vec2() * self.zoom
    }

    fn to_canvas(&self, p: Pos2) -> Pos2 {
        ((p - self.origin()) / self.zoom).to_pos2()
    }

    fn rect_to_screen(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.to_screen(r.min), self.to_screen(r.max))
    }

    fn fit(&mut self) {
        let avail = self.view_rect.shrink(40.0);
        let z = (avail.width() / self.doc.w as f32).min(avail.height() / self.doc.h as f32);
        self.zoom = z.clamp(0.05, 8.0);
        if self.doc.w <= 400 && self.doc.h <= 400 {
            self.zoom = self.zoom.min(4.0);
        }
        self.pan = Vec2::ZERO;
    }

    fn texture(&mut self, ctx: &egui::Context, o: &Object) -> Option<(egui::TextureId, Rect)> {
        let opts = egui::TextureOptions {
            magnification: egui::TextureFilter::Nearest,
            minification: egui::TextureFilter::Linear,
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..Default::default()
        };
        let cached = self
            .tex
            .get(&o.id)
            .filter(|(rev, _, _)| *rev == o.rev)
            .map(|(_, t, r)| (t.id(), *r));
        let (id, rect) = match cached {
            Some(c) => c,
            None => {
                let (pix, rect) = o.render(&self.doc.filters)?;
                let img = egui::ColorImage::from_rgba_premultiplied(
                    [pix.width() as usize, pix.height() as usize],
                    pix.data(),
                );
                let handle = ctx.load_texture(format!("obj{}", o.id), img, opts);
                let id = handle.id();
                self.tex.insert(o.id, (o.rev, handle, rect));
                (id, rect)
            }
        };
        let rect = match &o.kind {
            Kind::Image { rect, .. } if o.rotation == 0.0 && o.effects.is_none() => *rect,
            _ => rect,
        };
        Some((id, rect))
    }

    // ---------- interfaz ----------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.viewer {
            // Visor: solo copiar la imagen y ajustar la vista.
            if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
                self.copy();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Num0)) {
                self.fit();
            }
            return;
        }
        let typing = ctx.memory(|m| m.focused().is_some());
        let events = ctx.input(|i| i.events.clone());
        if !typing {
            for e in &events {
                match e {
                    egui::Event::Paste(_) | egui::Event::PasteImage(_) => {
                        self.start_paste(ctx);
                        break;
                    }
                    egui::Event::Copy => self.copy_shortcut(),
                    _ => {}
                }
            }
        }
        let mut act = None;
        let mut act_tool = None;
        ctx.input_mut(|i| {
            use egui::Modifiers as M;
            if i.consume_key(M::COMMAND | M::SHIFT, Key::Z) || i.consume_key(M::COMMAND, Key::Y) {
                act = Some("redo");
            } else if i.consume_key(M::COMMAND, Key::Z) {
                act = Some("undo");
            } else if i.consume_key(M::COMMAND | M::SHIFT, Key::S) {
                act = Some("save-as");
            } else if i.consume_key(M::COMMAND, Key::S) {
                act = Some("save");
            } else if i.consume_key(M::COMMAND, Key::D) {
                act = Some("dup");
            } else if i.consume_key(M::COMMAND | M::SHIFT, Key::C) {
                act = Some("copy-format");
            } else if i.consume_key(M::COMMAND | M::SHIFT, Key::V) {
                act = Some("paste-format");
            } else if i.consume_key(M::COMMAND, Key::Num0) {
                act = Some("fit");
            }
            if typing {
                return;
            }
            if i.consume_key(M::NONE, Key::Delete) || i.consume_key(M::NONE, Key::Backspace) {
                act = Some("delete");
            }
            if i.consume_key(M::NONE, Key::Escape) {
                act = Some("deselect");
            }
            if self.tool == Tool::Crop && self.crop.is_some() && i.consume_key(M::NONE, Key::Enter)
            {
                act = Some("crop");
            }
            for (k, t) in [
                (Key::V, Tool::Select),
                (Key::B, Tool::Brush),
                (Key::S, Tool::Clone),
                (Key::R, Tool::Shape(ShapeKind::Rect)),
                (Key::O, Tool::Shape(ShapeKind::Ellipse)),
                (Key::L, Tool::Shape(ShapeKind::Line)),
                (Key::A, Tool::Shape(ShapeKind::Arrow)),
                (Key::T, Tool::Text),
                (Key::C, Tool::Crop),
            ] {
                if i.consume_key(M::NONE, k) {
                    act_tool = Some(t);
                }
            }
            let step = if i.modifiers.shift { 10.0 } else { 1.0 };
            for (k, d) in [
                (Key::ArrowLeft, Vec2::new(-step, 0.0)),
                (Key::ArrowRight, Vec2::new(step, 0.0)),
                (Key::ArrowUp, Vec2::new(0.0, -step)),
                (Key::ArrowDown, Vec2::new(0.0, step)),
            ] {
                if i.key_pressed(k) && self.selected.is_some() {
                    act = Some(match k {
                        Key::ArrowLeft => "l",
                        Key::ArrowRight => "r",
                        Key::ArrowUp => "u",
                        _ => "d",
                    });
                    let _ = d;
                }
            }
        });
        if let Some(t) = act_tool {
            self.set_tool(t);
        }
        match act {
            Some("redo") => self.redo(),
            Some("undo") => self.undo(),
            Some("save") => self.save(ctx, false),
            Some("save-as") => self.save(ctx, true),
            Some("fit") => self.fit(),
            Some("delete") => self.delete_selected(),
            Some("copy-format") => {
                if let Some(o) = self.selected_obj() {
                    self.format_brush = Some(Format::from(o));
                    self.status = "Formato copiado: clic en otro objeto o Ctrl+Shift+V para pegarlo".into();
                }
            }
            Some("paste-format") => self.paste_format_to_selection(),
            Some("deselect") => {
                if self.format_brush.is_some() {
                    self.format_brush = None;
                } else if self.picker.active.is_some() {
                    self.picker.active = None;
                    self.picker.image = None;
                } else if self.erase_pick {
                    self.erase_pick = false;
                } else if self.tool == Tool::Crop {
                    self.set_tool(Tool::Select);
                } else {
                    self.selected = None;
                    self.group.clear();
                }
            }
            Some("crop") => self.apply_crop(),
            Some("dup") => {
                let copies: Vec<Object> = self
                    .sel_ids()
                    .iter()
                    .filter_map(|id| self.obj(*id))
                    .map(|o| o.duplicate())
                    .collect();
                if !copies.is_empty() {
                    self.snapshot();
                    let mut ids = vec![];
                    for mut o in copies {
                        o.translate(Vec2::splat(10.0));
                        ids.push(o.id);
                        self.doc.objects.push(o);
                    }
                    self.selected = ids.last().copied();
                    self.group = if ids.len() > 1 { ids } else { vec![] };
                }
            }
            Some(dir @ ("l" | "r" | "u" | "d")) => {
                let step = if ctx.input(|i| i.modifiers.shift) {
                    10.0
                } else {
                    1.0
                };
                let d = match dir {
                    "l" => Vec2::new(-step, 0.0),
                    "r" => Vec2::new(step, 0.0),
                    "u" => Vec2::new(0.0, -step),
                    _ => Vec2::new(0.0, step),
                };
                self.snapshot_once("nudge");
                for id in self.sel_ids() {
                    if let Some(o) = self.obj_mut(id).filter(|o| !o.locked) {
                        o.translate(d);
                    }
                }
            }
            _ => {}
        }
    }

    /// Manijas de escala de `b`, giradas `angle` grados alrededor de su centro.
    fn handle_rects(&self, b: Rect, corners_only: bool, angle: f32) -> Vec<(usize, Rect)> {
        HANDLES
            .iter()
            .enumerate()
            .filter(|(i, _)| !corners_only || i % 2 == 0)
            .map(|(i, (fx, fy))| {
                let p = Pos2::new(b.min.x + b.width() * fx, b.min.y + b.height() * fy);
                let p = doc::rotate_point(p, b.center(), angle);
                (i, Rect::from_center_size(self.to_screen(p), Vec2::splat(10.0)))
            })
            .collect()
    }

    /// Manija de giro (como en PowerPoint): arriba del centro, a distancia fija en pantalla.
    fn rotate_handle(&self, o: &Object) -> (Pos2, Pos2) {
        let b = o.bounds();
        let top = doc::rotate_point(Pos2::new(b.center().x, b.min.y), b.center(), o.rotation);
        let up = doc::rotate_point(Pos2::new(b.center().x, b.min.y - 30.0 / self.zoom), b.center(), o.rotation);
        (self.to_screen(top), self.to_screen(up))
    }

    /// Manijas del lienzo: solo con el lienzo enfocado (nada seleccionado, herramienta de
    /// selección) o mientras se arrastran; si no, estorban sobre las del objeto.
    fn canvas_handles(&self) -> Vec<((i32, i32), Rect)> {
        let focused = self.selected.is_none() && self.group.is_empty() && self.tool == Tool::Select;
        if !focused && !matches!(self.drag, Some(Drag::Canvas { .. })) {
            return vec![];
        }
        let s = self.rect_to_screen(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(self.doc.w as f32, self.doc.h as f32),
        ));
        let mut v = vec![];
        for (ex, ey) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (1, 0),
            (1, 1),
            (0, 1),
            (-1, 1),
            (-1, 0),
        ] {
            let x = match ex {
                -1 => s.min.x - 7.0,
                1 => s.max.x + 7.0,
                _ => s.center().x,
            };
            let y = match ey {
                -1 => s.min.y - 7.0,
                1 => s.max.y + 7.0,
                _ => s.center().y,
            };
            let size = if ex == 0 {
                Vec2::new(26.0, 8.0)
            } else if ey == 0 {
                Vec2::new(8.0, 26.0)
            } else {
                Vec2::splat(10.0)
            };
            v.push(((ex, ey), Rect::from_center_size(Pos2::new(x, y), size)));
        }
        v
    }

    fn describe(o: &Object) -> (&'static str, String) {
        match &o.kind {
            Kind::Image { src, .. } => ("new", format!("Imagen {}×{}", src.width(), src.height())),
            Kind::Stroke { color, paths } => ("brush", format!("Pincel #{:02x}{:02x}{:02x} ({})", color[0], color[1], color[2], paths.len())),
            Kind::Clone { .. } => ("clone", "Copia con pincel".into()),
            Kind::Text { text, .. } => {
                let t: String = text.lines().next().unwrap_or("").chars().take(24).collect();
                ("text", format!("Texto «{t}»"))
            }
            Kind::Shape { shape, .. } => match shape {
                ShapeKind::Rect => ("rect", "Rectángulo".into()),
                ShapeKind::Ellipse => ("ellipse", "Elipse".into()),
                ShapeKind::Line => ("line", "Línea".into()),
                ShapeKind::Arrow => ("arrow", "Flecha".into()),
            },
        }
    }

    /// Alt sobre una imagen sin girar: las manijas recortan en vez de escalar.
    fn quick_crop_ready(&self, o: &Object) -> bool {
        self.alt_down && o.is_image() && o.rotation == 0.0 && self.tool == Tool::Select
    }

    fn proportional(o: &Object) -> bool {
        matches!(o.kind, Kind::Image { .. } | Kind::Text { .. })
    }

    fn canvas_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        self.view_rect = resp.rect;
        if self.fit_pending {
            self.fit();
            self.fit_pending = false;
        }
        let pal = self.theme;

        // Ctrl+rueda: zoom centrado en el puntero (egui lo entrega como zoom_delta).
        // Rueda sola: mover la vista (Shift: hacia los lados).
        if resp.hovered() {
            let (zoom, scroll, pos) =
                ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.pointer.hover_pos()));
            if zoom != 1.0 {
                if let Some(p) = pos {
                    let before = self.to_canvas(p);
                    // Suavizado: cada paso de la rueda acerca poquito.
                    self.zoom = (self.zoom * zoom.powf(0.3)).clamp(0.05, 32.0);
                    let after = self.to_screen(before);
                    self.pan += p - after;
                }
            } else if scroll != Vec2::ZERO {
                self.pan += scroll;
            }
        }

        // Lienzo y capas en pixeles enteros de la pantalla: a medio pixel, el recorte de las capas se
        // redondea distinto que la cuadrícula y se asomaba una línea de ella en la orilla.
        let ppp = ctx.pixels_per_point();
        let canvas_rect = self
            .rect_to_screen(Rect::from_min_size(Pos2::ZERO, Vec2::new(self.doc.w as f32, self.doc.h as f32)))
            .round_to_pixels(ppp);
        painter.rect_filled(canvas_rect.expand(1.0), 0.0, Color32::from_black_alpha(90));
        if self.checker.is_none() {
            let img = egui::ColorImage::from_rgb(
                [2, 2],
                &[205, 205, 205, 160, 160, 160, 160, 160, 160, 205, 205, 205],
            );
            self.checker = Some(ctx.load_texture(
                "checker",
                img,
                egui::TextureOptions {
                    magnification: egui::TextureFilter::Nearest,
                    wrap_mode: egui::TextureWrapMode::Repeat,
                    ..Default::default()
                },
            ));
        }
        if let Some(bg) = self.doc.background_color() {
            painter.rect_filled(canvas_rect, 0.0, c32(bg));
        } else if let Some(ch) = &self.checker {
            let cells = canvas_rect.size() / 16.0;
            painter.image(
                ch.id(),
                canvas_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(cells.x / 2.0, cells.y / 2.0)),
                Color32::WHITE,
            );
        }

        // Objetos: tenues fuera del lienzo (no salen al exportar), completos dentro.
        let objs: Vec<Object> = self.doc.objects.clone();
        let clipped = painter.with_clip_rect(canvas_rect.intersect(resp.rect));
        for o in &objs {
            if let Some((tid, r)) = self.texture(&ctx, o) {
                let sr = self.rect_to_screen(r).round_to_pixels(ppp);
                let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                if !canvas_rect.contains_rect(sr) {
                    painter.image(tid, sr, uv, Color32::from_white_alpha(70));
                }
                clipped.image(tid, sr, uv, Color32::WHITE);
            }
        }
        self.tex.retain(|id, _| objs.iter().any(|o| o.id == *id));
        painter.rect_stroke(
            canvas_rect,
            0.0,
            Stroke::new(1.0, pal.line()),
            egui::StrokeKind::Outside,
        );

        if self.viewer {
            // Visor: arrastrar mueve la vista; nada se edita.
            if resp.dragged_by(egui::PointerButton::Primary) || resp.dragged_by(egui::PointerButton::Middle) {
                self.pan += resp.drag_delta();
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }
            if resp.double_clicked() {
                self.fit();
            }
            return;
        }

        // Manijas del lienzo.
        let pointer = resp.hover_pos();
        let mut cursor = None;
        for ((ex, ey), r) in self.canvas_handles() {
            let hot = pointer.is_some_and(|p| r.expand(3.0).contains(p));
            painter.rect_filled(r, 3.0, if hot { pal.accent() } else { pal.dim() });
            if hot {
                cursor = Some(match (ex, ey) {
                    (0, _) => egui::CursorIcon::ResizeVertical,
                    (_, 0) => egui::CursorIcon::ResizeHorizontal,
                    (a, b) if a == b => egui::CursorIcon::ResizeNwSe,
                    _ => egui::CursorIcon::ResizeNeSw,
                });
            }
        }

        // Resalta lo que está bajo el puntero, para que se note qué se puede agarrar.
        if self.drag.is_none() && matches!(self.tool, Tool::Select | Tool::Shape(_)) {
            if let Some(o) = pointer
                .and_then(|p| self.hit_at(self.to_canvas(p)))
                .and_then(|id| self.obj(id))
            {
                if Some(o.id) != self.selected && self.tool == Tool::Select {
                    painter.rect_stroke(
                        self.rect_to_screen(o.bounds()),
                        0.0,
                        Stroke::new(1.0, pal.accent().gamma_multiply(0.6)),
                        egui::StrokeKind::Outside,
                    );
                }
            }
        }

        // Selección.
        let sel = self.selected_obj().cloned();
        if self.is_group() {
            for id in self.sel_ids() {
                if let Some(o) = self.obj(id) {
                    painter.rect_stroke(
                        self.rect_to_screen(o.bounds()),
                        0.0,
                        Stroke::new(1.0, pal.accent().gamma_multiply(0.55)),
                        egui::StrokeKind::Outside,
                    );
                }
            }
            if let Some(gb) = self.group_bounds() {
                let b = self.rect_to_screen(gb);
                painter.rect_stroke(
                    b.expand(3.0),
                    0.0,
                    Stroke::new(1.5, pal.accent()),
                    egui::StrokeKind::Outside,
                );
                for (_, r) in self.handle_rects(gb.expand(3.0 / self.zoom), true, 0.0) {
                    painter.rect_filled(r, 2.0, pal.fg());
                    painter.rect_stroke(
                        r,
                        2.0,
                        Stroke::new(1.0, pal.accent()),
                        egui::StrokeKind::Inside,
                    );
                    if pointer.is_some_and(|p| r.expand(2.0).contains(p)) {
                        cursor = Some(egui::CursorIcon::Crosshair);
                    }
                }
            }
        } else if let Some(o) = sel.as_ref().filter(|o| o.locked) {
            // Bloqueada: solo el contorno punteado y un candado, sin manijas.
            let b = o.bounds();
            let corners: Vec<Pos2> = [b.left_top(), b.right_top(), b.right_bottom(), b.left_bottom(), b.left_top()]
                .into_iter()
                .map(|p| self.to_screen(doc::rotate_point(p, b.center(), o.rotation)))
                .collect();
            painter.extend(egui::Shape::dashed_line(&corners, Stroke::new(1.0, pal.accent()), 5.0, 4.0));
            if let Some(img) = self.icons.as_ref().and_then(|i| i.image("changes-prevent", 16.0, pal.accent())) {
                let at = self.to_screen(b.right_top()) + Vec2::new(-12.0, 12.0);
                painter.circle_filled(at, 12.0, Color32::from_black_alpha(170));
                img.paint_at(ui, Rect::from_center_size(at, Vec2::splat(16.0)));
            }
        } else if let Some(o) = &sel {
            let b = o.bounds();
            let corners: Vec<Pos2> = [b.left_top(), b.right_top(), b.right_bottom(), b.left_bottom()]
                .into_iter()
                .map(|p| self.to_screen(doc::rotate_point(p, b.center(), o.rotation)))
                .collect();
            painter.add(egui::Shape::closed_line(corners, Stroke::new(1.0, pal.accent())));
            if self.tool != Tool::Crop {
                let (top, knob) = self.rotate_handle(o);
                painter.line_segment([top, knob], Stroke::new(1.0, pal.accent()));
                let hot = pointer.is_some_and(|p| p.distance(knob) < 10.0) || matches!(self.drag, Some(Drag::Rotate { .. }));
                painter.circle_filled(knob, 7.0, if hot { pal.accent() } else { pal.fg() });
                painter.circle_stroke(knob, 7.0, Stroke::new(1.0, pal.accent()));
                // Flechita circular adentro.
                let arc: Vec<Pos2> = (0..=10).map(|i| {
                    let a = (40.0 + i as f32 * 25.0f32).to_radians();
                    knob + Vec2::new(a.cos(), a.sin()) * 3.6
                }).collect();
                let tip = *arc.last().unwrap();
                painter.add(egui::Shape::line(arc, Stroke::new(1.3, Color32::from_black_alpha(200))));
                painter.circle_filled(tip, 1.4, Color32::from_black_alpha(200));
                if hot {
                    cursor = Some(egui::CursorIcon::Grab);
                }
            }
            let handles = if self.tool == Tool::Crop {
                vec![]
            } else {
                self.handle_rects(o.bounds(), Self::proportional(o) && !self.quick_crop_ready(o), o.rotation)
            };
            for (_, r) in handles {
                painter.rect_filled(r, 2.0, pal.fg());
                painter.rect_stroke(
                    r,
                    2.0,
                    Stroke::new(1.0, pal.accent()),
                    egui::StrokeKind::Inside,
                );
                if pointer.is_some_and(|p| r.expand(2.0).contains(p)) {
                    cursor = Some(egui::CursorIcon::Crosshair);
                }
            }
        }

        if let Some(r) = self.marquee {
            let sr = self.rect_to_screen(r);
            painter.rect_filled(sr, 0.0, pal.accent().gamma_multiply(0.12));
            painter.rect_stroke(sr, 0.0, Stroke::new(1.0, pal.accent()), egui::StrokeKind::Inside);
        }

        // Guías de alineación.
        let dash = Stroke::new(1.0, Color32::from_rgb(255, 64, 160));
        for (vertical, c) in self.guides.clone() {
            let (a, b) = if vertical {
                (Pos2::new(self.to_screen(Pos2::new(c, 0.0)).x, resp.rect.top()), Pos2::new(self.to_screen(Pos2::new(c, 0.0)).x, resp.rect.bottom()))
            } else {
                (Pos2::new(resp.rect.left(), self.to_screen(Pos2::new(0.0, c)).y), Pos2::new(resp.rect.right(), self.to_screen(Pos2::new(0.0, c)).y))
            };
            painter.extend(egui::Shape::dashed_line(&[a, b], dash, 6.0, 4.0));
        }
        self.alt_down = ui.input(|i| i.modifiers.alt);

        // ----- interacción -----
        let (pressed, down, released, shift, space, ctrl) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.modifiers.shift,
                i.key_down(Key::Space),
                i.modifiers.command,
            )
        });
        if resp.dragged_by(egui::PointerButton::Middle)
            || (space && resp.dragged_by(egui::PointerButton::Primary))
        {
            self.pan += resp.drag_delta();
            self.drag = Some(Drag::Pan);
        }
        let p_screen = ui.input(|i| i.pointer.interact_pos());
        // Cuentagotas: lee la composición congelada; el clic toma el color y no hace nada más.
        if self.picker.active.is_some() {
            if self.picker.image.is_none() {
                self.picker.image = Some(self.doc.export());
            }
            let sample = pointer.filter(|_| resp.hovered()).and_then(|ps| {
                let p = self.to_canvas(ps);
                let img = self.picker.image.as_ref()?;
                (p.x >= 0.0
                    && p.y >= 0.0
                    && (p.x as u32) < img.width()
                    && (p.y as u32) < img.height())
                .then(|| (ps, img.get_pixel(p.x as u32, p.y as u32).0))
            });
            if let Some((ps, c)) = sample {
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                let center = ps + Vec2::new(26.0, -26.0);
                painter.circle_filled(center, 17.0, Color32::from_black_alpha(160));
                painter.circle_filled(center, 14.0, c32(c));
                painter.circle_stroke(center, 14.0, Stroke::new(1.5, pal.fg()));
                painter.text(
                    center + Vec2::new(20.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]),
                    egui::FontId::monospace(12.0),
                    pal.fg(),
                );
                if pressed {
                    let key = self.picker.active.take().unwrap();
                    self.picker.result = Some((key, c32(c)));
                    self.picker.image = None;
                    self.snap_key = None;
                }
            }
        }
        if pressed
            && resp.hovered()
            && !space
            && self.picker.active.is_none()
            && self.picker.result.is_none()
        {
            if let Some(ps) = p_screen {
                self.snap_key = None;
                self.press(ps, shift, ctrl, &sel);
                self.sync_group();
            }
        }
        if down {
            if let (Some(ps), Some(_)) = (p_screen, &self.drag) {
                self.drag_to(ps, shift);
            }
        }
        if released || !ui.input(|i| i.pointer.any_down()) {
            self.release();
        }

        if self.format_brush.is_some() && resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Copy);
        } else if self.picker.active.is_some() {
            // El cuentagotas ya puso su cursor.
        } else if self.erase_pick
            && pointer.is_some_and(|p| {
                sel.as_ref()
                    .is_some_and(|o| o.bounds().contains(self.to_canvas(p)))
            })
        {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        } else if let Some(c) = cursor {
            ctx.set_cursor_icon(c);
        } else if resp.hovered() {
            ctx.set_cursor_icon(match self.tool {
                Tool::Select => egui::CursorIcon::Default,
                Tool::Text => egui::CursorIcon::Text,
                _ => egui::CursorIcon::Crosshair,
            });
        }

        // Pincel y pincel de copia: círculo del tamaño del trazo; cruz donde se está copiando.
        if let (true, Some(ps)) = (matches!(self.tool, Tool::Brush | Tool::Clone) && resp.hovered(), pointer) {
            let w = if self.tool == Tool::Clone { self.clone_width } else { self.brush_width };
            let r = (w * self.zoom / 2.0).max(2.0);
            painter.circle_stroke(ps, r + 1.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
            painter.circle_stroke(ps, r, Stroke::new(1.0, Color32::WHITE));
        }
        if self.tool == Tool::Clone {
            let marker = match (self.clone_offset, pointer, self.clone_src) {
                (Some(off), Some(ps), _) => Some(self.to_screen(self.to_canvas(ps) + off)),
                (None, _, Some(src)) => Some(self.to_screen(src)),
                _ => None,
            };
            if let Some(m) = marker {
                let r = (self.clone_width * self.zoom / 2.0).max(4.0);
                painter.circle_stroke(m, r, Stroke::new(1.5, pal.accent()));
                for (a, b) in [(Vec2::new(-8.0, 0.0), Vec2::new(8.0, 0.0)), (Vec2::new(0.0, -8.0), Vec2::new(0.0, 8.0))] {
                    painter.line_segment([m + a, m + b], Stroke::new(1.5, pal.accent()));
                }
            }
        }

        // Recorte: oscurece lo que se va a quitar. Se calcula sin girar y se dibuja girado con el objeto.
        if let (Some(c), Some(ob)) = (self.crop, self.selected_obj().map(|o| o.bounds())) {
            let cr = self.rect_to_screen(c);
            let or = self.rect_to_screen(ob);
            let (pivot, angle) = self.crop_turn();
            let turn = |p: Pos2| doc::rotate_point(p, pivot, angle);
            let corners = |r: Rect| [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(turn);
            let pointer = pointer.map(|p| doc::rotate_point(p, pivot, -angle));
            // Malla sin suavizado: las franjas vecinas no dejan ver una línea entre ellas.
            let mut shade = egui::Mesh::default();
            for r in [
                Rect::from_min_max(or.min, Pos2::new(or.max.x, cr.min.y)),
                Rect::from_min_max(Pos2::new(or.min.x, cr.max.y), or.max),
                Rect::from_min_max(Pos2::new(or.min.x, cr.min.y), Pos2::new(cr.min.x, cr.max.y)),
                Rect::from_min_max(Pos2::new(cr.max.x, cr.min.y), Pos2::new(or.max.x, cr.max.y)),
            ] {
                let i = shade.vertices.len() as u32;
                corners(r).into_iter().for_each(|p| shade.colored_vertex(p, Color32::from_black_alpha(150)));
                shade.add_triangle(i, i + 1, i + 2);
                shade.add_triangle(i, i + 2, i + 3);
            }
            painter.add(shade);
            let thirds = Stroke::new(1.0, Color32::from_white_alpha(60));
            for k in 1..3 {
                let at = cr.min + cr.size() * (k as f32 / 3.0);
                painter.line_segment([Pos2::new(at.x, cr.min.y), Pos2::new(at.x, cr.max.y)].map(turn), thirds);
                painter.line_segment([Pos2::new(cr.min.x, at.y), Pos2::new(cr.max.x, at.y)].map(turn), thirds);
            }
            painter.add(egui::Shape::closed_line(corners(cr.expand(0.75)).to_vec(), Stroke::new(1.5, pal.accent())));
            let (label_at, anchor) = if angle == 0.0 {
                (cr.left_top(), egui::Align2::LEFT_BOTTOM)
            } else {
                (Rect::from_points(&corners(cr)).center_top(), egui::Align2::CENTER_BOTTOM)
            };
            painter.text(
                label_at + Vec2::new(0.0, if angle == 0.0 { -6.0 } else { -12.0 }),
                anchor,
                format!(
                    "{} × {}",
                    c.width().round() as u32,
                    c.height().round() as u32
                ),
                egui::FontId::proportional(12.0),
                pal.accent(),
            );
            let mut on_handle = false;
            for (i, r) in self.crop_handle_rects() {
                let hot = pointer.is_some_and(|p| r.expand(4.0).contains(p))
                    || matches!(self.drag, Some(Drag::CropHandle { handle }) if handle == i);
                let fill = if hot { pal.accent() } else { pal.fg() };
                let edge = Stroke::new(1.5, pal.accent());
                if angle == 0.0 {
                    painter.rect_filled(r, 3.0, fill);
                    painter.rect_stroke(r, 3.0, edge, egui::StrokeKind::Inside);
                } else {
                    painter.add(egui::Shape::convex_polygon(corners(r.shrink(0.75)).to_vec(), fill, edge));
                }
                if hot {
                    on_handle = true;
                    // Hacia dónde jala la manija ya girada, en pasos de 45° (0 = derecha).
                    let dir = (i as f32 - 3.0 + angle / 45.0).round() as i32;
                    ctx.set_cursor_icon(match dir.rem_euclid(4) {
                        0 => egui::CursorIcon::ResizeHorizontal,
                        1 => egui::CursorIcon::ResizeNwSe,
                        2 => egui::CursorIcon::ResizeVertical,
                        _ => egui::CursorIcon::ResizeNeSw,
                    });
                }
            }
            if !on_handle && self.tool == Tool::Crop && pointer.is_some_and(|p| cr.contains(p)) {
                ctx.set_cursor_icon(if matches!(self.drag, Some(Drag::CropMove { .. })) {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                });
            }
        }

        // Pie: tamaño del lienzo y del zoom.
        painter.text(
            canvas_rect.center_bottom() + Vec2::new(0.0, 20.0),
            egui::Align2::CENTER_TOP,
            format!("{} × {} px", self.doc.w, self.doc.h),
            egui::FontId::proportional(12.0),
            pal.dim(),
        );
    }

    fn press(&mut self, ps: Pos2, shift: bool, ctrl: bool, sel: &Option<Object>) {
        let p = self.to_canvas(ps);
        self.browser.focus = false;
        // Quitar con clic: borra la zona del color bajo el puntero en la imagen elegida.
        if self.erase_pick {
            if let Some(o) = sel.as_ref().filter(|o| o.bounds().contains(p)) {
                if let Kind::Image { src, rect } = &o.kind {
                    let x = ((p.x - rect.min.x) / rect.width() * src.width() as f32)
                        .floor()
                        .clamp(0.0, src.width() as f32 - 1.0) as u32;
                    let y = ((p.y - rect.min.y) / rect.height() * src.height() as f32)
                        .floor()
                        .clamp(0.0, src.height() as f32 - 1.0) as u32;
                    let out =
                        doc::remove_region(src, x, y, self.bg_tolerance, self.erase_everywhere);
                    let id = o.id;
                    self.snapshot();
                    if let Some(o) = self.obj_mut(id) {
                        if let Kind::Image { src, .. } = &mut o.kind {
                            *src = std::sync::Arc::new(out);
                        }
                        o.touch();
                    }
                    self.status =
                        "Zona borrada (Ctrl+Z si se fue de más; baja la tolerancia)".into();
                }
                return;
            }
            // Clic fuera de la imagen: termina el modo.
            self.erase_pick = false;
        }
        // 2) manijas del grupo o del objeto elegido
        if self.is_group() {
            if let Some(gb) = self.group_bounds() {
                for (i, r) in self.handle_rects(gb.expand(3.0 / self.zoom), true, 0.0) {
                    if r.expand(2.0).contains(ps) {
                        self.snapshot();
                        let snapshots = self
                            .sel_ids()
                            .iter()
                            .filter_map(|id| self.obj(*id).cloned())
                            .filter(|o| !o.locked)
                            .collect();
                        self.drag = Some(Drag::ScaleGroup {
                            handle: i,
                            orig: gb,
                            snapshots,
                        });
                        return;
                    }
                }
            }
        } else if let (Some(o), false) = (sel.as_ref().filter(|o| !o.locked), self.tool == Tool::Crop) {
            let (_, knob) = self.rotate_handle(o);
            if knob.distance(ps) < 10.0 {
                self.snapshot();
                let c = o.bounds().center();
                let start = (p - c).y.atan2((p - c).x).to_degrees();
                self.drag = Some(Drag::Rotate { id: o.id, center: c, start, orig: o.rotation });
                return;
            }
            for (i, r) in self.handle_rects(o.bounds(), Self::proportional(o) && !self.quick_crop_ready(o), o.rotation) {
                if r.expand(2.0).contains(ps) {
                    self.snapshot();
                    if self.quick_crop_ready(o) {
                        self.drag = Some(Drag::QuickCrop { id: o.id, handle: i, snapshot: o.clone() });
                        return;
                    }
                    self.drag = Some(Drag::Scale {
                        id: o.id,
                        handle: i,
                        orig: o.bounds(),
                        snapshot: o.clone(),
                    });
                    return;
                }
            }
        }
        // 3) manijas del lienzo (después de las del objeto: una imagen del tamaño del lienzo
        //    tiene sus esquinas encima de las del lienzo).
        for ((ex, ey), r) in self.canvas_handles() {
            if r.expand(3.0).contains(ps) {
                self.snapshot();
                self.drag = Some(Drag::Canvas {
                    ex,
                    ey,
                    start: p,
                    orig: self.doc.clone(),
                    last_w: self.doc.w,
                    last_h: self.doc.h,
                });
                return;
            }
        }
        let hit = self.hit_at(p);
        // Brocha de formato: el clic pega el formato (con Shift sigue activa para más objetos).
        if let Some(f) = self.format_brush.clone() {
            match hit {
                Some(id) => {
                    self.snapshot();
                    if let Some(o) = self.obj_mut(id) {
                        f.apply(o);
                    }
                    self.selected = Some(id);
                    self.group.clear();
                    if !shift {
                        self.format_brush = None;
                    }
                }
                None => self.format_brush = None,
            }
            return;
        }
        if self.tool == Tool::Clone && ctrl {
            self.clone_src = Some(p);
            self.clone_offset = None;
            self.status = format!("Origen de copia en {:.0}, {:.0}", p.x, p.y);
            return;
        }
        // Ctrl+clic sobre un objeto: agregarlo o quitarlo de la selección.
        if let (true, Some(id), false) = (ctrl, hit, self.tool == Tool::Crop) {
            self.last_press = (self.now, ps);
            self.toggle_in_selection(id);
            if self.sel_ids().contains(&id) {
                self.snapshot();
                self.drag = Some(self.start_move(self.sel_ids(), p));
            }
            return;
        }
        let now = self.now;
        let double = now - self.last_press.0 < 0.4 && self.last_press.1.distance(ps) < 8.0;
        self.last_press = (now, ps);
        if self.tool == Tool::Crop && double && self.crop.is_some_and(|c| c.contains(self.crop_local(p))) {
            self.apply_crop();
            return;
        }
        if let (Tool::Crop, true, Some(id)) = (self.tool, double, hit) {
            self.selected = Some(id);
            self.reset_crop();
            return;
        }
        // Doble clic sobre cualquier objeto: seleccionarlo, con la herramienta que sea.
        if let (true, Some(id)) = (double, hit) {
            self.select(id);
            if matches!(self.obj(id).map(|o| &o.kind), Some(Kind::Text { .. })) {
                self.focus_text = true;
            }
            return;
        }
        match self.tool {
            Tool::Select => {
                // En vacío (o con Shift aunque haya algo debajo): recuadro de selección.
                if hit.is_none() || shift {
                    self.drag = Some(Drag::Marquee { start: p, add: ctrl });
                    self.marquee = Some(Rect::from_min_size(p, Vec2::ZERO));
                    return;
                }
                // Clic sobre un miembro del grupo mueve todo el grupo.
                if hit.is_some_and(|id| self.is_group() && self.group.contains(&id)) {
                    self.snapshot();
                    self.drag = Some(self.start_move(self.sel_ids(), p));
                    return;
                }
                self.selected = hit;
                self.group.clear();
                if let Some(id) = hit {
                    self.snapshot();
                    self.drag = Some(self.start_move(vec![id], p));
                }
            }
            Tool::Clone => {
                let Some(src) = self.clone_src else {
                    self.status = "Primero Ctrl+clic para elegir de dónde copiar".into();
                    return;
                };
                let offset = *self.clone_offset.get_or_insert(src - p);
                self.snapshot();
                let o = Object::new(Kind::Clone {
                    points: vec![p],
                    width: self.clone_width,
                    hardness: self.clone_hardness,
                    offset,
                    source: std::sync::Arc::new(self.doc.export_pixmap_raw()),
                });
                self.drag = Some(Drag::Draw { id: o.id, over: None });
                self.selected = None;
                self.doc.objects.push(o);
            }
            Tool::Brush => {
                self.snapshot();
                let color = rgba(self.brush_color);
                let path = StrokePath { points: vec![p], width: self.brush_width };
                // Una capa por color: el trazo se suma a la capa de ese color más reciente,
                // salvo que se haya pedido una capa nueva.
                let target = if self.brush_new_layer {
                    None
                } else {
                    self.doc.objects.iter().rev().find(|o| matches!(&o.kind, Kind::Stroke { color: c, .. } if *c == color)).map(|o| o.id)
                };
                self.brush_new_layer = false;
                let id = match target {
                    Some(id) => {
                        if let Some(o) = self.obj_mut(id) {
                            if let Kind::Stroke { paths, .. } = &mut o.kind {
                                paths.push(path);
                            }
                            o.touch();
                        }
                        id
                    }
                    None => {
                        let o = Object::new(Kind::Stroke { paths: vec![path], color });
                        let id = o.id;
                        self.doc.objects.push(o);
                        id
                    }
                };
                self.drag = Some(Drag::Draw { id, over: None });
                self.selected = None;
            }
            Tool::Shape(shape) => {
                self.snapshot();
                let o = Object::new(Kind::Shape {
                    shape,
                    a: p,
                    b: p,
                    stroke: rgba(self.stroke_color),
                    width: self.stroke_width,
                    fill: self.fill_on.then(|| rgba(self.fill_color)),
                    radius: self.radius,
                });
                self.drag = Some(Drag::Draw { id: o.id, over: hit.filter(|h| matches!(self.obj(*h).map(|x| &x.kind), Some(Kind::Shape { .. }))) });
                self.selected = Some(o.id);
                self.doc.objects.push(o);
            }
            Tool::Crop => {
                let (pivot, angle) = self.crop_turn();
                let local = self.crop_local(p);
                let ps = doc::rotate_point(ps, pivot, -angle);
                if let Some((h, _)) = self
                    .crop_handle_rects()
                    .into_iter()
                    .find(|(_, r)| r.expand(4.0).contains(ps))
                {
                    self.drag = Some(Drag::CropHandle { handle: h });
                } else if self.crop.is_some_and(|c| c.contains(local)) {
                    self.drag = Some(Drag::CropMove { last: local });
                } else if self.selected.is_none() && hit.is_some() {
                    self.selected = hit;
                    self.reset_crop();
                }
            }
            Tool::Text => {
                if let Some(id) = hit
                    .filter(|id| matches!(self.obj(*id).map(|o| &o.kind), Some(Kind::Text { .. })))
                {
                    self.selected = Some(id);
                } else {
                    self.snapshot();
                    let o = Object::new(Kind::Text {
                        text: "Texto".into(),
                        family: self.text_family.clone(),
                        size: self.text_size,
                        color: rgba(self.text_color),
                        pos: p,
                        style: self.text_style,
                    });
                    self.selected = Some(o.id);
                    self.doc.objects.push(o);
                }
                self.focus_text = true;
                self.tool = Tool::Select;
            }
        }
        let _ = shift;
    }

    fn drag_to(&mut self, ps: Pos2, shift: bool) {
        let p = self.to_canvas(ps);
        let local = self.crop_local(p);
        let zoom = self.zoom;
        match self.drag.as_mut() {
            Some(Drag::Draw { id, .. }) => {
                let id = *id;
                if let Some(o) = self.doc.objects.iter_mut().find(|o| o.id == id) {
                    match &mut o.kind {
                        Kind::Stroke { paths, .. } => {
                            if let Some(points) = paths.last_mut().map(|sp| &mut sp.points) {
                                if points.last().is_none_or(|l| l.distance(p) > 0.75 / zoom) {
                                    points.push(p);
                                    o.rev += 1;
                                }
                            }
                        }
                        Kind::Clone { points, .. } => {
                            if points.last().is_none_or(|l| l.distance(p) > 0.75 / zoom) {
                                points.push(p);
                                o.rev += 1;
                            }
                        }
                        Kind::Shape { shape, a, b, .. } => {
                            let mut q = p;
                            if shift {
                                let d = p - *a;
                                if matches!(shape, ShapeKind::Line | ShapeKind::Arrow) {
                                    let ang = (d.y.atan2(d.x) / std::f32::consts::FRAC_PI_4)
                                        .round()
                                        * std::f32::consts::FRAC_PI_4;
                                    q = *a + Vec2::new(ang.cos(), ang.sin()) * d.length();
                                } else {
                                    let m = d.x.abs().max(d.y.abs());
                                    q = *a + Vec2::new(m * d.x.signum(), m * d.y.signum());
                                }
                            }
                            *b = q;
                            o.rev += 1;
                        }
                        _ => {}
                    }
                }
            }
            Some(Drag::Move { ids, start, applied, orig }) => {
                let (ids, start, done, orig) = (ids.clone(), *start, *applied, *orig);
                let want = (ps - start) / self.zoom;
                // Un clic sin mover no debe mover nada: sin esto el imán jalaba el objeto hacia
                // la guía más cercana en cada clic.
                if done == Vec2::ZERO && want.length() * self.zoom < 3.0 {
                    return;
                }
                let (snap, guides) = if self.alt_down { (Vec2::ZERO, vec![]) } else { self.snap_box(orig.translate(want), &ids) };
                let total = want + snap;
                let d = total - done;
                if let Some(Drag::Move { applied, .. }) = self.drag.as_mut() {
                    *applied = total;
                }
                self.guides = guides;
                if d != Vec2::ZERO {
                    for o in self.doc.objects.iter_mut().filter(|o| ids.contains(&o.id)) {
                        o.translate(d);
                    }
                }
            }
            Some(Drag::ScaleGroup {
                handle,
                orig,
                snapshots,
            }) => {
                // Siempre parejo: proyección del puntero sobre la diagonal del grupo.
                let (h, orig, snaps) = (*handle, *orig, snapshots.clone());
                let (fx, fy) = HANDLES[h];
                let anchor = Pos2::new(
                    orig.min.x + orig.width() * (1.0 - fx),
                    orig.min.y + orig.height() * (1.0 - fy),
                );
                let corner = Pos2::new(
                    orig.min.x + orig.width() * fx,
                    orig.min.y + orig.height() * fy,
                );
                let diag = corner - anchor;
                let k = ((p - anchor).dot(diag) / diag.length_sq().max(1e-6)).max(0.01);
                let new = Rect::from_two_pos(anchor, anchor + diag * k);
                for snap in snaps {
                    if let Some(o) = self.doc.objects.iter_mut().find(|o| o.id == snap.id) {
                        let rev = o.rev;
                        *o = snap;
                        o.transform(orig, new);
                        o.rev = if o.is_image() { rev } else { rev + 1 };
                    }
                }
            }
            Some(Drag::QuickCrop { id, handle, snapshot }) => {
                let (id, h, snap) = (*id, *handle, snapshot.clone());
                let Kind::Image { src, rect } = &snap.kind else { return };
                // Se mueven solo las orillas de esa manija, sin salir de la imagen.
                let (fx, fy) = HANDLES[h];
                let mut c = *rect;
                if fx == 0.0 { c.min.x = p.x.clamp(rect.min.x, rect.max.x - 1.0); }
                if fx == 1.0 { c.max.x = p.x.clamp(rect.min.x + 1.0, rect.max.x); }
                if fy == 0.0 { c.min.y = p.y.clamp(rect.min.y, rect.max.y - 1.0); }
                if fy == 1.0 { c.max.y = p.y.clamp(rect.min.y + 1.0, rect.max.y); }
                let (img, r) = Self::crop_pixels(src, *rect, c).unwrap_or(((**src).clone(), *rect));
                if let Some(o) = self.doc.objects.iter_mut().find(|o| o.id == id) {
                    o.kind = Kind::Image { src: std::sync::Arc::new(img), rect: r };
                    o.touch();
                }
            }
            Some(Drag::Marquee { start, .. }) => {
                self.marquee = Some(Rect::from_two_pos(*start, p));
            }
            Some(Drag::Rotate { id, center, start, orig }) => {
                let (id, c, start, orig) = (*id, *center, *start, *orig);
                let now = (p - c).y.atan2((p - c).x).to_degrees();
                let mut a = orig + now - start;
                if shift {
                    a = (a / 15.0).round() * 15.0;
                }
                let a = ((a + 180.0).rem_euclid(360.0)) - 180.0;
                if let Some(o) = self.doc.objects.iter_mut().find(|o| o.id == id) {
                    if o.rotation != a {
                        o.rotation = a;
                        o.touch();
                    }
                }
            }
            Some(Drag::Scale {
                id,
                handle,
                orig,
                snapshot,
            }) => {
                let (id, h, orig, snap) = (*id, *handle, *orig, snapshot.clone());
                // Con giro, el puntero se lleva al marco del objeto sin girar.
                let p = doc::rotate_point(p, orig.center(), -snap.rotation);
                let prop = Self::proportional(&snap) || shift;
                let (fx, fy) = HANDLES[h];
                let anchor = Pos2::new(
                    orig.min.x + orig.width() * (1.0 - fx),
                    orig.min.y + orig.height() * (1.0 - fy),
                );
                let new = if prop && h % 2 == 0 {
                    // Escala uniforme: proyección del puntero sobre la diagonal.
                    let corner = Pos2::new(
                        orig.min.x + orig.width() * fx,
                        orig.min.y + orig.height() * fy,
                    );
                    let diag = corner - anchor;
                    let s = ((p - anchor).dot(diag) / diag.length_sq().max(1e-6)).max(0.01);
                    Rect::from_two_pos(anchor, anchor + diag * s)
                } else {
                    let mut r = orig;
                    if fx == 0.0 {
                        r.min.x = p.x.min(orig.max.x - 1.0);
                    }
                    if fx == 1.0 {
                        r.max.x = p.x.max(orig.min.x + 1.0);
                    }
                    if fy == 0.0 {
                        r.min.y = p.y.min(orig.max.y - 1.0);
                    }
                    if fy == 1.0 {
                        r.max.y = p.y.max(orig.min.y + 1.0);
                    }
                    r
                };
                // Girado, el centro cambia al escalar: se corrige para que la esquina contraria no se mueva.
                let new = if snap.rotation != 0.0 {
                    let before = doc::rotate_point(anchor, orig.center(), snap.rotation);
                    let after = doc::rotate_point(anchor, new.center(), snap.rotation);
                    new.translate(before - after)
                } else {
                    new
                };
                if let Some(o) = self.doc.objects.iter_mut().find(|o| o.id == id) {
                    let rev = o.rev;
                    *o = snap;
                    o.rev = rev;
                    o.transform(orig, new);
                    if !o.is_image() {
                        o.rev = rev + 1;
                    }
                }
            }
            Some(Drag::Canvas {
                ex,
                ey,
                start,
                orig,
                last_w,
                last_h,
            }) => {
                let d = p - *start;
                let (ex, ey) = (*ex, *ey);
                let nw = (orig.w as f32 + d.x.round() * ex as f32).max(1.0) as u32;
                let nh = (orig.h as f32 + d.y.round() * ey as f32).max(1.0) as u32;
                let shift = Vec2::new(
                    if ex < 0 {
                        nw as f32 - orig.w as f32
                    } else {
                        0.0
                    },
                    if ey < 0 {
                        nh as f32 - orig.h as f32
                    } else {
                        0.0
                    },
                );
                let (dw, dh) = (nw as f32 - *last_w as f32, nh as f32 - *last_h as f32);
                *last_w = nw;
                *last_h = nh;
                let mut doc = orig.clone();
                doc.resize_canvas(nw, nh, shift);
                // Conserva la revisión de cada objeto para no rearmar texturas.
                for o in &mut doc.objects {
                    if let Some(cur) = self.doc.objects.iter().find(|c| c.id == o.id) {
                        o.rev = cur.rev
                            + if o.is_image() || shift == Vec2::ZERO {
                                0
                            } else {
                                1
                            };
                    }
                }
                self.doc = doc;
                // El lado opuesto se queda quieto en pantalla.
                self.pan.x += if ex > 0 {
                    dw
                } else if ex < 0 {
                    -dw
                } else {
                    0.0
                } * zoom
                    / 2.0;
                self.pan.y += if ey > 0 {
                    dh
                } else if ey < 0 {
                    -dh
                } else {
                    0.0
                } * zoom
                    / 2.0;
            }
            Some(Drag::CropHandle { handle }) => {
                let h = *handle;
                let (Some(mut c), Some(b)) = (self.crop, self.selected_obj().map(|o| o.bounds()))
                else {
                    return;
                };
                // Se pega a la rejilla de pixeles de la imagen original.
                let px = self.source_px();
                let snap = |v: f32, o: f32, step: f32| o + ((v - o) / step).round() * step;
                let (x, y) = (snap(local.x, b.min.x, px.x), snap(local.y, b.min.y, px.y));
                let (fx, fy) = HANDLES[h];
                if fx == 0.0 {
                    c.min.x = x.clamp(b.min.x, c.max.x - px.x);
                }
                if fx == 1.0 {
                    c.max.x = x.clamp(c.min.x + px.x, b.max.x);
                }
                if fy == 0.0 {
                    c.min.y = y.clamp(b.min.y, c.max.y - px.y);
                }
                if fy == 1.0 {
                    c.max.y = y.clamp(c.min.y + px.y, b.max.y);
                }
                let _ = shift;
                self.crop = Some(c);
            }
            Some(Drag::CropMove { last }) => {
                let d = local - *last;
                if d != Vec2::ZERO {
                    *last += d;
                    if let (Some(c), Some(b)) = (self.crop, self.selected_obj().map(|o| o.bounds()))
                    {
                        let d = Vec2::new(
                            d.x.clamp(b.min.x - c.min.x, b.max.x - c.max.x),
                            d.y.clamp(b.min.y - c.min.y, b.max.y - c.max.y),
                        );
                        self.crop = Some(c.translate(d));
                    }
                }
            }
            Some(Drag::Pan) | None => {}
        }
    }

    fn release(&mut self) {
        let Some(drag) = self.drag.take() else { return };
        match drag {
            Drag::Draw { id, over } => {
                let tiny = self.obj(id).is_some_and(|o| {
                    matches!(o.kind, Kind::Shape { .. }) && o.bounds().size().length() < 2.0
                });
                if tiny {
                    self.doc.objects.retain(|o| o.id != id);
                    self.undo.pop();
                    self.selected = None;
                    // Clic (sin arrastrar) sobre una forma ya hecha: pasar a seleccionarla.
                    if let Some(h) = over {
                        self.selected = Some(h);
                        self.group.clear();
                        self.tool = Tool::Select;
                    }
                } else if self
                    .obj(id)
                    .is_some_and(|o| matches!(o.kind, Kind::Shape { .. }))
                {
                    // La herramienta sigue activa para dibujar varias seguidas.
                    self.selected = Some(id);
                }
            }
            Drag::QuickCrop { id, snapshot, .. } => {
                // Si no cambió nada, no deja un paso vacío en el historial.
                let same = matches!((&snapshot.kind, self.obj(id).map(|o| &o.kind)), (Kind::Image { rect: a, .. }, Some(Kind::Image { rect: b, .. })) if a == b);
                if same {
                    self.undo.pop();
                } else if let Some(Kind::Image { src, .. }) = self.obj(id).map(|o| &o.kind) {
                    self.status = format!("Recortada a {}×{} px", src.width(), src.height());
                }
            }
            Drag::Marquee { add, .. } => {
                let r = self.marquee.take().unwrap_or(Rect::NOTHING);
                // Clic sin arrastrar: solo suelta la selección.
                let picked: Vec<u64> = if r.width() * self.zoom < 3.0 && r.height() * self.zoom < 3.0 {
                    vec![]
                } else {
                    self.doc.objects.iter().filter(|o| !o.locked && r.contains_rect(Self::visual_box(o))).map(|o| o.id).collect()
                };
                let mut ids = if add { self.sel_ids() } else { vec![] };
                for id in picked {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                self.selected = ids.last().copied();
                self.group = if ids.len() > 1 { ids } else { vec![] };
            }
            Drag::Move { ids, .. } => {
                self.guides.clear();
                // Un clic sin mover no deja un paso vacío en el historial.
                if let (Some(prev), Some(cur)) =
                    (self.undo.last(), ids.first().and_then(|id| self.obj(*id)))
                {
                    let id = cur.id;
                    if prev
                        .objects
                        .iter()
                        .find(|o| o.id == id)
                        .is_some_and(|o| o.bounds() == cur.bounds())
                    {
                        self.undo.pop();
                    }
                }
            }
            Drag::Canvas { .. } => {
                self.canvas_manual = true;
                self.status = format!("Lienzo {}×{}", self.doc.w, self.doc.h);
            }
            _ => {}
        }
    }

    // ---------- paneles ----------

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let pal = self.theme;
        let Some(icons) = &self.icons else { return };
        let mut pick = None;
        ui.vertical_centered(|ui| {
            ui.add_space(4.0);
            let tools = [
                (Tool::Select, "pointer", "Seleccionar, mover y escalar (V)"),
                (Tool::Brush, "brush", "Pincel (B)"),
                (Tool::Clone, "clone", "Pincel de copia (S): Ctrl+clic elige de dónde copiar"),
                (
                    Tool::Shape(ShapeKind::Rect),
                    "rect",
                    "Rectángulo (R) · Shift: cuadrado",
                ),
                (
                    Tool::Shape(ShapeKind::Ellipse),
                    "ellipse",
                    "Elipse (O) · Shift: círculo",
                ),
                (
                    Tool::Shape(ShapeKind::Line),
                    "line",
                    "Línea (L) · Shift: ángulos de 45°",
                ),
                (Tool::Shape(ShapeKind::Arrow), "arrow", "Flecha (A)"),
                (Tool::Text, "text", "Texto (T): clic en el lienzo"),
                (
                    Tool::Crop,
                    "crop",
                    "Recortar (C): arrastra el área que quieres conservar",
                ),
            ];
            for (i, (t, icon, tip)) in tools.into_iter().enumerate() {
                if i == 3 || i == 7 || i == 8 {
                    ui.add_space(2.0);
                    ui.separator();
                    ui.add_space(2.0);
                }
                if icons
                    .button(ui, icon, self.tool == t, true, tip, &pal)
                    .clicked()
                {
                    pick = Some(t);
                }
            }
        });
        let mut toggle_objects = false;
        let mut toggle_filters = false;
        let mut toggle_browser = false;
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.add_space(4.0);
            let tip = if self.show_objects {
                "Ocultar la lista de objetos"
            } else {
                "Mostrar la lista de objetos (capas)"
            };
            if icons
                .button(ui, "raise", self.show_objects, true, tip, &pal)
                .clicked()
            {
                toggle_objects = true;
            }
            let tip = if self.show_filters { "Ocultar los filtros" } else { "Mostrar los filtros" };
            if icons.button(ui, "filters", self.show_filters, true, tip, &pal).clicked() {
                toggle_filters = true;
            }
            let tip = if self.browser.visible { "Ocultar el explorador de imágenes" } else { "Explorador de imágenes de una carpeta" };
            if icons.button(ui, "folder-pictures", self.browser.visible, true, tip, &pal).clicked() {
                toggle_browser = true;
            }
        });
        if toggle_browser {
            self.browser.visible = !self.browser.visible;
        }
        if toggle_objects {
            self.show_objects = !self.show_objects;
        }
        if toggle_filters {
            self.show_filters = !self.show_filters;
        }
        if let Some(t) = pick {
            self.set_tool(t);
        }
    }

    fn viewer_topbar(&mut self, ui: &mut egui::Ui) {
        let pal = self.theme;
        let mut edit = false;
        let mut fit = false;
        ui.horizontal(|ui| {
            let Some(icons) = &self.icons else { return };
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(98.0, 34.0), Sense::click());
            let hot = resp.hovered();
            ui.painter().rect_filled(rect, pal.radius as f32, if hot { pal.selected_bg() } else { pal.hover_bg() });
            let col = if hot { pal.accent() } else { pal.fg() };
            if let Some(img) = icons.image("edit", 18.0, col) {
                img.paint_at(ui, Rect::from_center_size(rect.left_center() + Vec2::new(20.0, 0.0), Vec2::splat(18.0)));
            }
            ui.painter().text(rect.left_center() + Vec2::new(36.0, 0.0), egui::Align2::LEFT_CENTER, "Editar", theme::bold(14.0), col);
            if resp.on_hover_text("Mostrar las herramientas para editar").clicked() {
                edit = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons.button(ui, "fit", false, true, "Ajustar a la ventana (Ctrl+0 o doble clic)", &pal).clicked() {
                    fit = true;
                }
                ui.label(egui::RichText::new(format!("{:.0} %", self.zoom * 100.0)).color(pal.dim()));
            });
        });
        if edit {
            self.viewer = false;
            self.selected = None;
            self.group.clear();
            self.tool = Tool::Select;
        }
        if fit {
            self.fit();
        }
    }

    fn topbar(&mut self, ui: &mut egui::Ui) {
        let pal = self.theme;
        let mut act = None;
        ui.horizontal(|ui| {
            let Some(icons) = &self.icons else { return };
            ui.spacing_mut().item_spacing.x = 4.0;
            for (name, tip, en) in [
                ("new", "Lienzo nuevo de 100×100", true),
                ("open", "Abrir imagen o proyecto…", true),
                (
                    "save",
                    "Guardar (Ctrl+S · Ctrl+Shift+S: guardar como)",
                    true,
                ),
                ("save-copy", "Guardar como copia: archivo aparte junto al original, que ya no se toca", true),
                ("project", "Guardar como proyecto: conserva las capas para seguir editándolas después", true),
                ("pdf", "Exportar PDF al tamaño de impresión (cm y resolución en la tarjeta Lienzo)", true),
            ] {
                if icons.button(ui, name, false, en, tip, &pal).clicked() {
                    act = Some(name);
                }
            }
            let shrink = icons.button(ui, "shrink", false, true, "Guardar copia con peso máximo (KB)", &pal);
            egui::Popup::menu(&shrink).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.horizontal(|ui| {
                    ui.label("Peso máximo");
                    let r = ui.add(egui::DragValue::new(&mut self.settings.max_kb).range(1..=100_000).speed(5.0).suffix(" KB"));
                    if r.drag_stopped() || r.lost_focus() {
                        self.settings.save();
                    }
                });
                if ui
                    .button("Guardar copia…")
                    .on_hover_text("Reduce la imagen solo lo necesario para no pasar de ese peso. El lienzo y el archivo abierto no cambian.")
                    .clicked()
                {
                    act = Some("shrink");
                    ui.close();
                }
            });
            ui.add_space(16.0);
            if icons
                .button(
                    ui,
                    "paste",
                    self.pasting.is_some(),
                    true,
                    "Pegar imagen (Ctrl+V)",
                    &pal,
                )
                .clicked()
            {
                act = Some("paste");
            }
            if icons
                .button(
                    ui,
                    "copy",
                    false,
                    true,
                    "Copiar la imagen completa (Ctrl+C copia solo lo seleccionado)",
                    &pal,
                )
                .clicked()
            {
                act = Some("copy");
            }
            ui.add_space(16.0);
            if icons
                .button(ui, "watermark", self.show_watermarks, true, "Marcas de agua guardadas", &pal)
                .clicked()
            {
                act = Some("watermarks");
            }
            ui.add_space(16.0);
            if icons
                .button(
                    ui,
                    "undo",
                    false,
                    !self.undo.is_empty(),
                    "Deshacer (Ctrl+Z)",
                    &pal,
                )
                .clicked()
            {
                act = Some("undo");
            }
            if icons
                .button(
                    ui,
                    "redo",
                    false,
                    !self.redo.is_empty(),
                    "Rehacer (Ctrl+Y)",
                    &pal,
                )
                .clicked()
            {
                act = Some("redo");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons
                    .button(
                        ui,
                        "fit",
                        false,
                        true,
                        "Ajustar a la ventana (Ctrl+0)",
                        &pal,
                    )
                    .clicked()
                {
                    act = Some("fit");
                }
                ui.label(
                    egui::RichText::new(format!("{:.0} %", self.zoom * 100.0)).color(pal.dim()),
                );
            });
        });
        match act {
            Some("new") => self.new_doc(),
            Some("open") => Self::pick_files(ui.ctx(), self, "Imágenes, PDF y proyectos", &OPEN_EXTS, |app, ps| {
                for p in ps {
                    app.open_path(p);
                }
            }),
            Some("save") => self.save(ui.ctx(), false),
            Some("pdf") => self.export_pdf(ui.ctx()),
            Some("save-copy") => self.save_copy(ui.ctx()),
            Some("project") => self.save_project(ui.ctx()),
            Some("shrink") => self.save_under_limit(ui.ctx()),
            Some("paste") => self.start_paste(ui.ctx()),
            Some("copy") => self.copy(),
            Some("watermarks") => self.show_watermarks = !self.show_watermarks,
            Some("undo") => self.undo(),
            Some("redo") => self.redo(),
            Some("fit") => self.fit(),
            _ => {}
        }
    }

    /// Ícono de cada título de tarjeta.
    fn title_icon(title: &str) -> &'static str {
        match title {
            "OBJETOS" => "raise",
            "LIENZO" => "canvas",
            "FILTROS" => "filters",
            "GRUPO" => "group",
            "MARCA DE AGUA" => "watermark",
            "IMAGEN" => "new",
            "TRAZO" | "PINCEL" => "brush",
            "COPIA" | "PINCEL DE COPIA" => "clone",
            "FORMA" => "rect",
            "TEXTO" => "text",
            "RECORTE" => "crop",
            _ => "pointer",
        }
    }

    fn card<R>(
        pal: theme::Palette,
        ui: &mut egui::Ui,
        title: &str,
        add: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        egui::Frame::new()
            .fill(pal.card())
            .stroke(Stroke::new(1.0, pal.line()))
            .corner_radius(pal.radius as f32 + 2.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let col = pal.fg().gamma_multiply(0.85);
                    if let Some(id) = icons::texture_id(Self::title_icon(title)) {
                        ui.add(egui::Image::new((id, Vec2::splat(15.0))).tint(pal.accent()));
                    }
                    let font = if ui.fonts(|f| f.families().contains(&egui::FontFamily::Name("bold".into()))) { theme::bold(12.5) } else { egui::FontId::proportional(12.5) };
                    ui.label(egui::RichText::new(title).font(font).color(col));
                });
                ui.add_space(2.0);
                add(ui)
            })
            .inner
    }

    /// Botón de color + cuentagotas (dentro de un layout de derecha a izquierda).
    fn color_btn(
        ui: &mut egui::Ui,
        icons: &Option<icons::Icons>,
        pal: theme::Palette,
        picker: &mut Picker,
        key: &'static str,
        c: &mut Color32,
    ) -> bool {
        let mut changed = false;
        if let Some((k, col)) = picker.result {
            if k == key {
                *c = col;
                picker.result = None;
                changed = true;
            }
        }
        ui.spacing_mut().interact_size = Vec2::new(44.0, 26.0);
        changed |= ui.color_edit_button_srgba(c).changed();
        if let Some(icons) = icons {
            let active = picker.active == Some(key);
            if icons
                .button_sized(
                    ui,
                    "picker",
                    active,
                    true,
                    "Cuentagotas: clic en el lienzo para tomar un color (Esc cancela)",
                    &pal,
                    26.0,
                )
                .clicked()
            {
                picker.active = if active { None } else { Some(key) };
                picker.image = None;
            }
        }
        changed
    }

    #[allow(clippy::too_many_arguments)]
    fn color_row(
        ui: &mut egui::Ui,
        icons: &Option<icons::Icons>,
        pal: theme::Palette,
        picker: &mut Picker,
        key: &'static str,
        label: &str,
        c: &mut Color32,
    ) -> bool {
        ui.horizontal(|ui| {
            ui.label(label);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                Self::color_btn(ui, icons, pal, picker, key, c)
            })
            .inner
        })
        .inner
    }

    fn slider_row(
        ui: &mut egui::Ui,
        label: &str,
        v: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        suffix: &str,
    ) -> bool {
        // Columnas fijas (etiqueta | deslizador | valor) para que todas las filas queden alineadas.
        const LABEL_W: f32 = 86.0;
        const VALUE_W: f32 = 84.0;
        ui.horizontal(|ui| {
            let h = ui.spacing().interact_size.y;
            ui.add_sized([LABEL_W, h], egui::Label::new(label).truncate());
            let slider_w = (ui.available_width() - VALUE_W - ui.spacing().item_spacing.x).max(40.0);
            ui.spacing_mut().slider_width = slider_w;
            let a = ui.add_sized([slider_w, h], egui::Slider::new(v, range.clone()).show_value(false)).changed();
            let b = ui
                .add_sized([VALUE_W, h], egui::DragValue::new(v).range(range).speed(0.2).suffix(suffix))
                .changed();
            a | b
        })
        .inner
    }

    fn side(&mut self, ui: &mut egui::Ui) {
        let pal = self.theme;
        if self.show_watermarks {
            self.watermark_card(ui);
            ui.add_space(8.0);
        }
        let sel = self.selected_obj().cloned();

        // Propiedades del objeto elegido, o de la herramienta si no hay ninguno.
        if self.is_group() {
            let n = self.group.len();
            let mut act = None;
            Self::card(pal, ui, "GRUPO", |ui| {
                ui.label(format!("{n} objetos seleccionados"));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Alinear");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        icons::segmented(ui, &mut self.align_to_canvas, &[(false, "Selección"), (true, "Lienzo")], &pal);
                    });
                });
                if let Some(icons) = &self.icons {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (op, icon, tip) in [
                            (0u8, "align-horizontal-left", "Alinear a la izquierda"),
                            (1, "align-horizontal-center", "Centrar en horizontal"),
                            (2, "align-horizontal-right", "Alinear a la derecha"),
                            (3, "align-vertical-top", "Alinear arriba"),
                            (4, "align-vertical-center", "Centrar en vertical"),
                            (5, "align-vertical-bottom", "Alinear abajo"),
                        ] {
                            if op == 3 {
                                ui.add_space(8.0);
                            }
                            if icons.button_sized(ui, icon, false, true, tip, &pal, 34.0).clicked() {
                                act = Some(["al0", "al1", "al2", "al3", "al4", "al5"][op as usize]);
                            }
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_sized([86.0, 28.0], egui::Label::new("Repartir"));
                        let ok = n >= 3;
                        if icons.button_sized(ui, "distribute-horizontal-gaps", false, ok, "Mismo espacio entre ellos, en horizontal (3 o más)", &pal, 34.0).clicked() {
                            act = Some("dist-h");
                        }
                        if icons.button_sized(ui, "distribute-vertical-gaps", false, ok, "Mismo espacio entre ellos, en vertical (3 o más)", &pal, 34.0).clicked() {
                            act = Some("dist-v");
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add_sized([86.0, 28.0], egui::Label::new("Espacio fijo"));
                        ui.add(egui::DragValue::new(&mut self.dist_gap).range(-500.0..=2000.0).speed(0.5).suffix(" px"));
                        if icons.button_sized(ui, "distribute-horizontal-gaps", false, true, "Poner ese espacio entre ellos, en horizontal", &pal, 30.0).clicked() {
                            act = Some("gap-h");
                        }
                        if icons.button_sized(ui, "distribute-vertical-gaps", false, true, "Poner ese espacio entre ellos, en vertical", &pal, 30.0).clicked() {
                            act = Some("gap-v");
                        }
                    });
                }
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Se mueven y escalan juntos; los filtros y la opacidad se aplican a todos. Ctrl+clic agrega o quita.").small().color(pal.dim()));
                ui.horizontal(|ui| {
                    if ui.button("Soltar grupo").on_hover_text("Esc").clicked() {
                        act = Some("ungroup");
                    }
                    if ui.button("Traer al frente").clicked() {
                        act = Some("front");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(icons) = &self.icons {
                            if icons
                                .button(ui, "delete", false, true, "Eliminar todos (Supr)", &pal)
                                .clicked()
                            {
                                act = Some("delete");
                            }
                        }
                    });
                });
            });
            match act {
                Some(a) if a.starts_with("al") => self.align(a[2..].parse().unwrap_or(0)),
                Some("dist-h") => self.distribute(true, None),
                Some("dist-v") => self.distribute(false, None),
                Some("gap-h") => self.distribute(true, Some(self.dist_gap)),
                Some("gap-v") => self.distribute(false, Some(self.dist_gap)),
                Some("ungroup") => self.group.clear(),
                Some("delete") => self.delete_selected(),
                Some("front") => {
                    self.snapshot();
                    let ids = self.sel_ids();
                    let (mut members, rest): (Vec<Object>, Vec<Object>) =
                        std::mem::take(&mut self.doc.objects)
                            .into_iter()
                            .partition(|o| ids.contains(&o.id));
                    self.doc.objects = rest;
                    self.doc.objects.append(&mut members);
                }
                _ => {}
            }
        } else if sel.is_some() || self.tool != Tool::Select {
            self.single_card(ui, &sel);
        }

        if self.show_objects && !self.doc.objects.is_empty() {
            ui.add_space(8.0);
            let mut pick = None;
            let mut step: Option<(u64, i32)> = None;
            let mut lock_toggle: Option<u64> = None;
            let mut drop: Option<(u64, usize)> = None;
            let n = self.doc.objects.len();
            Self::card(pal, ui, "OBJETOS", |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("objs")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        // Lista de arriba (frente) hacia abajo (fondo).
                        let mut rows: Vec<(u64, Rect)> = vec![];
                        for (di, o) in self.doc.objects.iter().rev().enumerate() {
                            let (icon, name) = Self::describe(o);
                            let selected =
                                self.selected == Some(o.id) || self.group.contains(&o.id);
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 30.0),
                                Sense::click_and_drag(),
                            );
                            rows.push((o.id, rect));
                            let dragging = self.list_drag == Some(o.id);
                            let r = pal.radius as f32;
                            let hovered = resp.hovered() || ui.rect_contains_pointer(rect);
                            if selected || dragging {
                                ui.painter().rect_filled(rect, r, pal.selected_bg());
                            } else if hovered {
                                ui.painter().rect_filled(rect, r, pal.hover_bg());
                            }
                            let col = if selected || hovered {
                                pal.accent()
                            } else {
                                pal.fg()
                            };
                            if let Some(img) =
                                self.icons.as_ref().and_then(|i| i.image(icon, 16.0, col))
                            {
                                img.paint_at(
                                    ui,
                                    Rect::from_center_size(
                                        rect.left_center() + Vec2::new(16.0, 0.0),
                                        Vec2::splat(16.0),
                                    ),
                                );
                            }
                            let galley = ui.painter().layout(
                                name,
                                egui::FontId::proportional(13.0),
                                col,
                                rect.width() - 124.0,
                            );
                            ui.painter().galley(
                                rect.left_center() + Vec2::new(32.0, -galley.size().y / 2.0),
                                galley,
                                col,
                            );
                            // Candado: siempre visible si está bloqueada; si no, al pasar el mouse.
                            if hovered || selected || o.locked {
                                let lr = Rect::from_center_size(rect.right_center() - Vec2::new(16.0 + 26.0 * 2.0, 0.0), Vec2::splat(24.0));
                                let b = ui.interact(lr, ui.scope_id().with(("lock", o.id)), Sense::click());
                                if b.hovered() {
                                    ui.painter().rect_filled(lr, r, pal.hover_bg());
                                }
                                let (icon, col) = if o.locked { ("changes-prevent", pal.accent()) } else { ("changes-allow", if b.hovered() { pal.accent() } else { pal.dim() }) };
                                if let Some(img) = self.icons.as_ref().and_then(|i| i.image(icon, 14.0, col)) {
                                    img.paint_at(ui, Rect::from_center_size(lr.center(), Vec2::splat(14.0)));
                                }
                                if b.on_hover_text(if o.locked { "Desbloquear capa" } else { "Bloquear capa (no se mueve y los clics la atraviesan)" }).clicked() {
                                    lock_toggle = Some(o.id);
                                }
                            }
                            // Flechas: subir = más al frente, bajar = más al fondo.
                            if hovered || selected {
                                for (k, (icon, d, enabled, tip)) in [
                                    ("up", 1, di > 0, "Subir una capa"),
                                    ("down", -1, di + 1 < n, "Bajar una capa"),
                                ]
                                .into_iter()
                                .enumerate()
                                {
                                    let br = Rect::from_center_size(
                                        rect.right_center()
                                            - Vec2::new(16.0 + 26.0 * (1 - k) as f32, 0.0),
                                        Vec2::splat(24.0),
                                    );
                                    let b = ui.interact(
                                        br,
                                        ui.scope_id().with(("lyr", o.id, k)),
                                        if enabled {
                                            Sense::click()
                                        } else {
                                            Sense::hover()
                                        },
                                    );
                                    if enabled && b.hovered() {
                                        ui.painter().rect_filled(br, r, pal.hover_bg());
                                    }
                                    let ic = if !enabled {
                                        pal.dim().gamma_multiply(0.4)
                                    } else if b.hovered() {
                                        pal.accent()
                                    } else {
                                        pal.fg()
                                    };
                                    if let Some(img) =
                                        self.icons.as_ref().and_then(|i| i.image(icon, 14.0, ic))
                                    {
                                        img.paint_at(
                                            ui,
                                            Rect::from_center_size(br.center(), Vec2::splat(14.0)),
                                        );
                                    }
                                    if b.on_hover_text(tip).clicked() {
                                        step = Some((o.id, d));
                                    }
                                }
                            }
                            if resp.drag_started() {
                                self.list_drag = Some(o.id);
                            }
                            if resp.clicked() {
                                pick = Some(o.id);
                            }
                        }
                        // Arrastrar: línea donde va a caer la capa.
                        if let Some(id) = self.list_drag {
                            if let Some(py) = ui.input(|i| i.pointer.interact_pos()).map(|p| p.y) {
                                let target = rows.iter().filter(|(_, r)| r.center().y < py).count();
                                let y = if target == 0 {
                                    rows[0].1.top()
                                } else {
                                    rows[target - 1].1.bottom()
                                };
                                let x = rows[0].1.x_range();
                                ui.painter().hline(x, y, Stroke::new(2.0, pal.accent()));
                                if !ui.input(|i| i.pointer.any_down()) {
                                    drop = Some((id, target));
                                    self.list_drag = None;
                                }
                            }
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        }
                    });
            });
            if let Some((id, d)) = step {
                self.move_layer(id, d);
            }
            if let Some(id) = lock_toggle {
                self.toggle_lock(id);
            }
            if let Some((id, target)) = drop {
                // Posición en la lista (0 = frente) → índice en objects (0 = fondo).
                if let Some(cur) = self.doc.objects.iter().position(|o| o.id == id) {
                    let from_display = n - 1 - cur;
                    let to_display = if target > from_display {
                        target - 1
                    } else {
                        target
                    };
                    if to_display != from_display {
                        self.snapshot();
                        let o = self.doc.objects.remove(cur);
                        self.doc.objects.insert(n - 1 - to_display, o);
                    }
                }
            }
            let ctrl = ui.input(|i| i.modifiers.command);
            if let (Some(id), true) = (pick, ctrl) {
                self.toggle_in_selection(id);
            } else if let Some(id) = pick {
                if self.tool == Tool::Crop {
                    self.selected = Some(id);
                    self.reset_crop();
                } else {
                    self.select(id);
                    self.group.clear();
                }
            }
        }

        if self.sel_ids().is_empty() {
            ui.add_space(8.0);
            Self::card(pal, ui, "LIENZO", |ui| {
                let (mut w, mut h) = (self.doc.w, self.doc.h);
                ui.horizontal(|ui| {
                    let a = ui.add(egui::DragValue::new(&mut w).range(1..=16384).suffix(" px"));
                    ui.label("×");
                    let b = ui.add(egui::DragValue::new(&mut h).range(1..=16384).suffix(" px"));
                    if (a.changed() || b.changed()) && (w != self.doc.w || h != self.doc.h) {
                        self.snapshot_once("canvas");
                        self.doc.resize_canvas(w, h, Vec2::ZERO);
                        self.canvas_manual = true;
                    }
                });
                // Conversor a tamaño de impresión: cm = px ÷ ppp × 2.54.
                let dpi = self.settings.dpi;
                let (mut wc, mut hc) = (px_to_cm(self.doc.w, dpi), px_to_cm(self.doc.h, dpi));
                ui.horizontal(|ui| {
                    fn cm(v: &mut f32) -> egui::DragValue<'_> {
                        egui::DragValue::new(v).range(0.01..=500.0).speed(0.05).fixed_decimals(2).suffix(" cm")
                    }
                    let a = ui.add(cm(&mut wc));
                    ui.label("×");
                    let b = ui.add(cm(&mut hc));
                    if a.changed() || b.changed() {
                        let (w, h) = (cm_to_px(wc, dpi), cm_to_px(hc, dpi));
                        if w != self.doc.w || h != self.doc.h {
                            self.snapshot_once("canvas");
                            self.doc.resize_canvas(w, h, Vec2::ZERO);
                            self.canvas_manual = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Resolución");
                    let mut d = self.settings.dpi;
                    let r = ui
                        .add(egui::DragValue::new(&mut d).range(10.0..=2400.0).speed(1.0).fixed_decimals(0).suffix(" ppp"))
                        .on_hover_text("Pixeles por pulgada al imprimir: 300 para fotos, 150 para borradores. Cambia los cm, no los pixeles.");
                    if r.changed() {
                        self.settings.dpi = d;
                    }
                    if r.drag_stopped() || r.lost_focus() {
                        self.settings.save();
                    }
                });
                if self.doc.objects.is_empty() {
                    ui.checkbox(&mut self.canvas_manual, "Conservar este tamaño al pegar")
                        .on_hover_text("La primera imagen se acomoda en el lienzo en vez de cambiarlo. Se activa solo al escribir un tamaño.");
                }
                ui.horizontal(|ui| {
                    if ui
                        .button("Ajustar al contenido")
                        .on_hover_text(
                            "Recorta o agranda el lienzo para que quepa justo lo que hay",
                        )
                        .clicked()
                    {
                        self.fit_canvas_to_content();
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Fondo");
                    let mut solid = self.doc.background.is_some();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if solid {
                            let mut c = self.doc.background.map(c32).unwrap_or(self.bg_pick);
                            if Self::color_btn(ui, &self.icons, pal, &mut self.picker, "bg", &mut c)
                            {
                                self.snapshot_once("bg");
                                self.doc.background = Some(rgba(c));
                                self.bg_pick = c;
                            }
                        }
                        if icons::segmented(
                            ui,
                            &mut solid,
                            &[(false, "Transparente"), (true, "Color")],
                            &pal,
                        ) {
                            self.snapshot();
                            self.doc.background = solid.then(|| rgba(self.bg_pick));
                        }
                    });
                });
                ui.label(
                    egui::RichText::new(
                        "Con nada seleccionado (Esc o clic fuera), jala las orillas del lienzo para agrandarlo sin deformar nada",
                    )
                    .small()
                    .color(pal.dim()),
                );
            });
        }

        if self.show_filters && self.tool != Tool::Crop {
            ui.add_space(8.0);
            self.filters_card(ui);
        }

        ui.add_space(8.0);
        ui.label(egui::RichText::new(&self.status).small().color(pal.dim()));
    }

    /// Borde (imágenes) y sombra (imágenes y formas). Devuelve si cambió algo.
    fn effects_ui(icons: &Option<icons::Icons>, picker: &mut Picker, pal: theme::Palette, ui: &mut egui::Ui, fx: &mut Effects, border: bool) -> bool {
        let mut ch = false;
        ui.add_space(4.0);
        if border {
            let mut on = fx.border.is_some();
            let (mut bc, mut bw) = fx.border.map(|(c, w)| (c32(c), w)).unwrap_or((Color32::WHITE, 4.0));
            ui.horizontal(|ui| {
                ch |= ui.checkbox(&mut on, "Borde").changed();
                if on {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ch |= Self::color_btn(ui, icons, pal, picker, "eff-border", &mut bc);
                        ch |= ui.add(egui::DragValue::new(&mut bw).range(0.5..=100.0).speed(0.2).suffix(" px")).changed();
                    });
                }
            });
            fx.border = on.then(|| (rgba(bc), bw));
        }
        let mut son = fx.shadow.is_some();
        let mut sh = fx.shadow.unwrap_or(Shadow { color: [0, 0, 0, 140], dx: 6.0, dy: 6.0, blur: 8.0 });
        let mut sc = c32(sh.color);
        ui.horizontal(|ui| {
            ch |= ui.checkbox(&mut son, "Sombra").changed();
            if son {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ch |= Self::color_btn(ui, icons, pal, picker, "eff-shadow", &mut sc);
                });
            }
        });
        if son {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Desplazamiento").color(pal.dim()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ch |= ui.add(egui::DragValue::new(&mut sh.dy).range(-200.0..=200.0).speed(0.2).prefix("y ")).changed();
                    ch |= ui.add(egui::DragValue::new(&mut sh.dx).range(-200.0..=200.0).speed(0.2).prefix("x ")).changed();
                });
            });
            ch |= Self::slider_row(ui, "Desenfoque", &mut sh.blur, 0.0..=60.0, " px");
        }
        sh.color = rgba(sc);
        fx.shadow = son.then_some(sh);
        ch
    }

    /// Negrita, itálica, alineación, contorno y sombra. Devuelve si cambió algo.
    fn style_ui(
        icons: &Option<icons::Icons>,
        picker: &mut Picker,
        pal: theme::Palette,
        ui: &mut egui::Ui,
        st: &mut TextStyle,
    ) -> bool {
        let mut ch = false;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let Some(icons) = icons else { return };
            ui.spacing_mut().item_spacing.x = 2.0;
            if icons
                .button(ui, "format-text-bold", st.bold, true, "Negritas", &pal)
                .clicked()
            {
                st.bold = !st.bold;
                ch = true;
            }
            if icons
                .button(ui, "format-text-italic", st.italic, true, "Itálica", &pal)
                .clicked()
            {
                st.italic = !st.italic;
                ch = true;
            }
            ui.add_space(10.0);
            for (a, icon, tip) in [
                (Align::Left, "format-justify-left", "Alinear a la izquierda"),
                (Align::Center, "format-justify-center", "Centrar"),
                (Align::Right, "format-justify-right", "Alinear a la derecha"),
            ] {
                if icons
                    .button(ui, icon, st.align == a, true, tip, &pal)
                    .clicked()
                    && st.align != a
                {
                    st.align = a;
                    ch = true;
                }
            }
        });
        let mut on = st.outline.is_some();
        let (mut oc, mut ow) = st
            .outline
            .map(|(c, w)| (c32(c), w))
            .unwrap_or((Color32::BLACK, 2.0));
        ui.horizontal(|ui| {
            ch |= ui.checkbox(&mut on, "Contorno").changed();
            if on {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ch |= Self::color_btn(ui, icons, pal, picker, "outline", &mut oc);
                    ch |= ui
                        .add(
                            egui::DragValue::new(&mut ow)
                                .range(0.5..=40.0)
                                .speed(0.1)
                                .suffix(" px"),
                        )
                        .changed();
                });
            }
        });
        st.outline = on.then(|| (rgba(oc), ow));
        let mut son = st.shadow.is_some();
        let mut sh = st.shadow.unwrap_or(Shadow {
            color: [0, 0, 0, 170],
            dx: 3.0,
            dy: 3.0,
            blur: 4.0,
        });
        let mut sc = c32(sh.color);
        ui.horizontal(|ui| {
            ch |= ui.checkbox(&mut son, "Sombra").changed();
            if son {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ch |= Self::color_btn(ui, icons, pal, picker, "shadow", &mut sc);
                });
            }
        });
        if son {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Desplazamiento").color(pal.dim()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ch |= ui
                        .add(
                            egui::DragValue::new(&mut sh.dy)
                                .range(-100.0..=100.0)
                                .speed(0.2)
                                .prefix("y "),
                        )
                        .changed();
                    ch |= ui
                        .add(
                            egui::DragValue::new(&mut sh.dx)
                                .range(-100.0..=100.0)
                                .speed(0.2)
                                .prefix("x "),
                        )
                        .changed();
                });
            });
            ch |= Self::slider_row(ui, "Desenfoque", &mut sh.blur, 0.0..=40.0, " px");
        }
        sh.color = rgba(sc);
        st.shadow = son.then_some(sh);
        ui.add_space(2.0);
        ch |= Self::slider_row(ui, "Letras", &mut st.letter, -20.0..=100.0, " px");
        ch |= Self::slider_row(ui, "Interlineado", &mut st.line, 0.5..=3.0, "×");
        ch
    }

    fn single_card(&mut self, ui: &mut egui::Ui, sel: &Option<Object>) {
        let pal = self.theme;
        let sel = sel.clone();
        let kind_name = match (&sel, self.tool) {
            (_, Tool::Crop) => "RECORTE",
            (Some(o), _) => match &o.kind {
                Kind::Image { .. } => "IMAGEN",
                Kind::Stroke { .. } => "TRAZO",
                Kind::Clone { .. } => "COPIA",
                Kind::Shape { .. } => "FORMA",
                Kind::Text { .. } => "TEXTO",
            },
            (None, Tool::Brush) => "PINCEL",
            (None, Tool::Clone) => "PINCEL DE COPIA",
            (None, Tool::Shape(_)) => "FORMA",
            (None, Tool::Text) => "TEXTO",
            (None, Tool::Select) => "SELECCIÓN",
        };
        Self::card(pal, ui, kind_name, |ui| match (&sel, self.tool) {
            (_, Tool::Crop) => self.crop_panel(ui),
            (Some(o), _) => self.object_props(ui, o.clone()),
            (None, Tool::Clone) => {
                Self::slider_row(ui, "Tamaño", &mut self.clone_width, 2.0..=300.0, " px");
                let mut hard = self.clone_hardness * 100.0;
                if Self::slider_row(ui, "Dureza", &mut hard, 0.0..=100.0, " %") {
                    self.clone_hardness = hard / 100.0;
                }
                match self.clone_src {
                    None => {
                        ui.label(egui::RichText::new("Ctrl+clic en el lienzo para elegir de dónde copiar.").color(pal.accent()));
                    }
                    Some(src) => {
                        ui.label(format!("Origen: {:.0}, {:.0}", src.x, src.y));
                        ui.horizontal(|ui| {
                            if ui.button("Reiniciar alineación").on_hover_text("El siguiente trazo vuelve a empezar en el origen").clicked() {
                                self.clone_offset = None;
                            }
                        });
                    }
                }
                ui.label(egui::RichText::new("Pinta donde quieras tapar: copia lo que hay alrededor del origen (la cruz). Los trazos siguientes mantienen la misma distancia.").small().color(pal.dim()));
            }
            (None, Tool::Brush) => {
                Self::color_row(
                    ui,
                    &self.icons,
                    pal,
                    &mut self.picker,
                    "brush",
                    "Color",
                    &mut self.brush_color,
                );
                Self::slider_row(ui, "Grosor", &mut self.brush_width, 1.0..=80.0, " px");
                ui.add_space(4.0);
                let w = ui.available_width();
                let label = if self.brush_new_layer { "Siguiente trazo: capa nueva" } else { "Nueva capa" };
                if ui
                    .add(egui::Button::selectable(self.brush_new_layer, label).min_size(Vec2::new(w, 28.0)))
                    .on_hover_text("Los trazos de un color van a la misma capa. Esto hace que el siguiente empiece una capa aparte.")
                    .clicked()
                {
                    self.brush_new_layer = !self.brush_new_layer;
                }
            }
            (None, Tool::Shape(_)) => {
                Self::color_row(
                    ui,
                    &self.icons,
                    pal,
                    &mut self.picker,
                    "stroke",
                    "Borde",
                    &mut self.stroke_color,
                );
                Self::slider_row(ui, "Grosor", &mut self.stroke_width, 0.0..=60.0, " px");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.fill_on, "Relleno");
                    if self.fill_on {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            Self::color_btn(
                                ui,
                                &self.icons,
                                pal,
                                &mut self.picker,
                                "fill",
                                &mut self.fill_color,
                            );
                        });
                    }
                });
                if self.tool == Tool::Shape(ShapeKind::Rect) {
                    Self::slider_row(ui, "Esquinas", &mut self.radius, 0.0..=100.0, " px");
                }
            }
            (None, Tool::Text) => {
                Self::color_row(
                    ui,
                    &self.icons,
                    pal,
                    &mut self.picker,
                    "text",
                    "Color",
                    &mut self.text_color,
                );
                Self::slider_row(ui, "Tamaño", &mut self.text_size, 6.0..=300.0, " px");
                let mut fam = self.text_family.clone();
                if self.font_picker(ui, &mut fam) | self.quick_fonts(ui, &mut fam) {
                    self.text_family = fam;
                }
                let mut st = self.text_style;
                if Self::style_ui(&self.icons, &mut self.picker, pal, ui, &mut st) {
                    self.text_style = st;
                }
                ui.label(
                    egui::RichText::new("Clic en el lienzo para poner texto")
                        .small()
                        .color(pal.dim()),
                );
            }
            (None, Tool::Select) => {
                ui.label(egui::RichText::new("Clic en un objeto para moverlo o escalarlo. Las imágenes y el texto siempre escalan parejo.").small().color(pal.dim()));
            }
        });
    }

    fn filters_card(&mut self, ui: &mut egui::Ui) {
        let pal = self.theme;
        Self::card(pal, ui, "FILTROS", |ui| {
            // Con algo seleccionado, a eso; sin selección, a toda la composición.
            let scope = !self.sel_ids().is_empty();
            let target = match (scope, self.is_group()) {
                (true, true) => format!("Aplicando al grupo ({} objetos)", self.group.len()),
                (true, false) => format!(
                    "Aplicando a: {}",
                    self.selected_obj()
                        .map(|o| Self::describe(o).1)
                        .unwrap_or_default()
                ),
                _ => "Aplicando a todo (fondo incluido)".to_string(),
            };
            ui.label(egui::RichText::new(target).color(pal.accent()));
            let current = if scope {
                self.selected_obj().map(|o| o.filters).unwrap_or_default()
            } else {
                self.doc.filters
            };
            let mut f = current;
            Self::slider_row(ui, "Brillo", &mut f.brightness, -100.0..=100.0, "");
            Self::slider_row(ui, "Contraste", &mut f.contrast, -100.0..=100.0, "");
            Self::slider_row(ui, "Saturación", &mut f.saturation, -100.0..=100.0, "");
            Self::slider_row(ui, "Temperatura", &mut f.temperature, -100.0..=100.0, "");
            Self::slider_row(ui, "Nitidez", &mut f.sharpness, 0.0..=100.0, "");
            Self::slider_row(ui, "Desenfoque", &mut f.blur, 0.0..=50.0, " px");
            let mut op = f.opacity * 100.0;
            if Self::slider_row(ui, "Opacidad", &mut op, 0.0..=100.0, " %") {
                f.opacity = op / 100.0;
            }
            ui.add_space(2.0);
            // Dos interruptores del mismo ancho.
            ui.columns(2, |cols| {
                for (col, (on, label)) in cols.iter_mut().zip([(&mut f.grayscale, "Escala de grises"), (&mut f.invert, "Invertir colores")]) {
                    let w = col.available_width();
                    if col.add_sized([w, 28.0], egui::Button::selectable(*on, label)).clicked() {
                        *on = !*on;
                    }
                }
            });
            let w = ui.available_width();
            if ui.add_enabled(!f.is_identity(), egui::Button::new("Quitar filtros").min_size(Vec2::new(w, 0.0))).clicked() {
                f = Filters::default();
            }
            if f != current {
                self.snapshot_once(if scope { "filters-sel" } else { "filters-all" });
                if scope {
                    for id in self.sel_ids() {
                        if let Some(o) = self.obj_mut(id) {
                            o.filters = f;
                            o.touch();
                        }
                    }
                } else {
                    self.doc.filters = f;
                    self.doc.objects.iter_mut().for_each(|o| o.touch());
                }
            }

        });
    }

    fn crop_panel(&mut self, ui: &mut egui::Ui) {
        let pal = self.theme;
        let Some(o) = self.selected_obj() else {
            ui.label(
                egui::RichText::new("Haz clic en la imagen u objeto que quieres recortar.")
                    .small()
                    .color(pal.dim()),
            );
            return;
        };
        let (_, name) = Self::describe(o);
        let b = o.bounds();
        ui.label(egui::RichText::new(name).color(pal.accent()));
        let Some(c) = self.crop else { return };
        let px = self.source_px();
        // Orillas recortadas en pixeles de la imagen original.
        let (full_w, full_h) = (
            (b.width() / px.x).round() as i64,
            (b.height() / px.y).round() as i64,
        );
        let mut l = ((c.min.x - b.min.x) / px.x).round() as i64;
        let mut t = ((c.min.y - b.min.y) / px.y).round() as i64;
        let mut r = ((b.max.x - c.max.x) / px.x).round() as i64;
        let mut bo = ((b.max.y - c.max.y) / px.y).round() as i64;
        let mut changed = false;
        egui::Grid::new("crop-edges")
            .num_columns(4)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label("Izquierda");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut l)
                            .range(0..=full_w - r - 1)
                            .suffix(" px"),
                    )
                    .changed();
                ui.label("Derecha");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut r)
                            .range(0..=full_w - l - 1)
                            .suffix(" px"),
                    )
                    .changed();
                ui.end_row();
                ui.label("Arriba");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut t)
                            .range(0..=full_h - bo - 1)
                            .suffix(" px"),
                    )
                    .changed();
                ui.label("Abajo");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut bo)
                            .range(0..=full_h - t - 1)
                            .suffix(" px"),
                    )
                    .changed();
                ui.end_row();
            });
        if changed {
            self.crop = Some(Rect::from_min_max(
                Pos2::new(b.min.x + l as f32 * px.x, b.min.y + t as f32 * px.y),
                Pos2::new(b.max.x - r as f32 * px.x, b.max.y - bo as f32 * px.y),
            ));
        }
        ui.label(format!(
            "Queda de {} × {} px",
            full_w - l - r,
            full_h - t - bo
        ));
        ui.add_space(4.0);
        // Botón principal: relleno de acento, texto del color de fondo.
        let ink = Color32::from_rgb(pal.base[0] as u8, pal.base[1] as u8, pal.base[2] as u8);
        let apply = ui
            .scope(|ui| {
                let w = &mut ui.visuals_mut().widgets;
                for (st, fill) in [
                    (&mut w.inactive, pal.accent()),
                    (&mut w.hovered, pal.highlight()),
                    (&mut w.active, pal.highlight()),
                ] {
                    st.weak_bg_fill = fill;
                    st.bg_fill = fill;
                    st.bg_stroke = Stroke::NONE;
                    st.fg_stroke = Stroke::new(1.5, ink);
                }
                let text = egui::RichText::new("Recortar").size(15.0).strong().color(ink);
                let btn = match self.icons.as_ref().and_then(|i| i.image("crop", 18.0, ink)) {
                    Some(img) => egui::Button::image_and_text(img, text),
                    None => egui::Button::new(text),
                };
                ui.add(btn.min_size(Vec2::new(ui.available_width(), 36.0)))
            })
            .inner;
        if apply.on_hover_text("Enter o doble clic adentro").clicked() {
            self.apply_crop();
        }
        ui.horizontal(|ui| {
            if ui.button("Restablecer").clicked() {
                self.reset_crop();
            }
            if ui.button("Cancelar").on_hover_text("Esc").clicked() {
                self.set_tool(Tool::Select);
            }
        });
        ui.label(egui::RichText::new("Arrastra los puntos para meter cada orilla; adentro para mover el recuadro. Doble clic en otro objeto (o elígelo en Objetos) para cambiar.").small().color(pal.dim()));
    }

    fn font_picker(&mut self, ui: &mut egui::Ui, family: &mut String) -> bool {
        let mut changed = false;
        egui::ComboBox::from_id_salt("font")
            .selected_text(family.as_str())
            .width(ui.available_width())
            .height(320.0)
            .show_ui(ui, |ui| {
                let f = self.font_filter.to_lowercase();
                let matches = |fam: &String| f.is_empty() || fam.to_lowercase().contains(&f);
                let installed: Vec<&String> = text::families().iter().map(|(fam, _)| fam).collect();
                // Favoritas (fuentes rápidas) primero, luego el resto.
                let favs: Vec<String> = self.settings.fonts.iter().filter(|fav| installed.contains(fav) && matches(fav)).cloned().collect();
                let rest: Vec<&String> = installed.iter().copied().filter(|fam| matches(fam) && !favs.contains(fam)).collect();
                let list: Vec<&String> = favs.iter().chain(rest.iter().copied()).collect();
                // ↑/↓ recorren la lista y aplican la fuente al momento (vista previa en el lienzo).
                // Se consumen antes de dibujar el buscador para que no muevan su cursor.
                let (up, down, enter) = ui.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                        i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                        i.consume_key(egui::Modifiers::NONE, Key::Enter),
                    )
                });
                let mut moved = false;
                if (up || down) && !list.is_empty() {
                    let cur = list.iter().position(|fam| *fam == family);
                    let next = match (cur, down) {
                        (Some(i), true) => (i + 1).min(list.len() - 1),
                        (Some(i), false) => i.saturating_sub(1),
                        (None, true) => 0,
                        (None, false) => list.len() - 1,
                    };
                    if list[next] != family {
                        *family = list[next].clone();
                        changed = true;
                    }
                    moved = true;
                }
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.font_filter)
                        .hint_text("Buscar fuente… (↑/↓ para probar)"),
                );
                if !search.has_focus() && !moved {
                    search.request_focus();
                }
                let mut star_toggle = None;
                for (i, fam) in list.iter().enumerate() {
                    if i == 0 && !favs.is_empty() {
                        ui.label(egui::RichText::new("FUENTES RÁPIDAS").size(11.0).color(self.theme.dim()));
                    }
                    if i == favs.len() && !favs.is_empty() {
                        ui.separator();
                    }
                    let fav = i < favs.len();
                    let (r, star) = ui
                        .horizontal(|ui| {
                            let star = Self::star_button(ui, fav, self.theme);
                            (ui.selectable_label(*fam == family, fam.as_str()), star)
                        })
                        .inner;
                    if star.on_hover_text(if fav { "Quitar de fuentes rápidas" } else { "Agregar a fuentes rápidas" }).clicked() {
                        star_toggle = Some((*fam).clone());
                    }
                    if *fam == family && moved {
                        r.scroll_to_me(Some(egui::Align::Center));
                    }
                    if r.clicked() {
                        *family = (*fam).clone();
                        changed = true;
                    }
                }
                if let Some(fam) = star_toggle {
                    self.settings.toggle_font(&fam);
                }
                if enter {
                    ui.close();
                }
            });
        changed
    }

    /// Estrella llena (favorita) o vacía.
    fn star_button(ui: &mut egui::Ui, on: bool, pal: theme::Palette) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
        let c = rect.center();
        let pts: Vec<Pos2> = (0..10)
            .map(|i| {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let r = if i % 2 == 0 { 7.0 } else { 3.0 };
                c + Vec2::new(a.cos(), a.sin()) * r
            })
            .collect();
        let col = if on { Color32::from_rgb(0xf5, 0xc5, 0x42) } else if resp.hovered() { pal.accent() } else { pal.dim() };
        if on {
            // Abanico desde el centro: la estrella no es convexa pero sí se ve completa desde él.
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(c, col);
            for p in &pts {
                mesh.colored_vertex(*p, col);
            }
            for i in 0..10u32 {
                mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 10);
            }
            ui.painter().add(egui::Shape::mesh(mesh));
        } else {
            ui.painter().add(egui::Shape::closed_line(pts, Stroke::new(1.2, col)));
        }
        resp
    }

    /// Botones de las fuentes rápidas (favoritas). Devuelve si se eligió una.
    fn quick_fonts(&mut self, ui: &mut egui::Ui, family: &mut String) -> bool {
        let pal = self.theme;
        if self.settings.fonts.is_empty() {
            ui.label(egui::RichText::new("Marca fuentes con ★ en la lista para tenerlas aquí a un clic.").small().color(pal.dim()));
            return false;
        }
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            for fam in self.settings.fonts.clone() {
                if ui.selectable_label(*family == fam, fam.as_str()).on_hover_text("Fuente rápida").clicked() && *family != fam {
                    *family = fam;
                    changed = true;
                }
            }
        });
        changed
    }

    /// 0 = 90° izquierda, 1 = 90° derecha, 2 = voltear horizontal, 3 = voltear vertical.
    /// Al girar, el ancho y el alto se intercambian alrededor del mismo centro.
    fn rotate_image(&mut self, id: u64, op: u8) {
        let Some(Kind::Image { src, rect }) = self.obj(id).map(|o| o.kind.clone()) else { return };
        let img = match op {
            0 => image::imageops::rotate270(src.as_ref()),
            1 => image::imageops::rotate90(src.as_ref()),
            2 => image::imageops::flip_horizontal(src.as_ref()),
            _ => image::imageops::flip_vertical(src.as_ref()),
        };
        let new_rect = if op < 2 { Rect::from_center_size(rect.center(), Vec2::new(rect.height(), rect.width())) } else { rect };
        self.snapshot();
        if let Some(o) = self.obj_mut(id) {
            o.kind = Kind::Image { src: std::sync::Arc::new(img), rect: new_rect };
            o.touch();
        }
    }

    fn browser_panel(&mut self, ui: &mut egui::Ui) {
        let pal = self.theme;
        let root = self.settings.browse_dir.clone().or_else(|| user_dir("PICTURES").filter(|p| p.is_dir()));
        // Carpeta actual: una subcarpeta de la principal, o la principal.
        let cwd = self.browser.cwd.clone().filter(|c| c.is_dir() && root.as_ref().is_some_and(|r| c.starts_with(r))).or(root.clone());
        let mut pick = false;
        let mut force = false;
        let mut go: Option<PathBuf> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if let Some(icons) = &self.icons {
                if icons.button_sized(ui, "folder-open", false, true, "Elegir la carpeta principal (se recuerda)", &pal, 28.0).clicked() {
                    pick = true;
                }
                let can_up = cwd.as_ref().zip(root.as_ref()).is_some_and(|(c, r)| c != r);
                if icons.button_sized(ui, "go-up", false, can_up, "Subir a la carpeta de arriba", &pal, 28.0).clicked() {
                    go = cwd.as_ref().and_then(|c| c.parent()).map(std::path::Path::to_path_buf);
                }
                if icons.button_sized(ui, "refresh", false, true, "Volver a leer la carpeta", &pal, 28.0).clicked() {
                    force = true;
                }
            }
            // Ruta: principal › sub › sub (cada parte lleva ahí).
            if let (Some(r), Some(c)) = (&root, &cwd) {
                let mut acc = r.clone();
                let rname = r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.display().to_string());
                if ui.add(egui::Button::new(egui::RichText::new(rname).strong()).frame(false)).on_hover_text(r.display().to_string()).clicked() {
                    go = Some(r.clone());
                }
                if let Ok(rest) = c.strip_prefix(r) {
                    for part in rest.components() {
                        acc.push(part);
                        ui.label(egui::RichText::new("›").color(pal.dim()));
                        let here = acc.clone();
                        if ui.add(egui::Button::new(part.as_os_str().to_string_lossy()).frame(false)).clicked() {
                            go = Some(here);
                        }
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let n = self.browser.entries.iter().filter(|e| !e.is_dir).count();
                ui.label(egui::RichText::new(format!("{n} imágenes · doble clic: pegar una copia · Ctrl+C: copiar")).small().color(pal.dim()));
            });
        });
        if pick {
            let cur = root.clone();
            self.run_dialog(
                ui.ctx(),
                move || {
                    let mut d = rfd::AsyncFileDialog::new();
                    if let Some(cur) = &cur {
                        d = d.set_directory(cur);
                    }
                    pollster::block_on(d.pick_folder()).map(|h| h.path().to_path_buf())
                },
                |app, p| {
                    if let Some(p) = p {
                        app.settings.browse_dir = Some(p.clone());
                        app.settings.save();
                        app.browser.cwd = Some(p);
                        app.browser.scroll = 0.0;
                    }
                },
            );
        }
        if let Some(g) = go {
            self.browser.cwd = Some(g);
            self.browser.scroll = 0.0;
            force = true;
        }
        let Some(dir) = self.browser.cwd.clone().filter(|c| c.is_dir()).or(cwd) else {
            ui.label(egui::RichText::new("Elige una carpeta con el ícono de la izquierda.").small().color(pal.dim()));
            return;
        };
        self.browser.refresh(&dir, force);
        self.browser.poll(ui.ctx());

        // Tira horizontal en cápsula con flechas a los lados.
        let r = pal.radius as f32 + 4.0;
        let mut step = 0.0f32;
        let mut open = None;
        let mut enter = None;
        // Alto de la tira medido antes del marco (descontando su margen), si no se sale de la barra.
        let h = (ui.available_height() - 2.0 * 4.0 - 2.0).max(48.0);
        egui::Frame::new().fill(pal.surface()).corner_radius(r).inner_margin(4.0).show(ui, |ui| {
            ui.set_height(h);
            ui.horizontal_top(|ui| {
                let arrow = |ui: &mut egui::Ui, icon: &str, tip: &str| -> bool {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(22.0, h), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, r, pal.hover_bg());
                    }
                    if let Some(img) = self.icons.as_ref().and_then(|i| i.image(icon, 14.0, if resp.hovered() { pal.accent() } else { pal.dim() })) {
                        img.paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(14.0)));
                    }
                    resp.on_hover_text(tip).clicked()
                };
                if arrow(ui, "left", "Anterior") {
                    step = -1.0;
                }
                let avail_w = ui.available_width() - 26.0;
                let th = h - 18.0; // alto de la miniatura; abajo va el nombre
                let out = egui::ScrollArea::horizontal()
                    .id_salt("browser-scroll")
                    .max_width(avail_w)
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .horizontal_scroll_offset(self.browser.scroll)
                    .max_height(h)
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            for e in &self.browser.entries {
                                let thumb = if e.is_dir { None } else { self.browser.thumbs.get(&e.path) };
                                let w = match (e.is_dir, thumb) {
                                    (true, _) => th,
                                    (false, Some(t)) => (th * t.dims.0 as f32 / t.dims.1.max(1) as f32).clamp(th * 0.5, th * 2.2),
                                    (false, None) => th,
                                };
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
                                if !ui.is_rect_visible(rect) {
                                    continue;
                                }
                                let img_rect = Rect::from_min_size(rect.min, Vec2::new(w, th));
                                if self.browser.layout.is_none_or(|(_, first)| first == Rect::NOTHING) {
                                    self.browser.layout = Some((Rect::NOTHING, rect));
                                }
                                let ir = (pal.radius as f32).min(8.0);
                                let name = e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                let selected = self.browser.selected.as_ref() == Some(&e.path);
                                if e.is_dir {
                                    ui.painter().rect_filled(img_rect, ir, if resp.hovered() { pal.hover_bg() } else { pal.card() });
                                    let col = if resp.hovered() { pal.accent() } else { pal.fg().gamma_multiply(0.8) };
                                    if let Some(img) = self.icons.as_ref().and_then(|i| i.image("folder", th * 0.42, col)) {
                                        img.paint_at(ui, Rect::from_center_size(img_rect.center(), Vec2::splat(th * 0.42)));
                                    }
                                } else if let Some(t) = thumb {
                                    egui::Image::new((t.tex.id(), img_rect.size())).corner_radius(ir).paint_at(ui, img_rect);
                                } else {
                                    ui.painter().rect_filled(img_rect, ir, pal.hover_bg());
                                }
                                if selected {
                                    ui.painter().rect_stroke(img_rect, ir, Stroke::new(2.0, pal.accent()), egui::StrokeKind::Inside);
                                } else if resp.hovered() && !e.is_dir {
                                    ui.painter().rect_stroke(img_rect, ir, Stroke::new(1.0, pal.fg()), egui::StrokeKind::Inside);
                                }
                                let galley = ui.painter().layout(name.clone(), egui::FontId::proportional(11.0), if e.is_dir { pal.fg() } else { pal.dim() }, w);
                                let label_pos = Pos2::new(rect.center().x - galley.size().x.min(w) / 2.0, img_rect.max.y + 2.0);
                                ui.painter().with_clip_rect(rect).galley(label_pos, galley, pal.fg());
                                let resp = if e.is_dir {
                                    resp.on_hover_text(format!("Abrir «{name}»"))
                                } else {
                                    // Vista previa grande al pasar el mouse.
                                    resp.on_hover_ui(|ui| {
                                        if let Some(t) = thumb {
                                            let ts = t.tex.resolution_vec2();
                                            let k = (320.0 / ts.x).min(320.0 / ts.y).min(1.0);
                                            ui.add(egui::Image::new((t.tex.id(), ts * k)));
                                            ui.label(egui::RichText::new(&name).strong());
                                            ui.label(egui::RichText::new(format!("{}×{} px · {:.0} KB", t.dims.0, t.dims.1, e.bytes as f32 / 1024.0)).small().color(pal.dim()));
                                        } else {
                                            ui.label(&name);
                                        }
                                    })
                                };
                                if resp.clicked() {
                                    if e.is_dir {
                                        enter = Some(e.path.clone());
                                    } else {
                                        self.browser.selected = Some(e.path.clone());
                                        self.browser.focus = true;
                                    }
                                }
                                if resp.double_clicked() && !e.is_dir {
                                    open = Some(e.path.clone());
                                }
                            }
                        });
                    });
                self.browser.scroll = out.state.clamped_offset().x;
                // Rueda normal (vertical) sobre la tira: la recorre de lado.
                if ui.rect_contains_pointer(out.inner_rect) {
                    let dy = ui.input(|i| i.smooth_scroll_delta.y);
                    if dy != 0.0 {
                        let max = (out.content_size.x - out.inner_rect.width()).max(0.0);
                        self.browser.scroll = (self.browser.scroll - dy).clamp(0.0, max);
                        ui.ctx().request_repaint();
                    }
                }
                if arrow(ui, "right", "Siguiente") {
                    step = 1.0;
                }
                if step != 0.0 {
                    self.browser.scroll = (self.browser.scroll + step * avail_w * 0.8).clamp(0.0, (out.content_size.x - avail_w).max(0.0));
                }
            });
        });
        if let Some(d) = enter {
            self.browser.cwd = Some(d);
            self.browser.scroll = 0.0;
        }
        if let Some(p) = open {
            self.paste_file(&p);
            self.browser.focus = true;
        }
    }

    /// Desde el explorador entra siempre una copia al lienzo, nunca se abre el archivo: con el lienzo
    /// vacío se olvida cualquier ruta anterior, así Guardar pregunta dónde y no pisa el original.
    fn paste_file(&mut self, p: &std::path::Path) {
        match image::open(p) {
            Ok(img) => {
                if self.doc.objects.is_empty() && !self.path.as_deref().is_some_and(project::is_project) {
                    self.path = None;
                }
                self.add_image(img.to_rgba8());
            }
            Err(e) => self.status = format!("No se pudo abrir {}: {e}", p.display()),
        }
    }

    /// La marca entra como una capa más (igual que al pegar) y queda seleccionada.
    fn insert_watermark(&mut self, path: &std::path::Path) {
        match image::open(path) {
            Ok(i) => {
                self.add_image(i.to_rgba8());
                self.status = "Marca de agua puesta: muévela o escálala".into();
            }
            Err(e) => self.status = format!("No se pudo abrir la marca: {e}"),
        }
    }

    /// Aplica un formato guardado: a lo seleccionado del mismo tipo o, si no hay, a la
    /// herramienta (lo siguiente que se dibuje o escriba sale con ese formato).
    fn apply_mark(&mut self, id: u64) {
        let Some(m) = self.settings.marks.iter().find(|m| m.id == id).cloned() else { return };
        let is_text = matches!(m.kind, Kind::Text { .. });
        let same = |o: &Object| matches!(o.kind, Kind::Text { .. }) == is_text && marks::can_save(o);
        let ids: Vec<u64> = self.sel_ids().into_iter().filter(|id| self.obj(*id).is_some_and(same)).collect();
        if !ids.is_empty() {
            let f = Format::from(&m);
            self.snapshot();
            for id in ids {
                if let Some(o) = self.obj_mut(id) {
                    f.apply(o);
                }
            }
            self.status = "Formato aplicado".into();
            return;
        }
        match &m.kind {
            Kind::Text { family, size, color, style, .. } => {
                (self.text_family, self.text_size, self.text_color, self.text_style) = (family.clone(), *size, c32(*color), *style);
                self.tool = Tool::Text;
                self.status = "Formato listo: el próximo texto sale así".into();
            }
            Kind::Shape { shape, stroke, width, fill, radius, .. } => {
                (self.stroke_color, self.stroke_width, self.radius) = (c32(*stroke), *width, *radius);
                self.fill_on = fill.is_some();
                if let Some(f) = fill {
                    self.fill_color = c32(*f);
                }
                self.tool = Tool::Shape(*shape);
                self.status = "Formato listo: la próxima figura sale así".into();
            }
            _ => {}
        }
        self.selected = None;
        self.group.clear();
    }

    /// Guarda el formato de la figura o el texto seleccionado (sin su contenido).
    fn save_mark(&mut self) {
        let Some(o) = self.selected_obj().filter(|_| !self.is_group()).cloned() else { return };
        if self.settings.add_mark(&o) {
            self.status = "Formato guardado".into();
        }
    }

    /// Recuadro de 64 px con miniatura y ✕ al pasar el mouse. Devuelve (clic, clic en la ✕).
    fn mark_tile(ui: &mut egui::Ui, pal: theme::Palette, tex: Option<&egui::TextureHandle>, tip: String) -> (bool, bool) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::click());
        ui.painter().rect_filled(rect, pal.radius as f32, if resp.hovered() { pal.hover_bg() } else { pal.surface() });
        if let Some(tex) = tex {
            let ts = tex.resolution_vec2();
            let k = (56.0 / ts.x).min(56.0 / ts.y);
            ui.painter().image(tex.id(), Rect::from_center_size(rect.center(), ts * k), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        let x_rect = Rect::from_center_size(rect.right_top() + Vec2::new(-9.0, 9.0), Vec2::splat(16.0));
        let over_x = resp.hovered() && ui.input(|i| i.pointer.hover_pos()).is_some_and(|h| x_rect.contains(h));
        if resp.hovered() {
            ui.painter().circle_filled(x_rect.center(), 8.0, if over_x { Color32::from_rgb(200, 60, 60) } else { Color32::from_black_alpha(170) });
            let c = x_rect.center();
            for (a, b) in [(Vec2::new(-3.5, -3.5), Vec2::new(3.5, 3.5)), (Vec2::new(-3.5, 3.5), Vec2::new(3.5, -3.5))] {
                ui.painter().line_segment([c + a, c + b], Stroke::new(1.5, Color32::WHITE));
            }
        }
        (resp.on_hover_text(tip).clicked(), over_x)
    }

    /// Recuadro "+" (atenuado si no se puede usar).
    fn plus_tile(ui: &mut egui::Ui, pal: theme::Palette, enabled: bool, tip: &str) -> bool {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(64.0), if enabled { Sense::click() } else { Sense::hover() });
        let hot = enabled && resp.hovered();
        ui.painter().rect_stroke(rect.shrink(1.0), pal.radius as f32, Stroke::new(1.0, if hot { pal.accent() } else { pal.line() }), egui::StrokeKind::Inside);
        let col = if hot { pal.accent() } else if enabled { pal.dim() } else { pal.line() };
        let c = rect.center();
        ui.painter().line_segment([c - Vec2::new(10.0, 0.0), c + Vec2::new(10.0, 0.0)], Stroke::new(2.0, col));
        ui.painter().line_segment([c - Vec2::new(0.0, 10.0), c + Vec2::new(0.0, 10.0)], Stroke::new(2.0, col));
        resp.on_hover_text(tip).clicked() && enabled
    }

    fn mark_section(ui: &mut egui::Ui, pal: theme::Palette, title: &str) {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(title).small().strong().color(pal.dim()));
    }

    fn watermark_card(&mut self, ui: &mut egui::Ui) {
        let pal = self.theme;
        let (mut insert, mut remove, mut add) = (None, None, false);
        let (mut apply_mark, mut remove_mark, mut save_mark) = (None, None, false);
        let sel = self.selected_obj().filter(|_| !self.is_group()).filter(|o| marks::can_save(o));
        let sel_text = sel.map(|o| matches!(o.kind, Kind::Text { .. }));
        for m in &self.settings.marks {
            if !self.mark_thumbs.contains_key(&m.id) {
                if let Some((pix, _)) = m.render(&Filters::default()) {
                    let img = image::DynamicImage::ImageRgba8(doc::pixmap_to_image(&pix));
                    let t = img.thumbnail(128, 128).to_rgba8();
                    let ci = egui::ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw());
                    let tex = ui.ctx().load_texture(format!("mark:{}", m.id), ci, egui::TextureOptions::LINEAR);
                    self.mark_thumbs.insert(m.id, tex);
                }
            }
        }
        Self::card(pal, ui, "MARCA DE AGUA", |ui| {
            Self::mark_section(ui, pal, "Imágenes");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                for p in self.settings.watermarks.clone() {
                    if !self.wm_thumbs.contains_key(&p) {
                        if let Ok(img) = image::open(&p) {
                            let t = img.thumbnail(128, 128).to_rgba8();
                            let ci = egui::ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw());
                            let tex = ui.ctx().load_texture(format!("wm:{}", p.display()), ci, egui::TextureOptions::LINEAR);
                            self.wm_thumbs.insert(p.clone(), tex);
                        }
                    }
                    let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let (clicked, over_x) = Self::mark_tile(ui, pal, self.wm_thumbs.get(&p), format!("{name}\nClic: poner en el lienzo · ✕: quitar de la lista"));
                    if clicked {
                        if over_x { remove = Some(p.clone()) } else { insert = Some(p.clone()) }
                    }
                }
                add = Self::plus_tile(ui, pal, true, "Agregar una imagen (tu logo, firma…) como marca de agua");
            });
            for (text, title, what) in [(false, "Formatos de figura", "figura"), (true, "Formatos de texto", "texto")] {
                Self::mark_section(ui, pal, title);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                    for m in self.settings.marks.iter().filter(|m| matches!(m.kind, Kind::Text { .. }) == text) {
                        let tip = format!("Clic: aplicar a la {what} seleccionada (sin selección, la próxima {what} sale así) · ✕: quitar de la lista");
                        let (clicked, over_x) = Self::mark_tile(ui, pal, self.mark_thumbs.get(&m.id), tip);
                        if clicked {
                            if over_x { remove_mark = Some(m.id) } else { apply_mark = Some(m.id) }
                        }
                    }
                    let ok = sel_text == Some(text);
                    let tip = if ok { format!("Guardar el formato de la {what} seleccionada") } else { format!("Selecciona una {what} para guardar su formato") };
                    if Self::plus_tile(ui, pal, ok, &tip) {
                        save_mark = true;
                    }
                });
            }
        });
        if add {
            Self::pick_files(ui.ctx(), self, "Imágenes", &IMAGE_EXTS, |app, ps| {
                for p in ps {
                    if let Err(e) = app.settings.add_watermark(&p) {
                        app.status = e;
                    }
                }
            });
        }
        if let Some(p) = remove {
            self.settings.remove_watermark(&p);
            self.wm_thumbs.remove(&p);
        }
        if let Some(p) = insert {
            self.insert_watermark(&p);
        }
        if save_mark {
            self.save_mark();
        }
        if let Some(id) = remove_mark {
            self.settings.remove_mark(id);
            self.mark_thumbs.remove(&id);
        }
        if let Some(id) = apply_mark {
            self.apply_mark(id);
        }
    }

    fn object_props(&mut self, ui: &mut egui::Ui, o: Object) {
        let id = o.id;
        match o.kind.clone() {
            Kind::Image { src, rect } => {
                ui.label(format!(
                    "{}×{} px · al {:.0} %",
                    src.width(),
                    src.height(),
                    rect.width() / src.width() as f32 * 100.0
                ));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if let Some(icons) = &self.icons {
                        if let Some(img) = icons.image("removebg", 18.0, self.theme.accent()) {
                            ui.add(img);
                        }
                    }
                    if ui.button("Quitar fondo").on_hover_text("Borra el color de fondo que toca las orillas de la imagen").clicked() {
                        self.remove_background();
                    }
                    if ui
                        .selectable_label(self.erase_pick, "Quitar con clic")
                        .on_hover_text("Haz clic en lo que sobre (por ejemplo el hueco de una letra) para borrar esa zona")
                        .clicked()
                    {
                        self.erase_pick = !self.erase_pick;
                    }
                });
                if self.erase_pick {
                    ui.checkbox(&mut self.erase_everywhere, "Ese color en toda la imagen")
                        .on_hover_text("Borra todas las zonas de ese color de un clic, aunque no estén conectadas");
                    ui.label(
                        egui::RichText::new("Clic sobre la imagen para borrar · Esc para terminar")
                            .small()
                            .color(self.theme.accent()),
                    );
                }
                Self::slider_row(ui, "Tolerancia", &mut self.bg_tolerance, 5.0..=150.0, "");
                ui.add_space(4.0);
                let mut op = o.filters.opacity * 100.0;
                if Self::slider_row(ui, "Opacidad", &mut op, 0.0..=100.0, " %") {
                    self.snapshot_once("opacity");
                    if let Some(o) = self.obj_mut(id) {
                        o.filters.opacity = op / 100.0;
                        o.touch();
                    }
                }
                let mut clip = o.clip;
                let mut kind = match clip {
                    Clip::None => 0,
                    Clip::Rounded(_) => 1,
                    Clip::Ellipse => 2,
                };
                // Girar / voltear.
                let pal = self.theme;
                let mut turn = None;
                ui.horizontal(|ui| {
                    ui.add_sized([86.0, 28.0], egui::Label::new("Girar"));
                    if let Some(icons) = &self.icons {
                        for (op, icon, tip) in [
                            (0u8, "object-rotate-left", "Girar 90° a la izquierda"),
                            (1, "object-rotate-right", "Girar 90° a la derecha"),
                            (2, "object-flip-horizontal", "Voltear horizontal"),
                            (3, "object-flip-vertical", "Voltear vertical"),
                        ] {
                            if icons.button_sized(ui, icon, false, true, tip, &pal, 30.0).clicked() {
                                turn = Some(op);
                            }
                        }
                    }
                });
                if let Some(op) = turn {
                    self.rotate_image(id, op);
                }
                ui.label("Forma");
                icons::segmented_fill(ui, &mut kind, &[(0, "Rectángulo"), (1, "Redondeado"), (2, "Elipse")], &pal);
                let last_radius = if let Clip::Rounded(r) = clip {
                    r
                } else {
                    (rect.width().min(rect.height()) * 0.1).round().max(1.0)
                };
                clip = match kind {
                    1 => Clip::Rounded(last_radius),
                    2 => Clip::Ellipse,
                    _ => Clip::None,
                };
                if let Clip::Rounded(mut r) = clip {
                    let max = (rect.width().min(rect.height()) / 2.0).max(1.0);
                    if Self::slider_row(ui, "Esquinas", &mut r, 0.0..=max, " px") {
                        clip = Clip::Rounded(r);
                    }
                }
                if clip != o.clip {
                    self.snapshot_once("clip");
                    if let Some(o) = self.obj_mut(id) {
                        o.clip = clip;
                        o.touch();
                    }
                }
                ui.add_space(4.0);
                let busy = self.upscaling.as_ref().is_some_and(|(uid, _)| *uid == id);
                let available = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("realesrgan-ncnn-vulkan").is_file()));
                ui.horizontal(|ui| {
                    let pal = self.theme;
                    if busy {
                        ui.spinner();
                        ui.label(format!("Escalando x{} con IA…", self.upscale_factor));
                    } else {
                        let b = ui.add_enabled(available && self.upscaling.is_none(), egui::Button::new("Escalar con IA"));
                        let b = if available { b.on_hover_text("Real-ESRGAN: más resolución sin perder nitidez") } else { b.on_disabled_hover_text("Falta realesrgan-ncnn-vulkan") };
                        if b.clicked() {
                            self.start_upscale(ui.ctx());
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            icons::segmented(ui, &mut self.upscale_factor, &[(1.5, "x1.5"), (2.0, "x2"), (4.0, "x4")], &pal);
                        });
                    }
                });
                if ui.button("Tamaño original").clicked() {
                    self.snapshot();
                    if let Some(o) = self.obj_mut(id) {
                        let b = o.bounds();
                        o.transform(
                            b,
                            Rect::from_min_size(
                                b.min,
                                Vec2::new(src.width() as f32, src.height() as f32),
                            ),
                        );
                    }
                }
            }
            Kind::Clone { width, hardness, .. } => {
                let (mut w, mut h) = (width, hardness * 100.0);
                let a = Self::slider_row(ui, "Tamaño", &mut w, 2.0..=300.0, " px");
                let b = Self::slider_row(ui, "Dureza", &mut h, 0.0..=100.0, " %");
                if a || b {
                    self.snapshot_once("props");
                    if let Some(o) = self.obj_mut(id) {
                        if let Kind::Clone { width, hardness, .. } = &mut o.kind {
                            *width = w;
                            *hardness = h / 100.0;
                        }
                        o.touch();
                    }
                }
            }
            Kind::Stroke { color, paths } => {
                let (mut c, mut w) = (c32(color), paths.last().map(|p| p.width).unwrap_or(6.0));
                let a = Self::color_row(
                    ui,
                    &self.icons,
                    self.theme,
                    &mut self.picker,
                    "obj-stroke-color",
                    "Color",
                    &mut c,
                );
                let b = Self::slider_row(ui, "Grosor", &mut w, 1.0..=80.0, " px");
                if a || b {
                    self.snapshot_once("props");
                    if let Some(o) = self.obj_mut(id) {
                        if let Kind::Stroke { color, paths } = &mut o.kind {
                            *color = rgba(c);
                            paths.iter_mut().for_each(|p| p.width = w);
                        }
                        o.touch();
                    }
                    self.brush_color = c;
                    self.brush_width = w;
                }
            }
            Kind::Shape {
                shape,
                stroke,
                width,
                fill,
                radius,
                ..
            } => {
                let (mut sc, mut w, mut fon, mut fc, mut r) = (
                    c32(stroke),
                    width,
                    fill.is_some(),
                    fill.map(c32).unwrap_or(self.fill_color),
                    radius,
                );
                let mut ch = Self::color_row(
                    ui,
                    &self.icons,
                    self.theme,
                    &mut self.picker,
                    "obj-border",
                    "Borde",
                    &mut sc,
                );
                ch |= Self::slider_row(ui, "Grosor", &mut w, 0.0..=60.0, " px");
                if !matches!(shape, ShapeKind::Line | ShapeKind::Arrow) {
                    ui.horizontal(|ui| {
                        ch |= ui.checkbox(&mut fon, "Relleno").changed();
                        if fon {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ch |= Self::color_btn(
                                        ui,
                                        &self.icons,
                                        self.theme,
                                        &mut self.picker,
                                        "obj-fill",
                                        &mut fc,
                                    );
                                },
                            );
                        }
                    });
                }
                if shape == ShapeKind::Rect {
                    ch |= Self::slider_row(ui, "Esquinas", &mut r, 0.0..=100.0, " px");
                }
                if ch {
                    self.snapshot_once("props");
                    if let Some(o) = self.obj_mut(id) {
                        if let Kind::Shape {
                            stroke,
                            width,
                            fill,
                            radius,
                            ..
                        } = &mut o.kind
                        {
                            *stroke = rgba(sc);
                            *width = w;
                            *fill = fon.then(|| rgba(fc));
                            *radius = r;
                        }
                        o.touch();
                    }
                    (
                        self.stroke_color,
                        self.stroke_width,
                        self.fill_on,
                        self.fill_color,
                        self.radius,
                    ) = (sc, w, fon, fc, r);
                }
            }
            Kind::Text {
                text: t,
                family,
                size,
                color,
                style,
                ..
            } => {
                let (mut t2, mut fam, mut sz, mut c, mut st) =
                    (t.clone(), family.clone(), size, c32(color), style);
                let field = ui.add(
                    egui::TextEdit::multiline(&mut t2)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                if self.focus_text && !ui.input(|i| i.pointer.any_down()) {
                    field.request_focus();
                    // Selecciona todo para escribir encima del "Texto" de ejemplo.
                    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.id) {
                        let all = egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(t2.chars().count()),
                        );
                        state.cursor.set_char_range(Some(all));
                        state.store(ui.ctx(), field.id);
                    }
                    self.focus_text = false;
                }
                let mut ch = t2 != t;
                ch |= self.font_picker(ui, &mut fam);
                ch |= self.quick_fonts(ui, &mut fam);
                ch |= Self::slider_row(ui, "Tamaño", &mut sz, 6.0..=300.0, " px");
                ch |= Self::color_row(
                    ui,
                    &self.icons,
                    self.theme,
                    &mut self.picker,
                    "obj-text",
                    "Color",
                    &mut c,
                );
                ch |= Self::style_ui(&self.icons, &mut self.picker, self.theme, ui, &mut st);
                if ch {
                    self.snapshot_once("props");
                    if let Some(o) = self.obj_mut(id) {
                        if let Kind::Text {
                            text,
                            family,
                            size,
                            color,
                            style,
                            ..
                        } = &mut o.kind
                        {
                            *text = t2;
                            *family = fam.clone();
                            *size = sz;
                            *color = rgba(c);
                            *style = st;
                        }
                        o.touch();
                    }
                    (
                        self.text_family,
                        self.text_size,
                        self.text_color,
                        self.text_style,
                    ) = (fam, sz, c, st);
                }
            }
        }
        ui.add_space(6.0);
        if !matches!(o.kind, Kind::Text { .. }) {
            let mut fx = o.effects;
            if Self::effects_ui(&self.icons, &mut self.picker, self.theme, ui, &mut fx, o.is_image()) {
                self.snapshot_once("effects");
                if let Some(obj) = self.obj_mut(id) {
                    obj.effects = fx;
                    obj.touch();
                }
            }
        }
        // Giro libre (también con la manija circular de arriba del objeto).
        let mut ang = o.rotation;
        if Self::slider_row(ui, "Ángulo", &mut ang, -180.0..=180.0, "°") {
            self.snapshot_once("rotation");
            if let Some(o) = self.obj_mut(id) {
                o.rotation = ang;
                o.touch();
            }
        }
        let mut act_brush: Option<bool> = None;
        let mut act_lock = false;
        let (act, del) = ui
            .horizontal(|ui| {
                let pal = self.theme;
                let Some(icons) = &self.icons else {
                    return (None, false);
                };
                let mut act = None;
                let mut del = false;
                if icons
                    .button(ui, "raise", false, true, "Traer al frente", &pal)
                    .clicked()
                {
                    act = Some(true);
                }
                if ui.small_button("Enviar atrás").clicked() {
                    act = Some(false);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icons
                        .button(ui, "delete", false, true, "Eliminar (Supr)", &pal)
                        .clicked()
                    {
                        del = true;
                    }
                    let locked = self.obj(id).is_some_and(|o| o.locked);
                    if icons
                        .button(ui, if locked { "changes-prevent" } else { "changes-allow" }, locked, true, if locked { "Desbloquear capa" } else { "Bloquear capa (no se mueve y los clics la atraviesan)" }, &pal)
                        .clicked()
                    {
                        act_lock = true;
                    }
                    let on = self.format_brush.is_some();
                    if icons
                        .button(ui, "format-painter", on, true, "Copiar formato (Ctrl+Shift+C): clic en otro objeto lo pega; con Shift, a varios", &pal)
                        .clicked()
                    {
                        act_brush = Some(!on);
                    }
                });
                (act, del)
            })
            .inner;
        if let Some(front) = act {
            self.reorder(front);
        }
        if act_lock {
            self.toggle_lock(id);
        }
        match act_brush {
            Some(true) => {
                self.format_brush = self.obj(id).map(Format::from);
                self.status = "Clic en otro objeto para pegarle el formato (Shift: a varios · Esc cancela)".into();
            }
            Some(false) => self.format_brush = None,
            None => {}
        }
        if del {
            self.delete_selected();
        }
    }
}

impl App {
    /// Paneles de la ventana; devuelve el ancho del panel derecho.
    fn panels(&mut self, ui: &mut egui::Ui) -> f32 {
        let card_fill = self.theme.card();
        egui::Panel::top("top")
            .frame(
                egui::Frame::new()
                    .fill(card_fill)
                    .inner_margin(egui::Margin::symmetric(10, 6)),
            )
            .show(ui, |ui| self.topbar(ui));
        if self.browser.visible {
            self.browser.layout = None;
            let bar = egui::Panel::bottom("browser")
                .exact_size(168.0)
                .resizable(false)
                .frame(egui::Frame::new().fill(card_fill).inner_margin(egui::Margin::symmetric(10, 6)))
                .show(ui, |ui| self.browser_panel(ui))
                .response
                .rect;
            if let Some((_, first)) = self.browser.layout {
                self.browser.layout = Some((bar, first));
            }
        }
        egui::Panel::left("tools")
            .exact_size(56.0)
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)))
            .show(ui, |ui| self.toolbar(ui));
        // Si cambia lo que muestra el panel (otra selección u herramienta), su alto cambia y el
        // desplazamiento se corregía un cuadro tarde: se veía un salto. Se descarta ese cuadro.
        let key = (self.selected, self.group.len(), Some(self.tool));
        if key != self.side_key {
            self.side_key = key;
            ui.ctx().request_discard("cambió el panel derecho");
        }
        // Ancho fijo: si algún control pidiera de más, egui agrandaría el panel en cada cuadro
        // (crecía sin parar hacia la izquierda con una imagen girada fuera del lienzo).
        let side = egui::Panel::right("side")
            .exact_size(300.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                left: 4,
                right: 12,
                top: 8,
                bottom: 8,
            }))
            .show(ui, |ui| {
                // En un Ui hijo que no le pasa su tamaño al panel: si algún control se sale del
                // ancho, egui recortaba el panel a 300 px corriendo su orilla izquierda, y el
                // área del lienzo crecía y el lienzo se recentraba (parpadeo, y un clic "quieto"
                // se volvía arrastre).
                let rect = ui.max_rect();
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                child.shrink_clip_rect(rect);
                egui::ScrollArea::vertical().show(&mut child, |ui| self.side(ui));
            })
            .response
            .rect
            .width();
        // Un color tomado que ningún selector recogió (cambió la selección) no debe quedarse colgado.
        self.picker.result = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| self.canvas_ui(ui));
        side
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // En Hyprland el fondo lo pone el compositor (desenfoque detrás de la ventana transparente);
        // macOS no pinta nada detrás, así que ahí va el color de fondo del tema, opaco.
        if cfg!(target_os = "macos") {
            let [r, g, b] = self.theme.base;
            [r / 255.0, g / 255.0, b / 255.0, 1.0]
        } else {
            [0.0; 4]
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.icons.is_none() {
            theme::install_font(&ctx);
            *self.ctx_slot.lock().unwrap() = Some(ctx.clone());
            self.icons = Some(icons::Icons::load(&ctx));
        }
        if let Some(p) = self.watcher.poll(&ctx) {
            self.theme = p;
        }
        self.now = ctx.input(|i| i.time);
        self.poll_paste();
        self.poll_dialog();
        self.poll_upscale();
        self.sync_group();
        self.shortcuts(&ctx);

        // Archivos soltados sobre la ventana.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        for p in dropped {
            self.open_path(p);
        }

        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or("sin título".into());
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "PowerImage — {name}{}",
            if self.dirty { " •" } else { "" }
        )));

        if self.viewer {
            let card_fill = self.theme.card();
            egui::Panel::top("top")
                .frame(egui::Frame::new().fill(card_fill).inner_margin(egui::Margin::symmetric(10, 6)))
                .show(ui, |ui| self.viewer_topbar(ui));
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| self.canvas_ui(ui));
        } else {
            self.panels(ui);
        }
    }
}

/// "foto.png" → "foto (copia).png", "foto (copia 2).png"…: el primero que no exista.
fn copy_name(p: &std::path::Path) -> PathBuf {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    // Copia de una copia: sigue la numeración en vez de encimar "(copia) (copia)".
    let base = match stem.rsplit_once(" (copia") {
        Some((b, end)) if end.strip_suffix(')').is_some_and(|n| n.trim().chars().all(|c| c.is_ascii_digit())) => b,
        _ => &stem,
    };
    let ext = p.extension().unwrap_or_default().to_string_lossy();
    (1..)
        .map(|n| if n == 1 { format!("{base} (copia).{ext}") } else { format!("{base} (copia {n}).{ext}") })
        .map(|name| p.with_file_name(name))
        .find(|p| !p.exists())
        .unwrap()
}

/// Carpeta del usuario: "PICTURES" o "DOCUMENTS" (en macOS no hay xdg-user-dir, pero son fijas).
fn user_dir(name: &str) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let folder = if name == "PICTURES" { "Pictures" } else { "Documents" };
        return Some(PathBuf::from(std::env::var_os("HOME")?).join(folder));
    }
    let o = std::process::Command::new("xdg-user-dir").arg(name).output().ok()?;
    Some(PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
}

fn main() -> eframe::Result {
    // Nombre del proceso (pestaña Procesos del dashboard, prefijo ff- como el resto).
    let _ = std::fs::write("/proc/self/comm", "ff-powerimage");
    // Varias imágenes: la primera define el lienzo, las demás entran como capas.
    // Abrir una imagen directamente la muestra en modo visor; `--edit` (Thunar) abre para editar.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let edit = args.iter().any(|a| a == "--edit");
    let paths: Vec<PathBuf> = args.iter().filter(|a| *a != "--edit").map(PathBuf::from).collect();
    let viewer = !edit && !paths.is_empty();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 800.0])
            .with_app_id("powerimage")
            .with_transparent(!cfg!(target_os = "macos"))
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "PowerImage",
        options,
        Box::new(move |_cc| {
            let mut app = App::new(None);
            for p in paths {
                app.open_path(p);
            }
            // Si no se pudo abrir nada, el editor normal deja ver el motivo en la barra de estado.
            if viewer && !app.doc.objects.is_empty() {
                app.viewer = true;
                app.selected = None;
                app.status.clear();
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_trims_selected_object() {
        let mut app = App::new(None);
        // Imagen 200×100: mitad izquierda roja, derecha azul.
        let img = image::RgbaImage::from_fn(200, 100, |x, _| {
            if x < 100 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        app.add_image(img);
        app.set_tool(Tool::Crop);
        assert!(app.selected.is_some());
        app.crop = Some(app.crop_rect(Pos2::new(90.0, 10.0), Pos2::new(150.0, 60.0)));
        app.apply_crop();
        // El lienzo no cambia; la imagen sí.
        assert_eq!((app.doc.w, app.doc.h), (200, 100));
        let o = &app.doc.objects[0];
        let Kind::Image { src, rect } = &o.kind else {
            panic!()
        };
        assert_eq!(src.dimensions(), (60, 50));
        assert_eq!(
            *rect,
            Rect::from_min_max(Pos2::new(90.0, 10.0), Pos2::new(150.0, 60.0))
        );
        assert_eq!(src.get_pixel(5, 5).0, [255, 0, 0, 255]);
        assert_eq!(src.get_pixel(20, 5).0, [0, 0, 255, 255]);
        // Imagen escalada: el recorte se calcula en pixeles originales.
        app.undo();
        let b = app.doc.objects[0].bounds();
        app.doc.objects[0].transform(b, Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 50.0)));
        app.selected = Some(app.doc.objects[0].id);
        app.crop = Some(app.crop_rect(Pos2::new(-20.0, 0.0), Pos2::new(50.0, 25.0)));
        app.apply_crop();
        let Kind::Image { src, rect } = &app.doc.objects[0].kind else {
            panic!()
        };
        assert_eq!(src.dimensions(), (100, 50));
        assert_eq!((rect.width(), rect.height()), (50.0, 25.0));
        // Una forma recortada se vuelve imagen.
        let mut shape = Object::new(Kind::Shape {
            shape: ShapeKind::Rect,
            a: Pos2::new(10.0, 10.0),
            b: Pos2::new(60.0, 60.0),
            stroke: [0, 0, 0, 255],
            width: 2.0,
            fill: Some([0, 255, 0, 255]),
            radius: 0.0,
        });
        shape.id = 999_999;
        app.doc.objects.push(shape);
        app.selected = Some(999_999);
        app.crop = Some(app.crop_rect(Pos2::new(20.0, 20.0), Pos2::new(40.0, 40.0)));
        app.apply_crop();
        assert!(app.obj(999_999).unwrap().is_image());
    }

    #[test]
    fn crop_with_handles_on_selected_layer() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::from_pixel(
            400,
            300,
            image::Rgba([255, 0, 0, 255]),
        ));
        app.add_image(image::RgbaImage::from_pixel(
            100,
            100,
            image::Rgba([0, 0, 255, 255]),
        ));
        let second = app.doc.objects[1].id;
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.set_tool(Tool::Crop);
        assert_eq!(app.selected, Some(second));
        // El recuadro arranca del tamaño completo de la segunda imagen (150..250, 100..200).
        assert_eq!(
            app.crop,
            Some(Rect::from_min_max(
                Pos2::new(150.0, 100.0),
                Pos2::new(250.0, 200.0)
            ))
        );
        // Arrastrar el punto de arriba a la izquierda hasta (175.4, 124.6): se pega a pixeles enteros.
        let sel = app.selected_obj().cloned();
        app.press(app.to_screen(Pos2::new(150.0, 100.0)), false, false, &sel);
        app.drag_to(app.to_screen(Pos2::new(175.4, 124.6)), false);
        app.release();
        assert_eq!(app.selected, Some(second));
        app.apply_crop();
        let Kind::Image { src, .. } = &app.doc.objects[1].kind else {
            panic!()
        };
        assert_eq!(src.dimensions(), (75, 75));
        let Kind::Image { src, .. } = &app.doc.objects[0].kind else {
            panic!()
        };
        assert_eq!(src.dimensions(), (400, 300));
    }

    /// Girada, se recorta igual: las manijas siguen a la imagen y lo que queda no se mueve.
    #[test]
    fn crop_works_on_rotated_image() {
        for angle in [90.0, -33.71] {
            let mut app = App::new(None);
            app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
            app.add_image(image::RgbaImage::from_pixel(400, 400, image::Rgba([255, 255, 255, 255])));
            // Izquierda roja, derecha azul.
            app.add_image(image::RgbaImage::from_fn(200, 100, |x, _| image::Rgba(if x < 100 { [255, 0, 0, 255] } else { [0, 0, 255, 255] })));
            let id = app.doc.objects[1].id;
            app.obj_mut(id).unwrap().rotation = angle;
            app.zoom = 1.0;
            app.pan = Vec2::ZERO;
            app.selected = Some(id);
            app.set_tool(Tool::Crop);
            assert_eq!(app.crop, Some(app.obj(id).unwrap().bounds()), "{}", app.status);
            let before = app.doc.export();
            // Orilla derecha (100..300 sin girar) metida hasta la mitad, siguiendo el giro.
            let center = Pos2::new(200.0, 200.0);
            let at = |app: &App, x: f32| app.to_screen(doc::rotate_point(Pos2::new(x, 200.0), center, angle));
            let sel = app.selected_obj().cloned();
            app.press(at(&app, 300.0), false, false, &sel);
            app.drag_to(at(&app, 200.0), false);
            app.release();
            // El recuadro ya chico se mueve por dentro y regresa a la orilla.
            app.press(at(&app, 150.0), false, false, &sel);
            app.drag_to(at(&app, 180.0), false);
            assert!((app.crop.unwrap().min.x - 130.0).abs() < 0.1, "{:?}", app.crop);
            app.drag_to(at(&app, 100.0), false);
            app.release();
            app.apply_crop();
            let o = app.obj(id).unwrap();
            let Kind::Image { src, .. } = &o.kind else { panic!() };
            assert_eq!((src.dimensions(), o.rotation), ((100, 100), angle));
            assert!(src.pixels().all(|p| p.0 == [255, 0, 0, 255]), "quedó la mitad roja");
            let after = app.doc.export();
            for x in [110.0, 150.0, 190.0] {
                let p = doc::rotate_point(Pos2::new(x, 200.0), center, angle);
                let (x, y) = (p.x as u32, p.y as u32);
                assert_eq!(after.get_pixel(x, y), before.get_pixel(x, y), "a {angle}° se movió");
            }
            let gone = doc::rotate_point(Pos2::new(250.0, 200.0), center, angle);
            assert_eq!(after.get_pixel(gone.x as u32, gone.y as u32).0, [255, 255, 255, 255]);
        }
    }

    /// La imagen tapa por completo la cuadrícula de transparencia, caiga donde caiga en la pantalla
    /// (se veía una línea de 1 px cuando la orilla quedaba a medio pixel).
    #[test]
    fn opaque_image_covers_the_checker() {
        for ppp in [1.0, 1.5] {
            let ctx = egui::Context::default();
            let mut app = App::new(None);
            app.viewer = true;
            app.add_image(image::RgbaImage::from_pixel(253, 102, image::Rgba([9, 9, 9, 255])));
            let mut bad = vec![];
            for n in 0..40 {
                // Solo al abrir: después la ventana cambia de tamaño y la imagen puede quedar a medio pixel.
                app.fit_pending = n == 0;
                let size = Vec2::new(500.0 + n as f32, 460.0 + (n / 3) as f32) / ppp;
                let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
                input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(ppp);
                let mut out = ctx.run_ui(input, |ui| app.canvas_ui(ui));
                out.textures_delta.clear();
                assert_eq!(ctx.pixels_per_point(), ppp);
                // Pixeles físicos que pinta cada textura: centro adentro de la malla y del recorte.
                let mut area = HashMap::new();
                for p in ctx.tessellate(out.shapes, ppp) {
                    let egui::epaint::Primitive::Mesh(m) = p.primitive else { continue };
                    let b = m.calc_bounds() * ppp;
                    let c = p.clip_rect * ppp;
                    let px = |lo: f32, hi: f32, clo: f32, chi: f32| ((lo - 0.5).ceil().max(clo.round()), (hi - 0.5).ceil().min(chi.round()));
                    area.insert(m.texture_id, (px(b.min.x, b.max.x, c.min.x, c.max.x), px(b.min.y, b.max.y, c.min.y, c.max.y)));
                }
                let (checker, img) = (area[&app.checker.as_ref().unwrap().id()], area[&app.tex.values().next().unwrap().1.id()]);
                if checker != img {
                    bad.push((n, checker, img));
                }
            }
            assert!(bad.is_empty(), "a {ppp}x se asoma la cuadrícula en {} de 40: {:?}", bad.len(), bad[0]);
        }
    }

    /// La copia y el proyecto nunca tocan el original, y el proyecto se reabre con sus capas.
    #[test]
    fn copy_and_project_leave_the_original_alone() {
        let dir = std::env::temp_dir().join(format!("powerimage-proj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("foto.png");
        image::RgbaImage::from_pixel(40, 30, image::Rgba([0, 0, 255, 255])).save(&file).unwrap();
        let original = std::fs::read(&file).unwrap();
        let ctx = egui::Context::default();
        let mut app = App::new(None);
        app.open_path(file.clone());
        app.doc.background = Some([255, 0, 0, 255]);
        app.add_image(image::RgbaImage::from_pixel(10, 10, image::Rgba([0, 255, 0, 255])));
        app.save_copy(&ctx);
        assert_eq!(app.path, Some(dir.join("foto (copia).png")), "{}", app.status);
        app.save(&ctx, false);
        app.save_copy(&ctx);
        assert_eq!(app.path, Some(dir.join("foto (copia 2).png")));
        assert_eq!(std::fs::read(&file).unwrap(), original);
        // Proyecto: Ctrl+S lo sigue actualizando aunque se saque un PNG.
        let proj = dir.join("foto.powerimage");
        app.save_to(proj.clone());
        app.save_to(dir.join("salida.png"));
        assert!(dir.join("salida.png").exists());
        assert_eq!(app.path, Some(proj.clone()));
        let want = app.doc.export();
        // Reabierto sobre un lienzo con cosas: entran las capas y deshacer suelta el archivo.
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::new(5, 5));
        app.open_path(proj.clone());
        assert_eq!((app.doc.objects.len(), app.dirty, app.path.clone()), (2, false, Some(proj.clone())), "{}", app.status);
        assert!(app.doc.export() == want);
        app.add_image(image::RgbaImage::new(5, 5));
        app.undo();
        assert_eq!(app.path, Some(proj), "deshacer dentro del proyecto lo conserva");
        app.undo();
        assert_eq!((app.doc.w, app.path.clone()), (5, None), "deshacer hasta el lienzo anterior no debe pisar el proyecto");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// El explorador pega una copia: ni con el lienzo vacío queda ligado al archivo original.
    #[test]
    fn browser_pastes_a_copy_without_linking_the_file() {
        let dir = std::env::temp_dir().join(format!("powerimage-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("original.png");
        image::RgbaImage::from_pixel(40, 30, image::Rgba([0, 0, 255, 255])).save(&file).unwrap();
        let mut app = App::new(None);
        app.paste_file(&file);
        assert_eq!((app.doc.objects.len(), app.doc.w, app.doc.h), (1, 40, 30));
        assert!(app.path.is_none(), "guardar pisaría el original");
        // Un archivo abierto y después borrado del lienzo tampoco deja su ruta.
        let mut app = App::new(None);
        app.open_path(file.clone());
        assert!(app.path.is_some());
        app.delete_selected();
        app.paste_file(&file);
        assert!(app.path.is_none(), "quedó la ruta del archivo anterior");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn background_and_filters() {
        let mut app = App::new(None);
        // Fondo de color sin objetos.
        app.doc.background = Some([255, 255, 255, 255]);
        assert_eq!(app.doc.export().get_pixel(50, 50).0, [255, 255, 255, 255]);
        app.doc.background = None;
        assert_eq!(app.doc.export().get_pixel(50, 50).0[3], 0);
        // Dos capas: rojo (todo el lienzo) y verde (chica).
        app.add_image(image::RgbaImage::from_pixel(
            100,
            100,
            image::Rgba([200, 0, 0, 255]),
        ));
        app.add_image(image::RgbaImage::from_pixel(
            20,
            20,
            image::Rgba([0, 200, 0, 255]),
        ));
        // Invertir solo la selección (la verde).
        app.doc.objects[1].filters.invert = true;
        let out = app.doc.export();
        assert_eq!(out.get_pixel(50, 50).0, [255, 55, 255, 255]);
        assert_eq!(out.get_pixel(5, 5).0, [200, 0, 0, 255]);
        // Escala de grises a todo.
        app.doc.filters.grayscale = true;
        let out = app.doc.export();
        let p = out.get_pixel(5, 5).0;
        assert!(p[0] == p[1] && p[1] == p[2]);
        // El desenfoque no vuelve transparente la orilla de una imagen opaca.
        app.doc.filters = Filters {
            blur: 6.0,
            ..Default::default()
        };
        assert_eq!(app.doc.export().get_pixel(0, 0).0[3], 255);
        // Brillo y contraste en cero no cambian nada.
        let f = Filters::default();
        assert_eq!(f.color([12, 130, 250]), [12, 130, 250]);
    }

    #[test]
    fn remove_region_clears_letter_hole() {
        // Fondo blanco con un anillo negro: el hueco blanco de adentro no toca la orilla.
        let img = image::RgbaImage::from_fn(60, 60, |x, y| {
            let d = ((x as f32 - 30.0).powi(2) + (y as f32 - 30.0).powi(2)).sqrt();
            if (12.0..20.0).contains(&d) {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            }
        });
        let bg = doc::remove_background(&img, 20.0);
        assert_eq!(bg.get_pixel(1, 1).0[3], 0);
        assert_eq!(
            bg.get_pixel(30, 30).0[3],
            255,
            "el hueco sigue ahí después de quitar el fondo"
        );
        let clean = doc::remove_region(&bg, 30, 30, 20.0, false);
        assert_eq!(clean.get_pixel(30, 30).0[3], 0);
        assert_eq!(
            clean.get_pixel(30, 15).0[3],
            255,
            "el anillo negro se queda"
        );
        // "En toda la imagen" borra el blanco aunque no esté conectado.
        let all = doc::remove_region(&img, 30, 30, 20.0, true);
        assert_eq!(all.get_pixel(1, 1).0[3], 0);
        assert_eq!(all.get_pixel(30, 30).0[3], 0);
    }

    #[test]
    fn opacity_and_clip() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::from_pixel(
            100,
            100,
            image::Rgba([0, 0, 255, 255]),
        ));
        app.doc.objects[0].filters.opacity = 0.5;
        let p = app.doc.export().get_pixel(50, 50).0;
        assert!((126..=129).contains(&p[3]), "alpha {}", p[3]);
        assert_eq!(&p[..3], &[0, 0, 255]);
        app.doc.objects[0].filters.opacity = 1.0;
        app.doc.objects[0].clip = Clip::Rounded(20.0);
        let out = app.doc.export();
        assert_eq!(out.get_pixel(0, 0).0[3], 0, "la esquina queda transparente");
        assert_eq!(out.get_pixel(50, 50).0[3], 255);
        assert_eq!(
            out.get_pixel(50, 0).0[3],
            255,
            "la orilla recta se conserva"
        );
        app.doc.objects[0].clip = Clip::Ellipse;
        let out = app.doc.export();
        assert_eq!(out.get_pixel(8, 8).0[3], 0);
        assert_eq!(out.get_pixel(50, 2).0[3], 255);
    }

    #[test]
    fn layers_move_up_and_down() {
        let mut app = App::new(None);
        for _ in 0..3 {
            app.add_image(image::RgbaImage::new(10, 10));
        }
        let ids: Vec<u64> = app.doc.objects.iter().map(|o| o.id).collect();
        app.move_layer(ids[0], 1);
        assert_eq!(
            app.doc.objects.iter().map(|o| o.id).collect::<Vec<_>>(),
            vec![ids[1], ids[0], ids[2]]
        );
        // En los extremos no hace nada ni deja pasos vacíos en el historial.
        let steps = app.undo.len();
        app.move_layer(ids[2], 1);
        assert_eq!(app.undo.len(), steps);
        app.undo();
        assert_eq!(
            app.doc.objects.iter().map(|o| o.id).collect::<Vec<_>>(),
            ids
        );
    }

    #[test]
    fn export_single_object() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::from_pixel(
            200,
            200,
            image::Rgba([255, 0, 0, 255]),
        ));
        // Capa de 100×50 mostrada al doble: se copia al tamaño en pantalla.
        app.add_image(image::RgbaImage::from_pixel(
            100,
            50,
            image::Rgba([0, 0, 255, 255]),
        ));
        let b = app.doc.objects[1].bounds();
        app.doc.objects[1].transform(
            b,
            Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(180.0, 90.0)),
        );
        let img = app.doc.export_object(&app.doc.objects[1]).unwrap();
        assert_eq!(img.dimensions(), (180, 90));
        assert_eq!(img.get_pixel(90, 45).0, [0, 0, 255, 255]);
        // Un texto se copia sin el margen transparente.
        let t = Object::new(Kind::Text {
            text: "Hola".into(),
            family: text::default_family(),
            size: 40.0,
            color: [0, 0, 0, 255],
            pos: Pos2::new(5.0, 5.0),
            style: TextStyle::default(),
        });
        let img = app.doc.export_object(&t).unwrap();
        assert!(
            img.height() < 60 && img.width() < 120,
            "{:?}",
            img.dimensions()
        );
        assert!(img.pixels().any(|p| p.0[3] == 255));
    }

    #[test]
    fn ctrl_click_groups_move_scale_and_filters() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::from_pixel(
            400,
            300,
            image::Rgba([255, 255, 255, 255]),
        ));
        app.add_image(image::RgbaImage::from_pixel(
            50,
            50,
            image::Rgba([255, 0, 0, 255]),
        ));
        app.add_image(image::RgbaImage::from_pixel(
            50,
            50,
            image::Rgba([0, 0, 255, 255]),
        ));
        let (a, b) = (app.doc.objects[1].id, app.doc.objects[2].id);
        // Las dos capas chicas quedan centradas una encima de otra; se separan.
        app.doc.objects[1].translate(Vec2::new(-100.0, 0.0));
        app.doc.objects[2].translate(Vec2::new(100.0, 0.0));
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.tool = Tool::Select;
        let click = |app: &mut App, p: Pos2, ctrl: bool| {
            app.now += 1.0;
            let sel = app.selected_obj().cloned();
            app.press(app.to_screen(p), false, ctrl, &sel);
            app.release();
            app.sync_group();
        };
        let ca = app.obj(a).unwrap().bounds().center();
        let cb = app.obj(b).unwrap().bounds().center();
        click(&mut app, ca, false);
        click(&mut app, cb, true);
        assert!(app.is_group());
        assert_eq!(app.sel_ids().len(), 2);
        // Arrastrar uno mueve los dos (con Alt, sin el imán de las guías).
        app.alt_down = true;
        app.now += 1.0;
        let sel = app.selected_obj().cloned();
        app.press(app.to_screen(ca), false, false, &sel);
        app.drag_to(app.to_screen(ca + Vec2::new(10.0, 20.0)), false);
        app.release();
        assert_eq!(
            app.obj(a).unwrap().bounds().center(),
            ca + Vec2::new(10.0, 20.0)
        );
        assert_eq!(
            app.obj(b).unwrap().bounds().center(),
            cb + Vec2::new(10.0, 20.0)
        );
        assert!(app.is_group());
        // Copiar el grupo da el área de los dos juntos (de orilla a orilla).
        let objs: Vec<&Object> = app.sel_ids().iter().filter_map(|id| app.obj(*id)).collect();
        let img = app.doc.export_objects(&objs).unwrap();
        assert_eq!(img.dimensions(), (250, 50));
        // Ctrl+clic otra vez saca uno: deja de ser grupo.
        let cb2 = app.obj(b).unwrap().bounds().center();
        click(&mut app, cb2, true);
        assert!(!app.is_group());
        assert_eq!(app.selected, Some(a));
    }

    #[test]
    fn clone_brush_copies_from_source() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        // Mitad izquierda roja, derecha azul.
        let img = image::RgbaImage::from_fn(200, 100, |x, _| if x < 100 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
        app.add_image(img);
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.set_tool(Tool::Clone);
        app.clone_hardness = 1.0;
        let press = |app: &mut App, p: Pos2, ctrl: bool| {
            app.now += 1.0;
            let sel = app.selected_obj().cloned();
            app.press(app.to_screen(p), false, ctrl, &sel);
        };
        // Sin origen no pinta.
        press(&mut app, Pos2::new(150.0, 50.0), false);
        app.release();
        assert_eq!(app.doc.objects.len(), 1);
        // Ctrl+clic en lo rojo, pintar en lo azul.
        press(&mut app, Pos2::new(40.0, 30.0), true);
        press(&mut app, Pos2::new(140.0, 30.0), false);
        app.drag_to(app.to_screen(Pos2::new(160.0, 30.0)), false);
        app.release();
        assert_eq!(app.doc.objects.len(), 2);
        let out = app.doc.export();
        assert_eq!(out.get_pixel(150, 30).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(150, 90).0, [0, 0, 255, 255], "fuera del trazo sigue azul");
        // El siguiente trazo conserva la distancia: (150, 70) copia de (50, 70), rojo.
        press(&mut app, Pos2::new(150.0, 70.0), false);
        app.release();
        assert_eq!(app.doc.export().get_pixel(150, 70).0, [255, 0, 0, 255]);
        // Mover el trazo no cambia lo que muestra.
        let id = app.doc.objects[1].id;
        app.obj_mut(id).unwrap().translate(Vec2::new(0.0, 5.0));
        assert_eq!(app.doc.export().get_pixel(150, 35).0, [255, 0, 0, 255]);
    }

    #[test]
    fn ai_upscale_defaults_to_one_and_a_half() {
        if std::process::Command::new("realesrgan-ncnn-vulkan").arg("-h").output().is_err() {
            return;
        }
        // Cuadrícula de pixeles grandes (como pixel art) generada aquí mismo.
        let face = image::RgbaImage::from_fn(64, 64, |x, y| {
            let c = ((x / 8 + y / 8) % 3) as u8;
            image::Rgba([60 + c * 60, 120, 200 - c * 50, 255])
        });
        let mut app = App::new(None);
        app.add_image(face);
        let rect_before = app.doc.objects[0].bounds();
        let ctx = egui::Context::default();
        app.start_upscale(&ctx);
        let t = std::time::Instant::now();
        while app.upscaling.is_some() && t.elapsed().as_secs() < 60 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            app.poll_upscale();
        }
        assert!(app.upscaling.is_none(), "{}", app.status);
        let Kind::Image { src, rect } = &app.doc.objects[0].kind else { panic!() };
        assert_eq!(src.dimensions(), (96, 96), "{}", app.status);
        assert_eq!(*rect, rect_before, "en el lienzo ocupa lo mismo");
        if let Ok(out) = std::env::var("OUT") {
            src.save(out).unwrap();
        }
    }

    #[test]
    fn watermark_and_quick_fonts_persist() {
        let tmp = std::env::temp_dir().join(format!("powerimage-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        // Solo esta prueba toca XDG_DATA_HOME.
        unsafe { std::env::set_var("XDG_DATA_HOME", &tmp) };
        let logo = tmp.join("logo.png");
        image::RgbaImage::from_pixel(100, 50, image::Rgba([0, 255, 0, 255])).save(&logo).unwrap();
        let mut app = App::new(None);
        app.settings = settings::Settings::default();
        let saved = app.settings.add_watermark(&logo).unwrap();
        assert!(saved.starts_with(tmp.join("powerimage/watermarks")));
        app.settings.toggle_font("Adwaita Sans");
        app.settings.save();
        // Al abrir otra vez, todo sigue ahí.
        let again = settings::Settings::load();
        assert_eq!(again.watermarks, vec![saved.clone()]);
        assert_eq!(again.fonts, vec!["Adwaita Sans".to_string()]);
        // Insertar: entra como capa (100×50 cabe en el lienzo) y queda seleccionada.
        app.add_image(image::RgbaImage::new(1000, 500));
        app.insert_watermark(&saved);
        let o = app.doc.objects.last().unwrap();
        assert_eq!((o.bounds().width(), o.bounds().height()), (100.0, 50.0));
        assert_eq!(app.selected, Some(o.id));
        app.settings.remove_watermark(&saved);
        assert!(!saved.exists());
        // Formatos de figura y de texto: solo el formato, sin el texto ni la geometría.
        let mut shape = Object::new(Kind::Shape { shape: ShapeKind::Ellipse, a: Pos2::new(10.0, 10.0), b: Pos2::new(210.0, 110.0), stroke: [255, 0, 0, 255], width: 6.0, fill: Some([0, 0, 255, 128]), radius: 0.0 });
        shape.filters.opacity = 0.5;
        shape.effects.shadow = Some(Shadow { color: [0, 0, 0, 200], dx: 3.0, dy: 4.0, blur: 5.0 });
        let style = TextStyle { bold: true, align: Align::Center, outline: Some(([255, 255, 255, 255], 2.0)), letter: 1.5, ..Default::default() };
        let text = Object::new(Kind::Text { text: "© Ralf".into(), family: "Adwaita Sans".into(), size: 40.0, color: [10, 20, 30, 255], pos: Pos2::new(5.0, 5.0), style });
        assert!(app.settings.add_mark(&shape) && app.settings.add_mark(&text));
        assert!(!app.settings.add_mark(&app.doc.objects[0]), "una imagen no se guarda como formato");
        let again = settings::Settings::load();
        assert_eq!(again.marks.len(), 2);
        let (s2, t2) = (&again.marks[0], &again.marks[1]);
        assert_eq!((s2.filters.opacity, s2.effects.shadow), (0.5, shape.effects.shadow));
        let Kind::Shape { fill: Some([0, 0, 255, 128]), width, .. } = s2.kind else { panic!() };
        assert_eq!(width, 6.0);
        let Kind::Text { text: ref txt, size, style: st, .. } = t2.kind else { panic!() };
        assert_eq!((txt.as_str(), size, st), ("Aa", 40.0, style), "el texto no se guarda");
        app.settings = again;
        let (sid, tid) = (app.settings.marks[0].id, app.settings.marks[1].id);
        // Con un texto seleccionado: le cambia el formato pero no lo que dice.
        let mine = Object::new(Kind::Text { text: "Hola".into(), family: "Adwaita Sans".into(), size: 12.0, color: [0, 0, 0, 255], pos: Pos2::new(50.0, 60.0), style: TextStyle::default() });
        app.selected = Some(mine.id);
        app.doc.objects.push(mine);
        let n = app.doc.objects.len();
        app.apply_mark(tid);
        assert_eq!(app.doc.objects.len(), n, "no agrega objetos");
        let Kind::Text { text: ref txt, size, style: st, color, pos, .. } = app.doc.objects.last().unwrap().kind else { panic!() };
        assert_eq!((txt.as_str(), size, st, color, pos), ("Hola", 40.0, style, [10, 20, 30, 255], Pos2::new(50.0, 60.0)));
        // Un formato de figura no toca un texto; sin figura seleccionada queda listo en la herramienta.
        app.apply_mark(sid);
        assert_eq!(app.tool, Tool::Shape(ShapeKind::Ellipse));
        assert!(app.fill_on && app.stroke_width == 6.0);
        let Kind::Text { size, .. } = app.doc.objects.last().unwrap().kind else { panic!() };
        assert_eq!(size, 40.0);
        app.settings.remove_mark(sid);
        assert_eq!(settings::Settings::load().marks.len(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pasting_own_copy_keeps_text_editable() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::new(400, 300));
        let t = Object::new(Kind::Text { text: "Hola".into(), family: "Adwaita Sans".into(), size: 40.0, color: [0, 0, 0, 255], pos: Pos2::new(20.0, 20.0), style: TextStyle::default() });
        let img = app.doc.export_objects(&[&t]).unwrap();
        app.obj_clip = Some((vec![t.clone()], img.clone()));
        let feed = |app: &mut App, imgs: Vec<image::RgbaImage>| {
            let (tx, rx) = mpsc::channel();
            tx.send(Ok(imgs)).unwrap();
            app.pasting = Some(rx);
            app.poll_paste();
        };
        // El portapapeles sigue con lo que copiamos: entra como texto, 10 px más allá.
        feed(&mut app, vec![img.clone()]);
        let o = app.doc.objects.last().unwrap();
        let Kind::Text { text, pos, .. } = &o.kind else { panic!("se pegó como imagen") };
        assert_eq!((text.as_str(), *pos), ("Hola", Pos2::new(30.0, 30.0)));
        assert_eq!(app.selected, Some(o.id));
        feed(&mut app, vec![img]);
        let Kind::Text { pos, .. } = &app.doc.objects.last().unwrap().kind else { panic!() };
        assert_eq!(*pos, Pos2::new(40.0, 40.0), "cada pegado avanza");
        // Otra imagen en el portapapeles (copiada fuera): se pega como imagen.
        feed(&mut app, vec![image::RgbaImage::new(5, 5)]);
        assert!(app.doc.objects.last().unwrap().is_image());
    }

    #[test]
    fn rotate_and_flip_image() {
        let mut app = App::new(None);
        // 4×2: esquina superior izquierda roja, el resto azul.
        let img = image::RgbaImage::from_fn(4, 2, |x, y| if x == 0 && y == 0 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
        app.add_image(img);
        app.add_image(image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 255, 255])));
        let id = app.doc.objects[0].id;
        app.rotate_image(id, 1);
        let Kind::Image { src, rect } = &app.obj(id).unwrap().kind else { panic!() };
        assert_eq!(src.dimensions(), (2, 4));
        assert_eq!(src.get_pixel(1, 0).0, [255, 0, 0, 255], "90° a la derecha: la esquina roja pasa arriba a la derecha");
        assert_eq!((rect.width(), rect.height(), rect.center()), (2.0, 4.0, Pos2::new(2.0, 1.0)));
        app.rotate_image(id, 0);
        app.rotate_image(id, 2);
        let Kind::Image { src, .. } = &app.obj(id).unwrap().kind else { panic!() };
        assert_eq!(src.get_pixel(3, 0).0, [255, 0, 0, 255], "volteada horizontal");
        app.undo();
        app.undo();
        app.undo();
        let Kind::Image { src, .. } = &app.obj(id).unwrap().kind else { panic!() };
        assert_eq!(src.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn free_rotation_renders_and_hits() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::from_pixel(300, 300, image::Rgba([255, 255, 255, 255])));
        // Barra roja horizontal de 200×20 centrada.
        app.add_image(image::RgbaImage::from_pixel(200, 20, image::Rgba([255, 0, 0, 255])));
        let id = app.doc.objects[1].id;
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.tool = Tool::Select;
        app.selected = Some(id);
        // Arrastrar la manija de giro 90° (de arriba hacia la derecha del centro).
        let o = app.obj(id).unwrap().clone();
        let (_, knob) = app.rotate_handle(&o);
        let c = o.bounds().center();
        app.press(knob, false, false, &Some(o.clone()));
        let r = c.distance(app.to_canvas(knob));
        app.drag_to(app.to_screen(c + Vec2::new(r, 0.0)), false);
        app.release();
        let rot = app.obj(id).unwrap().rotation;
        assert!((rot - 90.0).abs() < 0.5, "{rot}");
        // Ahora es vertical: rojo arriba del centro, blanco a los lados.
        let out = app.doc.export();
        assert_eq!(out.get_pixel(150, 80).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(230, 150).0, [255, 255, 255, 255]);
        // El clic respeta el giro.
        let o = app.obj(id).unwrap();
        assert!(o.hit(Pos2::new(150.0, 80.0), 0.0));
        assert!(!o.hit(Pos2::new(230.0, 150.0), 0.0));
        // Escalar desde una esquina estando girada no la deforma ni la descoloca.
        let b = o.bounds();
        let mut o2 = o.clone();
        o2.transform(b, Rect::from_center_size(b.center(), b.size() * 0.5));
        assert_eq!(o2.bounds().size(), Vec2::new(100.0, 10.0));
    }

    #[test]
    fn manual_canvas_keeps_its_size_on_first_paste() {
        let img = || image::RgbaImage::from_pixel(1000, 500, image::Rgba([10, 20, 30, 255]));
        let mut app = App::new(None);
        app.add_image(img());
        assert_eq!((app.doc.w, app.doc.h), (1000, 500), "sin tamaño manual la imagen define el lienzo");

        let mut app = App::new(None);
        app.doc.resize_canvas(400, 400, Vec2::ZERO);
        app.canvas_manual = true;
        app.add_image(img());
        assert_eq!((app.doc.w, app.doc.h), (400, 400), "el lienzo manual no cambia");
        let r = app.doc.objects[0].bounds();
        assert_eq!((r.width(), r.height()), (400.0, 200.0), "la imagen se encoge para caber");
        assert_eq!(r.min.y, 100.0, "y queda centrada");

        app.new_doc();
        assert!(!app.canvas_manual, "un lienzo nuevo vuelve al comportamiento normal");
    }

    #[test]
    fn cm_conversion_and_pdf_page_size() {
        assert_eq!(cm_to_px(21.0, 300.0), 2480);
        assert!((px_to_cm(2480, 300.0) - 21.0).abs() < 0.01);
        let dir = std::env::temp_dir().join(format!("powerimage-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.pdf");
        let mut img = image::RgbaImage::from_pixel(600, 300, image::Rgba([200, 0, 0, 255]));
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        pdf::write(&path, &img, 300.0).unwrap();
        let txt = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        assert!(txt.starts_with("%PDF-1.4"));
        assert!(txt.contains("/MediaBox [0 0 144.000 72.000]"), "600×300 px a 300 ppp = 2×1 pulgadas");
        assert!(txt.contains("/SMask 6 0 R"), "la transparencia va en una máscara");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn single_page_pdf_becomes_canvas() {
        let dir = std::env::temp_dir().join(format!("powerimage-openpdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Carta: mitad izquierda roja, derecha transparente (en papel, blanca).
        let img = image::RgbaImage::from_fn(850, 1100, |x, _| image::Rgba(if x < 425 { [255, 0, 0, 255] } else { [0; 4] }));
        let one = dir.join("carta.PDF");
        pdf::write(&one, &img, 100.0).unwrap();

        let mut app = App::new(None);
        app.settings.dpi = 150.0;
        app.open_path(one.clone());
        assert_eq!((app.doc.w, app.doc.h), (1275, 1650), "{}", app.status);
        let out = app.doc.export();
        assert_eq!(out.get_pixel(300, 800).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(1000, 800).0, [255, 255, 255, 255]);
        assert!(app.path.is_none() && !app.dirty, "guardar no debe pisar el PDF original");

        // Con algo abierto: lienzo nuevo, y deshacer recupera lo anterior.
        let mut app = App::new(None);
        app.settings.dpi = 100.0;
        app.add_image(image::RgbaImage::from_pixel(40, 30, image::Rgba([0, 0, 255, 255])));
        app.open_path(one.clone());
        assert_eq!((app.doc.w, app.doc.h, app.doc.objects.len()), (850, 1100, 1));
        app.undo();
        assert_eq!((app.doc.w, app.doc.h), (40, 30));

        // Varias páginas o basura: se avisa y no se toca nada.
        let raw = std::fs::read(&one).unwrap();
        let find = |pat: &[u8]| raw.windows(pat.len()).position(|w| w == pat).unwrap();
        let mut two = raw.clone();
        let at = find(b"/Kids [3 0 R] /Count 1 ");
        two.splice(at..at + 23, *b"/Kids [3 0 R 7 0 R] /Count 2 ");
        let at = two.windows(5).position(|w| w == b"xref\n").unwrap();
        two.splice(at..at, *b"7 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>\nendobj\n");
        let many = dir.join("dos.pdf");
        std::fs::write(&many, two).unwrap();
        app.open_path(many);
        assert!(app.status.contains("2 páginas"), "{}", app.status);
        let bad = dir.join("malo.pdf");
        std::fs::write(&bad, b"hola").unwrap();
        app.open_path(bad);
        assert!(app.status.contains("No se pudo abrir"), "{}", app.status);
        assert_eq!((app.doc.w, app.doc.h), (40, 30));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn crop_hides_filters_and_shows_crop_button() {
        fn texts(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
            match shape {
                egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::from_pixel(400, 300, image::Rgba([200, 200, 200, 255])));
        app.selected = Some(app.doc.objects[0].id);
        let ctx = egui::Context::default();
        theme::install_font(&ctx);
        let frame = |app: &mut App| {
            let mut found = vec![];
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 1600.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    if app.icons.is_none() {
                        app.icons = Some(icons::Icons::load(ui.ctx()));
                    }
                    app.panels(ui);
                });
                out.textures_delta.clear();
                found.clear();
                out.shapes.iter().for_each(|c| texts(&c.shape, &mut found));
            }
            found
        };
        let has = |f: &[(String, Rect)], t: &str| f.iter().any(|(s, _)| s == t);
        assert!(!has(&frame(&mut app), "FILTROS"), "los filtros arrancan ocultos");
        app.show_filters = true;
        assert!(has(&frame(&mut app), "FILTROS"), "con el botón activo se ven los filtros");
        app.set_tool(Tool::Crop);
        let f = frame(&mut app);
        assert!(!has(&f, "FILTROS"), "en recorte no se ven los filtros");
        assert!(has(&f, "Recortar"), "falta el botón Recortar");
    }

    #[test]
    fn side_panel_keeps_its_width_with_rotated_image() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::from_pixel(400, 300, image::Rgba([200, 200, 200, 255])));
        let id = app.doc.objects[0].id;
        app.obj_mut(id).unwrap().rotation = -33.71;
        app.selected = Some(id);
        let ctx = egui::Context::default();
        theme::install_font(&ctx);
        if let Some(p) = theme::load() {
            ctx.set_visuals(p.visuals());
            app.theme = p;
        }
        let mut widths = vec![];
        for _ in 0..60 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 560.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                if app.icons.is_none() {
                    app.icons = Some(icons::Icons::load(ui.ctx()));
                }
                widths.push(app.panels(ui));
            });
            out.textures_delta.clear();
        }
        let first = widths[3];
        let last = *widths.last().unwrap();
        assert!((last - first).abs() < 1.0, "el panel cambió de {first} a {last}: {widths:?}");
    }

    #[test]
    fn side_panel_keeps_width_while_dragging_rotation() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::from_pixel(400, 300, image::Rgba([200, 200, 200, 255])));
        let id = app.doc.objects[0].id;
        app.selected = Some(id);
        let ctx = egui::Context::default();
        theme::install_font(&ctx);
        let mut widths = vec![];
        let mut events: Vec<Vec<egui::Event>> = vec![vec![]; 5];
        let frame = |app: &mut App, ev: Vec<egui::Event>, widths: &mut Vec<f32>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 700.0))),
                events: ev,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                if app.icons.is_none() {
                    app.icons = Some(icons::Icons::load(ui.ctx()));
                }
                widths.push(app.panels(ui));
            });
            out.textures_delta.clear();
        };
        for ev in events.drain(..) {
            frame(&mut app, ev, &mut widths);
        }
        // Agarrar la manija de giro y dar vuelta.
        let o = app.obj(id).unwrap().clone();
        let (_, knob) = app.rotate_handle(&o);
        let c = app.to_screen(o.bounds().center());
        let r = c.distance(knob);
        frame(&mut app, vec![egui::Event::PointerMoved(knob)], &mut widths);
        frame(&mut app, vec![egui::Event::PointerButton { pos: knob, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }], &mut widths);
        for k in 0..60 {
            let a = (-90.0f32 + k as f32 * 3.0).to_radians();
            let p = c + Vec2::new(a.cos(), a.sin()) * r;
            frame(&mut app, vec![egui::Event::PointerMoved(p)], &mut widths);
        }
        let rot = app.obj(id).unwrap().rotation;
        frame(&mut app, vec![egui::Event::PointerButton { pos: c, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }], &mut widths);
        for _ in 0..30 {
            frame(&mut app, vec![], &mut widths);
        }
        let first = widths[3];
        let max = widths.iter().cloned().fold(0.0, f32::max);
        assert!(rot.abs() > 20.0, "no giró: {rot}");
        assert!((max - first).abs() < 1.0, "el panel creció de {first} a {max} (giro {rot}): {:?}", &widths[widths.len() - 10..]);
    }

    #[test]
    fn text_spacing_changes_size() {
        let mk = |letter: f32, line: f32| {
            Object::new(Kind::Text {
                text: "Hola\nmundo".into(),
                family: text::default_family(),
                size: 30.0,
                color: [0, 0, 0, 255],
                pos: Pos2::ZERO,
                style: TextStyle { letter, line, ..Default::default() },
            })
        };
        let base = mk(0.0, 1.0).bounds();
        let wide = mk(10.0, 1.0).bounds();
        let tall = mk(0.0, 2.0).bounds();
        assert!((wide.width() - base.width() - 40.0).abs() < 2.0, "{} vs {}", wide.width(), base.width());
        assert!(tall.height() > base.height() * 1.4);
    }

    #[test]
    fn color_adjustments() {
        let f = Filters { saturation: -100.0, ..Default::default() };
        let g = f.color([200, 50, 50]);
        assert!(g[0] == g[1] && g[1] == g[2]);
        let warm = Filters { temperature: 60.0, ..Default::default() }.color([128, 128, 128]);
        assert!(warm[0] > 128 && warm[2] < 128);
        let vivid = Filters { saturation: 80.0, ..Default::default() }.color([150, 100, 100]);
        assert!(vivid[0] > 150 && vivid[1] < 100);
        // La nitidez realza una orilla.
        let mut img = image::RgbaImage::from_pixel(20, 20, image::Rgba([100, 100, 100, 255]));
        for y in 0..20 {
            for x in 10..20 {
                img.put_pixel(x, y, image::Rgba([160, 160, 160, 255]));
            }
        }
        let mut pix = doc::image_to_pixmap(&img).unwrap();
        Filters { sharpness: 100.0, ..Default::default() }.apply(&mut pix, 1.0);
        let out = doc::pixmap_to_image(&pix);
        assert!(out.get_pixel(10, 10).0[0] > 160 && out.get_pixel(9, 10).0[0] < 100);
    }

    #[test]
    fn border_and_shadow() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::from_pixel(200, 200, image::Rgba([255, 255, 255, 255])));
        app.add_image(image::RgbaImage::from_pixel(60, 60, image::Rgba([0, 0, 255, 255])));
        let o = app.doc.objects.last_mut().unwrap();
        o.effects = Effects { border: Some(([255, 0, 0, 255], 6.0)), shadow: Some(Shadow { color: [0, 0, 0, 255], dx: 10.0, dy: 10.0, blur: 0.0 }) };
        o.touch();
        // La capa va de 70 a 130.
        let out = app.doc.export();
        assert_eq!(out.get_pixel(100, 70).0, [255, 0, 0, 255], "borde sobre la orilla");
        assert_eq!(out.get_pixel(100, 100).0, [0, 0, 255, 255], "adentro sigue la imagen");
        assert_eq!(out.get_pixel(136, 136).0, [0, 0, 0, 255], "sombra abajo a la derecha");
        assert_eq!(out.get_pixel(64, 64).0, [255, 255, 255, 255], "arriba a la izquierda no hay sombra");
    }

    #[test]
    fn copy_format_between_objects() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::new(300, 300));
        let mk_shape = |c: Rgba| Object::new(Kind::Shape { shape: ShapeKind::Rect, a: Pos2::new(10.0, 10.0), b: Pos2::new(60.0, 60.0), stroke: c, width: 2.0, fill: None, radius: 0.0 });
        let mut a = mk_shape([255, 0, 0, 255]);
        a.filters.opacity = 0.5;
        a.effects.shadow = Some(Shadow { color: [0, 0, 0, 200], dx: 3.0, dy: 3.0, blur: 2.0 });
        let Kind::Shape { width, fill, .. } = &mut a.kind else { panic!() };
        *width = 9.0;
        *fill = Some([0, 255, 0, 255]);
        let mut b = mk_shape([0, 0, 0, 255]);
        let f = Format::from(&a);
        f.apply(&mut b);
        let Kind::Shape { stroke, width, fill, .. } = &b.kind else { panic!() };
        assert_eq!((*stroke, *width, *fill), ([255, 0, 0, 255], 9.0, Some([0, 255, 0, 255])));
        assert_eq!(b.filters.opacity, 0.5);
        assert!(b.effects.shadow.is_some());
        // De forma a imagen: pasan filtros y sombra, no los colores de la forma.
        let img_id = app.doc.objects[0].id;
        f.apply(app.obj_mut(img_id).unwrap());
        assert_eq!(app.obj(img_id).unwrap().filters.opacity, 0.5);
    }

    #[test]
    fn alignment_guides_snap_to_canvas_center() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::new(400, 300));
        app.add_image(image::RgbaImage::new(50, 50));
        let id = app.doc.objects[1].id;
        app.obj_mut(id).unwrap().translate(Vec2::new(-100.0, -80.0));
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.tool = Tool::Select;
        app.selected = Some(id);
        let c = app.obj(id).unwrap().bounds().center();
        app.now += 1.0;
        let sel = app.selected_obj().cloned();
        app.press(app.to_screen(c), false, false, &sel);
        // Soltarla cerca (a 3 px) del centro del lienzo: se pega exacto.
        app.drag_to(app.to_screen(c + Vec2::new(97.0, 77.0)), false);
        assert_eq!(app.obj(id).unwrap().bounds().center(), Pos2::new(200.0, 150.0));
        assert!(app.guides.contains(&(true, 200.0)) && app.guides.contains(&(false, 150.0)));
        // Con Alt se mueve libre.
        app.alt_down = true;
        app.drag_to(app.to_screen(c + Vec2::new(97.0, 77.0)), false);
        assert_eq!(app.obj(id).unwrap().bounds().center(), c + Vec2::new(97.0, 77.0));
        app.release();
        assert!(app.guides.is_empty());
    }

    #[test]
    fn marquee_select_align_and_distribute() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::new(500, 400));
        for _ in 0..3 {
            app.add_image(image::RgbaImage::new(40, 40));
        }
        let ids: Vec<u64> = app.doc.objects[1..].iter().map(|o| o.id).collect();
        // Separadas: x = 50, 150, 400 y alturas distintas.
        for (id, d) in ids.iter().zip([Vec2::new(-180.0, -100.0), Vec2::new(-80.0, 0.0), Vec2::new(170.0, 60.0)]) {
            app.obj_mut(*id).unwrap().translate(d);
        }
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.tool = Tool::Select;
        // Recuadro con Shift (la imagen base está debajo), que encierre las tres pero no la base.
        app.now += 1.0;
        app.press(app.to_screen(Pos2::new(10.0, 10.0)), true, false, &None);
        app.drag_to(app.to_screen(Pos2::new(490.0, 390.0)), true);
        app.release();
        assert!(app.is_group());
        let mut sel = app.sel_ids();
        sel.sort();
        let mut want = ids.clone();
        want.sort();
        assert_eq!(sel, want, "la base no queda dentro del recuadro");
        // Alinear arriba.
        app.align(3);
        let tops: Vec<f32> = ids.iter().map(|id| app.obj(*id).unwrap().bounds().min.y).collect();
        assert!(tops.iter().all(|t| (t - tops[0]).abs() < 1e-3), "{tops:?}");
        // Repartir con espacios iguales: el primero y el último no se mueven.
        let xs = |app: &App| -> Vec<(f32, f32)> { ids.iter().map(|id| { let b = app.obj(*id).unwrap().bounds(); (b.min.x, b.max.x) }).collect() };
        let before = xs(&app);
        app.distribute(true, None);
        let after = xs(&app);
        assert_eq!(after[0], before[0]);
        assert_eq!(after[2], before[2]);
        let (g1, g2) = (after[1].0 - after[0].1, after[2].0 - after[1].1);
        assert!((g1 - g2).abs() < 1e-3, "{g1} {g2}");
        // Espacio fijo de 10 px.
        app.distribute(true, Some(10.0));
        let fixed = xs(&app);
        assert!((fixed[1].0 - fixed[0].1 - 10.0).abs() < 1e-3 && (fixed[2].0 - fixed[1].1 - 10.0).abs() < 1e-3);
        // Clic en vacío sin arrastrar suelta la selección.
        app.now += 1.0;
        app.press(app.to_screen(Pos2::new(-50.0, -50.0)), false, false, &None);
        app.release();
        assert!(app.sel_ids().is_empty());
    }

    #[test]
    fn alt_drag_on_corner_crops_image() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::from_fn(200, 100, |x, _| if x < 100 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) }));
        let id = app.doc.objects[0].id;
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.tool = Tool::Select;
        app.selected = Some(id);
        app.alt_down = true;
        // Esquina de abajo a la derecha (200, 100) → (150, 60).
        let o = app.obj(id).cloned();
        app.now += 1.0;
        app.press(app.to_screen(Pos2::new(200.0, 100.0)), false, false, &o);
        app.drag_to(app.to_screen(Pos2::new(150.0, 60.0)), false);
        app.release();
        let Kind::Image { src, rect } = &app.obj(id).unwrap().kind else { panic!() };
        assert_eq!(src.dimensions(), (150, 60));
        assert_eq!(*rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(150.0, 60.0)), "la esquina contraria no se mueve");
        assert_eq!(src.get_pixel(140, 10).0, [0, 0, 255, 255]);
        // Con Alt se ven también las manijas de los lados: la izquierda recorta solo esa orilla.
        let o = app.obj(id).cloned();
        app.now += 1.0;
        app.press(app.to_screen(Pos2::new(0.0, 30.0)), false, false, &o);
        app.drag_to(app.to_screen(Pos2::new(120.0, 30.0)), false);
        app.release();
        let Kind::Image { src, rect } = &app.obj(id).unwrap().kind else { panic!() };
        assert_eq!((src.dimensions(), rect.min), ((30, 60), Pos2::new(120.0, 0.0)));
        assert_eq!(src.get_pixel(0, 0).0, [0, 0, 255, 255]);
        // Sin Alt, la esquina escala como siempre.
        app.alt_down = false;
        app.undo();
        app.undo();
        let Kind::Image { src, .. } = &app.obj(id).unwrap().kind else { panic!() };
        assert_eq!(src.dimensions(), (200, 100));
    }

    #[test]
    fn shape_tool_click_on_shape_selects_it() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::new(400, 300));
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.set_tool(Tool::Shape(ShapeKind::Rect));
        let drag = |app: &mut App, a: Pos2, b: Pos2| {
            app.now += 1.0;
            let sel = app.selected_obj().cloned();
            app.press(app.to_screen(a), false, false, &sel);
            app.drag_to(app.to_screen(b), false);
            app.release();
        };
        // Dos rectángulos seguidos sin volver a elegir la herramienta.
        drag(&mut app, Pos2::new(20.0, 20.0), Pos2::new(80.0, 80.0));
        drag(&mut app, Pos2::new(50.0, 50.0), Pos2::new(150.0, 120.0));
        assert_eq!(app.doc.objects.len(), 3);
        assert_eq!(app.tool, Tool::Shape(ShapeKind::Rect));
        // Clic sobre la imagen base (no es forma): sigue la herramienta.
        drag(&mut app, Pos2::new(300.0, 250.0), Pos2::new(300.0, 250.0));
        assert_eq!(app.tool, Tool::Shape(ShapeKind::Rect));
        // Clic sobre el primer rectángulo: pasa a Seleccionar con él elegido.
        let first = app.doc.objects[1].id;
        drag(&mut app, Pos2::new(30.0, 30.0), Pos2::new(30.0, 30.0));
        assert_eq!(app.tool, Tool::Select);
        assert_eq!(app.selected, Some(first));
        assert_eq!(app.doc.objects.len(), 3);
    }

    #[test]
    fn browser_lists_newest_first_and_renders() {
        let tmp = std::env::temp_dir().join(format!("powerimage-browse-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for (i, name) in ["vieja.png", "media.jpg", "nueva.webp"].iter().enumerate() {
            let img = image::RgbImage::from_pixel(30 + i as u32 * 10, 20, image::Rgb([i as u8 * 80, 0, 0]));
            let p = tmp.join(name);
            match i {
                2 => image::DynamicImage::ImageRgb8(img).to_rgba8().save(&p).unwrap(),
                _ => img.save(&p).unwrap(),
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::write(tmp.join("notas.txt"), "no es imagen").unwrap();
        std::fs::create_dir_all(tmp.join("Capturas")).unwrap();
        image::RgbImage::new(8, 8).save(tmp.join("Capturas/dentro.png")).unwrap();
        std::fs::create_dir_all(tmp.join(".oculta")).unwrap();
        let mut app = App::new(None);
        app.settings.browse_dir = Some(tmp.clone());
        app.browser.visible = true;
        app.browser.refresh(&tmp, true);
        let names: Vec<String> = app.browser.entries.iter().map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["Capturas", "nueva.webp", "media.jpg", "vieja.png"], "carpetas primero, ocultas fuera");
        // Entrar a la subcarpeta.
        app.browser.refresh(&tmp.join("Capturas"), true);
        assert_eq!(app.browser.entries.len(), 1);
        app.browser.refresh(&tmp, true);
        // El panel se arma sin trabarse y las miniaturas llegan del hilo.
        let ctx = egui::Context::default();
        *app.ctx_slot.lock().unwrap() = Some(ctx.clone());
        let t = std::time::Instant::now();
        while app.browser.thumbs.len() < 3 && t.elapsed().as_secs() < 10 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 700.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if app.icons.is_none() {
                    app.icons = Some(icons::Icons::load(ui.ctx()));
                }
                app.panels(ui);
            });
            out.textures_delta.clear();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert_eq!(app.browser.thumbs.len(), 3);
        // La primera miniatura cabe completa en la barra, pegada arriba (sin margen de sobra).
        let (bar, first) = app.browser.layout.unwrap();
        assert!(first.bottom() <= bar.bottom() + 0.5, "se sale por abajo: {first:?} en {bar:?}");
        assert!(first.top() - bar.top() < 60.0, "demasiado abajo: {first:?} en {bar:?}");
        assert_eq!(app.browser.thumbs[&tmp.join("vieja.png")].dims, (30, 20));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mouse_wheel_scrolls_browser_strip() {
        let tmp = std::env::temp_dir().join(format!("powerimage-wheel-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for i in 0..30 {
            image::RgbImage::new(40, 30).save(tmp.join(format!("img{i:02}.png"))).unwrap();
        }
        let mut app = App::new(None);
        app.settings.browse_dir = Some(tmp.clone());
        app.browser.visible = true;
        let ctx = egui::Context::default();
        *app.ctx_slot.lock().unwrap() = Some(ctx.clone());
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 700.0))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if app.icons.is_none() {
                    app.icons = Some(icons::Icons::load(ui.ctx()));
                }
                app.panels(ui);
            });
            out.textures_delta.clear();
        };
        let t = std::time::Instant::now();
        while app.browser.thumbs.len() < 30 && t.elapsed().as_secs() < 10 {
            frame(&mut app, vec![]);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        frame(&mut app, vec![]);
        let (_, first) = app.browser.layout.unwrap();
        let over = first.center();
        frame(&mut app, vec![egui::Event::PointerMoved(over)]);
        assert_eq!(app.browser.scroll, 0.0);
        for _ in 0..3 {
            frame(&mut app, vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, -120.0), phase: egui::TouchPhase::Move, modifiers: Default::default(), source: egui::MouseWheelSource::Wheel }]);
        }
        for _ in 0..30 {
            frame(&mut app, vec![]);
        }
        assert!(app.browser.scroll > 50.0, "la rueda no movió la tira: {}", app.browser.scroll);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn brush_strokes_share_one_layer_per_color() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::new(400, 300));
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.set_tool(Tool::Brush);
        let stroke = |app: &mut App, y: f32| {
            app.now += 1.0;
            app.press(app.to_screen(Pos2::new(20.0, y)), false, false, &None);
            app.drag_to(app.to_screen(Pos2::new(120.0, y)), false);
            app.release();
        };
        let layers = |app: &App| app.doc.objects.iter().filter(|o| matches!(o.kind, Kind::Stroke { .. })).count();
        app.brush_color = Color32::RED;
        stroke(&mut app, 20.0);
        stroke(&mut app, 40.0);
        stroke(&mut app, 60.0);
        assert_eq!(layers(&app), 1, "mismo color, misma capa");
        app.brush_color = Color32::BLUE;
        stroke(&mut app, 80.0);
        assert_eq!(layers(&app), 2, "otro color, otra capa");
        app.brush_color = Color32::RED;
        stroke(&mut app, 100.0);
        assert_eq!(layers(&app), 2, "volver al rojo sigue en su capa");
        // Capa nueva a mano: el siguiente trazo rojo empieza una aparte y los demás siguen en ella.
        app.brush_new_layer = true;
        stroke(&mut app, 120.0);
        stroke(&mut app, 140.0);
        assert_eq!(layers(&app), 3);
        let Kind::Stroke { paths, .. } = &app.doc.objects.last().unwrap().kind else { panic!() };
        assert_eq!(paths.len(), 2);
        // Deshacer quita solo el último trazo.
        app.undo();
        let Kind::Stroke { paths, .. } = &app.doc.objects.last().unwrap().kind else { panic!() };
        assert_eq!(paths.len(), 1);
        // Se ven todos.
        let out = app.doc.export();
        assert_eq!(out.get_pixel(70, 40).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(70, 80).0, [0, 0, 255, 255]);
    }

    #[test]
    fn locked_layer_does_not_move_and_clicks_pass_through() {
        let mut app = App::new(None);
        app.view_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
        app.add_image(image::RgbaImage::new(400, 300));
        app.add_image(image::RgbaImage::new(50, 50));
        let (base, small) = (app.doc.objects[0].id, app.doc.objects[1].id);
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.tool = Tool::Select;
        app.toggle_lock(base);
        assert!(app.obj(base).unwrap().locked);
        let before = app.obj(base).unwrap().bounds();
        // Arrastrar sobre la base bloqueada: no la mueve, hace recuadro y agarra la capa chica.
        app.now += 1.0;
        app.press(app.to_screen(Pos2::new(10.0, 10.0)), false, false, &None);
        app.drag_to(app.to_screen(Pos2::new(390.0, 290.0)), false);
        app.release();
        assert_eq!(app.obj(base).unwrap().bounds(), before);
        assert_eq!(app.sel_ids(), vec![small], "el recuadro no toma la capa bloqueada");
        // Elegida desde la lista, las flechas del teclado tampoco la mueven.
        app.selected = Some(base);
        app.group.clear();
        let nudge = app.start_move(vec![base], Pos2::ZERO);
        assert!(matches!(nudge, Drag::Move { ref ids, .. } if ids.is_empty()));
        // Desbloquear la vuelve normal.
        app.toggle_lock(base);
        assert_eq!(app.hit_at(Pos2::new(390.0, 290.0)), Some(base));
    }

    #[test]
    fn viewer_mode_only_pans() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::from_pixel(300, 200, image::Rgba([10, 200, 10, 255])));
        app.viewer = true;
        app.selected = None;
        let before = app.obj(app.doc.objects[0].id).unwrap().bounds();
        let ctx = egui::Context::default();
        theme::install_font(&ctx);
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if app.icons.is_none() {
                    app.icons = Some(icons::Icons::load(ui.ctx()));
                }
                if app.viewer {
                    egui::Panel::top("top").show(ui, |ui| app.viewer_topbar(ui));
                    egui::CentralPanel::default().show(ui, |ui| app.canvas_ui(ui));
                }
            });
            out.textures_delta.clear();
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        let pan0 = app.pan;
        let c = Pos2::new(500.0, 400.0);
        frame(&mut app, vec![egui::Event::PointerMoved(c)]);
        frame(&mut app, vec![egui::Event::PointerButton { pos: c, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
        for k in 1..=10 {
            frame(&mut app, vec![egui::Event::PointerMoved(c + Vec2::new(8.0 * k as f32, 0.0))]);
        }
        frame(&mut app, vec![egui::Event::PointerButton { pos: c + Vec2::new(80.0, 0.0), button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
        assert!(app.pan.x - pan0.x > 40.0, "la vista no se movió: {:?} → {:?}", pan0, app.pan);
        assert_eq!(app.obj(app.doc.objects[0].id).unwrap().bounds(), before, "en el visor nada se edita");
        assert!(app.selected.is_none());
    }

    #[test]
    fn second_image_fits_inside_canvas() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::new(400, 300));
        app.add_image(image::RgbaImage::new(1000, 500));
        assert_eq!((app.doc.w, app.doc.h), (400, 300));
        let b = app.doc.objects[1].bounds();
        assert_eq!((b.width(), b.height()), (400.0, 200.0));
        assert_eq!(b.min, Pos2::new(0.0, 50.0));
        // Una más chica se queda a su tamaño, centrada.
        app.add_image(image::RgbaImage::new(100, 100));
        let b = app.doc.objects[2].bounds();
        assert_eq!((b.min, b.width()), (Pos2::new(150.0, 100.0), 100.0));
    }
}


#[cfg(test)]
mod side_scroll {
    use super::*;

    fn texts(s: &egui::Shape, out: &mut Vec<String>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|x| texts(x, out)),
            egui::Shape::Text(t) if t.pos.x > 900.0 => out.push(format!("{:.0},{:.0}:{}", t.pos.x, t.pos.y, t.galley.text())),
            _ => {}
        }
    }

    /// Un clic sin mover el mouse no mueve el objeto (el imán lo jalaba a la guía más cercana).
    #[test]
    fn click_without_moving_does_not_snap() {
        let mut app = App::new(None);
        app.add_image(image::RgbaImage::from_pixel(1000, 500, image::Rgba([200, 200, 200, 255])));
        let t = Object::new(Kind::Text { text: "Hola".into(), family: text::default_family(), size: 40.0, color: [0, 0, 0, 255], pos: Pos2::new(20.0, 20.0), style: TextStyle::default() });
        let tid = t.id;
        app.doc.objects.push(t);
        // Centro del texto 4 px a la derecha del centro del lienzo: dentro del alcance del imán.
        let b = app.obj(tid).unwrap().bounds();
        app.obj_mut(tid).unwrap().translate(Vec2::new(504.0 - b.center().x, 0.0));
        let before = app.obj(tid).unwrap().bounds();
        let ctx = egui::Context::default();
        theme::install_font(&ctx);
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 800.0))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if app.icons.is_none() {
                    app.icons = Some(icons::Icons::load(ui.ctx()));
                }
                app.panels(ui);
            });
            out.textures_delta.clear();
        };
        for _ in 0..4 {
            frame(&mut app, vec![]);
        }
        let on_text = app.to_screen(before.center());
        let empty = app.to_screen(Pos2::new(-30.0, -30.0));
        let press = |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for _ in 0..5 {
            for pos in [on_text, empty] {
                frame(&mut app, vec![egui::Event::PointerMoved(pos)]);
                frame(&mut app, vec![press(pos, true)]);
                frame(&mut app, vec![press(pos, false)]);
            }
        }
        assert_eq!(app.obj(tid).unwrap().bounds(), before, "el texto se movió solo");
        // Si la vista se corre entre el clic y el siguiente cuadro (como pasaba en la app real),
        // con el mouse quieto el texto tampoco se mueve.
        frame(&mut app, vec![egui::Event::PointerMoved(on_text)]);
        frame(&mut app, vec![press(on_text, true)]);
        app.pan += Vec2::new(-5.0, 0.0);
        frame(&mut app, vec![]);
        frame(&mut app, vec![press(on_text, false)]);
        app.pan += Vec2::new(5.0, 0.0);
        assert_eq!(app.obj(tid).unwrap().bounds(), before, "la vista se corrió y arrastró el texto");
        // Arrastrar sí sigue usando el imán: soltado cerca del centro queda en el centro.
        // (Antes un clic fuera: sin reloj, dos clics en el mismo punto cuentan como doble clic.)
        frame(&mut app, vec![egui::Event::PointerMoved(empty)]);
        frame(&mut app, vec![press(empty, true)]);
        frame(&mut app, vec![press(empty, false)]);
        frame(&mut app, vec![egui::Event::PointerMoved(on_text)]);
        frame(&mut app, vec![press(on_text, true)]);
        frame(&mut app, vec![egui::Event::PointerMoved(on_text + Vec2::new(0.0, 20.0))]);
        frame(&mut app, vec![press(on_text + Vec2::new(0.0, 20.0), false)]);
        assert_eq!(app.obj(tid).unwrap().bounds().center().x, 500.0);
    }

    /// El botón de peso máximo abre su menú con el valor guardado, y sigue abierto al tocar el campo.
    #[test]
    fn weight_limit_menu_opens_from_topbar() {
        fn all(s: &egui::Shape, out: &mut Vec<(Pos2, String)>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|x| all(x, out)),
                egui::Shape::Text(t) => out.push((t.pos, t.galley.text().to_string())),
                _ => {}
            }
        }
        let mut app = App::new(None);
        app.settings.max_kb = 321;
        app.add_image(image::RgbaImage::from_pixel(200, 100, image::Rgba([200, 200, 200, 255])));
        let ctx = egui::Context::default();
        theme::install_font(&ctx);
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 800.0))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if app.icons.is_none() {
                    app.icons = Some(icons::Icons::load(ui.ctx()));
                }
                app.panels(ui);
            });
            out.textures_delta.clear();
            let mut found = vec![];
            out.shapes.iter().for_each(|s| all(&s.shape, &mut found));
            found
        };
        let click = |app: &mut App, pos: Pos2| {
            frame(app, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(app, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
            frame(app, vec![]);
            frame(app, vec![])
        };
        for _ in 0..4 {
            frame(&mut app, vec![]);
        }
        // Séptimo botón de la barra: 36 px cada uno y 4 de separación.
        let shown = click(&mut app, Pos2::new(6.0 * 40.0 + 26.0, 24.0));
        let field = shown.iter().find(|(_, t)| t.contains("321")).unwrap_or_else(|| panic!("no abrió: {shown:?}")).0;
        assert!(shown.iter().any(|(_, t)| t == "Guardar copia…"), "{shown:?}");
        let shown = click(&mut app, field + Vec2::new(6.0, 6.0));
        assert!(shown.iter().any(|(_, t)| t == "Guardar copia…"), "se cerró al editar: {shown:?}");
    }

    /// El área del lienzo no cambia al seleccionar un texto, aunque algún control del panel
    /// pida más ancho (pasaba con tamaños grandes: el lienzo se recentraba y parpadeaba).
    #[test]
    fn canvas_area_stays_put_with_text_selected() {
        let ctx = egui::Context::default();
        theme::install_font(&ctx);
        let mut app = App::new(None);
        app.show_watermarks = true;
        app.add_image(image::RgbaImage::from_pixel(963, 768, image::Rgba([200, 200, 200, 255])));
        for (txt, size) in [("Hola", 40.0f32), ("Una frase más larga de prueba", 73.4), ("Hola mundo", 133.7), ("Hola", 300.0)] {
            let t = Object::new(Kind::Text { text: txt.into(), family: text::default_family(), size, color: [0, 0, 0, 255], pos: Pos2::new(20.0, 20.0), style: TextStyle { outline: Some(([255, 255, 255, 255], 12.5)), letter: 10.25, line: 1.75, ..Default::default() } });
            let tid = t.id;
            app.doc.objects.retain(|o| o.is_image());
            app.doc.objects.push(t);
            let mut v = vec![];
            for k in 0..6 {
                app.selected = if k < 3 { None } else { Some(tid) };
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1561.0, 1000.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    if app.icons.is_none() {
                        app.icons = Some(icons::Icons::load(ui.ctx()));
                    }
                    app.panels(ui);
                });
                v.push(app.view_rect);
                out.textures_delta.clear();
            }
            assert!(v.iter().all(|r| *r == v[0]), "{txt} {size}: {v:?}");
        }
    }

    /// Con el panel derecho desplazado, cambiar de una imagen a un texto no debe dar un cuadro
    /// con el contenido fuera de lugar (el desplazamiento se corregía un cuadro tarde).
    #[test]
    fn switching_selection_does_not_jump() {
        for wm in [false, true] {
            for from in 0..3 {
                for h in (360..=900).step_by(20) {
                    let mut app = App::new(None);
                    app.show_watermarks = wm;
                    app.add_image(image::RgbaImage::from_pixel(400, 300, image::Rgba([200, 200, 200, 255])));
                    let img = app.doc.objects[0].id;
                    let shape = Object::new(Kind::Shape { shape: ShapeKind::Rect, a: Pos2::new(200.0, 100.0), b: Pos2::new(300.0, 200.0), stroke: [255, 0, 0, 255], width: 4.0, fill: None, radius: 0.0 });
                    let sid = shape.id;
                    app.doc.objects.push(shape);
                    let t = Object::new(Kind::Text { text: "Hola".into(), family: text::default_family(), size: 40.0, color: [0, 0, 0, 255], pos: Pos2::new(20.0, 20.0), style: TextStyle::default() });
                    let tid = t.id;
                    app.doc.objects.push(t);
                    app.selected = [Some(img), None, Some(sid)][from];
                    let ctx = egui::Context::default();
                    theme::install_font(&ctx);
                    let mut frames = vec![];
                    for k in 0..10 {
                        let mut events = vec![];
                        if k == 2 {
                            events.push(egui::Event::PointerMoved(Pos2::new(1050.0, 200.0)));
                            events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, -3000.0), modifiers: Default::default(), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel });
                        }
                        if k == 5 {
                            app.selected = Some(tid);
                        }
                        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, h as f32))), events, ..Default::default() };
                        let mut out = ctx.run_ui(input, |ui| {
                            if app.icons.is_none() {
                                app.icons = Some(icons::Icons::load(ui.ctx()));
                            }
                            app.panels(ui);
                        });
                        let mut v = vec![];
                        out.shapes.iter().for_each(|c| texts(&c.shape, &mut v));
                        frames.push(v);
                        out.textures_delta.clear();
                    }
                    assert_eq!(frames[5], frames[9], "marcas {wm}, desde {from}, alto {h}: el primer cuadro del texto ya sale acomodado");
                }
            }
        }
    }
}



