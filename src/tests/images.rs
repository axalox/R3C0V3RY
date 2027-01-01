//! Essais sur des images faites par les outils de Linux (voir `tools/images.sh`).

use std::fs::File;
use std::path::Path;

use std::io::Cursor;

use super::temp_folder;
use crate::carve::carve;
use crate::lost::find;
use crate::partitions::Window;
use crate::scan::Volume;
use crate::volume::{Disk, FreeMap};

/// Analyse `R3_IMAGE`, restaure tout dans `R3_OUT` et liste les résultats.
#[test]
#[ignore]
fn scan_image() {
    let path = std::env::var("R3_IMAGE").expect("R3_IMAGE");
    let deep = std::env::var_os("R3_DEEP").is_some();
    let mut volume = Volume::open(File::open(path).unwrap()).unwrap();
    let report = volume.scan(deep, &mut |_, _, _| true).unwrap();
    let out = std::env::var("R3_OUT").map_or_else(|_| temp_folder("image"), Into::into);
    for warning in report.warnings {
        println!("AVERTISSEMENT {warning}");
    }
    for entry in report.entries {
        let restored = volume.restore(&entry, &out, &|_: &Path| Ok(()));
        println!(
            "FICHIER\t{}\t{}\t{:?}\t{}\t{}",
            entry.path,
            entry.name,
            entry.health,
            entry.content.size(),
            restored.map_or_else(|e| format!("- {e}"), |p| p.display().to_string())
        );
    }
}

/// Cherche les partitions effacées de `R3_IMAGE` et restaure leurs fichiers
/// dans `R3_OUT/<système>`.
#[test]
#[ignore = "essai manuel sur une image de disque"]
fn recover_lost_partitions() {
    let path = std::env::var("R3_IMAGE").expect("R3_IMAGE");
    let out = std::path::PathBuf::from(std::env::var("R3_OUT").expect("R3_OUT"));
    let size = std::fs::metadata(&path).unwrap().len();
    let disk = File::open(&path).unwrap();
    let search = find(disk, size, &[], false, &mut |_, _| true).unwrap();
    for warning in &search.warnings {
        println!("AVERTISSEMENT {warning}");
    }
    for found in search.found {
        println!("PARTITION\t{found:?}");
        let window =
            Window::new(File::open(&path).unwrap(), found.start, found.length).redirect(found.copy);
        let mut volume = Volume::open(window).unwrap();
        volume.include_present(found.covered);
        let report = volume.scan(false, &mut |_, _, _| true).unwrap();
        let folder = out.join(format!("{}-{}", found.system, found.start));
        std::fs::create_dir_all(&folder).unwrap();
        for warning in report.warnings {
            println!("AVERTISSEMENT {warning}");
        }
        for entry in report.entries {
            let restored = volume.restore(&entry, &folder, &|_: &Path| Ok(()));
            println!(
                "FICHIER\t{}\t{}\t{:?}\t{}",
                entry.path,
                entry.name,
                entry.health,
                restored.is_ok()
            );
        }
    }
}

/// Place chaque fichier de `R3_SAMPLES` dans un disque rempli d'octets
/// aléatoires et compare la longueur retrouvée par signatures.
#[test]
#[ignore = "essai manuel sur de vrais fichiers"]
fn carve_samples() {
    const CLUSTER: u64 = 4096;
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut noise = |length: usize| -> Vec<u8> { (0..length).map(|_| random() as u8).collect() };
    let carve_all = |data: Vec<u8>| {
        let count = data.len() as u64 / CLUSTER;
        let map = FreeMap {
            base: 0,
            cluster: CLUSTER,
            count,
            used: vec![0; count.div_ceil(8) as usize],
        };
        let mut disk = Disk::new(Cursor::new(data));
        disk.align = CLUSTER;
        carve(
            &mut disk,
            &map,
            &Default::default(),
            &mut Default::default(),
            &mut |_, _| true,
        )
        .entries
    };
    let folder = std::env::var("R3_SAMPLES").expect("R3_SAMPLES");
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        let content = std::fs::read(&path).unwrap();
        let mut data = content.clone();
        let total = (content.len() as u64).next_multiple_of(CLUSTER) + 64 * CLUSTER;
        data.extend(noise(total as usize - content.len()));
        let found = carve_all(data);
        let first = found.iter().find(|e| e.content.start() == Some(0));
        println!(
            "ESSAI\t{}\t{}\t{:?}",
            path.file_name().unwrap().display(),
            content.len(),
            first.map(|e| (&e.name, e.content.size()))
        );
    }
    let false_hits = carve_all(noise(256 << 20));
    println!(
        "ALEA\t{:?}",
        false_hits.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
}

/// Analyse `R3_IMAGE` et restaure dans `R3_OUT` les noms de `R3_NAMES`.
#[test]
#[ignore = "essai manuel sur une image fabriquée"]
fn recover_by_name() {
    let var = |name: &str| std::env::var(name).expect(name);
    let mut volume = Volume::open(std::fs::File::open(var("R3_IMAGE")).unwrap()).unwrap();
    if std::env::var_os("R3_PRESENT").is_some() {
        volume.include_present(false);
    }
    let report = volume.scan(true, &mut |_, _, _| true).unwrap();
    let folder = std::path::PathBuf::from(var("R3_OUT"));
    for name in var("R3_NAMES").split(',') {
        for entry in report.entries.iter().filter(|e| e.name == name) {
            let result = volume.restore(entry, &folder, &|_| Ok(()));
            println!(
                "ESSAI\t{name}\t{}\t{:?}\t{:?}",
                entry.path,
                entry.health,
                result.map(|p| p.strip_prefix(&folder).map(|p| p.display().to_string()))
            );
        }
    }
    println!("TOTAL\t{}\t{:?}", report.entries.len(), report.warnings);
}
