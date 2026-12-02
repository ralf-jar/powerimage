//! Portapapeles: imágenes, archivos y enlaces a imágenes. En Linux con wl-paste/wl-copy (Wayland),
//! en macOS con NSPasteboard vía osascript (JavaScript for Automation) y pbpaste.

use std::io::Write;
use std::process::{Command, Stdio};

const MACOS: bool = cfg!(target_os = "macos");

/// Tipo MIME → UTI de NSPasteboard.
const MAC_TYPES: [(&str, &str); 9] = [
    ("image/png", "public.png"),
    ("image/jpeg", "public.jpeg"),
    ("image/gif", "com.compuserve.gif"),
    ("image/bmp", "com.microsoft.bmp"),
    ("image/webp", "org.webmproject.webp"),
    ("image/tiff", "public.tiff"),
    ("text/uri-list", "public.file-url"),
    ("text/html", "public.html"),
    ("text/plain", "public.utf8-plain-text"),
];

fn osascript(script: &str, args: &[&str]) -> Option<String> {
    let o = Command::new("osascript")
        .args(["-l", "JavaScript", "-e", script])
        .args(args)
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
}

fn temp_file(ext: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("powerimage-clip-{}.{ext}", std::process::id()))
}

fn mac_list_types() -> Option<Vec<String>> {
    let utis = osascript(
        "ObjC.import('AppKit');function run(){return ObjC.deepUnwrap($.NSPasteboard.generalPasteboard.types).join('\\n')}",
        &[],
    )?;
    Some(
        MAC_TYPES
            .iter()
            .filter(|(_, uti)| utis.lines().any(|l| l == *uti))
            .map(|(mime, _)| mime.to_string())
            .collect(),
    )
}

fn mac_paste(mime: &str) -> Option<Vec<u8>> {
    match mime {
        "text/plain" | "text/plain;charset=utf-8" => {
            let o = Command::new("pbpaste").output().ok()?;
            return (o.status.success() && !o.stdout.is_empty()).then_some(o.stdout);
        }
        // Todas las rutas copiadas en Finder (public.file-url solo trae la primera).
        "text/uri-list" => {
            let paths = osascript(
                "ObjC.import('AppKit');function run(){var u=$.NSPasteboard.generalPasteboard.readObjectsForClassesOptions($([$.NSURL]),$({}));return u.isNil()?'':ObjC.deepUnwrap(u.valueForKey('path')).join('\\n')}",
                &[],
            )?;
            return (!paths.is_empty()).then(|| paths.into_bytes());
        }
        _ => {}
    }
    let uti = MAC_TYPES.iter().find(|(m, _)| *m == mime)?.1;
    let path = temp_file("bin");
    let ok = osascript(
        "ObjC.import('AppKit');function run(a){var d=$.NSPasteboard.generalPasteboard.dataForType(a[0]);return d.isNil()?'':(d.writeToFileAtomically(a[1],true)?'ok':'')}",
        &[uti, &path.to_string_lossy()],
    );
    let mut bytes = (ok.as_deref() == Some("ok")).then(|| std::fs::read(&path).ok()).flatten();
    // Las capturas y Vista Previa copian TIFF, que `image` no lee: se pasa a PNG con sips.
    if mime == "image/tiff" && bytes.is_some() {
        let png = temp_file("png");
        bytes = Command::new("sips")
            .args(["-s", "format", "png"])
            .arg(&path)
            .arg("--out")
            .arg(&png)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|_| std::fs::read(&png).ok());
        let _ = std::fs::remove_file(png);
    }
    let _ = std::fs::remove_file(path);
    bytes.filter(|b| !b.is_empty())
}

fn list_types() -> Result<Vec<String>, String> {
    if MACOS {
        return mac_list_types().ok_or_else(|| "No se pudo leer el portapapeles (osascript)".into());
    }
    let o = Command::new("wl-paste")
        .arg("--list-types")
        .output()
        .map_err(|_| "Falta wl-paste".to_string())?;
    Ok(String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(str::to_string)
        .collect())
}

fn wl_paste(mime: &str) -> Option<Vec<u8>> {
    if MACOS {
        return mac_paste(mime);
    }
    let o = Command::new("wl-paste")
        .args(["--no-newline", "--type", mime])
        .output()
        .ok()?;
    (o.status.success() && !o.stdout.is_empty()).then_some(o.stdout)
}

