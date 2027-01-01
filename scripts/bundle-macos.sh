#!/bin/bash
# Собирает dist/Screenshotter.app.
#   --universal  для Apple Silicon и Intel сразу
#                (нужны обе цели: rustup target add aarch64-apple-darwin x86_64-apple-darwin)
#   --dmg        ещё и dist/Screenshotter.dmg — образ диска для раздачи
set -euo pipefail
cd "$(dirname "$0")/.."

universal= dmg=
for arg in "$@"; do
    case "$arg" in
        --universal) universal=1 ;;
        --dmg) dmg=1 ;;
        *) echo "неизвестный флаг: $arg" >&2; exit 2 ;;
    esac
done

version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
app=dist/Screenshotter.app
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

if [ -n "$universal" ]; then
    for t in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --release --locked --target "$t"
    done
    lipo -create -output "$tmp/screenshotter" \
        target/aarch64-apple-darwin/release/screenshotter \
        target/x86_64-apple-darwin/release/screenshotter
else
    cargo build --release --locked
    cp target/release/screenshotter "$tmp/screenshotter"
fi

# Значок: самый крупный кадр из icon.ico (256 точек), размеры больше получаются увеличением.
sips -s format png assets/icon.ico --out "$tmp/icon.png" >/dev/null
set_dir="$tmp/icon.iconset"
mkdir "$set_dir"
for s in 16 32 128 256 512; do
    sips -z $s $s "$tmp/icon.png" --out "$set_dir/icon_${s}x${s}.png" >/dev/null
    sips -z $((s * 2)) $((s * 2)) "$tmp/icon.png" --out "$set_dir/icon_${s}x${s}@2x.png" >/dev/null
done

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$tmp/screenshotter" "$app/Contents/MacOS/screenshotter"
iconutil -c icns "$set_dir" -o "$app/Contents/Resources/icon.icns"
sed "s/__VERSION__/$version/g" assets/Info.plist > "$app/Contents/Info.plist"

# Подпись без сертификата: годится для своего Мака, на чужом Gatekeeper спросит подтверждение.
codesign --force -s - "$app"
echo "готово: $app ($version)"

if [ -n "$dmg" ]; then
    # В образе — программа и ярлык «Программы»: открыл, перетащил, готово.
    stage="$tmp/dmg"
    mkdir "$stage"
    cp -R "$app" "$stage/"
    ln -s /Applications "$stage/Applications"
    rm -f dist/Screenshotter.dmg
    hdiutil create -quiet -volname Screenshotter -srcfolder "$stage" -format UDZO dist/Screenshotter.dmg
    codesign --force -s - dist/Screenshotter.dmg
    echo "готово: dist/Screenshotter.dmg"
fi
