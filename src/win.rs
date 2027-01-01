//! Les quelques appels Win32 nécessaires (lecteurs, volumes, élévation).

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::{self, Seek};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use crate::identity::{self, Identity};
use crate::lost;
use crate::partitions::{self, Redirect, Span, Window};
use crate::volume::Tick;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLogicalDrives() -> u32;
    fn GetVolumeInformationW(
        root: *const u16,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_name_len: u32,
    ) -> i32;
    fn GetVolumePathNameW(path: *const u16, mount: *mut u16, len: u32) -> i32;
    fn GetVolumeNameForVolumeMountPointW(mount: *const u16, name: *mut u16, len: u32) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        window: *mut c_void,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> isize;
}

const BUFFER: usize = 1024;

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

const SUPPORTED: [&str; 4] = ["NTFS", "FAT32", "FAT", "exFAT"];

fn file_system(letter: char) -> Option<String> {
    let root = wide(format!("{letter}:\\"));
    let mut fs = [0u16; 32];
    // SAFETY: `root` est terminé par zéro ; la longueur de `fs` est exacte.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    (ok != 0).then(|| from_wide(&fs))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Volume,
    /// Disque entier : on y cherche les partitions effacées.
    Disk,
    /// Partition retrouvée, avec l'éventuelle copie de son premier secteur.
    Lost {
        copy: Option<Redirect>,
        covered: bool,
    },
}

/// Ce qu'on peut analyser : un lecteur, ou une partition que Windows ne monte pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub letter: Option<char>,
    /// Partition sans lettre : sa place sur le disque physique.
    pub span: Option<Span>,
    pub label: String,
    pub kind: Kind,
    /// Volume attendu : un autre, sous la même lettre, est refusé.
    pub expect: Option<Identity>,
}

impl Source {
    pub fn name(&self) -> String {
        match (self.letter, self.span) {
            (Some(letter), _) => format!("{letter}:"),
            (None, Some(span)) => format!("disque {}", span.disk),
            (None, None) => self.label.clone(),
        }
    }
}

fn size_text(bytes: u64) -> String {
    if bytes < 1 << 30 {
        format!("{:.0} Mo", bytes as f64 / f64::from(1 << 20))
    } else {
        format!("{:.1} Go", bytes as f64 / f64::from(1 << 30))
    }
}

/// Lecteurs analysables, puis partitions sans lettre.
pub fn sources() -> Vec<Source> {
    // SAFETY: aucun argument.
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| char::from(b'A' + i));
    let mut sources = Vec::new();
    let mut mounted = Vec::new();
    for letter in letters {
        let spans = partitions::spans_of(&format!("\\\\.\\{letter}:")).unwrap_or_default();
        // Sans nom de format : volume que Windows ne sait pas lire (« RAW »).
        let label = match file_system(letter) {
            Some(fs) if SUPPORTED.contains(&fs.as_str()) => format!("{letter}: {fs}"),
            None if !spans.is_empty() => format!("{letter}: inconnu"),
            _ => continue,
        };
        mounted.extend(spans);
        sources.push(Source {
            letter: Some(letter),
            span: None,
            label,
            kind: Kind::Volume,
            expect: None,
        });
    }
    let unmounted = partitions::all()
        .into_iter()
        .filter(|(_, span)| !mounted.iter().any(|m| span.overlaps(m)));
    sources.extend(unmounted.map(|(number, span)| Source {
        letter: None,
        label: format!(
            "Disque {} · partition {number} · {}",
            span.disk,
            size_text(span.length)
        ),
        span: Some(span),
        kind: Kind::Volume,
        expect: None,
    }));
    sources.extend(
        partitions::disks()
            .into_iter()
            .map(|(disk, length)| Source {
                letter: None,
                span: Some(Span {
                    disk,
                    offset: 0,
                    length,
                }),
                label: format!("Disque {disk} · {}", size_text(length)),
                kind: Kind::Disk,
                expect: None,
            }),
    );
    sources
}

/// Partitions effacées du disque `source` ; `everywhere` fouille aussi
/// l'intérieur des partitions actuelles.
pub fn find_lost(
    source: &Source,
    everywhere: bool,
    progress: &mut Tick,
) -> io::Result<(Vec<Source>, Vec<String>)> {
    let span = source
        .span
        .ok_or_else(|| io::Error::other("disque inconnu"))?;
    let current: Vec<(u64, u64)> = partitions::all()
        .into_iter()
        .filter(|(_, p)| p.disk == span.disk)
        .map(|(_, p)| (p.offset, p.length))
        .collect();
    let window = open_source(source)?;
    let search = lost::find(window, span.length, &current, everywhere, progress)?;
    let found = search.found.into_iter().map(|f| Source {
        letter: None,
        span: Some(Span {
            disk: span.disk,
            offset: f.start,
            length: f.length,
        }),
        label: format!(
            "{} {} · disque {} à {}{}",
            f.system,
            size_text(f.length),
            span.disk,
            size_text(f.start),
            if f.covered {
                " (recouverte en partie)"
            } else {
                ""
            },
        ),
        kind: Kind::Lost {
            copy: f.copy,
            covered: f.covered,
        },
        expect: None,
    });
    Ok((found.collect(), search.warnings))
}

