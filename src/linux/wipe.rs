//! Écrasement et suppression sous Linux.

use std::ffi::{CStr, CString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use super::{Identity, Noise, Outcome, Target, overwrite, refuse};
use crate::topology::{self, Topology};

/// Dossiers du système et des programmes installés.
const SYSTEM: [&str; 11] = [
    "/bin", "/boot", "/dev", "/etc", "/lib", "/proc", "/sbin", "/snap", "/sys", "/usr", "/var",
];
/// Écraser un fichier y remplace réellement les anciens secteurs.
const IN_PLACE: [&str; 7] = ["ext2", "ext3", "ext4", "vfat", "exfat", "ntfs3", "tmpfs"];
/// Contenu ailleurs que sur ce disque : rien à y détruire.
const ELSEWHERE: [&str; 7] = ["nfs", "nfs4", "cifs", "smb3", "9p", "overlay", "fuse.sshfs"];

fn identity(metadata: &Metadata) -> Identity {
    let dev = metadata.dev();
    let (major, minor) = (libc::major(dev), libc::minor(dev));
    Identity {
        serial: topology::number(major, minor),
        index: metadata.ino(),
        size: metadata.len(),
        modified: (metadata.mtime() as u64)
            .wrapping_mul(1_000_000_000)
            .wrapping_add(metadata.mtime_nsec() as u64),
    }
}

/// Format du volume qui porte `path`, s'il est connu.
fn file_system(path: &Path) -> Option<String> {
    let topology = Topology::current().ok()?;
    Some(topology.mount_of(path)?.system.clone())
}

fn inspect(path: &Path) -> io::Result<Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        return Err(refuse("dossier"));
    }
    if metadata.file_type().is_symlink() {
        return Err(refuse("lien symbolique"));
    }
    if !metadata.is_file() {
        return Err(refuse("ce n'est pas un fichier ordinaire"));
    }
    let real = path.canonicalize()?;
    if SYSTEM.iter().any(|folder| real.starts_with(folder)) || real.starts_with("/opt") {
        return Err(refuse("fichier du système ou d'un programme installé"));
    }
    if std::env::current_exe()?.canonicalize()? == real {
        return Err(refuse("c'est R3C0V3RY lui-même"));
    }
    if file_system(&real).is_some_and(|s| ELSEWHERE.contains(&s.as_str())) {
        return Err(refuse("fichier d'un partage ou d'un volume superposé"));
    }
    if metadata.nlink() > 1 {
        return Err(refuse("plusieurs noms désignent ce contenu (liens durs)"));
    }
    Ok(metadata)
}

/// Note un fichier à détruire, sans rien écrire.
pub fn mark(path: &Path) -> io::Result<Target> {
    let identity = identity(&inspect(path)?);
    Ok(Target {
        path: path.to_path_buf(),
        identity,
    })
}

/// Écrase la valeur des attributs étendus de l'utilisateur, sans changer leur
/// taille.
fn overwrite_attributes(file: &File, noise: &mut Noise) {
    let fd = file.as_raw_fd();
    // SAFETY: tampon nul et taille nulle : seule la longueur est demandée.
    let length = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0) };
    let Ok(length) = usize::try_from(length) else {
        return;
    };
    let mut names = vec![0u8; length];
    // SAFETY: tampon annoncé avec sa taille.
    let read = unsafe { libc::flistxattr(fd, names.as_mut_ptr().cast(), names.len()) };
    names.truncate(usize::try_from(read).unwrap_or(0));
    for name in names.split_inclusive(|&b| b == 0) {
        let Ok(name) = CStr::from_bytes_with_nul(name) else {
            continue;
        };
        if !name.to_bytes().starts_with(b"user.") {
            continue;
        }
        let name = CString::from(name);
        // SAFETY: nom terminé par zéro ; seule la longueur est demandée.
        let size = unsafe { libc::fgetxattr(fd, name.as_ptr(), std::ptr::null_mut(), 0) };
        if let Ok(size) = usize::try_from(size) {
            let data = noise.bytes(size);
            // SAFETY: tampon annoncé avec sa taille.
            unsafe { libc::fsetxattr(fd, name.as_ptr(), data.as_ptr().cast(), data.len(), 0) };
        }
    }
}

/// Détruit le fichier marqué, s'il n'a pas changé depuis.
pub fn destroy(target: &Target) -> io::Result<Outcome> {
    let path = &target.path;
    let before = inspect(path)?;
    let changed = || refuse("modifié ou remplacé depuis son marquage");
    if identity(&before) != target.identity {
        return Err(changed());
    }
    let mode = before.permissions().mode();
    if mode & 0o200 == 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o200))?;
    }
    // Un lien posé entre-temps ne détourne pas l'écriture.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let info = file.metadata()?;
    if identity(&info) != target.identity || info.nlink() > 1 {
        return Err(changed());
    }
    let system = file_system(&path.canonicalize()?);
    // Fichier à trous, ou système qui écrit ailleurs (copie sur écriture,
    // compression, journal) : d'anciens blocs peuvent subsister.
    let sparse = info.blocks().saturating_mul(512) < info.len();
    let in_place = system.is_some_and(|s| IN_PLACE.contains(&s.as_str()));
    let mut noise = Noise::new();
    overwrite_attributes(&file, &mut noise);
    overwrite(&mut file, target.identity.size, &mut noise)?;
    file.set_len(0)?;
    file.sync_all()?;
    drop(file);
    // Le nom d'origine disparaît du répertoire avant la suppression.
    let hidden = path.with_file_name(format!("{:016x}.tmp", noise.number()));
    fs::rename(path, &hidden)?;
    fs::remove_file(&hidden)?;
    if let Some(parent) = path.parent() {
        // Facultatif : certains formats refusent de synchroniser un dossier.
        let _ = File::open(parent).and_then(|d| d.sync_all());
    }
    Ok(if sparse || !in_place {
        Outcome::BestEffort
    } else {
        Outcome::Destroyed
    })
}
