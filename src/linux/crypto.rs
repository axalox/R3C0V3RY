//! SHA-256 et ECDSA P-256 par `ring`.

use std::io;

use ring::{digest, signature};

pub fn sha256(data: &[u8]) -> io::Result<[u8; 32]> {
    digest::digest(&digest::SHA256, data)
        .as_ref()
        .try_into()
        .map_err(io::Error::other)
}

/// `key` : `X` puis `Y` ; `signature` : `r` puis `s`.
pub fn signed(key: &[u8; 64], data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
    let mut point = [4u8; 65];
    point[1..].copy_from_slice(key);
    let key = signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point);
    Ok(key.verify(data, signature).is_ok())
}
