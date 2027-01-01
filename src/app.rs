//! État de l'application et actions (scan, restauration).

use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use gpui::{Context, FocusHandle, PathPromptOptions, UniformListScrollHandle};

use crate::columns::{Resize, Widths};
use crate::filters::Filters;
use crate::list::{self, Sort, SortKey};
use crate::plan::Plan;
use crate::preview_view::Panel;
use crate::report::{self, Outcome};
use crate::resume::{self, Resume};
use crate::scan::{Report, Volume};
use crate::system::{self, Kind, Source};
use crate::tools_view;
use crate::update_view::Update;
use crate::volume::Entry;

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

pub struct Recovery {
    pub sources: Vec<Source>,
    /// Chercher aussi par signatures.
    pub deep: bool,
    pub source: Option<Source>,
    /// Lecteur d'où proviennent `entries` (peut différer de `drive`).
    pub scanned: Option<Source>,
    pub entries: Arc<Vec<Entry>>,
    /// Indices de `entries` qui passent le filtre.
    pub visible: Arc<Vec<usize>>,
    pub selected: BTreeSet<usize>,
    pub filter: String,
    pub restorable_only: bool,
    /// Type, date et taille.
    pub filters: Filters,
    /// Analyse enregistrée affichée.
    pub loaded: Option<PathBuf>,
    /// `None` : ordre du scan.
    pub sort: Option<Sort>,
    pub status: String,
    pub needs_admin: bool,
    pub busy: bool,
    pub scanning: Option<Arc<Progress>>,
    /// Rafraîchissements depuis le début de l'analyse (clignotement).
    pub ticks: u32,
    pub focus: FocusHandle,
    /// Ce qui sera détruit à la fermeture.
    pub plan: Plan,
    /// Écran de confirmation affiché.
    pub confirming: bool,
    /// Mot de confirmation saisi.
    pub typed: String,
    pub launch_error: String,
    pub widths: Widths,
    /// `widths` adaptées à la fenêtre actuelle.
    pub shown: Widths,
    /// Bordure de colonne en cours de glissement.
    pub resizing: Option<Resize>,
    /// Défilement de la liste.
    pub scroll: UniformListScrollHandle,
    /// Curseur de défilement saisi : écart entre la souris et son haut.
    pub scrolling: Option<f32>,
    /// Mise à jour de l'application.
    pub update: Update,
    /// Panneau de prévisualisation.
    pub panel: Panel,
}

