//! Lignes affichées : filtrage et tri. `entries` n'est jamais réordonné, la
//! sélection et la restauration désignent les fichiers par leur indice.

use crate::volume::Entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Path,
    Type,
    Size,
    Modified,
    Health,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
}

impl Sort {
    /// Tri obtenu en cliquant l'en-tête `key` : croissant, puis inversé.
    pub fn clicked(current: Option<Sort>, key: SortKey) -> Sort {
        let descending = current.is_some_and(|s| s.key == key && !s.descending);
        Sort { key, descending }
    }
}

/// Extension en minuscules ; vide si le nom n'en a pas.
pub fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_lowercase(),
        _ => String::new(),
    }
}

/// Indices des entrées qui passent le filtre, dans l'ordre d'affichage.
pub fn visible(
    entries: &[Entry],
    filter: &str,
    restorable_only: bool,
    sort: Option<Sort>,
) -> Vec<usize> {
    let needle = filter.to_lowercase();
    let mut shown: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !restorable_only || e.health.is_restorable())
        .filter(|(_, e)| {
            e.name.to_lowercase().contains(&needle) || e.path.to_lowercase().contains(&needle)
        })
        .map(|(i, _)| i)
        .collect();
    if let Some(sort) = sort {
        order(entries, &mut shown, sort);
    }
    shown
}

fn order(entries: &[Entry], shown: &mut [usize], Sort { key, descending }: Sort) {
    match key {
        SortKey::Name => shown.sort_by_cached_key(|&i| entries[i].name.to_lowercase()),
        SortKey::Path => shown.sort_by_cached_key(|&i| entries[i].path.to_lowercase()),
        SortKey::Type => shown.sort_by_cached_key(|&i| {
            let name = &entries[i].name;
            (extension(name), name.to_lowercase())
        }),
        SortKey::Size => shown.sort_by_key(|&i| entries[i].content.size()),
        SortKey::Modified => shown.sort_by_key(|&i| entries[i].modified),
        SortKey::Health => shown.sort_by_key(|&i| entries[i].health),
    }
    if descending {
        shown.reverse();
    }
    // Une date inconnue (0) reste en fin de liste dans les deux sens.
    if key == SortKey::Modified {
        shown.sort_by_key(|&i| entries[i].modified == 0);
    }
    // De même pour les fichiers sans extension.
    if key == SortKey::Type {
        shown.sort_by_cached_key(|&i| extension(&entries[i].name).is_empty());
    }
}
