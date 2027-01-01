#!/bin/sh
# Essai sur un périphérique réel, dans une machine de test seulement (WSL, VM).
# usage : sudo sh essai-disque.sh <utilisateur> <binaire de test> <application>
# Crée une image FAT32, y efface un fichier, autorise provisoirement pkexec sans
# mot de passe, lance l'essai puis défait tout.
set -eu
user=$1 tests=$2 app=$3
work=$(mktemp -d /var/tmp/r3-essai.XXXXXX)
chmod 755 "$work"
rule=/etc/polkit-1/rules.d/00-r3-essai.rules
loop= mapped= grouped=
cleanup() {
    rm -f "$rule"
    umount "$work/dm" "$work/btrfs" 2>/dev/null || true
    [ -z "$mapped" ] || { dmsetup remove --retry r3-essai; losetup -d "$mapped"; }
    [ -z "$grouped" ] || losetup -d "$grouped"
    umount "$work/mnt" 2>/dev/null || true
    [ -z "$loop" ] || losetup -d "$loop"
    rm -rf "$work"
}
trap cleanup EXIT

truncate -s 64M "$work/disque.img"
mkfs.vfat -F 32 "$work/disque.img" >/dev/null
loop=$(losetup --find --show "$work/disque.img")
mkdir "$work/mnt"
mount -o "uid=$(id -u "$user")" "$loop" "$work/mnt"
# Comme un bureau : le périphérique est lu avant l'écriture du fichier, et Linux
# garde ces anciens octets en cache.
dd if="$loop" of=/dev/null bs=1M count=8 status=none
echo "contenu à retrouver" > "$work/mnt/souvenir.txt"
sync
rm "$work/mnt/souvenir.txt"
sync

# Un volume device-mapper et un btrfs, chacun sur sa propre image.
truncate -s 128M "$work/dm.img" "$work/btrfs.img"
mapped=$(losetup --find --show "$work/dm.img")
dmsetup create r3-essai --table "0 $(blockdev --getsz "$mapped") linear $mapped 0"
mkfs.ext4 -q /dev/mapper/r3-essai
grouped=$(losetup --find --show "$work/btrfs.img")
mkfs.btrfs -q "$grouped"
mkdir "$work/dm" "$work/btrfs"
mount /dev/mapper/r3-essai "$work/dm"
mount "$grouped" "$work/btrfs"
# Le disque racine porte les images : écrire dans l'une d'elles l'atteint.
root=$(lsblk -no NAME "$(findmnt -no SOURCE /)" | head -1)
refused="${mapped#/dev/}=$work/dm ${grouped#/dev/}=$work/btrfs $root=$work/mnt"

printf 'polkit.addRule(function(a, s) { if (a.id == "org.freedesktop.policykit.exec" && s.user == "%s") return polkit.Result.YES; });\n' "$user" > "$rule"
sleep 1
runuser -u "$user" -- env HOME="$(getent passwd "$user" | cut -d: -f6)" \
    R3_DEVICE="$loop" R3_MOUNT="$work/mnt" R3_EXE="$app" R3_REFUSED="$refused" \
    "$tests" --ignored --nocapture linux_devices
