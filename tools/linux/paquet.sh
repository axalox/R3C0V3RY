#!/bin/sh
# Construit le binaire, le paquet .deb et l'archive .tar.gz dans release/.
# À lancer sur Ubuntu 22.04 (conteneur distrobox) : le binaire marche alors sur
# toutes les versions suivantes. usage : sh tools/linux/paquet.sh [dossier de sortie]
# ARCH=arm64 compile pour ARM64 depuis une machine x86_64 (compilateur croisé et
# bibliothèques arm64 installés).
set -eu
cd "$(dirname "$0")/../.."
out=${1:-release}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/target}"
# Aucun chemin personnel dans le binaire publié.
export RUSTFLAGS="--remap-path-prefix=$HOME=~ --remap-path-prefix=$PWD=."
arch=${ARCH:-$(dpkg --print-architecture)}
case $arch in
    amd64) cpu=x86_64 ;;
    arm64) cpu=aarch64 ;;
    *) echo "architecture non prise en charge : $arch" >&2; exit 1 ;;
esac
triple=$cpu-unknown-linux-gnu
if [ "$arch" != "$(dpkg --print-architecture)" ]; then
    tools=$cpu-linux-gnu-
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=${tools}gcc
    export CC_aarch64_unknown_linux_gnu=${tools}gcc CXX_aarch64_unknown_linux_gnu=${tools}g++
    export AR_aarch64_unknown_linux_gnu=${tools}ar
    export PKG_CONFIG_ALLOW_CROSS=1
    export PKG_CONFIG_LIBDIR=/usr/lib/$cpu-linux-gnu/pkgconfig:/usr/share/pkgconfig
else
    tools=
fi
cargo build --release --locked --target $triple

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
deb="$work/deb"
install -Dm755 "$CARGO_TARGET_DIR/$triple/release/r3c0v3ry" "$deb/usr/bin/r3c0v3ry"
${tools}strip "$deb/usr/bin/r3c0v3ry"
install -Dm644 assets/icon.png "$deb/usr/share/icons/hicolor/256x256/apps/r3c0v3ry.png"
install -Dm644 tools/linux/r3c0v3ry.desktop "$deb/usr/share/applications/r3c0v3ry.desktop"
install -Dm644 tools/linux/r3c0v3ry.policy \
    "$deb/usr/share/polkit-1/actions/io.github.axalox.r3c0v3ry.policy"

mkdir -p "$deb/DEBIAN" "$out"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: r3c0v3ry
Version: $version
Architecture: $arch
Maintainer: R3C0V3RY <https://github.com/axalox/R3C0V3RY>
Section: utils
Priority: optional
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libvulkan1, libfontconfig1, libgstreamer1.0-0, libgstreamer-plugins-base1.0-0, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, pkexec | policykit-1
Recommends: mesa-vulkan-drivers, gstreamer1.0-libav, fonts-dejavu-core, xdg-desktop-portal-gtk | xdg-desktop-portal-backend
Description: récupération de fichiers supprimés
 NTFS, FAT, exFAT, ext et recherche par signatures, partitions effacées,
 aperçus et destruction définitive de fichiers.
CONTROL
# xz : lisible par tous les dpkg, et par l'outil de signature.
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/R3C0V3RY-$arch.deb" >/dev/null

cp "$deb/usr/bin/r3c0v3ry" "$out/R3C0V3RY-linux-$cpu"
archive="$work/R3C0V3RY-$version"
mkdir "$archive"
cp "$deb/usr/bin/r3c0v3ry" "$archive/"
sed "1s/x86_64/$cpu/" tools/linux/LISEZ-MOI.txt > "$archive/LISEZ-MOI.txt"
tar -C "$work" --owner=0 --group=0 -czf "$out/R3C0V3RY-linux-$cpu.tar.gz" "R3C0V3RY-$version"

# Le programme pour terminal. Son paquet lit le son et la vidéo par GStreamer ;
# le binaire seul s'en passe et ne dépend que de la glibc.
tui() { # usage : tui <fonctions de cargo>
    cargo build --release --locked --target $triple --no-default-features \
        --features "$1" --bin r3c0v3ry-tui
    install -Dm755 "$CARGO_TARGET_DIR/$triple/release/r3c0v3ry-tui" "$2"
    ${tools}strip "$2"
}

deb="$work/deb-tui"
tui tui,media "$deb/usr/bin/r3c0v3ry-tui"
install -Dm644 tools/linux/r3c0v3ry-tui.policy \
    "$deb/usr/share/polkit-1/actions/io.github.axalox.r3c0v3ry-tui.policy"
mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: r3c0v3ry-tui
Version: $version
Architecture: $arch
Maintainer: R3C0V3RY <https://github.com/axalox/R3C0V3RY>
Section: utils
Priority: optional
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libgstreamer1.0-0, libgstreamer-plugins-base1.0-0, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good
Recommends: pkexec | policykit-1, gstreamer1.0-libav
Description: récupération de fichiers supprimés, dans le terminal
 NTFS, FAT, exFAT, ext et recherche par signatures, partitions effacées,
 aperçus et destruction définitive de fichiers, sans bureau.
CONTROL
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/R3C0V3RY-tui-$arch.deb" >/dev/null

tui tui "$out/R3C0V3RY-tui-linux-$cpu"
archive="$work/R3C0V3RY-tui-$version"
mkdir "$archive"
cp "$out/R3C0V3RY-tui-linux-$cpu" "$archive/r3c0v3ry-tui"
sed "s/x86_64/$cpu/" tools/linux/LISEZ-MOI-tui.txt > "$archive/LISEZ-MOI.txt"
tar -C "$work" --owner=0 --group=0 -czf "$out/R3C0V3RY-tui-linux-$cpu.tar.gz" "R3C0V3RY-tui-$version"

for f in "$out/R3C0V3RY-linux-$cpu" "$out/R3C0V3RY-tui-linux-$cpu"; do
    echo "${f##*/} : glibc requise $(${tools}objdump -T "$f" | grep -oE 'GLIBC_[0-9.]+' | sort -uV | tail -1)"
done
ls -l "$out"/R3C0V3RY*-$arch.deb "$out"/R3C0V3RY*-linux-*
