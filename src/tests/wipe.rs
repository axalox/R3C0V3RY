use std::fs;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use super::temp_folder;
use crate::wipe::{Outcome, destroy, mark};

fn file(folder: &Path, name: &str, content: &[u8]) -> PathBuf {
    let path = folder.join(name);
    fs::write(&path, content).unwrap();
    path
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let mut names: Vec<String> = entries
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn destroys_only_the_marked_file() {
    let folder = temp_folder("wipe-one");
    let doomed = file(&folder, "secret.txt", &vec![7; 3_000_000]);
    file(&folder, "voisin.txt", b"intact");

    let target = mark(&doomed).unwrap();
    assert_eq!(destroy(&target).unwrap(), Outcome::Destroyed);

    assert_eq!(names(&folder), ["voisin.txt"]);
    assert_eq!(fs::read(folder.join("voisin.txt")).unwrap(), b"intact");
}

#[test]
fn destroys_small_empty_readonly_files_and_alternate_streams() {
    let folder = temp_folder("wipe-kinds");
    let small = file(&folder, "petit", b"abc");
    let empty = file(&folder, "vide", b"");
    let locked = file(&folder, "protege", b"abc");
    let streamed = file(&folder, "flux", b"principal");
    // Flux alternatif NTFS, ou attribut étendu.
    #[cfg(windows)]
    fs::write(folder.join("flux:cache"), b"secret cache").unwrap();
    let mut permissions = fs::metadata(&locked).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&locked, permissions).unwrap();

    for path in [small, empty, locked, streamed] {
        destroy(&mark(&path).unwrap()).unwrap();
    }
    assert!(names(&folder).is_empty());
}

#[test]
fn keeps_a_file_changed_since_it_was_marked() {
    let folder = temp_folder("wipe-changed");
    let path = file(&folder, "a.txt", b"avant");
    let target = mark(&path).unwrap();
    fs::write(&path, b"apres modification").unwrap();

    assert!(destroy(&target).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"apres modification");
}

#[cfg(windows)]
#[test]
fn keeps_a_file_used_by_another_program() {
    let folder = temp_folder("wipe-busy");
    let path = file(&folder, "a.txt", b"ouvert");
    let target = mark(&path).unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();

    assert!(destroy(&target).is_err());
    drop(held);
    assert_eq!(fs::read(&path).unwrap(), b"ouvert");
}

#[test]
fn refuses_hard_links_folders_and_system_files() {
    let folder = temp_folder("wipe-refused");
    let path = file(&folder, "a.txt", b"partage");
    fs::hard_link(&path, folder.join("b.txt")).unwrap();
    #[cfg(windows)]
    let installed = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("notepad.exe");
    #[cfg(target_os = "linux")]
    let installed = PathBuf::from("/usr/bin/env");

    assert!(mark(&path).is_err());
    assert!(mark(&folder).is_err());
    assert!(mark(&installed).is_err());
    assert!(mark(&std::env::current_exe().unwrap()).is_err());
}
