use std::path::PathBuf;

use super::*;
use crate::tests::temp_folder;

// Signé par une clé jetable créée pour ces essais, pas par la clé de publication.
const KEY: &str = "3ea1fedf676bd44477837d4a43b87d8b63d7e052f527daab5573e725b26e80dd2916f700dbfebb8ee33b5e1258c264887c8393cdc8e7c333f1629d3fb1702f35";
const SIGNATURE: &str = "95d6432f0e4722251f93b84399bfc8e1e05b4511492d994a96f8a445e7301b7a8b925bbd029896a245da497104e3789f26ec6ab625eef2cc7de9a1f923bd317f";
const DATA: &[u8] = b"nouveau programme";

fn manifest() -> Vec<u8> {
    let sum: String = sha256(DATA)
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut text = format!("{HEADER}\nversion = 9.1.0\n");
    for name in [
        "R3C0V3RY-x64.exe",
        "R3C0V3RY-x86.exe",
        "R3C0V3RY-arm64.exe",
        "R3C0V3RY-linux-x86_64",
        "R3C0V3RY-amd64.deb",
        "R3C0V3RY-linux-aarch64",
        "R3C0V3RY-arm64.deb",
    ] {
        text += &format!("{name} = {} {sum}\n", DATA.len());
    }
    text.into_bytes()
}

#[test]
fn accepts_only_a_signed_and_newer_version() {
    let check = |m: &[u8], s: &str, current| check_manifest(KEY, m, s.as_bytes(), current);
    let release = check(&manifest(), SIGNATURE, "0.4.0").unwrap().unwrap();
    assert_eq!(release.version, "9.1.0");
    assert!(verify(&release, DATA).is_ok());
    assert!(verify(&release, b"autre programme!!").is_err());
    assert!(verify(&release, &DATA[1..]).is_err());
    // Ni la même version ni une plus ancienne.
    assert_eq!(check(&manifest(), SIGNATURE, "9.1.0").unwrap(), None);
    assert_eq!(check(&manifest(), SIGNATURE, "10.0.0").unwrap(), None);
    // Un octet changé, une autre clé ou une signature absente : refus.
    let mut altered = manifest();
    *altered.last_mut().unwrap() = b' ';
    assert!(check(&altered, SIGNATURE, "0.4.0").is_err());
    assert!(check(&manifest(), "", "0.4.0").is_err());
    assert!(check_manifest(PUBLIC_KEY, &manifest(), SIGNATURE.as_bytes(), "0.4.0").is_err());
}

#[test]
fn versions_are_compared_as_numbers() {
    assert!(numbers("0.10.0") > numbers("0.9.9"));
    for bad in [
        "1.2", "1.2.3.4", "1.2.x", "+1.2.3", "v1.2.3", "../1.2.3", "",
    ] {
        assert_eq!(numbers(bad), None, "{bad}");
    }
}

#[test]
fn replaces_the_program_and_can_come_back() {
    let folder = temp_folder("update");
    let exe = folder.join("r3c0v3ry.exe");
    std::fs::write(&exe, b"ancien").unwrap();
    install(&exe, DATA).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), DATA);
    assert_eq!(std::fs::read(beside(&exe, ".old")).unwrap(), b"ancien");
    roll_back(&exe).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"ancien");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn never_removes_the_program_without_the_previous_one() {
    let folder = temp_folder("no-old");
    let exe = folder.join("r3c0v3ry.exe");
    std::fs::write(&exe, b"seul").unwrap();
    assert!(roll_back(&exe).is_err());
    assert_eq!(std::fs::read(&exe).unwrap(), b"seul");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
#[ignore = "remplace un programme en cours d'exécution, copie jetable dans R3_EXE"]
fn replaces_a_running_program() {
    let exe = PathBuf::from(std::env::var("R3_EXE").expect("R3_EXE"));
    let start = || {
        std::process::Command::new(&exe)
            .env("R3C0V3RY_NO_MAJ", "1")
            .spawn()
            .unwrap()
    };
    let wait = || std::thread::sleep(std::time::Duration::from_secs(4));
    let original = std::fs::read(&exe).unwrap();
    // Un exécutable valable mais différent.
    let mut next = original.clone();
    next.extend_from_slice(b"essai");
    let mut old = start();
    wait();
    install(&exe, &next).unwrap();
    // Comme le fait la mise à jour : la nouvelle version laisse `.old` en place.
    let mut new = std::process::Command::new(&exe)
        .env("R3C0V3RY_NO_MAJ", "1")
        .env(TRIAL_FLAG, "1")
        .spawn()
        .unwrap();
    wait();
    let alive = new.try_wait().unwrap().is_none();
    let kept = beside(&exe, ".old").is_file();
    new.kill().unwrap();
    new.wait().unwrap();
    let back = roll_back(&exe);
    old.kill().unwrap();
    old.wait().unwrap();
    println!("ESSAI vivant={alive} ancien-garde={kept} retour={back:?}");
    assert!(alive && kept && back.is_ok());
    assert_eq!(std::fs::read(&exe).unwrap(), original);
}

#[test]
#[ignore = "manifeste produit par l'outil de signature, dans R3_SIGNED"]
fn accepts_what_the_signing_tool_produces() {
    let folder = PathBuf::from(std::env::var("R3_SIGNED").expect("R3_SIGNED"));
    let read = |name: &str| std::fs::read(folder.join(name)).unwrap();
    let manifest = read(MANIFEST);
    let signature = read("R3C0V3RY.manifeste.sig");
    let release = check_manifest(PUBLIC_KEY, &manifest, &signature, CURRENT)
        .unwrap()
        .expect("plus récente");
    println!("ESSAI version={} octets={}", release.version, release.size);
    verify(&release, &read(asset())).unwrap();
}

#[test]
#[ignore = "interroge GitHub"]
fn reaches_github() {
    let url = format!("{RELEASES}/download/v0.4.0/{}", asset());
    let data = http::get(&url, EXE_LIMIT).unwrap();
    println!("RESEAU {} {:?}", data.len(), check());
    assert!(data.starts_with(b"MZ"));
    assert!(http::get(&url, 1000).is_err());
}
