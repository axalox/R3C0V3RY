//! État et règles communs à la fenêtre et au terminal : analyse, sélection,
//! restauration, analyses enregistrées et fichiers à détruire. Aucune des deux
//! interfaces ne doit recopier ces règles.

use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::filters::Filters;
use crate::format;
use crate::list::{self, Sort, SortKey};
use crate::plan::Plan;
use crate::progress::Progress;
use crate::report::{self, Outcome};
use crate::resume;
use crate::saved::{self, Saved};
use crate::scan::{Report, Volume};
use crate::system::{self, Kind, Source};
use crate::volume::Entry;
use crate::wipe::{self, Target};

/// Mot à saisir pour détruire les fichiers marqués.
pub const WORD: &str = "DETRUIRE";

const DENIED: &str = "Accès refusé : lire un disque exige les droits administrateur.";

/// FILETIME actuel.
pub fn now() -> u64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    (seconds + 11_644_473_600) * 10_000_000
}

pub struct Session {
    pub sources: Vec<Source>,
    /// Chercher aussi par signatures.
    pub deep: bool,
    pub source: Option<Source>,
    /// Lecteur d'où proviennent `entries`.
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
    /// Ce qui sera détruit à la fermeture.
    pub plan: Plan,
}

/// Travail long demandé par « Analyser », à exécuter hors de l'interface.
pub enum Job {
    Scan { source: Source, deep: bool },
    Partitions { disk: Source, everywhere: bool },
}

pub enum Done {
    Scan(Source, io::Result<Report>),
    Partitions(Source, io::Result<(Vec<Source>, Vec<String>)>),
}

impl Job {
    pub fn run(self, progress: &Progress) -> Done {
        match self {
            Job::Scan { source, deep } => {
                let result = scan(&source, deep, progress);
                Done::Scan(source, result)
            }
            Job::Partitions { disk, everywhere } => {
                let result = system::find_lost(&disk, everywhere, &mut |done, total| {
                    progress.done.store(done, Ordering::Relaxed);
                    progress.total.store(total, Ordering::Relaxed);
                    !progress.cancel.load(Ordering::Relaxed)
                });
                Done::Partitions(disk, result)
            }
        }
    }
}

fn scan(source: &Source, deep: bool, progress: &Progress) -> io::Result<Report> {
    let mut volume = Volume::open(system::open_source(source)?)?;
    // Sur une partition effacée, les fichiers ne sont pas marqués supprimés.
    if let Kind::Lost { covered, .. } = source.kind {
        volume.include_present(covered);
    }
    volume.scan(deep, &mut |in_deep, done, total| {
        progress.in_deep.store(in_deep, Ordering::Relaxed);
        progress.done.store(done, Ordering::Relaxed);
        progress.total.store(total, Ordering::Relaxed);
        !progress.cancel.load(Ordering::Relaxed)
    })
}

/// Restaure les entrées choisies dans `folder` et rend le compte rendu.
pub fn restore(
    source: &Source,
    entries: &[Entry],
    selected: &[usize],
    folder: &Path,
) -> io::Result<String> {
    system::check_destination(source, folder)?;
    let mut volume = Volume::open(system::open_source(source)?)?;
    if let Kind::Lost { covered, .. } = source.kind {
        volume.include_present(covered);
    }
    let is_safe = |f: &std::path::Path| system::check_destination(source, f);
    let mut outcomes = Vec::new();
    for entry in selected.iter().filter_map(|&i| entries.get(i)) {
        let result = volume
            .restore(entry, folder, &is_safe)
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
    match is_safe(folder).and_then(|()| report::write(folder, &outcomes)) {
        Ok(path) => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            message += &format!(" Rapport : {name}.");
        }
        Err(e) => message += &format!(" Rapport non écrit : {e}."),
    }
    Ok(message)
}

/// Ce qu'il faut pour écrire une analyse hors de l'interface.
pub struct Save {
    scanned: Option<Source>,
    lost: Vec<Source>,
    entries: Arc<Vec<Entry>>,
}

impl Save {
    pub fn write(&self, path: &Path) -> io::Result<()> {
        // Écrire sur un disque à récupérer détruirait ses fichiers.
        let folder = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        for source in self.scanned.iter().chain(&self.lost) {
            system::check_destination(source, folder)?;
        }
        saved::write(
            path,
            now(),
            self.scanned.as_ref(),
            &self.lost,
            &self.entries,
        )
    }
}

/// Lit une analyse, et dit si son disque est accessible et toujours le même.
pub fn read_saved(path: &Path) -> io::Result<(Saved, io::Result<()>)> {
    let saved = saved::read(path)?;
    let check = match &saved.scanned {
        Some(source) => system::open_source(source).map(drop),
        None => Ok(()),
    };
    Ok((saved, check))
}

/// Vérifie chaque fichier avant de le marquer pour destruction.
pub fn check_marks(paths: &[PathBuf]) -> (Vec<Target>, Vec<String>) {
    let mut targets = Vec::new();
    let mut refused = Vec::new();
    for path in paths {
        match wipe::mark(path) {
            Ok(target) => targets.push(target),
            Err(e) => refused.push(format!("{} : {e}", path.display())),
        }
    }
    (targets, refused)
}