/// Ouvre une source en lecture seule (droits administrateur requis).
pub fn open_source(source: &Source) -> io::Result<Window<File>> {
    let mut window = window_of(source)?;
    if let Some(expected) = &source.expect
        && identity::read(&mut window)? != *expected
    {
        return Err(io::Error::other(
            "le disque ne correspond plus à celui qui a été analysé",
        ));
    }
    window.rewind()?;
    Ok(window)
}

fn window_of(source: &Source) -> io::Result<Window<File>> {
    match (source.letter, source.span) {
        (Some(letter), _) => {
            let file = File::open(format!("\\\\.\\{letter}:"))?;
            let length = partitions::length_of(&file)?;
            Ok(Window::new(file, 0, length))
        }
        (None, Some(span)) => {
            let file = File::open(format!("\\\\.\\PhysicalDrive{}", span.disk))?;
            let copy = match source.kind {
                Kind::Lost { copy, .. } => copy,
                _ => None,
            };
            Ok(Window::new(file, span.offset, span.length).redirect(copy))
        }
        (None, None) => Err(io::Error::other("source inconnue")),
    }
}

/// Identifiant `\\?\Volume{…}\` du volume qui contient `path`.
fn volume_id(path: &Path) -> io::Result<String> {
    let path = wide(path);
    let mut mount = [0u16; BUFFER];
    let mut name = [0u16; BUFFER];
    // SAFETY: chaînes terminées par zéro et tailles de tampon exactes.
    let ok = unsafe {
        GetVolumePathNameW(path.as_ptr(), mount.as_mut_ptr(), BUFFER as u32) != 0
            && GetVolumeNameForVolumeMountPointW(mount.as_ptr(), name.as_mut_ptr(), BUFFER as u32)
                != 0
    };
    if ok {
        Ok(from_wide(&name))
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Refuse toute destination située sur le volume source, ou non identifiable
/// (partage réseau) : écrire sur la source détruirait ce qu'on récupère.
pub fn check_destination(source: &Source, folder: &Path) -> io::Result<()> {
    let real = folder.canonicalize()?;
    let destination = volume_id(&real)
        .map_err(|_| io::Error::other("choisissez un dossier sur un disque local"))?;
    let same = match (source.letter, source.span) {
        (Some(letter), _) => destination == volume_id(Path::new(&format!("{letter}:\\")))?,
        // Partition sans lettre : elle peut être montée dans un dossier.
        (None, Some(span)) => partitions::spans_of(destination.trim_end_matches('\\'))?
            .iter()
            .any(|s| s.overlaps(&span)),
        (None, None) => true,
    };
    if same {
        return Err(io::Error::other(
            "la destination est sur le disque analysé : choisissez un autre disque",
        ));
    }
    Ok(())
}

/// Relance le programme via l'invite UAC.
pub fn relaunch_as_admin(arguments: &str) -> io::Result<()> {
    let exe = wide(std::env::current_exe()?);
    let verb = wide("runas");
    let arguments = wide(arguments);
    // SAFETY: chaînes terminées par zéro ; les pointeurs nuls sont permis.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            exe.as_ptr(),
            arguments.as_ptr(),
            std::ptr::null(),
            1,
        )
    };
    // Convention ShellExecute : succès si la valeur dépasse 32.
    if code > 32 {
        Ok(())
    } else {
        Err(io::Error::other("élévation refusée"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_letter() -> char {
        std::env::temp_dir()
            .to_string_lossy()
            .chars()
            .next()
            .unwrap()
    }

    fn lettered(letter: char) -> Source {
        Source {
            letter: Some(letter),
            span: None,
            label: String::new(),
            kind: Kind::Volume,
            expect: None,
        }
    }

    #[test]
    fn refuses_destination_on_source_volume() {
        let source = lettered(temp_letter());
        let error = check_destination(&source, &std::env::temp_dir()).unwrap_err();
        assert!(error.to_string().contains("disque analysé"), "{error}");
    }

    #[test]
    fn accepts_destination_on_another_volume() {
        let mut letters = sources().into_iter().filter_map(|s| s.letter);
        let Some(other) = letters.find(|&l| l != temp_letter()) else {
            return; // Machine à un seul volume : rien à vérifier.
        };
        check_destination(&lettered(other), &std::env::temp_dir()).unwrap();
    }

    #[test]
    fn refuses_destination_on_an_overlapping_partition() {
        let name = format!("\\\\.\\{}:", temp_letter());
        let source = Source {
            letter: None,
            span: partitions::spans_of(&name).unwrap().first().copied(),
            label: String::new(),
            kind: Kind::Volume,
            expect: None,
        };
        assert!(check_destination(&source, &std::env::temp_dir()).is_err());
    }

    #[test]
    fn lists_whole_disks_without_elevation() {
        let disks: Vec<Source> = sources()
            .into_iter()
            .filter(|s| s.kind == Kind::Disk)
            .collect();
        assert!(!disks.is_empty());
        assert!(disks.iter().all(|d| d.span.is_some_and(|s| s.length > 0)));
    }

    #[test]
    fn refuses_missing_destination() {
        let missing = Path::new("Z:\\n\\existe\\pas");
        assert!(check_destination(&lettered('C'), missing).is_err());
    }
}
