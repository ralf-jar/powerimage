# PowerImage

Visor y editor de imágenes (PNG, JPEG, WebP, GIF, BMP) hecho en Rust con eframe. Nativo para Linux (Wayland, pensado para Hyprland); también corre en macOS.

Es el visor y editor de imágenes predeterminado de [shb3r-dots](https://github.com/ralf-jar/shb3r-dots), y en Linux toma de ahí sus colores y redondeo (Themer de flipfrog).

## Instalación en Linux

Dependencias (nombres de Arch/CachyOS); `realesrgan-ncnn-vulkan-bin` es opcional, solo para el escalado con IA:

```sh
sudo pacman -S --needed rust wl-clipboard fontconfig xdg-user-dirs curl
paru -S realesrgan-ncnn-vulkan-bin
```

Compilar e instalar:

```sh
git clone https://github.com/ralf-jar/powerimage.git
cd powerimage
./install.sh
```

Instala `ff-powerimage` en `~/.cargo/bin`, su ícono y `~/.local/share/applications/powerimage.desktop`. Para que abra las imágenes por defecto:

```sh
xdg-mime default powerimage.desktop image/png image/jpeg image/webp image/gif image/bmp
```

También hay un binario listo en cada publicación (ver "Descarga").

## Descarga

Cada publicación ([Releases](https://github.com/ralf-jar/powerimage/releases)) trae los binarios, compilados por GitHub Actions al crear un tag `v*`:

- `powerimage-linux-x86_64.tar.gz`: el binario `ff-powerimage` y su ícono.
- `powerimage-macos.zip`: `PowerImage.app` (Apple Silicon e Intel). Descomprimir, moverla a Aplicaciones y, como no está firmada por Apple, quitarle la cuarentena la primera vez:

  ```sh
  xattr -dr com.apple.quarantine /Applications/PowerImage.app
  ```

## Instalación en macOS desde el código

```sh
xcode-select --install
curl --proto '=https' -sSf https://sh.rustup.rs | sh
source ~/.cargo/env
git clone https://github.com/ralf-jar/powerimage.git
cd powerimage
./install.sh
```

`install.sh` revisa el sistema operativo: en macOS instala `ff-powerimage` en `~/.cargo/bin` y arma `~/Applications/PowerImage.app`, que aparece en el Dock, en Launchpad y en "Abrir con" de Finder para PNG, JPEG, WebP, GIF y BMP.

## Diferencias entre Linux y macOS

PowerImage está pensado para Linux (Hyprland); en macOS cambia esto:

- **Copiar y pegar**: en Linux usa `wl-copy`/`wl-paste` (Wayland); en macOS el portapapeles del sistema (`osascript`, `pbpaste`), incluidas las capturas de pantalla y los archivos copiados en Finder.
- **Colores y redondeo**: en Linux se leen del Themer de flipfrog (`~/.config/flipfrog/themer/`); en macOS usa un esquema grafito fijo.
- **Escalado con IA** necesita `realesrgan-ncnn-vulkan` instalado aparte.
