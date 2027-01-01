//! Téléchargement HTTPS par WinHTTP : la réponse reste en mémoire et n'entre
//! dans aucun cache sur disque.

use std::ffi::c_void;
use std::io;

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR, w};

const TIMEOUT_MS: i32 = 30_000;
const CHUNK: usize = 64 * 1024;

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: ouvert par WinHTTP, fermé une seule fois.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Le corps d'une réponse 200, d'au plus `limit` octets. Les redirections sont
/// suivies par WinHTTP, qui refuse de passer de HTTPS à HTTP.
pub fn get(url: &str, limit: u64) -> io::Result<Vec<u8>> {
    let (host, path) = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
        .ok_or_else(|| io::Error::other("adresse non HTTPS"))?;
    let agent = HSTRING::from(concat!("R3C0V3RY/", env!("CARGO_PKG_VERSION")));
    // SAFETY: chaînes terminées par zéro, tampons passés avec leur taille ;
    // chaque poignée survit à celles qu'elle a ouvertes.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)?;
        let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), 443, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(format!("/{path}")),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )?;
        match status {
            200 => {}
            404 => return Err(io::ErrorKind::NotFound.into()),
            other => return Err(io::Error::other(format!("le serveur répond {other}"))),
        }
        let mut body = Vec::new();
        let mut chunk = vec![0u8; CHUNK];
        loop {
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                CHUNK as u32,
                &mut read,
            )?;
            if read == 0 {
                return Ok(body);
            }
            if body.len() as u64 + u64::from(read) > limit {
                return Err(io::Error::other("réponse plus grande que prévu"));
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }
    }
}
