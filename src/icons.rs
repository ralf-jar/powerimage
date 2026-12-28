#![allow(dead_code)]
//! Íconos SVG (Miya-black, GPL-3) rasterizados como máscara blanca para teñirlos con el tema.

use eframe::egui::{self, Color32, Sense, Stroke, TextureHandle, Vec2};
use std::collections::HashMap;

const RAW: &[(&str, &[u8])] = &[
    ("pointer", include_bytes!("../assets/icons/pointer.svg")),
    ("brush", include_bytes!("../assets/icons/brush.svg")),
    ("rect", include_bytes!("../assets/icons/rect.svg")),
    ("ellipse", include_bytes!("../assets/icons/ellipse.svg")),
    ("line", include_bytes!("../assets/icons/line.svg")),
    ("arrow", include_bytes!("../assets/icons/arrow.svg")),
    ("text", include_bytes!("../assets/icons/text.svg")),
    ("paste", include_bytes!("../assets/icons/paste.svg")),
    ("copy", include_bytes!("../assets/icons/copy.svg")),
    ("delete", include_bytes!("../assets/icons/delete.svg")),
    ("save", include_bytes!("../assets/icons/save.svg")),
    ("save-copy", include_bytes!("../assets/icons/save-copy.svg")),
    ("project", include_bytes!("../assets/icons/project.svg")),
    ("shrink", include_bytes!("../assets/icons/shrink.svg")),
    ("pdf", include_bytes!("../assets/icons/pdf.svg")),
    ("open", include_bytes!("../assets/icons/open.svg")),
    ("undo", include_bytes!("../assets/icons/undo.svg")),
    ("redo", include_bytes!("../assets/icons/redo.svg")),
    ("fit", include_bytes!("../assets/icons/fit.svg")),
    ("canvas", include_bytes!("../assets/icons/canvas.svg")),
    ("removebg", include_bytes!("../assets/icons/removebg.svg")),
    ("new", include_bytes!("../assets/icons/new.svg")),
    ("raise", include_bytes!("../assets/icons/raise.svg")),
    ("crop", include_bytes!("../assets/icons/crop.svg")),
    ("edit", include_bytes!("../assets/icons/edit.svg")),
    ("filters", include_bytes!("../assets/icons/filters.svg")),
    ("group", include_bytes!("../assets/icons/group.svg")),
    ("changes-prevent", include_bytes!("../assets/icons/changes-prevent.svg")),
    ("changes-allow", include_bytes!("../assets/icons/changes-allow.svg")),
    ("go-up", include_bytes!("../assets/icons/go-up.svg")),
    ("left", include_bytes!("../assets/icons/left.svg")),
    ("right", include_bytes!("../assets/icons/right.svg")),
    ("folder", include_bytes!("../assets/icons/folder.svg")),
    ("folder-pictures", include_bytes!("../assets/icons/folder-pictures.svg")),
    ("folder-open", include_bytes!("../assets/icons/folder-open.svg")),
    ("refresh", include_bytes!("../assets/icons/refresh.svg")),
    ("align-horizontal-left", include_bytes!("../assets/icons/align-horizontal-left.svg")),
    ("align-horizontal-center", include_bytes!("../assets/icons/align-horizontal-center.svg")),
    ("align-horizontal-right", include_bytes!("../assets/icons/align-horizontal-right.svg")),
    ("align-vertical-top", include_bytes!("../assets/icons/align-vertical-top.svg")),
    ("align-vertical-center", include_bytes!("../assets/icons/align-vertical-center.svg")),
    ("align-vertical-bottom", include_bytes!("../assets/icons/align-vertical-bottom.svg")),
    ("distribute-horizontal-gaps", include_bytes!("../assets/icons/distribute-horizontal-gaps.svg")),
    ("distribute-vertical-gaps", include_bytes!("../assets/icons/distribute-vertical-gaps.svg")),
    ("format-painter", include_bytes!("../assets/icons/format-painter.svg")),
    ("object-rotate-left", include_bytes!("../assets/icons/object-rotate-left.svg")),
    ("object-rotate-right", include_bytes!("../assets/icons/object-rotate-right.svg")),
    ("object-flip-horizontal", include_bytes!("../assets/icons/object-flip-horizontal.svg")),
    ("object-flip-vertical", include_bytes!("../assets/icons/object-flip-vertical.svg")),
    ("watermark", include_bytes!("../assets/icons/watermark.svg")),
    ("clone", include_bytes!("../assets/icons/clone.svg")),
    ("picker", include_bytes!("../assets/icons/picker.svg")),
    ("up", include_bytes!("../assets/icons/up.svg")),
    ("down", include_bytes!("../assets/icons/down.svg")),
    (
        "format-text-bold",
        include_bytes!("../assets/icons/format-text-bold.svg"),
    ),
    (
        "format-text-italic",
        include_bytes!("../assets/icons/format-text-italic.svg"),
    ),
    (
        "format-justify-left",
        include_bytes!("../assets/icons/format-justify-left.svg"),
    ),
    (
        "format-justify-center",
        include_bytes!("../assets/icons/format-justify-center.svg"),
    ),
    (
        "format-justify-right",
        include_bytes!("../assets/icons/format-justify-right.svg"),
    ),
];

const RASTER: u32 = 64;

static IDS: std::sync::Mutex<Vec<(String, egui::TextureId)>> = std::sync::Mutex::new(Vec::new());

/// Textura de un ícono ya cargado, por nombre.
pub fn texture_id(name: &str) -> Option<egui::TextureId> {
    IDS.lock().ok()?.iter().find(|(k, _)| k == name).map(|(_, id)| *id)
}

