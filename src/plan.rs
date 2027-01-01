//! Ce qui sera détruit à la fermeture. Transmis au processus de destruction par
//! son entrée standard : rien n'est enregistré sur disque.

use std::path::{Path, PathBuf};

use crate::wipe::{Identity, Target};

/// Windows interdit la tabulation et le retour à la ligne dans un nom.
#[cfg(windows)]
fn encode_path(path: &Path) -> String {
    path.display().to_string()
}

#[cfg(windows)]
fn decode_path(text: &str) -> Option<PathBuf> {
    Some(PathBuf::from(text))
}

/// Linux admet tous les octets sauf zéro : ils passent en hexadécimal.
#[cfg(target_os = "linux")]
fn encode_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(target_os = "linux")]
fn decode_path(text: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    if text.len() % 2 != 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    Some(std::ffi::OsString::from_vec(bytes).into())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Plan {
    pub files: Vec<Target>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn add(&mut self, target: Target) {
        self.files.retain(|t| t.path != target.path);
        self.files.push(target);
    }

    pub fn encode(&self) -> String {
        let lines = self.files.iter().map(|t| {
            let i = t.identity;
            let path = encode_path(&t.path);
            format!(
                "F\t{}\t{}\t{}\t{}\t{path}\n",
                i.serial, i.index, i.size, i.modified
            )
        });
        lines.collect()
    }

    /// `None` si la moindre ligne est invalide : on ne détruit rien à moitié compris.
    pub fn decode(text: &str) -> Option<Plan> {
        let mut plan = Plan::default();
        for line in text.lines() {
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["F", serial, index, size, modified, path] => plan.files.push(Target {
                    path: decode_path(path)?,
                    identity: Identity {
                        serial: serial.parse().ok()?,
                        index: index.parse().ok()?,
                        size: size.parse().ok()?,
                        modified: modified.parse().ok()?,
                    },
                }),
                _ => return None,
            }
        }
        Some(plan)
    }
}