fn download(url: &str) -> Option<Vec<u8>> {
    let o = Command::new("curl")
        .args(["-fsSL", "--max-time", "20", "-A", "Mozilla/5.0", url])
        .output()
        .ok()?;
    (o.status.success() && !o.stdout.is_empty()).then_some(o.stdout)
}

fn decode(bytes: &[u8]) -> Option<image::RgbaImage> {
    image::load_from_memory(bytes).ok().map(|i| i.to_rgba8())
}

fn from_reference(s: &str) -> Option<image::RgbaImage> {
    let s = s.trim();
    if let Some(path) = s.strip_prefix("file://") {
        let path = percent_decode(path);
        return std::fs::read(path).ok().and_then(|b| decode(&b));
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return download(s).and_then(|b| decode(&b));
    }
    if s.starts_with('/') {
        return std::fs::read(s).ok().and_then(|b| decode(&b));
    }
    None
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Primer `src` de un `<img>` en HTML copiado de una página.
fn img_src(html: &str) -> Option<String> {
    let lower = html.to_lowercase();
    let at = lower.find("<img")?;
    let rest = &html[at..];
    let i = rest.to_lowercase().find("src=")?;
    let after = &rest[i + 4..];
    let quote = after.chars().next()?;
    let url = if quote == '"' || quote == '\'' {
        after[1..].split(quote).next()?
    } else {
        after
            .split(|c: char| c.is_whitespace() || c == '>')
            .next()?
    };
    Some(url.replace("&amp;", "&"))
}

/// Imágenes del portapapeles (varias si se copiaron varios archivos).
pub fn paste_images() -> Result<Vec<image::RgbaImage>, String> {
    let types = list_types()?;
    if types.is_empty() {
        return Err("El portapapeles está vacío".into());
    }
    for pref in [
        "image/png",
        "image/webp",
        "image/jpeg",
        "image/gif",
        "image/bmp",
    ] {
        if types.iter().any(|t| t == pref) {
            if let Some(img) = wl_paste(pref).and_then(|b| decode(&b)) {
                return Ok(vec![img]);
            }
        }
    }
    if let Some(t) = types.iter().find(|t| t.starts_with("image/")) {
        if let Some(img) = wl_paste(t).and_then(|b| decode(&b)) {
            return Ok(vec![img]);
        }
    }
    if types.iter().any(|t| t == "text/uri-list") {
        if let Some(b) = wl_paste("text/uri-list") {
            let imgs: Vec<_> = String::from_utf8_lossy(&b)
                .lines()
                .filter(|l| !l.starts_with('#'))
                .filter_map(from_reference)
                .collect();
            if !imgs.is_empty() {
                return Ok(imgs);
            }
        }
    }
    if types.iter().any(|t| t == "text/html") {
        if let Some(url) = wl_paste("text/html").and_then(|b| img_src(&String::from_utf8_lossy(&b)))
        {
            if let Some(img) = from_reference(&url) {
                return Ok(vec![img]);
            }
        }
    }
    if let Some(b) = wl_paste("text/plain;charset=utf-8").or_else(|| wl_paste("text/plain")) {
        if let Some(img) = from_reference(&String::from_utf8_lossy(&b)) {
            return Ok(vec![img]);
        }
    }
    Err("No hay ninguna imagen en el portapapeles".into())
}

pub fn encode_png(img: &image::RgbaImage) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let _ = img.write_to(&mut buf, image::ImageFormat::Png);
    buf.into_inner()
}

pub fn copy_image(img: &image::RgbaImage) -> Result<(), String> {
    let png = encode_png(img);
    if MACOS {
        let path = temp_file("png");
        std::fs::write(&path, &png).map_err(|e| e.to_string())?;
        let ok = osascript(
            "ObjC.import('AppKit');function run(a){var pb=$.NSPasteboard.generalPasteboard;pb.clearContents;return pb.setDataForType($.NSData.dataWithContentsOfFile(a[0]),'public.png')?'ok':''}",
            &[&path.to_string_lossy()],
        );
        let _ = std::fs::remove_file(path);
        return (ok.as_deref() == Some("ok"))
            .then_some(())
            .ok_or_else(|| "No se pudo copiar al portapapeles (osascript)".into());
    }
    let mut child = Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Falta wl-copy".to_string())?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&png)
        .map_err(|e| e.to_string())?;
    Ok(())
}
