//! Les quelques appels Win32 nécessaires (lecteurs, volumes, élévation).

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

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

const SUPPORTED: [&str; 3] = ["NTFS", "FAT32", "exFAT"];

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

/// Lecteurs analysables, avec le nom de leur système de fichiers.
pub fn drives() -> Vec<(char, String)> {
    // SAFETY: aucun argument.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| char::from(b'A' + i))
        .filter_map(|letter| Some((letter, file_system(letter)?)))
        .filter(|(_, fs)| SUPPORTED.contains(&fs.as_str()))
        .collect()
}

/// Ouvre le volume brut en lecture seule (droits administrateur requis).
pub fn open_volume(letter: char) -> io::Result<File> {
    File::open(format!("\\\\.\\{letter}:"))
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
pub fn check_destination(source: char, folder: &Path) -> io::Result<()> {
    let real = folder.canonicalize()?;
    let destination = volume_id(&real)
        .map_err(|_| io::Error::other("choisissez un dossier sur un disque local"))?;
    if destination == volume_id(Path::new(&format!("{source}:\\")))? {
        return Err(io::Error::other(
            "la destination est sur le disque analysé : choisissez un autre disque",
        ));
    }
    Ok(())
}

/// Relance le programme via l'invite UAC.
pub fn relaunch_as_admin() -> io::Result<()> {
    let exe = wide(std::env::current_exe()?);
    let verb = wide("runas");
    // SAFETY: chaînes terminées par zéro ; les pointeurs nuls sont permis.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            exe.as_ptr(),
            std::ptr::null(),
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

    #[test]
    fn refuses_destination_on_source_volume() {
        let error = check_destination(temp_letter(), &std::env::temp_dir()).unwrap_err();
        assert!(error.to_string().contains("disque analysé"), "{error}");
    }

    #[test]
    fn accepts_destination_on_another_volume() {
        let Some((other, _)) = drives().into_iter().find(|d| d.0 != temp_letter()) else {
            return; // Machine à un seul volume : rien à vérifier.
        };
        check_destination(other, &std::env::temp_dir()).unwrap();
    }

    #[test]
    fn refuses_missing_destination() {
        assert!(check_destination('C', Path::new("Z:\\n\\existe\\pas")).is_err());
    }
}
