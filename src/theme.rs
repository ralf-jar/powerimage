#![allow(dead_code)]
//! Colores y redondeo del Themer de flipfrog (`colors.css` + `corner-radius.json`), recargados en vivo.

use eframe::egui::{self, Color32, CornerRadius, Stroke};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

type Rgbf = [f32; 3];

#[derive(Clone, Copy)]
pub struct Palette {
    pub base: Rgbf,
    pub bg_alpha: f32,
    pub fg: Rgbf,
    pub accent: Rgbf,
    pub accent2: Rgbf,
    pub hover: Rgbf,
    pub border: Rgbf,
    pub radius: u8,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            base: [20.0, 20.0, 20.0],
            bg_alpha: 1.0,
            fg: [235.0, 235.0, 235.0],
            accent: [120.0, 180.0, 110.0],
            accent2: [140.0, 190.0, 120.0],
            hover: [45.0, 45.0, 45.0],
            border: [70.0, 70.0, 70.0],
            radius: 4,
        }
    }
}

impl Palette {
    /// Esquema grafito (gris neutro, como el acento "Grafito" de macOS), usado en Mac en lugar del Themer.
    pub fn graphite() -> Self {
        Self {
            base: [30.0, 30.0, 32.0],
            bg_alpha: 1.0,
            fg: [228.0, 228.0, 230.0],
            accent: [152.0, 152.0, 157.0],
            accent2: [178.0, 178.0, 183.0],
            hover: [52.0, 52.0, 55.0],
            border: [74.0, 74.0, 78.0],
            radius: 6,
        }
    }
}

fn mix(a: Rgbf, b: Rgbf, t: f32) -> Rgbf {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn c32(c: Rgbf) -> Color32 {
    Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8)
}

fn c32a(c: Rgbf, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0] as u8, c[1] as u8, c[2] as u8, (a * 255.0) as u8)
}

impl Palette {
    pub fn accent(&self) -> Color32 {
        c32(self.accent)
    }
    pub fn fg(&self) -> Color32 {
        c32(self.fg)
    }
    pub fn dim(&self) -> Color32 {
        c32(mix(self.base, self.fg, 0.55))
    }
    /// Fondo de los lienzos (más sólido que el de los paneles para que se lean los colores de la skin).
    pub fn canvas_bg(&self) -> Color32 {
        c32a(mix(self.base, self.fg, 0.05), self.bg_alpha.max(0.75))
    }
    pub fn checker(&self, odd: bool) -> Color32 {
        c32(mix(self.base, self.fg, if odd { 0.24 } else { 0.18 }))
    }
    pub fn unused(&self) -> Color32 {
        c32(mix(self.base, self.fg, 0.07))
    }
    pub fn highlight(&self) -> Color32 {
        c32(self.accent2)
    }
    pub fn surface(&self) -> Color32 {
        c32a(mix(self.base, self.fg, 0.08), self.bg_alpha.max(0.55))
    }
    pub fn card(&self) -> Color32 {
        c32a(mix(self.base, self.fg, 0.04), self.bg_alpha.max(0.45))
    }
    pub fn hover_bg(&self) -> Color32 {
        c32(self.hover)
    }
    pub fn selected_bg(&self) -> Color32 {
        c32(mix(self.hover, self.accent, 0.18))
    }
    pub fn line(&self) -> Color32 {
        c32a(self.border, 0.35)
    }

