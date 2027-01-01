//! Téléchargement HTTPS en mémoire, avec une taille limite.

use std::io::{self, Read};
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(15);
const TOTAL: Duration = Duration::from_secs(600);

/// Le corps d'une réponse 200, d'au plus `limit` octets. HTTPS seulement, y
/// compris après redirection.
pub fn get(url: &str, limit: u64) -> io::Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .user_agent(concat!("R3C0V3RY/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(CONNECT))
        .timeout_global(Some(TOTAL))
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => io::ErrorKind::NotFound.into(),
        ureq::Error::StatusCode(code) => io::Error::other(format!("le serveur répond {code}")),
        other => io::Error::other(other.to_string()),
    })?;
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limit.saturating_add(1))
        .read_to_end(&mut body)?;
    if body.len() as u64 > limit {
        return Err(io::Error::other("réponse plus grande que prévu"));
    }
    Ok(body)
}
