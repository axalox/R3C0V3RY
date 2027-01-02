//! Sous Linux : un binaire seul (archive) se remplace comme sous Windows ; un
//! paquet installé dans `/usr` passe par `apt`, en administrateur.

use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{check, download};

pub const INSTALL_FLAG: &str = "--install-update";
/// Écrit par l'administrateur seul : le paquet vérifié ne peut plus changer.
const CACHE: &str = "/var/cache/r3c0v3ry";

pub fn packaged(exe: &Path) -> bool {
    exe.starts_with("/usr") && !exe.starts_with("/usr/local")
}

fn asset_for(packaged: bool, arm: bool, terminal: bool) -> &'static str {
    match (packaged, arm, terminal) {
        (true, false, false) => "R3C0V3RY-amd64.deb",
        (true, true, false) => "R3C0V3RY-arm64.deb",
        (false, false, false) => "R3C0V3RY-linux-x86_64",
        (false, true, false) => "R3C0V3RY-linux-aarch64",
        (true, false, true) => "R3C0V3RY-tui-amd64.deb",
        (true, true, true) => "R3C0V3RY-tui-arm64.deb",
        (false, false, true) => "R3C0V3RY-tui-linux-x86_64",
        (false, true, true) => "R3C0V3RY-tui-linux-aarch64",
    }
}

/// Nom du fichier de la release qui remplace cette installation.
pub fn asset() -> &'static str {
    let installed = std::env::current_exe().is_ok_and(|exe| packaged(&exe));
    asset_for(installed, cfg!(target_arch = "aarch64"), super::terminal())
}

/// Côté fenêtre : l'administrateur refait toute la vérification lui-même, rien
/// de ce qu'il installe ne passe par les fichiers de l'utilisateur.
pub fn install_package(exe: &Path) -> io::Result<()> {
    let output = Command::new("pkexec")
        .arg(exe)
        .arg(INSTALL_FLAG)
        .output()
        .map_err(|e| io::Error::other(format!("pkexec indisponible : {e}")))?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let reason = error.lines().rfind(|l| !l.trim().is_empty());
    Err(io::Error::other(
        reason.unwrap_or("élévation refusée").to_string(),
    ))
}

fn write_package(data: &[u8]) -> io::Result<PathBuf> {
    // Lisible par `apt`, modifiable par l'administrateur seul.
    match std::fs::DirBuilder::new().mode(0o755).create(CACHE) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let path = Path::new(CACHE).join("mise-a-jour.deb");
    let _ = std::fs::remove_file(&path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&path)?;
    io::Write::write_all(&mut file, data)?;
    file.sync_all()?;
    Ok(path)
}

fn install_latest() -> io::Result<()> {
    let release = check()?.ok_or_else(|| io::Error::other("aucune version plus récente"))?;
    let package = write_package(&download(&release)?)?;
    let status = Command::new("/usr/bin/apt-get")
        .args(["install", "--yes", "--no-remove"])
        .arg(&package)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .status();
    let _ = std::fs::remove_file(&package);
    match status? {
        status if status.success() => Ok(()),
        status => Err(io::Error::other(format!("apt-get a échoué ({status})"))),
    }
}

/// Point d'entrée de `--install-update`, lancé par `pkexec`.
pub fn serve_install() -> bool {
    install_latest().inspect_err(|e| eprintln!("{e}")).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_system_installation_is_updated_as_a_package() {
        assert!(packaged(Path::new("/usr/bin/r3c0v3ry")));
        assert!(!packaged(Path::new("/usr/local/bin/r3c0v3ry")));
        assert!(!packaged(Path::new("/home/moi/r3c0v3ry")));
        assert_eq!(asset_for(true, false, false), "R3C0V3RY-amd64.deb");
        assert_eq!(asset_for(false, false, false), "R3C0V3RY-linux-x86_64");
        assert_eq!(asset_for(true, false, true), "R3C0V3RY-tui-amd64.deb");
    }
}