    pub fn visuals(&self) -> egui::Visuals {
        let lum = (self.base[0] * 0.299 + self.base[1] * 0.587 + self.base[2] * 0.114) / 255.0;
        let mut v = if lum < 0.5 {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let r = CornerRadius::same(self.radius);
        let surface = mix(self.base, self.fg, 0.12);
        let active = mix(self.hover, self.accent, 0.3);

        v.panel_fill = c32a(self.base, self.bg_alpha);
        v.window_fill = c32(mix(self.base, self.fg, 0.08));
        v.faint_bg_color = c32a(mix(self.base, self.fg, 0.04), self.bg_alpha);
        v.extreme_bg_color = c32a(mix(self.base, self.fg, 0.07), self.bg_alpha.max(0.6));
        v.window_stroke = Stroke::new(1.0, c32(self.border));
        v.window_corner_radius = r;
        v.menu_corner_radius = r;
        v.hyperlink_color = c32(self.accent2);
        v.selection.bg_fill = c32(mix(self.base, self.accent, 0.6));
        v.selection.stroke = Stroke::new(1.0, c32(self.fg));

        v.widgets.noninteractive.bg_fill = c32a(self.base, self.bg_alpha);
        v.widgets.noninteractive.weak_bg_fill = c32a(self.base, self.bg_alpha);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c32a(self.border, 0.6));
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, c32(self.fg));
        for (w, bg, fg) in [
            (&mut v.widgets.inactive, surface, self.fg),
            (&mut v.widgets.hovered, self.hover, self.accent),
            (&mut v.widgets.active, active, self.accent2),
            (&mut v.widgets.open, self.hover, self.accent),
        ] {
            w.bg_fill = c32(bg);
            w.weak_bg_fill = c32(bg);
            w.fg_stroke = Stroke::new(1.5, c32(fg));
        }
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, c32a(self.border, 0.45));
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, c32(self.border));
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = r;
        }
        v
    }
}

fn themer_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/flipfrog/themer")
}

fn parse_rgba(s: &str) -> Option<(Rgbf, f32)> {
    let s = s.trim().trim_end_matches(';').trim();
    if let Some(h) = s.strip_prefix('#') {
        let b = |i: usize| {
            u8::from_str_radix(h.get(i..i + 2)?, 16)
                .ok()
                .map(|v| v as f32)
        };
        return Some((
            [b(0)?, b(2)?, b(4)?],
            if h.len() == 8 { b(6)? / 255.0 } else { 1.0 },
        ));
    }
    let inner = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let n: Vec<f32> = inner
        .split(',')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    (n.len() >= 3).then(|| ([n[0], n[1], n[2]], *n.get(3).unwrap_or(&1.0)))
}

/// Lee el tema activo; `None` si no hay Themer (otra máquina). En macOS, siempre el esquema grafito.
pub fn load() -> Option<Palette> {
    if cfg!(target_os = "macos") {
        return Some(Palette::graphite());
    }
    let css = std::fs::read_to_string(themer_dir().join("colors.css")).ok()?;
    let mut colors: HashMap<String, (Rgbf, f32)> = HashMap::new();
    for line in css.lines() {
        let Some(rest) = line.trim().strip_prefix("@define-color") else {
            continue;
        };
        let mut it = rest.trim().splitn(2, char::is_whitespace);
        if let (Some(name), Some(val)) = (it.next(), it.next()) {
            if let Some(c) = parse_rgba(val) {
                colors.insert(name.to_string(), c);
            }
        }
    }
    let get = |n: &str| colors.get(n).copied();
    let (bg, bg_alpha) = get("mybackground")?;
    // Colores con alpha compuestos sobre el fondo (sobre negro el fondo mismo).
    let base = mix([0.0; 3], bg, 1.0);
    let flat = |n: &str, under: Rgbf| get(n).map(|(c, a)| mix(under, c, a));
    let mut p = Palette::default();
    p.base = base;
    p.bg_alpha = bg_alpha;
    p.fg = flat("myforeground", base).unwrap_or(p.fg);
    p.accent = flat("myforegroundhover", base).unwrap_or(p.accent);
    p.accent2 = flat("myforegroundhover2", base).unwrap_or(p.accent);
    p.hover = flat("mybackgroundhover", base).unwrap_or(mix(base, p.fg, 0.15));
    p.border = flat("myborders", base).unwrap_or(p.border);
    if let Ok(txt) = std::fs::read_to_string(themer_dir().join("corner-radius.json")) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
            p.radius = v["radius"].as_u64().unwrap_or(4).min(30) as u8;
        }
    }
    Some(p)
}

