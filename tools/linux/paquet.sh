#!/bin/sh
# Construit le binaire, le paquet .deb et l'archive .tar.gz dans release/.
# À lancer sur Ubuntu 22.04 (conteneur distrobox) : le binaire marche alors sur
# toutes les versions suivantes. usage : sh tools/linux/paquet.sh [dossier de sortie]
set -eu
cd "$(dirname "$0")/../.."
out=${1:-release}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/target}"
# Aucun chemin personnel dans le binaire publié.
export RUSTFLAGS="--remap-path-prefix=$HOME=~ --remap-path-prefix=$PWD=."
cargo build --release --locked

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
deb="$work/deb"
install -Dm755 "$CARGO_TARGET_DIR/release/r3c0v3ry" "$deb/usr/bin/r3c0v3ry"
strip "$deb/usr/bin/r3c0v3ry"
install -Dm644 assets/icon.png "$deb/usr/share/icons/hicolor/256x256/apps/r3c0v3ry.png"
install -Dm644 tools/linux/r3c0v3ry.desktop "$deb/usr/share/applications/r3c0v3ry.desktop"
install -Dm644 tools/linux/r3c0v3ry.policy \
    "$deb/usr/share/polkit-1/actions/io.github.axalox.r3c0v3ry.policy"

mkdir -p "$deb/DEBIAN" "$out"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: r3c0v3ry
Version: $version
Architecture: amd64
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
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/R3C0V3RY-amd64.deb" >/dev/null

cp "$deb/usr/bin/r3c0v3ry" "$out/R3C0V3RY-linux-x86_64"
archive="$work/R3C0V3RY-$version"
mkdir "$archive"
cp "$deb/usr/bin/r3c0v3ry" tools/linux/LISEZ-MOI.txt "$archive/"
tar -C "$work" --owner=0 --group=0 -czf "$out/R3C0V3RY-linux-x86_64.tar.gz" "R3C0V3RY-$version"

echo "glibc requise : $(objdump -T "$out/R3C0V3RY-linux-x86_64" | grep -oE 'GLIBC_[0-9.]+' | sort -uV | tail -1)"
ls -l "$out"/R3C0V3RY-amd64.deb "$out"/R3C0V3RY-linux-*
