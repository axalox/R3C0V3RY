//! SHA-256 et ECDSA P-256 par la bibliothèque de Windows.

use std::ffi::c_void;
use std::io;

use windows::Win32::Security::Cryptography::{
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
    BCRYPT_FLAGS, BCRYPT_KEY_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptDestroyKey, BCryptHash,
    BCryptImportKeyPair, BCryptVerifySignature,
};

pub fn sha256(data: &[u8]) -> io::Result<[u8; 32]> {
    let mut digest = [0; 32];
    // SAFETY: tampons passés avec leur taille.
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut digest) }
        .ok()
        .map_err(io::Error::other)?;
    Ok(digest)
}

/// ECDSA P-256 sur le SHA-256 de `data`, par la bibliothèque de Windows.
pub fn signed(key: &[u8; 64], data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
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
