# PowerImage

Visor y editor de imágenes (PNG, JPEG, WebP, GIF, BMP) hecho en Rust con eframe.

## Instalación en macOS

No hay binario listo para Mac: se compila desde el código.

```sh
xcode-select --install                                          # compilador de Apple
curl --proto '=https' -sSf https://sh.rustup.rs | sh            # Rust
source ~/.cargo/env
git clone https://github.com/ralf-jar/powerimage.git
cd powerimage
cargo install --path .        # compila e instala en ~/.cargo/bin/ff-powerimage
ff-powerimage foto.png
```

Si el repositorio es privado, `git clone` pide el usuario de GitHub y un token personal en lugar de la contraseña.

### Limitaciones en macOS

PowerImage está pensado para Linux (Hyprland); en Mac abre, pero:

- **Copiar y pegar** no funciona: usa `wl-copy`/`wl-paste` (Wayland).
- **Fuentes de la herramienta de texto** usan `fc-list`/`fc-match`: instalar con `brew install fontconfig`.
- **Colores y redondeo** se leen del Themer de flipfrog (`~/.config/flipfrog/themer/`), que en Mac no existe.
- **Carpeta de imágenes por defecto** usa `xdg-user-dir`, que no existe en Mac.
- **Escalado con IA** necesita `realesrgan-ncnn-vulkan` instalado aparte.
- No se instala como `.app`: no aparece en el Dock ni en "Abrir con" de Finder.
