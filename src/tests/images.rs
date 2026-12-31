//! Essais sur des images faites par les outils de Linux (voir `tools/images.sh`).

use std::fs::File;
use std::path::Path;

use super::temp_folder;
use crate::scan::Volume;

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
