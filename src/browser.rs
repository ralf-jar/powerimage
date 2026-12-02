//! Explorador de imágenes de una carpeta: lista (más recientes primero) y miniaturas
//! generadas en un hilo aparte para no trabar la ventana.

use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Instant, SystemTime};

/// Lado mayor de las miniaturas (sirve también para la vista previa al pasar el mouse).
const THUMB: u32 = 320;
const EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];

pub struct Entry {
    pub path: PathBuf,
    pub mtime: SystemTime,
    pub bytes: u64,
    pub is_dir: bool,
}

pub struct Thumb {
    pub tex: egui::TextureHandle,
    /// Tamaño real de la imagen.
    pub dims: (u32, u32),
    mtime: SystemTime,
}

type Job = (PathBuf, SystemTime);
type Done = (PathBuf, SystemTime, Option<(egui::ColorImage, (u32, u32))>);

pub struct Browser {
    pub visible: bool,
    pub entries: Vec<Entry>,
    pub selected: Option<PathBuf>,
    /// El último clic fue en el explorador (Ctrl+C copia la imagen marcada).
    pub focus: bool,
    pub thumbs: HashMap<PathBuf, Thumb>,
    pub scroll: f32,
    /// Carpeta que se está viendo (la principal o una subcarpeta).
    pub cwd: Option<PathBuf>,
    /// Barra y primera miniatura del último cuadro (para revisar el acomodo en las pruebas).
    pub layout: Option<(egui::Rect, egui::Rect)>,
    pending: HashSet<PathBuf>,
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<Done>,
    scanned: Option<(PathBuf, Instant)>,
}

impl Browser {
    pub fn new(ctx_slot: std::sync::Arc<std::sync::Mutex<Option<egui::Context>>>) -> Self {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel::<Done>();
        std::thread::spawn(move || {
            for (path, mtime) in rx {
                let thumb = image::open(&path).ok().map(|img| {
                    let dims = (img.width(), img.height());
                    let t = img.thumbnail(THUMB, THUMB).to_rgba8();
                    (egui::ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw()), dims)
                });
                if tx.send((path, mtime, thumb)).is_err() {
                    break;
                }
                if let Some(ctx) = ctx_slot.lock().ok().and_then(|c| c.clone()) {
                    ctx.request_repaint();
                }
            }
        });
        Self {
            visible: false,
            entries: vec![],
            selected: None,
            focus: false,
            thumbs: HashMap::new(),
            scroll: 0.0,
            cwd: None,
            layout: None,
            pending: HashSet::new(),
            jobs,
            done,
            scanned: None,
        }
    }

    /// Relee la carpeta si cambió o pasaron unos segundos (aparecen las imágenes nuevas).
    pub fn refresh(&mut self, dir: &Path, force: bool) {
        let stale = match &self.scanned {
            Some((d, t)) => d != dir || t.elapsed().as_secs() >= 3,
            None => true,
        };
        if !(stale || force) {
            return;
        }
        let mut entries: Vec<Entry> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                // Ocultas fuera (.cache, .thumbnails...).
                if path.file_name()?.to_string_lossy().starts_with('.') {
                    return None;
                }
                let meta = std::fs::metadata(&path).ok()?;
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                if meta.is_dir() {
                    return Some(Entry { path, mtime, bytes: 0, is_dir: true });
                }
                let ext = path.extension()?.to_string_lossy().to_lowercase();
                (meta.is_file() && EXTS.contains(&ext.as_str())).then(|| Entry { path, mtime, bytes: meta.len(), is_dir: false })
            })
            .collect();
        // Carpetas primero (por nombre), luego imágenes de la más reciente a la más vieja.
        entries.sort_by(|a, b| {
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                if a.is_dir {
                    a.path.file_name().map(|n| n.to_string_lossy().to_lowercase()).cmp(&b.path.file_name().map(|n| n.to_string_lossy().to_lowercase()))
                } else {
                    b.mtime.cmp(&a.mtime).then_with(|| a.path.cmp(&b.path))
                }
            })
        });
        self.thumbs.retain(|p, _| entries.iter().any(|e| &e.path == p));
        self.entries = entries;
        self.scanned = Some((dir.to_path_buf(), Instant::now()));
    }

    /// Pide la miniatura si falta o cambió el archivo; recoge las que ya están listas.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((path, mtime, res)) = self.done.try_recv() {
            self.pending.remove(&path);
            if let Some((img, dims)) = res {
                let tex = ctx.load_texture(format!("browse:{}", path.display()), img, egui::TextureOptions::LINEAR);
                self.thumbs.insert(path, Thumb { tex, dims, mtime });
            }
        }
        for e in self.entries.iter().filter(|e| !e.is_dir) {
            let fresh = self.thumbs.get(&e.path).is_some_and(|t| t.mtime == e.mtime);
            if !fresh && !self.pending.contains(&e.path) {
                self.pending.insert(e.path.clone());
                let _ = self.jobs.send((e.path.clone(), e.mtime));
            }
        }
    }
}
