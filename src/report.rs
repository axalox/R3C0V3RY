//! Rapport de restauration, au format CSV, dans le dossier de destination.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::format;
use crate::volume::{Entry, create_unique};

pub struct Outcome<'a> {
    pub entry: &'a Entry,
    /// Fichier écrit, ou raison de l'échec.
    pub result: Result<PathBuf, String>,
}

/// Champ entre guillemets. Un nom lu sur le disque ne doit pas devenir une
/// formule à l'ouverture dans un tableur.
fn field(text: &str) -> String {
    let guard = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        "'"
    } else {
        ""
    };
    format!("\"{guard}{}\"", text.replace('"', "\"\""))
}

pub fn write(folder: &Path, outcomes: &[Outcome]) -> io::Result<PathBuf> {
    let (path, file) = create_unique(folder, "rapport-restauration.csv")?;
    let mut out = io::BufWriter::new(file);
    // Marque UTF-8 et point-virgule : ce qu'attend un tableur en français.
    out.write_all("\u{feff}".as_bytes())?;
    writeln!(
        out,
        "Résultat;Nom;Dossier d'origine;Taille;État;Fichier restauré ou erreur\r"
    )?;
    for Outcome { entry, result } in outcomes {
        let (status, detail) = match result {
            Ok(path) => ("Réussi", path.display().to_string()),
            Err(error) => ("Échec", error.clone()),
        };
        let row = [
            status,
            &entry.name,
            &entry.path,
            &format::size(entry.content.size()),
            entry.health.label(),
            &detail,
        ]
        .map(field)
        .join(";");
        writeln!(out, "{row}\r")?;
    }
    out.flush()?;
    Ok(path)
}
