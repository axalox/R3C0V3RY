//! Mises à jour : un manifeste signé dit quel exécutable accepter. Rien n'est
//! écrit sur un disque avant que l'exécutable reçu ait été vérifié.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::crypto::{sha256, signed};
use crate::http;

/// La clé publique de publication, `X` puis `Y`. La changer coupe les mises à
/// jour des versions déjà installées.
const PUBLIC_KEY: &str = concat!(
    "e1b96cbb311a97928546f6b1e8153f22fe796dfdce863740580010592f0a618a",
    "24dc9a15acf5c3b510a05592934fda0f3d98828f51c428fce30b2480fd9e30ca",
);
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Cherché par l'outil de signature dans chaque programme publié ; gardé entier
/// dans le binaire même quand l'optimiseur découpe les autres chaînes.
#[used]
static VERSION_MARK: &str = concat!("R3C0V3RY/", env!("CARGO_PKG_VERSION"));
const RELEASES: &str = "https://github.com/axalox/R3C0V3RY/releases";
const MANIFEST: &str = "R3C0V3RY.manifeste";
const HEADER: &str = "R3C0V3RY-manifeste 1";
const MANIFEST_LIMIT: u64 = 4096;
const EXE_LIMIT: u64 = 128 << 20;
/// La version pour terminal a ses propres fichiers : elle ne doit pas se
/// remplacer par la fenêtre.
static TERMINAL: AtomicBool = AtomicBool::new(false);

/// À appeler au démarrage du programme pour terminal.
pub fn use_terminal_assets() {
    TERMINAL.store(true, Ordering::Relaxed);
}

fn terminal() -> bool {
    TERMINAL.load(Ordering::Relaxed)
}

/// Posée par la version qui lance la nouvelle à l'essai : celle-ci ne doit pas
/// encore effacer l'ancienne.
pub const TRIAL_FLAG: &str = "R3C0V3RY_ESSAI";

#[cfg_attr(windows, path = "windows/update.rs")]
#[cfg_attr(target_os = "linux", path = "linux/update.rs")]
mod os;
pub use os::*;

/// Ce que le manifeste signé annonce pour ce processeur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

/// « 1.2.3 » en nombres comparables ; rien d'autre n'est admis.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| {
        p.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| p.parse().ok())
            .flatten()
    });
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim();
    if text.len() != 2 * N || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; N];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

/// La signature d'abord, sur les octets bruts ; la lecture ensuite. `None` :
/// rien de plus récent que `current`.
pub fn check_manifest(
    key: &str,
    manifest: &[u8],
    signature: &[u8],
    current: &str,
) -> io::Result<Option<Release>> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let key = hex::<64>(key).ok_or_else(|| bad("clé publique illisible"))?;
    let signature = std::str::from_utf8(signature)
        .ok()
        .and_then(hex::<64>)
        .ok_or_else(|| bad("signature illisible"))?;
    if !signed(&key, manifest, &signature)? {
        return Err(bad("la signature de la mise à jour n'est pas valide"));
    }
    let (version, file) = parse(manifest, asset()).ok_or_else(|| bad("manifeste illisible"))?;
    // Une ancienne version, signée elle aussi, ne doit pas revenir.
    if numbers(&version) <= numbers(current) {
        return Ok(None);
    }
    let (size, sha256) = file.ok_or_else(|| bad("pas de fichier pour ce système"))?;
    Ok(Some(Release {
        version,
        size,
        sha256,
    }))
}

/// La version annoncée, et la taille et l'empreinte de `wanted` s'il y figure.
type Announced = (String, Option<(u64, [u8; 32])>);

fn parse(manifest: &[u8], wanted: &str) -> Option<Announced> {
    let mut lines = std::str::from_utf8(manifest).ok()?.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let (mut version, mut file) = (None, None);
    for (name, value) in lines.filter_map(|l| l.split_once(" = ")) {
        if name == "version" {
            numbers(value)?;
            version = Some(value.to_string());
        } else if name == wanted {
            let (size, sum) = value.split_once(' ')?;
            file = Some((size.parse().ok()?, hex::<32>(sum)?));
        }
    }
    Some((version?, file.filter(|f| f.0 <= EXE_LIMIT)))
}

/// Interroge la dernière release publiée. N'écrit rien.
pub fn check() -> io::Result<Option<Release>> {
    let latest = format!("{RELEASES}/latest/download/{MANIFEST}");
    let manifest = match http::get(&latest, MANIFEST_LIMIT) {
        // Les releases d'avant la mise à jour automatique n'en ont pas.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let signature = http::get(&format!("{latest}.sig"), MANIFEST_LIMIT)?;
    check_manifest(PUBLIC_KEY, &manifest, &signature, CURRENT)
}

/// L'exécutable annoncé, gardé en mémoire tant qu'il n'est pas vérifié.
pub fn download(release: &Release) -> io::Result<Vec<u8>> {
    let url = format!("{RELEASES}/download/v{}/{}", release.version, asset());
    let data = http::get(&url, release.size)?;
    verify(release, &data)?;
    Ok(data)
}

fn verify(release: &Release, data: &[u8]) -> io::Result<()> {
    if data.len() as u64 != release.size || sha256(data)? != release.sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "le fichier reçu n'est pas celui qui a été signé",
        ));
    }
    Ok(())
}

fn beside(exe: &Path, suffix: &str) -> PathBuf {
    let mut path = exe.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

/// Met `data` à la place de l'exécutable. Windows permet de renommer un
/// programme en cours, pas de l'écraser.
pub fn install(exe: &Path, data: &[u8]) -> io::Result<()> {
    let (new, old) = (beside(exe, ".new"), beside(exe, ".old"));
    let result = std::fs::write(&new, data).and_then(|()| {
        // Droit d'exécution compris, sous Linux.
        std::fs::set_permissions(&new, std::fs::metadata(exe)?.permissions())?;
        let _ = std::fs::remove_file(&old);
        std::fs::rename(exe, &old)?;
        std::fs::rename(&new, exe).inspect_err(|_| {
            let _ = std::fs::rename(&old, exe);
        })
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    result
}

/// Télécharge, vérifie et met en place `release`. Rend le programme à relancer.
pub fn apply(release: &Release) -> io::Result<PathBuf> {
    // Lu avant le remplacement : ensuite, ce nom désignerait l'ancienne version.
    let exe = std::env::current_exe()?;
    if packaged(&exe) {
        install_package(&exe)?;
    } else {
        install(&exe, &download(release)?)?;
    }
    Ok(exe)
}

/// Remet l'ancienne version, si la nouvelle ne démarre pas.
pub fn roll_back(exe: &Path) -> io::Result<()> {
    let (bad, old) = (beside(exe, ".new"), beside(exe, ".old"));
    // Ne rien déplacer sans l'ancienne version sous la main.
    if !old.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    std::fs::rename(exe, &bad)?;
    std::fs::rename(old, exe).inspect_err(|_| {
        let _ = std::fs::rename(&bad, exe);
    })?;
    let _ = std::fs::remove_file(bad);
    Ok(())
}

/// Efface la version précédente, restée après une mise à jour.
pub fn clean_up() {
    // À l'essai, l'ancienne version doit rester : Linux la laisserait effacer.
    if std::env::var_os(TRIAL_FLAG).is_some() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        // Absente la plupart du temps.
        let _ = std::fs::remove_file(beside(&exe, ".old"));
    }
}

#[cfg(test)]
#[path = "tests/update.rs"]
mod tests;
