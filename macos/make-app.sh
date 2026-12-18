#!/bin/sh
# Arma PowerImage.app con el binario adentro: un applet de AppleScript que recibe los archivos de
# Finder ("Abrir con", arrastrar al ícono del Dock) y se los pasa a ff-powerimage.
# Uso: sh macos/make-app.sh <ruta al binario> <carpeta destino>
set -eu
bin=$1
app="${2:-.}/PowerImage.app"
pb=/usr/libexec/PlistBuddy

rm -rf "$app"
osacompile -o "$app" <<'APPLESCRIPT'
on run
	launchWith("")
end run

on open theFiles
	set args to ""
	repeat with f in theFiles
		set args to args & " " & quoted form of POSIX path of f
	end repeat
	launchWith(args)
end open

on launchWith(args)
	set bin to quoted form of (POSIX path of (path to me) & "Contents/Resources/ff-powerimage")
	do shell script bin & args & " > /dev/null 2>&1 &"
end launchWith
APPLESCRIPT
cp "$bin" "$app/Contents/Resources/ff-powerimage"

plist="$app/Contents/Info.plist"
set_key() { $pb -c "Set :$1 $3" "$plist" 2>/dev/null || $pb -c "Add :$1 $2 $3" "$plist"; }
set_key CFBundleIdentifier string io.github.ralf-jar.powerimage
set_key CFBundleName string PowerImage
set_key CFBundleShortVersionString string "${POWERIMAGE_VERSION:-0.1.0}"

$pb -c "Delete :CFBundleDocumentTypes" "$plist" 2>/dev/null || true
$pb -c "Add :CFBundleDocumentTypes array" "$plist"
$pb -c "Add :CFBundleDocumentTypes:0 dict" "$plist"
$pb -c "Add :CFBundleDocumentTypes:0:CFBundleTypeName string Imagen" "$plist"
$pb -c "Add :CFBundleDocumentTypes:0:CFBundleTypeRole string Editor" "$plist"
$pb -c "Add :CFBundleDocumentTypes:0:LSHandlerRank string Alternate" "$plist"
$pb -c "Add :CFBundleDocumentTypes:0:LSItemContentTypes array" "$plist"
i=0
for uti in public.png public.jpeg org.webmproject.webp com.compuserve.gif com.microsoft.bmp com.adobe.pdf; do
	$pb -c "Add :CFBundleDocumentTypes:0:LSItemContentTypes:$i string $uti" "$plist"
	i=$((i + 1))
done

# Cambiar Info.plist y meter el binario rompe la firma de osacompile: se vuelve a firmar ad hoc.
codesign --force --deep --sign - "$app"
