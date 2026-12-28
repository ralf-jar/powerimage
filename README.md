# PowerImage

Visor y editor de imágenes (PNG, JPEG, WebP, GIF, BMP). Nativo para Linux; también disponible para macOS.

Es el visor y editor de imágenes predeterminado de [shb3r-dots](https://github.com/ralf-jar/shb3r-dots).

## Descarga

Los binarios para Linux (x86_64) y macOS (Apple Silicon e Intel) están en [Releases](https://github.com/ralf-jar/powerimage/releases).

En macOS, como la app no está firmada por Apple, la primera vez hay que quitarle la cuarentena:

```sh
xattr -dr com.apple.quarantine /Applications/PowerImage.app
```

## Instalación en Linux desde el código

Dependencias en Arch/CachyOS (`realesrgan-ncnn-vulkan-bin` es opcional, para el escalado con IA):

```sh
sudo pacman -S --needed rust wl-clipboard fontconfig xdg-user-dirs curl
paru -S realesrgan-ncnn-vulkan-bin
```

```sh
git clone https://github.com/ralf-jar/powerimage.git
cd powerimage
./install.sh
```

Para que abra las imágenes por defecto:

```sh
xdg-mime default powerimage.desktop image/png image/jpeg image/webp image/gif image/bmp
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

Queda en Aplicaciones como PowerImage y aparece en "Abrir con" de Finder.

## Notas

- En Linux toma los colores y el redondeo de shb3r-dots; en macOS usa un tema grafito.
- Abre PDF de una sola página: el lienzo toma el tamaño de la página, a la resolución de la tarjeta Lienzo. La página entra como imagen (su texto no es editable).
- "Guardar como proyecto" crea un archivo `.powerimage` con todas las capas editables. "Guardar como copia" escribe un archivo aparte junto al original.
- "Guardar copia con peso máximo" reduce la imagen lo necesario para no pasar de los KB indicados (PNG o JPEG).
- El escalado con IA necesita `realesrgan-ncnn-vulkan`.