/// Détruit le plan, une ligne de compte rendu par fichier.
pub fn destroy(plan: &Plan, progress: &Progress, report: &mut dyn FnMut(String)) {
    progress
        .total
        .store(plan.files.len() as u64, Ordering::Relaxed);
    for (done, target) in plan.files.iter().enumerate() {
        progress.done.store(done as u64, Ordering::Relaxed);
        if progress.cancel.load(Ordering::Relaxed) {
            report("Annulé : les fichiers restants sont conservés.".into());
            break;
        }
        let path = target.path.display();
        report(match wipe::destroy(target) {
            Ok(wipe::Outcome::Destroyed) => format!("Détruit : {path}"),
            Ok(wipe::Outcome::BestEffort) => {
                format!("Supprimé au mieux (compressé, creux ou chiffré) : {path}")
            }
            Err(e) => format!("NON détruit : {path} ({e})"),
        });
    }
}

/// Relance ce programme en mode `--destroy` et lui envoie le plan.
pub fn launch_destroy(plan: &str) -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--destroy")
        .stdin(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdin.take().expect("entrée demandée en tube");
    pipe.write_all(plan.as_bytes())
}

impl Default for Session {
    fn default() -> Self {
        Session {
            sources: Vec::new(),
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
            plan: Plan::default(),
        }
    }
}

impl Session {
    pub fn apply_filter(&mut self) {
        let mut visible =
            list::visible(&self.entries, &self.filter, self.restorable_only, self.sort);
        if self.filters.is_active() {
            let now = now();
            visible.retain(|&i| self.filters.matches(&self.entries[i], now));
        }
        self.visible = Arc::new(visible);
        // Ne jamais restaurer une ligne que l'utilisateur ne voit plus.
        let shown: BTreeSet<usize> = self.visible.iter().copied().collect();
        self.selected = self.selected.intersection(&shown).copied().collect();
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

    /// Prépare l'analyse du lecteur choisi, ou la recherche de partitions sur
    /// un disque entier.
    pub fn start(&mut self) -> Option<(Job, Arc<Progress>)> {
        let mut source = self.source.clone()?;
        // Une nouvelle analyse part du disque présent, quel qu'il soit.
        source.expect = None;
        if self.busy {
            return None;
        }
        let progress = Arc::new(Progress {
            partitions: source.kind == Kind::Disk,
            ..Progress::default()
        });
        self.scanning = Some(progress.clone());
        self.busy = true;
        self.needs_admin = false;
        self.loaded = None;
        let job = if source.kind == Kind::Disk {
            self.status = format!(
                "Recherche des partitions effacées du {} (long sur un grand disque ; \
                 « Annuler » garde les résultats) …",
                source.name()
            );
            Job::Partitions {
                disk: source,
                everywhere: self.deep,
            }
        } else {
            self.scanned = None;
            self.entries = Arc::default();
            self.selected.clear();
            self.apply_filter();
            self.status = format!("Analyse de {} …", source.name());
            Job::Scan {
                source,
                deep: self.deep,
            }
        };
        Some((job, progress))
    }

    pub fn finish(&mut self, done: Done) {
        match done {
            Done::Scan(source, result) => self.finish_scan(source, result),
            Done::Partitions(disk, result) => self.finish_search(disk, result),
        }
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
                self.status = DENIED.into();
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
                self.status = DENIED.into();
            }
            Err(e) => self.status = format!("Analyse de {name} impossible — {e}"),
        }
    }

    pub fn has_lost(&self) -> bool {
        self.sources
            .iter()
            .any(|s| matches!(s.kind, Kind::Lost { .. }))
    }

    pub fn can_save(&self) -> bool {
        !self.busy && (!self.entries.is_empty() || self.has_lost())
    }

    pub fn save_job(&self) -> Save {
        Save {
            scanned: self.scanned.clone(),
            lost: self
                .sources
                .iter()
                .filter(|s| matches!(s.kind, Kind::Lost { .. }))
                .cloned()
                .collect(),
            entries: self.entries.clone(),
        }
    }

    /// Affiche l'analyse lue par [`read_saved`].
    pub fn show_saved(&mut self, path: PathBuf, saved: Saved, check: io::Result<()>) {
        let Saved {
            date,
            scanned,
            lost,
            entries,
        } = saved;
        self.status = format!(
            "Analyse du {} : {} fichier(s), {} partition(s) retrouvée(s). Le disque a pu \
             changer depuis.",
            format::date(date),
            entries.len(),
            lost.len()
        );
        self.needs_admin = false;
        match check {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                self.needs_admin = true;
                self.status += " Restaurer exige les droits administrateur.";
            }
            Err(e) => self.status += &format!(" Restauration impossible pour l'instant : {e}"),
            Ok(()) => {}
        }
        self.sources
            .retain(|s| !matches!(s.kind, Kind::Lost { .. }));
        self.sources.extend(lost.iter().cloned());
        // La liste compare les sources entières : reprendre la sienne.
        self.source = match &scanned {
            Some(wanted) => self
                .sources
                .iter()
                .find(|s| resume::key(s) == resume::key(wanted))
                .cloned(),
            None => lost.first().cloned(),
        };
        self.scanned = scanned;
        self.selected.clear();
        self.entries = Arc::new(entries);
        self.loaded = Some(path);
        self.apply_filter();
    }

    /// Ajoute les fichiers vérifiés au plan et signale les refus.
    pub fn add_marks(&mut self, (targets, refused): (Vec<Target>, Vec<String>)) {
        for target in targets {
            self.plan.add(target);
        }
        if let Some(first) = refused.first() {
            self.status = format!("{} fichier(s) refusé(s), dont {first}.", refused.len());
        }
    }
}
