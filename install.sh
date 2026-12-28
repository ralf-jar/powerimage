#!/bin/sh
# Compila e instala PowerImage según el sistema operativo.
set -eu
cd "$(dirname "$0")"

case "$(uname -s)" in
Darwin)
	cargo install --path .
	mkdir -p "$HOME/Applications"
	POWERIMAGE_VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1) \
		sh macos/make-app.sh "$HOME/.cargo/bin/ff-powerimage" "$HOME/Applications"
	/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
		-f "$HOME/Applications/PowerImage.app" || true
	echo "Instalado: ~/Applications/PowerImage.app y ff-powerimage en ~/.cargo/bin"
	;;
Linux)
	cargo install --path .
	data="${XDG_DATA_HOME:-$HOME/.local/share}"
	install -Dm644 assets/powerimage.png "$data/icons/hicolor/128x128/apps/powerimage.png"
	install -Dm644 assets/mime/powerimage.xml "$data/mime/packages/powerimage.xml"
	update-mime-database "$data/mime" 2>/dev/null || true
	mkdir -p "$data/applications"
	cat > "$data/applications/powerimage.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Power Image
GenericName=Editor de imágenes
Comment=Pega imágenes, dibuja, pon formas y texto, quita fondos
Exec=$HOME/.cargo/bin/ff-powerimage %f
Icon=powerimage
Terminal=false
Categories=Graphics;2DGraphics;
StartupWMClass=powerimage
MimeType=image/png;image/jpeg;image/webp;image/gif;image/bmp;application/pdf;application/x-powerimage;
DESKTOP
	update-desktop-database "$data/applications" 2>/dev/null || true
	echo "Instalado: ff-powerimage en ~/.cargo/bin y powerimage.desktop en $data/applications"
	;;
*)
	echo "Sistema no soportado: $(uname -s)" >&2
	exit 1
	;;
esac
