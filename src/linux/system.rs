//! Disques, destination et droits sous Linux.

use std::fs::File;
use std::io;
use std::path::Path;

use super::{Kind, Source, size_text};
use crate::access;
use crate::partitions::{self, Span, Window};
use crate::topology::Topology;

/// Volume ou disque ouvert en lecture.
pub type Device = File;

/// « sda », « nvme0n1 » : le nom sous `/dev`.
fn device_name(disk: u32) -> String {
    Topology::current()
        .ok()
        .and_then(|t| t.name(disk))
        .unwrap_or_else(|| format!("{}:{}", disk >> 20, disk & 0xF_FFFF))
}

pub fn disk_name(disk: u32) -> String {
    format!("disque {}", device_name(disk))
}

/// Format annoncé par udev, ou par le montage.
fn file_system(topology: &Topology, dev: u32) -> Option<String> {
    let id = format!("/run/udev/data/b{}:{}", dev >> 20, dev & 0xF_FFFF);
    let udev = std::fs::read_to_string(id).ok().and_then(|data| {
        data.lines()
            .find_map(|l| l.strip_prefix("E:ID_FS_TYPE=").map(str::to_string))
    });
    udev.or_else(|| {
        let mount = topology.mounts.iter().find(|m| m.dev == dev)?;
        Some(mount.system.clone())
    })
}

fn volume(topology: &Topology, name: &str, dev: u32, span: Span) -> Source {
    let mut label = name.to_string();
    // Nom donné à un volume chiffré ou LVM.
    if let Some(mapped) = topology.attribute(dev, "dm/name") {
        label = format!("{mapped} ({name})");
    }
    if let Some(system) = file_system(topology, dev) {
        label = format!("{label} · {system}");
    }
    label = format!("{label} · {}", size_text(span.length));
    if let Some(mount) = topology.mounts.iter().find(|m| m.dev == dev) {
        label = format!("{label} · monté sur {}", mount.point.display());
    }
    Source {
        letter: None,
        span: Some(span),
        label,
        kind: Kind::Volume,
        expect: None,
    }
}

/// Partitions et volumes, puis disques entiers.
pub fn sources() -> Vec<Source> {
    let Ok(topology) = Topology::current() else {
        return Vec::new();
    };
    let mut sources = Vec::new();
    for (name, dev) in topology.devices() {
        if partitions::ignored(&topology, &name, dev) {
            continue;
        }
        if let Some((_, span)) = topology.partition(dev) {
            sources.push(volume(&topology, &name, dev, span));
            continue;
        }
        // Volume LVM ou RAID, ou disque formaté sans table de partitions.
        let Some(length) = topology.length(dev) else {
            continue;
        };
        if !topology.has_partitions(dev) {
            let span = Span {
                disk: dev,
                offset: 0,
                length,
            };
            sources.push(volume(&topology, &name, dev, span));
        }
    }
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
                label: format!("Disque {} · {}", device_name(disk), size_text(length)),
                kind: Kind::Disk,
                expect: None,
            }),
    );
    sources
}

pub fn window_of(source: &Source) -> io::Result<Window<File>> {
    let span = source
        .span
        .ok_or_else(|| io::Error::other("source inconnue"))?;
    let name = Topology::current()?
        .name(span.disk)
        .ok_or_else(|| io::Error::other("ce disque n'est plus branché"))?;
    let file = access::open(&format!("/dev/{name}"))?;
    let copy = match source.kind {
        Kind::Lost { copy, .. } => copy,
        _ => None,
    };
    Ok(Window::new(file, span.offset, span.length).redirect(copy))
}

/// Refuse toute destination qui repose sur les mêmes secteurs que la source, ou
/// dont on ne sait pas sur quoi elle repose (réseau, mémoire, superposition).
pub fn check_destination(source: &Source, folder: &Path) -> io::Result<()> {
    let real = folder.canonicalize()?;
    let unknown = || io::Error::other("choisissez un dossier sur un disque local");
    let same = || {
        io::Error::other("la destination est sur le disque analysé : choisissez un autre disque")
    };
    let topology = Topology::current()?;
    let span = source.span.ok_or_else(same)?;
    let sources = topology.reach(span, false).ok_or_else(same)?;
    let mount = topology.mount_of(&real).ok_or_else(unknown)?;
    for dev in topology.backing(mount).ok_or_else(unknown)? {
        let whole = Span {
            disk: dev,
            offset: 0,
            length: topology.length(dev).ok_or_else(unknown)?,
        };
        // Une partition est ramenée à sa place sur le disque par `reach`.
        let reached = topology.reach(whole, true).ok_or_else(unknown)?;
        if reached
            .iter()
            .any(|d| sources.iter().any(|s| s.overlaps(d)))
        {
            return Err(same());
        }
    }
    Ok(())
}

/// Demande le mot de passe administrateur ; la fenêtre reste ouverte.
/// `false` : il n'y a pas à la fermer.
pub fn grant_access(_arguments: &str) -> io::Result<bool> {
    access::start().map(|()| false)
}
