//! Une arborescence `/sys` factice : un disque à deux partitions, un second
//! disque, un volume chiffré, une image montée et un btrfs sur deux disques.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::{Topology, number};
use crate::partitions::Span;

struct Fake(PathBuf);

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// `at` : chemin sous `devices/`, qui place une partition dans son disque.
fn device(root: &Path, at: &str, dev: &str, sectors: u64) -> PathBuf {
    let folder = root.join("devices").join(at);
    write(&folder.join("dev"), dev);
    write(&folder.join("size"), &sectors.to_string());
    for link in ["dev/block", "class/block"] {
        fs::create_dir_all(root.join(link)).unwrap();
    }
    symlink(&folder, root.join("dev/block").join(dev)).unwrap();
    let name = folder.file_name().unwrap();
    symlink(&folder, root.join("class/block").join(name)).unwrap();
    folder
}

fn partition(root: &Path, at: &str, dev: &str, number: u32, start: u64, sectors: u64) {
    let folder = device(root, at, dev, sectors);
    write(&folder.join("partition"), &number.to_string());
    write(&folder.join("start"), &start.to_string());
}

const MOUNTS: &str = "\
22 1 8:1 / / rw - ext4 /dev/sda1 rw
23 22 253:0 / /secret rw - ext4 /dev/mapper/coffre rw
24 22 8:17 / /mnt/usb\\040stick rw - vfat /dev/sdb1 rw
25 22 7:0 / /mnt/image rw - ext4 /dev/loop0 rw
26 22 0:40 / /reseau rw - nfs4 serveur:/partage rw
27 22 0:41 / /grappe rw - btrfs /dev/sdb1 rw
";

fn fake(name: &str) -> (Fake, Topology) {
    let root = std::env::temp_dir().join(format!("r3-sys-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    device(&root, "sda", "8:0", 1000);
    partition(&root, "sda/sda1", "8:1", 1, 100, 300);
    partition(&root, "sda/sda2", "8:2", 2, 400, 300);
    device(&root, "sdb", "8:16", 1000);
    partition(&root, "sdb/sdb1", "8:17", 1, 100, 800);
    // Coffre chiffré posé sur sda2.
    let dm = device(&root, "dm-0", "253:0", 200);
    write(&dm.join("slaves/sda2/dev"), "8:2");
    // Image rangée sur la racine, donc sur sda1.
    let image = device(&root, "loop0", "7:0", 100);
    write(&image.join("loop/backing_file"), "/home/moi/disque.img");
    write(&root.join("fs/btrfs/abcd/devices/sdb1/dev"), "8:17");
    write(&root.join("fs/btrfs/abcd/devices/sda2/dev"), "8:2");
    let topology = Topology::new(root.clone(), MOUNTS);
    (Fake(root), topology)
}

const fn span(disk: u32, offset: u64, length: u64) -> Span {
    Span {
        disk,
        offset,
        length,
    }
}

fn overlaps(t: &Topology, folder: &str, source: Span) -> bool {
    let mount = t.mount_of(Path::new(folder)).unwrap();
    let mut destinations = Vec::new();
    for dev in t.backing(mount).unwrap() {
        let whole = span(dev, 0, t.length(dev).unwrap());
        destinations.extend(t.reach(whole, true).unwrap());
    }
    let sources = t.reach(source, false).unwrap();
    destinations
        .iter()
        .any(|d| sources.iter().any(|s| s.overlaps(d)))
}

const SDA: u32 = 8 << 20;
const SDA1: Span = span(SDA, 100 * 512, 300 * 512);
const SDA2: Span = span(SDA, 400 * 512, 300 * 512);

#[test]
fn reads_partitions_and_escaped_mount_points() {
    let (_fake, t) = fake("lecture");
    assert_eq!(t.partition(number(8, 2)), Some((2, SDA2)));
    assert_eq!(t.partition(number(8, 0)), None);
    assert!(t.has_partitions(number(8, 0)));
    let mount = t.mount_of(Path::new("/mnt/usb stick/photos")).unwrap();
    assert_eq!(mount.source, "/dev/sdb1");
}

#[test]
fn a_folder_on_the_scanned_partition_overlaps_it() {
    let (_fake, t) = fake("meme");
    assert!(overlaps(&t, "/home/moi", SDA1));
    assert!(!overlaps(&t, "/mnt/usb stick", SDA1));
    // Le disque entier contient la racine.
    assert!(overlaps(&t, "/home/moi", span(SDA, 0, 1000 * 512)));
}

#[test]
fn encrypted_volumes_and_images_lead_back_to_their_disk() {
    let (_fake, t) = fake("etages");
    assert!(overlaps(&t, "/secret", SDA2));
    assert!(!overlaps(&t, "/secret", SDA1));
    // Analyser le coffre interdit aussi d'écrire sur ce qui le porte.
    assert!(overlaps(&t, "/secret", span(number(253, 0), 0, 200 * 512)));
    // L'image montée est un fichier de sda1.
    assert!(overlaps(&t, "/mnt/image", SDA1));
    assert!(!overlaps(&t, "/mnt/image", SDA2));
}

#[test]
fn btrfs_covers_every_one_of_its_devices() {
    let (_fake, t) = fake("btrfs");
    assert!(overlaps(&t, "/grappe", SDA2));
    assert!(!overlaps(&t, "/grappe", SDA1));
}

#[test]
fn an_unidentified_destination_is_not_guessed() {
    let (_fake, t) = fake("reseau");
    let mount = t.mount_of(Path::new("/reseau/x")).unwrap();
    assert_eq!(t.backing(mount), None);
    assert_eq!(t.reach(span(number(9, 9), 0, 1), false), None);
}
