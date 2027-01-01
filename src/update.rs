//! Mises à jour : un manifeste signé dit quel exécutable accepter. Rien n'est
//! écrit sur un disque avant que l'exécutable reçu ait été vérifié.

use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};

use windows::Win32::Security::Cryptography::{
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
    BCRYPT_FLAGS, BCRYPT_KEY_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptDestroyKey, BCryptHash,
    BCryptImportKeyPair, BCryptVerifySignature,
};

use crate::http;

/// La clé publique de publication, `X` puis `Y`. La changer coupe les mises à
/// jour des versions déjà installées.
const PUBLIC_KEY: &str = concat!(
    "e1b96cbb311a97928546f6b1e8153f22fe796dfdce863740580010592f0a618a",
    "24dc9a15acf5c3b510a05592934fda0f3d98828f51c428fce30b2480fd9e30ca",
);
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://github.com/axalox/R3C0V3RY/releases";
const MANIFEST: &str = "R3C0V3RY.manifeste";
const HEADER: &str = "R3C0V3RY-manifeste 1";
const MANIFEST_LIMIT: u64 = 4096;
const EXE_LIMIT: u64 = 128 << 20;
const ASSET: &str = if cfg!(target_arch = "x86") {
    "R3C0V3RY-x86.exe"
} else if cfg!(target_arch = "aarch64") {
    "R3C0V3RY-arm64.exe"
} else {
    "R3C0V3RY-x64.exe"
};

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

fn sha256(data: &[u8]) -> io::Result<[u8; 32]> {
    let mut digest = [0; 32];
    // SAFETY: tampons passés avec leur taille.
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut digest) }
        .ok()
        .map_err(io::Error::other)?;
    Ok(digest)
}

/// ECDSA P-256 sur le SHA-256 de `data`, par la bibliothèque de Windows.
fn signed(key: &[u8; 64], data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
    let digest = sha256(data)?;
    let mut blob = BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes().to_vec();
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(key);
    let mut handle = BCRYPT_KEY_HANDLE::default();
    // SAFETY: `blob` a la forme BCRYPT_ECCKEY_BLOB ; la clé n'est détruite
    // qu'après un import réussi, et une seule fois.
    unsafe {
        BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            None,
            BCRYPT_ECCPUBLIC_BLOB,
            &mut handle,
            &blob,
            0,
        )
        .ok()
        .map_err(io::Error::other)?;
        let no_padding: Option<*const c_void> = None;
        let valid =
            BCryptVerifySignature(handle, no_padding, &digest, signature, BCRYPT_FLAGS(0)).is_ok();
        let _ = BCryptDestroyKey(handle);
        Ok(valid)
    }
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
    let release = parse(manifest).ok_or_else(|| bad("manifeste illisible"))?;
    // Une ancienne version, signée elle aussi, ne doit pas revenir.
    let newer = numbers(&release.version) > numbers(current);
    Ok(newer.then_some(release))
}

fn parse(manifest: &[u8]) -> Option<Release> {
    let mut lines = std::str::from_utf8(manifest).ok()?.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let (mut version, mut file) = (None, None);
    for (name, value) in lines.filter_map(|l| l.split_once(" = ")) {
        if name == "version" {
            numbers(value)?;
            version = Some(value.to_string());
        } else if name == ASSET {
            let (size, sum) = value.split_once(' ')?;
            file = Some((size.parse().ok()?, hex::<32>(sum)?));
        }
    }
    let (size, sha256) = file.filter(|f| f.0 <= EXE_LIMIT)?;
    Some(Release {
        version: version?,
        size,
        sha256,
    })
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
    let url = format!("{RELEASES}/download/v{}/{ASSET}", release.version);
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
    if let Ok(exe) = std::env::current_exe() {
        // Absente la plupart du temps.
        let _ = std::fs::remove_file(beside(&exe, ".old"));
    }
}

#[cfg(test)]
#[path = "tests/update.rs"]
mod tests;