impl Recovery {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            sources: system::sources(),
            deep: false,
            source: None,
            scanned: None,
            entries: Arc::default(),
            visible: Arc::default(),
            selected: BTreeSet::new(),
            filter: String::new(),
            restorable_only: true,
            filters: Filters::default(),
            loaded: None,
            sort: None,
            status: "Choisissez un lecteur puis lancez l'analyse.".into(),
            needs_admin: false,
            busy: false,
            scanning: None,
            ticks: 0,
            focus: cx.focus_handle(),
            plan: Plan::default(),
            confirming: false,
            typed: String::new(),
            launch_error: String::new(),
            widths: Widths::default(),
            shown: Widths::default(),
            resizing: None,
            scroll: UniformListScrollHandle::new(),
            scrolling: None,
            panel: Panel::default(),
            update: Update::default(),
        }
    }

    /// Reprend les choix faits avant la relance, puis relance l'analyse.
    pub fn resume(&mut self, choices: Resume, cx: &mut Context<Self>) {
        self.deep = choices.deep;
        self.restorable_only = choices.restorable_only;
        self.sort = choices.sort;
        self.widths = choices.widths;
        self.filter = choices.filter;
        self.filters = choices.filters;
        if !choices.file.is_empty() {
            self.load_scan(choices.file.into(), cx);
            return;
        }
        self.source = self
            .sources
            .iter()
            .find(|s| resume::key(s) == choices.source)
            .cloned();
        self.scan(cx);
    }

    fn choices(&self) -> Resume {
        Resume {
            source: self.source.as_ref().map(resume::key).unwrap_or_default(),
            deep: self.deep,
            restorable_only: self.restorable_only,
            sort: self.sort,
            widths: self.widths,
            filter: self.filter.clone(),
            filters: self.filters,
            file: self
                .loaded
                .as_ref()
                .and_then(|p| p.to_str())
                .unwrap_or_default()
                .to_string(),
        }
    }

    pub fn apply_filter(&mut self) {
        let mut visible =
            list::visible(&self.entries, &self.filter, self.restorable_only, self.sort);
        if self.filters.is_active() {
            let now = tools_view::now();
            visible.retain(|&i| self.filters.matches(&self.entries[i], now));
        }
        self.visible = Arc::new(visible);
        // Ne jamais restaurer une ligne que l'utilisateur ne voit plus.
        let shown: BTreeSet<usize> = self.visible.iter().copied().collect();
        self.selected = self.selected.intersection(&shown).copied().collect();
        // Après une nouvelle analyse, l'indice désignerait un autre fichier.
        if self.panel.index().is_some_and(|i| !shown.contains(&i)) {
            self.panel.clear();
        }
    }

    pub fn sort_by(&mut self, key: SortKey) {
        self.sort = Some(Sort::clicked(self.sort, key));
        self.apply_filter();
    }

    pub fn toggle(&mut self, index: usize) {
        if self.entries[index].health.is_restorable() && !self.selected.remove(&index) {
            self.selected.insert(index);
        }
    }

    pub fn toggle_all(&mut self) {
        let all: BTreeSet<usize> = self
            .visible
            .iter()
            .copied()
            .filter(|&i| self.entries[i].health.is_restorable())
            .collect();
        self.selected = if self.selected == all {
            BTreeSet::new()
        } else {
            all
        };
    }

    pub fn cancel(&mut self) {
        if let Some(progress) = &self.scanning {
            progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn scan(&mut self, cx: &mut Context<Self>) {
        let Some(mut source) = self.source.clone() else {
            return;
        };
        // Une nouvelle analyse part du disque présent, quel qu'il soit.
        source.expect = None;
        if self.busy {
            return;
        }
        if source.kind == Kind::Disk {
            self.find_partitions(source, cx);
            return;
        }
        let progress = Arc::new(Progress::default());
        self.scanning = Some(progress.clone());
        self.busy = true;
        self.ticks = 0;
        self.needs_admin = false;
        self.scanned = None;
        self.loaded = None;
        self.entries = Arc::default();
        self.selected.clear();
        self.apply_filter();
        let name = source.name();
        self.status = format!("Analyse de {name} …");

        let deep = self.deep;
        let scanned = source.clone();
        let work = cx.background_executor().spawn(async move {
            let mut volume = Volume::open(system::open_source(&scanned)?)?;
            // Sur une partition effacée, les fichiers ne sont pas marqués supprimés.
            if let Kind::Lost { covered, .. } = scanned.kind {
                volume.include_present(covered);
            }
            volume.scan(deep, &mut |in_deep, done, total| {
                progress.in_deep.store(in_deep, Ordering::Relaxed);
                progress.done.store(done, Ordering::Relaxed);
                progress.total.store(total, Ordering::Relaxed);
                !progress.cancel.load(Ordering::Relaxed)
            })
        });
        watch_progress(cx);
        cx.spawn(async move |this, cx| {
            let result = work.await;
            // Échec seulement si la fenêtre est fermée : rien à afficher.
            let _ = this.update(cx, |this, cx| {
                this.finish_scan(source, result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn find_partitions(&mut self, source: Source, cx: &mut Context<Self>) {
        self.loaded = None;
        let progress = Arc::new(Progress {
            partitions: true,
            ..Progress::default()
        });
        self.scanning = Some(progress.clone());
        self.busy = true;
        self.ticks = 0;
        self.needs_admin = false;
        self.status = format!(
            "Recherche des partitions effacées du {} (long sur un grand disque ; \
             « Annuler » garde les résultats) …",
            source.name()
        );
        let everywhere = self.deep;
        let searched = source.clone();
        let work = cx.background_executor().spawn(async move {
            system::find_lost(&searched, everywhere, &mut |done, total| {
                progress.done.store(done, Ordering::Relaxed);
                progress.total.store(total, Ordering::Relaxed);
                !progress.cancel.load(Ordering::Relaxed)
            })
        });
        watch_progress(cx);
        cx.spawn(async move |this, cx| {
            let result = work.await;
            // Échec seulement si la fenêtre est fermée : rien à afficher.
            let _ = this.update(cx, |this, cx| {
                this.finish_search(source, result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_search(&mut self, disk: Source, result: io::Result<(Vec<Source>, Vec<String>)>) {
        self.scanning = None;
        self.busy = false;
        let name = disk.name();
        match result {
            Ok((found, warnings)) => {
                let number = disk.span.map(|s| s.disk);
                self.sources.retain(|s| {
                    !matches!(s.kind, Kind::Lost { .. }) || s.span.map(|p| p.disk) != number
                });
                self.status = if found.is_empty() {
                    format!("{name} : aucune partition effacée trouvée.")
                } else {
                    format!(
                        "{name} : {} partition(s) retrouvée(s). Choisissez-en une puis « Analyser ».",
                        found.len()
                    )
                };
                if !self.deep {
                    self.status += " Une partition attendue manque ? Cochez « Analyse \
                                    approfondie » pour fouiller tout le disque.";
                }
                for warning in warnings {
                    self.status += &format!(" {warning}");
                }
                if let Some(first) = found.first() {
                    self.source = Some(first.clone());
                }
                self.sources.extend(found);
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                self.needs_admin = true;
                self.status =
                    "Accès refusé : lire un disque exige les droits administrateur.".into();
            }
            Err(e) => self.status = format!("Recherche sur le {name} impossible — {e}"),
        }
    }

    fn finish_scan(&mut self, mut source: Source, result: io::Result<Report>) {
        let name = source.name();
        self.scanning = None;
        self.busy = false;
        match result {
            Ok(Report {
                entries,
                warnings,
                identity,
            }) => {
                source.expect = identity;
                let good = entries.iter().filter(|e| e.health.is_restorable()).count();
                self.status = format!(
                    "{name} {} fichiers trouvés, {good} potentiellement récupérables.",
                    entries.len()
                );
                for warning in warnings {
                    self.status += &format!(" {warning}");
                }
                self.scanned = Some(source);
                self.entries = Arc::new(entries);
                self.apply_filter();
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                self.needs_admin = true;
                self.status =
                    "Accès refusé : lire un disque exige les droits administrateur.".into();
            }
            Err(e) => self.status = format!("Analyse de {name} impossible — {e}"),
        }
    }

    pub fn elevate(&mut self, cx: &mut Context<Self>) {
        // La relance perdrait les marques : l'utilisateur les croirait détruits.
        // Sous Linux, la fenêtre reste ouverte.
        if cfg!(windows) && !self.plan.is_empty() {
            self.status = "Retirez d'abord les marques de destruction, relancez en \
                           administrateur, puis marquez à nouveau."
                .into();
            cx.notify();
            return;
        }
        // Hors du fil d'interface : l'invite UAC pompe des messages.
        let arguments = format!("{} {}", resume::FLAG, self.choices().encode());
        let work = cx
            .background_executor()
            .spawn(async move { system::grant_access(&arguments) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(true) => cx.quit(),
                    // Accès accordé sans relance : reprendre où l'on en était.
                    Ok(false) => {
                        this.needs_admin = false;
                        this.resume(this.choices(), cx);
                    }
                    Err(e) => this.status = format!("Relance impossible : {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn restore(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.scanned.clone() else {
            return;
        };
        if self.busy || self.selected.is_empty() {
            return;
        }
        self.busy = true;
        let entries = self.entries.clone();
        let selected: Vec<usize> = self.selected.iter().copied().collect();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Restaurer ici (sur un autre disque)".into()),
        });
        cx.spawn(async move |this, cx| {
            let outcome = match prompt.await {
                Ok(Ok(paths)) => match paths.and_then(|p| p.into_iter().next()) {
                    None => "Restauration annulée.".to_string(),
                    Some(folder) => {
                        let work = cx.background_executor().spawn(async move {
                            restore_all(&source, &entries, &selected, folder)
                        });
                        work.await
                            .unwrap_or_else(|e| format!("Restauration impossible : {e}"))
                    }
                },
                Ok(Err(e)) => format!("Sélection du dossier impossible : {e}"),
                Err(e) => format!("Sélection du dossier impossible : {e}"),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.status = outcome;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// Rafraîchit la progression tant que l'analyse tourne.
fn watch_progress(cx: &mut Context<Recovery>) {
    cx.spawn(async move |this, cx| {
        while this
            .update(cx, |this, cx| {
                this.ticks = this.ticks.wrapping_add(1);
                cx.notify();
                this.scanning.is_some()
            })
            .unwrap_or(false)
        {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
        }
    })
    .detach();
}

fn restore_all(
    source: &Source,
    entries: &[Entry],
    selected: &[usize],
    folder: PathBuf,
) -> io::Result<String> {
    system::check_destination(source, &folder)?;
    let mut volume = Volume::open(system::open_source(source)?)?;
    if let Kind::Lost { covered, .. } = source.kind {
        volume.include_present(covered);
    }
    let is_safe = |f: &std::path::Path| system::check_destination(source, f);
    let mut outcomes = Vec::new();
    for entry in selected.iter().filter_map(|&i| entries.get(i)) {
        let result = volume
            .restore(entry, &folder, &is_safe)
            .map_err(|e| e.to_string());
        outcomes.push(Outcome { entry, result });
    }
    let restored = outcomes.iter().filter(|o| o.result.is_ok()).count();
    let mut message = format!(
        "{restored} fichier(s) restauré(s) dans {}.",
        folder.display()
    );
    let first = outcomes
        .iter()
        .find_map(|o| Some((o, o.result.as_ref().err()?)));
    if let Some((failed, error)) = first {
        message += &format!(
            " {} échec(s), dont {} ({error}).",
            outcomes.len() - restored,
            failed.entry.name
        );
    }
    // Un rapport manquant n'annule pas la restauration.
    match is_safe(&folder).and_then(|()| report::write(&folder, &outcomes)) {
        Ok(path) => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            message += &format!(" Rapport : {name}.");
        }
        Err(e) => message += &format!(" Rapport non écrit : {e}."),
    }
    Ok(message)
}
