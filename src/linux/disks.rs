//! Disques et partitions vus par Linux (`/sys`).

use super::SMALLEST;
use super::Span;
use crate::topology::Topology;

/// Mémoire vive, disquettes et lecteurs optiques : rien à y récupérer ici.
/// Les images des paquets Snap non plus.
pub fn ignored(topology: &Topology, name: &str, dev: u32) -> bool {
    if ["ram", "zram", "fd", "sr", "nbd"]
        .iter()
        .any(|p| name.starts_with(p))
    {
        return true;
    }
    if topology.length(dev).is_none_or(|l| l < SMALLEST) {
        return true;
    }
    name.starts_with("loop")
        && topology
            .attribute(dev, "loop/backing_file")
            .is_none_or(|f| f.starts_with("/var/lib/snapd/"))
}

/// Partitions des disques, avec leur numéro.
pub fn all() -> Vec<(u32, Span)> {
    let Ok(topology) = Topology::current() else {
        return Vec::new();
    };
    topology
        .devices()
        .into_iter()
        .filter_map(|(_, dev)| topology.partition(dev))
        .filter(|(_, span)| span.length >= SMALLEST)
        .collect()
}

/// Disques entiers et leur taille (sans les volumes LVM, LUKS ou RAID).
pub fn disks() -> Vec<(u32, u64)> {
    let Ok(topology) = Topology::current() else {
        return Vec::new();
    };
    topology
        .devices()
        .into_iter()
        .filter(|(name, dev)| {
            !ignored(&topology, name, *dev)
                && !name.starts_with("dm-")
                && !name.starts_with("md")
                && topology.partition(*dev).is_none()
        })
        .filter_map(|(_, dev)| Some((dev, topology.length(dev)?)))
        .collect()
}
