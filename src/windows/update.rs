//! Sous Windows, l'application est un exécutable seul, par architecture.

use std::io;
use std::path::Path;

/// Nom du fichier de la release qui remplace celui-ci.
pub fn asset() -> &'static str {
    if cfg!(target_arch = "x86") {
        "R3C0V3RY-x86.exe"
    } else if cfg!(target_arch = "aarch64") {
        "R3C0V3RY-arm64.exe"
    } else {
        "R3C0V3RY-x64.exe"
    }
}

pub fn packaged(_exe: &Path) -> bool {
    false
}

pub fn install_package(_exe: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
