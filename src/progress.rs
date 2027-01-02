//! Avancement d'un travail long, et demande d'abandon.

use std::sync::atomic::{AtomicBool, AtomicU64};

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    /// Phase de recherche par signatures.
    pub in_deep: AtomicBool,
    /// Recherche de partitions effacées.
    pub partitions: bool,
}
