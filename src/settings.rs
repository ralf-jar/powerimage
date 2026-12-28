//! Preferencias que sobreviven entre sesiones: marcas de agua (imágenes, formas y textos) y fuentes rápidas.
//! Viven en ~/.local/share/powerimage/ (no en ~/.config, que es un repo de git).

use std::path::{Path, PathBuf};

pub struct Settings {
    /// Copias propias de las imágenes de marca de agua.
    pub watermarks: Vec<PathBuf>,
    /// Formatos de figura y de texto (sin contenido, ver `marks::as_format`).
    pub marks: Vec<crate::doc::Object>,
    /// Familias de fuente favoritas.
    pub fonts: Vec<String>,
    /// Carpeta del explorador de imágenes.
    pub browse_dir: Option<PathBuf>,
    /// Pixeles por pulgada para el tamaño de impresión (cm) y el PDF.
    pub dpi: f32,
    /// Peso máximo de «Guardar copia con peso máximo», en KB de 1000 bytes.
    pub max_kb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { watermarks: vec![], marks: vec![], fonts: vec![], browse_dir: None, dpi: 300.0, max_kb: 500 }
    }
}

fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"))
}

pub fn dir() -> PathBuf {
    data_home().join("powerimage")
}

/// Carpeta del nombre anterior (Frogpaint); se mueve a la nueva la primera vez.
fn old_dir() -> PathBuf {
    data_home().join("frogpaint")
}

fn file() -> PathBuf {
    dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let migrated = !dir().exists() && old_dir().is_dir() && std::fs::rename(old_dir(), dir()).is_ok();
        let mut s = Self::default();
        let Ok(txt) = std::fs::read_to_string(file()) else { return s };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else { return s };
        if let Some(a) = v["watermarks"].as_array() {
            let (old, new) = (old_dir(), dir());
            s.watermarks = a
                .iter()
                .filter_map(|x| x.as_str())
                .map(PathBuf::from)
                .map(|p| p.strip_prefix(&old).map(|rest| new.join(rest)).unwrap_or(p))
                .filter(|p| p.exists())
                .collect();
        }
        if let Some(a) = v["marks"].as_array() {
            s.marks = a.iter().filter_map(crate::marks::from_json).collect();
        }
        if let Some(a) = v["fonts"].as_array() {
            s.fonts = a.iter().filter_map(|x| x.as_str()).map(str::to_string).collect();
        }
        s.browse_dir = v["browse_dir"].as_str().map(PathBuf::from).filter(|p| p.is_dir());
        if let Some(d) = v["dpi"].as_f64() {
            s.dpi = (d as f32).clamp(10.0, 2400.0);
        }
        if let Some(k) = v["max_kb"].as_u64() {
            s.max_kb = k.clamp(1, 100_000) as u32;
        }
        if migrated {
            s.save();
        }
        s
    }

    pub fn save(&self) {
        let v = serde_json::json!({
            "watermarks": self.watermarks.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
            "marks": self.marks.iter().filter_map(crate::marks::to_json).collect::<Vec<_>>(),
            "fonts": self.fonts,
            "browse_dir": self.browse_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "dpi": self.dpi,
            "max_kb": self.max_kb,
        });
        let _ = std::fs::create_dir_all(dir());
        // Archivo temporal + rename: nunca queda a medias.
        let tmp = file().with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&v).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, file());
        }
    }

    /// Guarda una copia PNG de la imagen y la agrega a la lista.
    pub fn add_watermark(&mut self, src: &Path) -> Result<PathBuf, String> {
        let img = image::open(src).map_err(|e| format!("No se pudo abrir: {e}"))?.to_rgba8();
        let wm_dir = dir().join("watermarks");
        std::fs::create_dir_all(&wm_dir).map_err(|e| e.to_string())?;
        let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "marca".into());
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let dest = wm_dir.join(format!("{stem}-{stamp}.png"));
        img.save(&dest).map_err(|e| e.to_string())?;
        self.watermarks.push(dest.clone());
        self.save();
        Ok(dest)
    }

    pub fn remove_watermark(&mut self, p: &Path) {
        self.watermarks.retain(|x| x != p);
        if p.starts_with(dir()) {
            let _ = std::fs::remove_file(p);
        }
        self.save();
    }

    /// Guarda el formato de la figura o el texto (sin su contenido).
    pub fn add_mark(&mut self, o: &crate::doc::Object) -> bool {
        if !crate::marks::can_save(o) {
            return false;
        }
        self.marks.push(crate::marks::as_format(o));
        self.save();
        true
    }

    pub fn remove_mark(&mut self, id: u64) {
        self.marks.retain(|m| m.id != id);
        self.save();
    }

    pub fn toggle_font(&mut self, family: &str) {
        if let Some(i) = self.fonts.iter().position(|f| f == family) {
            self.fonts.remove(i);
        } else {
            self.fonts.push(family.to_string());
        }
        self.save();
    }
}
