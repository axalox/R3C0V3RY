//! Essai sur un vrai périphérique, préparé par `tools/linux/essai-disque.sh` :
//! `R3_DEVICE` (image FAT32 en loop, montée sur `R3_MOUNT`, avec le fichier
//! effacé `souvenir.txt`) et `R3_EXE` (l'application, lancée par `pkexec`).

use std::path::{Path, PathBuf};

use super::temp_folder;
use crate::partitions::Span;
use crate::scan::Volume;
use crate::system::{self, Kind, Source};
use crate::topology::Topology;

fn variable(name: &str) -> String {
    std::env::var(name).expect(name)
}

#[test]
#[ignore = "demande un périphérique préparé et pkexec"]
fn recovers_from_a_real_device_through_the_helper() {
    let device = variable("R3_DEVICE");
    let name = device.trim_start_matches("/dev/");
    let mount = PathBuf::from(variable("R3_MOUNT"));

    // L'utilisateur ne peut pas lire le disque sans l'assistant.
    let refused = std::fs::File::open(&device).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    crate::access::start_program(Path::new(&variable("R3_EXE"))).unwrap();

    let source = system::sources()
        .into_iter()
        .find(|s| s.kind == Kind::Volume && s.label.starts_with(name))
        .expect("le périphérique doit être proposé");
    println!("ESSAI source : {}", source.label);

    let mut volume = Volume::open(system::open_source(&source).unwrap()).unwrap();
    let report = volume.scan(false, &mut |_, _, _| true).unwrap();
    let lost = report
        .entries
        .iter()
        .find(|e| e.name.to_lowercase().ends_with("ouvenir.txt"))
        .expect("le fichier effacé doit être retrouvé");

    // Jamais sur le disque analysé, ni dans l'image montée.
    assert!(system::check_destination(&source, &mount).is_err());
    // Ni là où l'on ne sait pas ce qu'on écrit.
    assert!(system::check_destination(&source, Path::new("/proc")).is_err());

    let folder = temp_folder("essai-disque");
    let home = PathBuf::from(variable("HOME"));
    let target = home.join(folder.file_name().unwrap());
    std::fs::create_dir_all(&target).unwrap();
    system::check_destination(&source, &target).unwrap();
    let safe = |f: &Path| system::check_destination(&source, f);
    let restored = volume.restore(lost, &target, &safe).unwrap();
    assert_eq!(
        std::fs::read_to_string(&restored).unwrap(),
        "contenu à retrouver\n"
    );
    println!("ESSAI restauré : {}", restored.display());
    std::fs::remove_dir_all(target).unwrap();
}

/// `R3_REFUSED` : des couples `périphérique=dossier`, le dossier reposant sur le
/// périphérique (volume device-mapper, btrfs, image montée).
#[test]
#[ignore = "demande des périphériques préparés"]
fn refuses_destinations_stacked_on_the_source() {
    for pair in variable("R3_REFUSED").split_whitespace() {
        let (device, folder) = pair.split_once('=').unwrap();
        let topology = Topology::current().unwrap();
        let disk = topology.by_name(device).expect(device);
        let source = Source {
            letter: None,
            span: Some(Span {
                disk,
                offset: 0,
                length: topology.length(disk).unwrap(),
            }),
            label: String::new(),
            kind: Kind::Volume,
            expect: None,
        };
        let refusal = system::check_destination(&source, Path::new(folder)).unwrap_err();
        println!("ESSAI {pair} : {refusal}");
        assert!(refusal.to_string().contains("disque analysé"), "{pair}");
    }
}