pub struct Icons {
    tex: HashMap<&'static str, TextureHandle>,
}

impl Icons {
    pub fn load(ctx: &egui::Context) -> Self {
        let mut tex = HashMap::new();
        for (name, data) in RAW {
            let Ok(tree) = resvg::usvg::Tree::from_data(data, &Default::default()) else {
                continue;
            };
            let Some(mut pix) = resvg::tiny_skia::Pixmap::new(RASTER, RASTER) else {
                continue;
            };
            let s = tree.size();
            let scale = RASTER as f32 / s.width().max(s.height());
            let dx = (RASTER as f32 - s.width() * scale) / 2.0;
            let dy = (RASTER as f32 - s.height() * scale) / 2.0;
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy),
                &mut pix.as_mut(),
            );
            // Solo la forma: blanco con el alpha del dibujo.
            let rgba: Vec<u8> = pix
                .data()
                .chunks(4)
                .flat_map(|p| [255, 255, 255, p[3]])
                .collect();
            let img =
                egui::ColorImage::from_rgba_unmultiplied([RASTER as usize, RASTER as usize], &rgba);
            tex.insert(
                *name,
                ctx.load_texture(*name, img, egui::TextureOptions::LINEAR),
            );
        }
        // Registro global para dibujar íconos desde funciones sin acceso a `Icons` (títulos).
        if let Ok(mut ids) = IDS.lock() {
            ids.clear();
            ids.extend(tex.iter().map(|(k, t)| (k.to_string(), t.id())));
        }
        Self { tex }
    }

    pub fn image(&self, name: &str, size: f32, color: Color32) -> Option<egui::Image<'static>> {
        self.tex
            .get(name)
            .map(|t| egui::Image::new((t.id(), Vec2::splat(size))).tint(color))
    }

    /// Botón cuadrado de ícono; `selected` lo pinta con el acento.
    pub fn button(
        &self,
        ui: &mut egui::Ui,
        name: &str,
        selected: bool,
        enabled: bool,
        tip: &str,
        pal: &crate::theme::Palette,
    ) -> egui::Response {
        self.button_sized(ui, name, selected, enabled, tip, pal, 36.0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn button_sized(
        &self,
        ui: &mut egui::Ui,
        name: &str,
        selected: bool,
        enabled: bool,
        tip: &str,
        pal: &crate::theme::Palette,
        side: f32,
    ) -> egui::Response {
        let size = Vec2::splat(side);
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, resp) = ui.allocate_exact_size(size, sense);
        let r = pal.radius as f32;
        let hovered = enabled && resp.hovered();
        if selected {
            ui.painter().rect_filled(rect, r, pal.selected_bg());
        } else if hovered {
            ui.painter().rect_filled(rect, r, pal.hover_bg());
        }
        if selected {
            ui.painter().rect_stroke(
                rect,
                r,
                Stroke::new(1.0, pal.accent()),
                egui::StrokeKind::Inside,
            );
        }
        let color = if !enabled {
            pal.dim().gamma_multiply(0.45)
        } else if selected {
            pal.accent()
        } else if hovered {
            pal.accent()
        } else {
            pal.fg().gamma_multiply(0.85)
        };
        let icon = (side * 0.55).round();
        if let Some(img) = self.image(name, icon, color) {
            img.paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), Vec2::splat(icon)),
            );
        }
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp.on_hover_text(tip)
    }
}

/// Control segmentado: una fila de opciones de texto, la elegida con el acento.
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], pal: &crate::theme::Palette) -> bool {
    segmented_impl(ui, value, options, pal, None)
}

/// Igual, pero ocupando todo el ancho disponible en partes iguales.
pub fn segmented_fill<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], pal: &crate::theme::Palette) -> bool {
    let w = ui.available_width();
    segmented_impl(ui, value, options, pal, Some(w))
}

fn segmented_impl<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
    pal: &crate::theme::Palette,
    total: Option<f32>,
) -> bool {
    let mut changed = false;
    let font = egui::FontId::proportional(13.0);
    let widths: Vec<f32> = match total {
        Some(t) => vec![(t - 4.0) / options.len() as f32; options.len()],
        None => options
            .iter()
            .map(|(_, l)| ui.painter().layout_no_wrap(l.to_string(), font.clone(), Color32::WHITE).size().x + 20.0)
            .collect(),
    };
    let total: f32 = widths.iter().sum::<f32>() + 4.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total, 28.0), Sense::hover());
    let r = pal.radius as f32;
    ui.painter().rect_filled(rect, r + 2.0, pal.surface());
    let mut x = rect.left() + 2.0;
    for ((v, label), w) in options.iter().zip(widths) {
        let cell = egui::Rect::from_min_size(egui::pos2(x, rect.top() + 2.0), Vec2::new(w, rect.height() - 4.0));
        let resp = ui.interact(cell, ui.scope_id().with(label), Sense::click());
        let sel = *value == *v;
        if sel {
            ui.painter().rect_filled(cell, r, pal.selected_bg());
        } else if resp.hovered() {
            ui.painter().rect_filled(cell, r, pal.hover_bg());
        }
        let color = if sel || resp.hovered() { pal.accent() } else { pal.fg().gamma_multiply(0.8) };
        ui.painter().text(cell.center(), egui::Align2::CENTER_CENTER, *label, font.clone(), color);
        if resp.clicked() && !sel {
            *value = *v;
            changed = true;
        }
        x += w;
    }
    changed
}
