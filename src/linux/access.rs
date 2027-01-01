//! Lire un disque sans faire tourner la fenêtre en administrateur : un
//! assistant, lancé par `pkexec`, ouvre le périphérique **en lecture seule** et
//! passe le descripteur à la fenêtre (`SCM_RIGHTS`).

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;

pub const FLAG: &str = "--open-disks";
const READY: u8 = b'+';
const OPENED: u8 = b'f';
const FAILED: u8 = b'-';

static HELPER: Mutex<Option<UnixStream>> = Mutex::new(None);

#[repr(C)]
union Control {
    header: libc::cmsghdr,
    bytes: [u8; 64],
}

/// Un octet, accompagné d'un descripteur le cas échéant.
fn send(stream: &UnixStream, byte: u8, fd: Option<RawFd>) -> io::Result<()> {
    let mut data = [byte];
    let mut part = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control = Control { bytes: [0; 64] };
    // SAFETY: structure C où zéro signifie « absent ».
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut part;
    message.msg_iovlen = 1;
    if let Some(fd) = fd {
        let size = size_of::<RawFd>() as u32;
        // SAFETY: `control` est aligné et assez grand pour un descripteur.
        unsafe {
            message.msg_control = control.bytes.as_mut_ptr().cast();
            message.msg_controllen = libc::CMSG_SPACE(size) as _;
            let header = libc::CMSG_FIRSTHDR(&message);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(size) as _;
            std::ptr::write_unaligned(libc::CMSG_DATA(header).cast::<RawFd>(), fd);
        }
    }
    // SAFETY: `message` ne désigne que des tampons vivants.
    if unsafe { libc::sendmsg(stream.as_raw_fd(), &message, libc::MSG_NOSIGNAL) } != 1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn receive(stream: &UnixStream) -> io::Result<(u8, Option<OwnedFd>)> {
    let mut data = [0u8];
    let mut part = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control = Control { bytes: [0; 64] };
    // SAFETY: structure C où zéro signifie « absent ».
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut part;
    message.msg_iovlen = 1;
    // SAFETY: `control` reste vivant pendant l'appel.
    message.msg_control = unsafe { control.bytes.as_mut_ptr() }.cast();
    message.msg_controllen = 64 as _;
    // SAFETY: tampons annoncés avec leur taille.
    let read = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) };
    if read != 1 {
        return Err(io::Error::other("l'assistant administrateur s'est arrêté"));
    }
    // SAFETY: l'en-tête, s'il existe, a été rempli par le noyau ; le
    // descripteur reçu n'appartient qu'à nous.
    let fd = unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        (!header.is_null() && (*header).cmsg_type == libc::SCM_RIGHTS).then(|| {
            let fd = std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<RawFd>());
            OwnedFd::from_raw_fd(fd)
        })
    };
    Ok((data[0], fd))
}

/// Seuls les périphériques par blocs de `/dev` sont ouverts, en lecture.
fn open_block(path: &str) -> io::Result<File> {
    let real = Path::new(path).canonicalize()?;
    if !real.starts_with("/dev") || !std::fs::metadata(&real)?.file_type().is_block_device() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    File::open(real)
}

/// Côté assistant : répondre aux demandes jusqu'à la fermeture de la fenêtre.
fn answer(stream: UnixStream, open: impl Fn(&str) -> io::Result<File>) -> io::Result<()> {
    send(&stream, READY, None)?;
    for line in BufReader::new(stream.try_clone()?).take(1 << 20).lines() {
        match open(&line?) {
            Ok(file) => send(&stream, OPENED, Some(file.as_raw_fd()))?,
            Err(_) => send(&stream, FAILED, None)?,
        }
    }
    Ok(())
}

/// Point d'entrée de `--open-disks` : le socket arrive en entrée standard.
pub fn serve() {
    let Ok(fd) = io::stdin().as_fd().try_clone_to_owned() else {
        return;
    };
    // Fenêtre fermée : il n'y a plus rien à faire.
    let _ = answer(UnixStream::from(fd), open_block);
}

fn request(stream: &mut UnixStream, path: &str) -> io::Result<File> {
    writeln!(stream, "{path}")?;
    match receive(stream)? {
        (OPENED, Some(fd)) => Ok(File::from(fd)),
        _ => Err(io::Error::other(format!("impossible d'ouvrir {path}"))),
    }
}

/// Fait apparaître la demande de mot de passe et garde l'assistant ouvert.
pub fn start() -> io::Result<()> {
    start_program(&std::env::current_exe()?)
}

/// `program` : l'application elle-même ; distincte seulement pendant les essais.
pub fn start_program(program: &Path) -> io::Result<()> {
    let (ours, theirs) = UnixStream::pair()?;
    let mut child = Command::new("pkexec")
        .arg(program)
        .arg(FLAG)
        .stdin(Stdio::from(OwnedFd::from(theirs)))
        .spawn()
        .map_err(|e| io::Error::other(format!("pkexec indisponible : {e}")))?;
    match receive(&ours) {
        Ok((READY, _)) => {}
        _ => {
            let _ = child.wait();
            return Err(io::Error::other("élévation refusée"));
        }
    }
    // L'assistant s'arrête de lui-même quand le socket se ferme.
    std::thread::spawn(move || child.wait());
    if let Ok(mut helper) = HELPER.lock() {
        *helper = Some(ours);
    }
    Ok(())
}

/// Ouvre un périphérique en lecture : directement, sinon par l'assistant.
/// Chaque appel donne un descripteur neuf, avec sa propre position.
pub fn open(path: &str) -> io::Result<File> {
    let file = obtain(path)?;
    // Un volume monté écrit ses fichiers sans passer par le cache du
    // périphérique, qui peut garder d'anciens octets : relire le disque.
    // SAFETY: descripteur ouvert ; simple conseil au noyau, sans effet sinon.
    unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    Ok(file)
}

fn obtain(path: &str) -> io::Result<File> {
    let direct = File::open(path);
    let Err(error) = direct else {
        return direct;
    };
    if error.kind() != io::ErrorKind::PermissionDenied {
        return Err(error);
    }
    let Ok(mut helper) = HELPER.lock() else {
        return Err(error);
    };
    match helper.as_mut() {
        Some(stream) => request(stream, path),
        None => Err(error),
    }
}

#[cfg(test)]
#[path = "../tests/access.rs"]
mod tests;