/// Revisa una vez por segundo si cambió el tema.
pub struct Watcher {
    stamp: Option<(SystemTime, SystemTime)>,
    last_check: Instant,
}

impl Watcher {
    pub fn new() -> Self {
        Self {
            stamp: None,
            last_check: Instant::now() - std::time::Duration::from_secs(10),
        }
    }

    fn mtimes() -> Option<(SystemTime, SystemTime)> {
        let m = |f: &str| {
            std::fs::metadata(themer_dir().join(f))
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH)
        };
        Some((m("colors.css"), m("corner-radius.json")))
    }

    /// Devuelve la paleta nueva si cambió.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Palette> {
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
        if self.last_check.elapsed().as_millis() < 1000 {
            return None;
        }
        self.last_check = Instant::now();
        let now = Self::mtimes();
        if now == self.stamp {
            return None;
        }
        self.stamp = now;
        let p = load().unwrap_or_default();
        ctx.set_visuals(p.visuals());
        Some(p)
    }
}

/// Fuente de la interfaz de GTK (la que elige "Personalización"), vía fc-match.
pub fn install_font(ctx: &egui::Context) {
    let home = std::env::var("HOME").unwrap_or_default();
    let family = std::fs::read_to_string(format!("{home}/.config/gtk-3.0/settings.ini"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.trim().strip_prefix("gtk-font-name=").map(str::to_string))
        })
        .map(|f| {
            f.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
                .trim()
                .to_string()
        })
        .unwrap_or_else(|| "sans-serif".into());
    let fc = |pattern: &str| -> Option<String> {
        let o = std::process::Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
        Some(String::from_utf8_lossy(&o.stdout).to_string()).filter(|s| !s.is_empty())
    };
    let mut fonts = egui::FontDefinitions::default();
    // macOS no tiene GTK ni fc-match: ahí va la fuente del sistema que encuentre `text`.
    let mac = cfg!(target_os = "macos");
    let data = |(bytes, index): (Vec<u8>, u32)| {
        let mut d = egui::FontData::from_owned(bytes);
        d.index = index;
        std::sync::Arc::new(d)
    };
    let read = |p: &String| std::fs::read(p).ok().map(|b| (b, 0));
    let regular = if mac { None } else { fc(&family) };
    let regular_font = if mac { crate::text::ui_font(false) } else { regular.as_ref().and_then(read) };
    if let Some(font) = regular_font {
        fonts.font_data.insert("gtk".into(), data(font));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "gtk".into());
    }
    // Negritas para los títulos: el archivo bold de la fuente de GTK si tiene uno propio;
    // si no (Adwaita Sans es variable), una copia estática en Bold que trae el programa.
    let bold = if mac {
        crate::text::ui_font(true)
    } else {
        fc(&format!("{family}:bold")).filter(|p| Some(p) != regular.as_ref()).as_ref().and_then(read)
    }
    .unwrap_or_else(|| (include_bytes!("../assets/fonts/AdwaitaSans-Bold.ttf").to_vec(), 0));
    fonts.font_data.insert("bold".into(), data(bold));
    let mut chain = vec!["bold".to_string()];
    chain.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(egui::FontFamily::Name("bold".into()), chain);
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size.y = 28.0;
        for (style, size) in [
            (egui::TextStyle::Body, 14.0),
            (egui::TextStyle::Button, 14.0),
            (egui::TextStyle::Small, 11.5),
            (egui::TextStyle::Heading, 15.0),
            (egui::TextStyle::Monospace, 13.0),
        ] {
            if let Some(f) = s.text_styles.get_mut(&style) {
                f.size = size;
            }
        }
    });
}

/// Fuente en negritas (registrada por `install_font`).
pub fn bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("bold".into()))
}
