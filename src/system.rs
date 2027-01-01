//! Lecteurs, partitions et droits ; ce qui dépend du système est dans `os`.

use std::io::{self, Seek};

use crate::identity::{self, Identity};
use crate::lost;
use crate::partitions::{self, Redirect, Span, Window};
use crate::volume::Tick;

#[cfg_attr(windows, path = "windows/system.rs")]
#[cfg_attr(target_os = "linux", path = "linux/system.rs")]
mod os;
use os::window_of;
pub use os::{Device, check_destination, disk_name, grant_access, sources};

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
            (None, Some(span)) => disk_name(span.disk),
            (None, None) => self.label.clone(),
        }
    }
}

pub fn size_text(bytes: u64) -> String {
    if bytes < 1 << 30 {
        format!("{:.0} Mo", bytes as f64 / f64::from(1 << 20))
    } else {
        format!("{:.1} Go", bytes as f64 / f64::from(1 << 30))
    }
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
            "{} {} · {} à {}{}",
            f.system,
            size_text(f.length),
            disk_name(span.disk),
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
pub fn open_source(source: &Source) -> io::Result<Window<Device>> {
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
