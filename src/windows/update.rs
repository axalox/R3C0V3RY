//! Sous Windows, l'application est un exécutable seul, par architecture.

use std::io;
use std::path::Path;

fn asset_for(arch: &str, terminal: bool) -> &'static str {
    match (arch, terminal) {
        ("x86", false) => "R3C0V3RY-x86.exe",
        ("x86", true) => "R3C0V3RY-tui-x86.exe",
        ("aarch64", false) => "R3C0V3RY-arm64.exe",
        ("aarch64", true) => "R3C0V3RY-tui-arm64.exe",
        (_, false) => "R3C0V3RY-x64.exe",
        (_, true) => "R3C0V3RY-tui-x64.exe",
    }
}

/// Nom du fichier de la release qui remplace celui-ci.
pub fn asset() -> &'static str {
    asset_for(std::env::consts::ARCH, super::terminal())
}

pub fn packaged(_exe: &Path) -> bool {
    false
}

pub fn install_package(_exe: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
