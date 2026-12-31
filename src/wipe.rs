//! Destruction définitive de fichiers présents : écrasement, puis suppression.
//! C'est la seule partie de l'application qui écrit sur une source.

use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const READONLY: u32 = 0x1;
const SPARSE: u32 = 0x200;
const COMPRESSED: u32 = 0x800;
const ENCRYPTED: u32 = 0x4000;
/// Contenu absent du disque (OneDrive « en ligne seulement », archivage).
const NOT_LOCAL: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;
const CHUNK: usize = 1 << 20;

#[repr(C)]
#[derive(Default)]
struct HandleInfo {
    attributes: u32,
    creation: [u32; 2],
    access: [u32; 2],
    write: [u32; 2],
    serial: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}

#[repr(C)]
struct StreamData {
    size: i64,
    name: [u16; 296],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandle(file: *mut c_void, info: *mut HandleInfo) -> i32;
    fn FindFirstStreamW(path: *const u16, level: i32, data: *mut StreamData, flags: u32) -> isize;
    fn FindNextStreamW(find: isize, data: *mut StreamData) -> i32;
    fn FindClose(find: isize) -> i32;
}

/// Ce qui prouve qu'un fichier est resté celui qu'on a marqué.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub serial: u32,
    pub index: u64,
    pub size: u64,
    pub modified: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub identity: Identity,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Destroyed,
    /// Supprimé, mais d'anciens blocs ont pu échapper à l'écrasement.
    BestEffort,
}

fn refuse(reason: &str) -> io::Error {
    io::Error::other(reason.to_string())
}

fn information(file: &File) -> io::Result<HandleInfo> {
    let mut info = HandleInfo::default();
    // SAFETY: le descripteur est ouvert et `info` a la taille attendue.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

fn identity(info: &HandleInfo) -> Identity {
    let join = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    Identity {
        serial: info.serial,
        index: join(info.index_high, info.index_low),
        size: join(info.size_high, info.size_low),
        modified: join(info.write[1], info.write[0]),
    }
}

/// Refus indépendants du contenu : dossiers, liens, système, application.
fn check_path(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        return Err(refuse("dossier"));
    }
    if metadata.file_type().is_symlink() {
        return Err(refuse("lien symbolique"));
    }
    if metadata.file_attributes() & NOT_LOCAL != 0 {
        return Err(refuse(
            "contenu en ligne seulement : téléchargez-le d'abord",
        ));
    }
    let real = path.canonicalize()?;
    let system = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ]
    .iter()
    .filter_map(|name| Path::new(&std::env::var_os(name)?).canonicalize().ok())
    .any(|folder| real.starts_with(folder));
    if system {
        return Err(refuse("fichier du système ou d'un programme installé"));
    }
    if std::env::current_exe()?.canonicalize()? == real {
        return Err(refuse("c'est R3C0V3RY lui-même"));
    }
    Ok(())
}

fn inspect(path: &Path) -> io::Result<HandleInfo> {
    check_path(path)?;
    let info = information(&File::open(path)?)?;
    if info.links > 1 {
        return Err(refuse("plusieurs noms désignent ce contenu (liens durs)"));
    }
    Ok(info)
}

/// Note un fichier à détruire, sans rien écrire.
pub fn mark(path: &Path) -> io::Result<Target> {
    let identity = identity(&inspect(path)?);
    Ok(Target {
        path: path.to_path_buf(),
        identity,
    })
}

/// Données pseudo-aléatoires (xorshift) : il s'agit d'écraser, pas de chiffrer.
pub struct Noise {
    state: u64,
    buffer: Vec<u8>,
}

impl Noise {
    pub fn new() -> Self {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        Noise {
            state: time.map_or(0, |t| t.as_nanos() as u64) | 1,
            buffer: vec![0; CHUNK],
        }
    }

    pub fn number(&mut self) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state
    }

    pub fn bytes(&mut self, length: usize) -> &[u8] {
        let length = length.min(CHUNK);
        for start in (0..length).step_by(8) {
            let value = self.number().to_le_bytes();
            let end = (start + 8).min(CHUNK);
            self.buffer[start..end].copy_from_slice(&value[..end - start]);
        }
        &self.buffer[..length]
    }
}

/// Écrase sur place, sans changer la taille : un petit fichier logé dans la MFT
/// ne doit pas en sortir en y laissant l'ancien contenu.
fn overwrite(file: &mut File, size: u64, noise: &mut Noise) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let mut left = size;
    while left > 0 {
        let block = noise.bytes(left.min(CHUNK as u64) as usize);
        file.write_all(block)?;
        left -= block.len() as u64;
    }
    file.sync_all()
}

/// Flux alternatifs (`:nom:$DATA`) et leur taille ; le flux principal est exclu.
fn streams(path: &Path) -> io::Result<Vec<(String, u64)>> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut data = StreamData {
        size: 0,
        name: [0; 296],
    };
    // SAFETY: chemin terminé par zéro et `data` de la taille attendue.
    let find = unsafe { FindFirstStreamW(wide.as_ptr(), 0, &mut data, 0) };
    if find == -1 {
        // FAT32 et exFAT n'ont pas de flux ; un fichier vide peut n'en avoir aucun.
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(1 | 38 | 50 | 87) => Ok(Vec::new()),
            _ => Err(error),
        };
    }
    let mut found = Vec::new();
    loop {
        let end = data.name.iter().position(|&c| c == 0).unwrap_or(0);
        let name = String::from_utf16_lossy(&data.name[..end]);
        if name != "::$DATA" {
            found.push((name, data.size as u64));
        }
        // SAFETY: `find` est valide jusqu'à `FindClose`.
        if unsafe { FindNextStreamW(find, &mut data) } == 0 {
            break;
        }
    }
    // SAFETY: fermeture unique du descripteur de recherche.
    unsafe { FindClose(find) };
    Ok(found)
}

fn exclusive(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(path)
}

/// Détruit le fichier marqué, s'il n'a pas changé depuis.
pub fn destroy(target: &Target) -> io::Result<Outcome> {
    let path = &target.path;
    let before = inspect(path)?;
    let changed = || refuse("modifié ou remplacé depuis son marquage");
    if identity(&before) != target.identity {
        return Err(changed());
    }
    if before.attributes & READONLY != 0 {
        let mut permissions = fs::metadata(path)?.permissions();
        #[expect(clippy::permissions_set_readonly_false, reason = "Windows seul")]
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions)?;
    }
    let mut file = exclusive(path)?;
    let info = information(&file)?;
    if identity(&info) != target.identity || info.links > 1 {
        return Err(changed());
    }
    let mut noise = Noise::new();
    for (name, size) in streams(path)? {
        let mut full = path.clone().into_os_string();
        full.push(&name);
        overwrite(&mut exclusive(Path::new(&full))?, size, &mut noise)?;
    }
    overwrite(&mut file, target.identity.size, &mut noise)?;
    file.set_len(0)?;
    file.sync_all()?;
    drop(file);
    // Le nom d'origine disparaît du répertoire avant la suppression.
    let hidden = path.with_file_name(format!("{:016x}.tmp", noise.number()));
    fs::rename(path, &hidden)?;
    fs::remove_file(&hidden)?;
    Ok(
        if info.attributes & (SPARSE | COMPRESSED | ENCRYPTED) != 0 {
            Outcome::BestEffort
        } else {
            Outcome::Destroyed
        },
    )
}
