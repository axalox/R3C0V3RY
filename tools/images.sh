#!/bin/sh
# Fabrique des images FAT avec des fichiers supprimés, dans le dossier $1.
# À lancer dans un conteneur jetable : apk add dosfstools mtools
set -eu
out=$1
mkdir -p "$out/temoins"
cd "$out/temoins"
head -c 700 /dev/urandom > petit.bin
head -c 300000 /dev/urandom > grand.bin
head -c 5000 /dev/urandom > "Nom assez long pour exiger plusieurs entrees.dat"
head -c 9000 /dev/urandom > dans_dossier.bin
sha256sum * > ../temoins.sha256

fat() { # nom, type, taille en Kio
    img="$out/$1.img"
    rm -f "$img"
    mkfs.vfat -F "$2" -C "$img" "$3" >/dev/null
    export MTOOLS_SKIP_CHECK=1
    mcopy -i "$img" petit.bin grand.bin "Nom assez long pour exiger plusieurs entrees.dat" ::/
    mmd -i "$img" ::/dossier
    mcopy -i "$img" dans_dossier.bin ::/dossier/
    mdel -i "$img" ::/petit.bin ::/grand.bin "::/Nom assez long pour exiger plusieurs entrees.dat"
    mdeltree -i "$img" ::/dossier
}
fat fat12 12 1440
fat fat16 16 32768

# ext : écriture puis suppression via un montage (conteneur --privileged).
linux() { # nom, commande mkfs, option de montage
    img="$out/$1.img"
    rm -f "$img"
    truncate -s 64M "$img"
    $2 "$img" >/dev/null 2>&1
    mkdir -p /mnt/essai
    mount -o "loop$3" "$img" /mnt/essai
    cp petit.bin grand.bin "Nom assez long pour exiger plusieurs entrees.dat" /mnt/essai/
    mkdir /mnt/essai/dossier
    cp dans_dossier.bin /mnt/essai/dossier/
    sync
    umount /mnt/essai
    mount -o "loop$3" "$img" /mnt/essai
    rm -r /mnt/essai/petit.bin /mnt/essai/grand.bin "/mnt/essai/Nom assez long pour exiger plusieurs entrees.dat" /mnt/essai/dossier
    sync
    umount /mnt/essai
}
if grep -q ext4 /proc/filesystems; then
    linux ext4 "mkfs.ext4 -q -F" ""
    linux ext3 "mkfs.ext3 -q -F" ""
    linux ext2 "mkfs.ext2 -q -F" ""
fi

# Signatures seulement : Btrfs rempli sans montage, avec le dossier $out/racine
# (y placer une image de plus de 2 Kio).
if command -v mkfs.btrfs >/dev/null && [ -d "$out/racine" ]; then
    img="$out/btrfs.img"
    rm -f "$img"
    truncate -s 256M "$img"
    mkfs.btrfs -q -f --rootdir "$out/racine" "$img"
fi
