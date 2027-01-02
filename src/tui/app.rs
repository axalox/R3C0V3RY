//! État de l'interface et réponse aux touches. Les règles (sélection,
//! restauration, destruction) viennent de `session`.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use r3c0v3ry::list::{Sort, SortKey};
use r3c0v3ry::panel::Panel;
use r3c0v3ry::preview::{Kind, Picture};
use r3c0v3ry::progress::Progress;
use r3c0v3ry::resume::{self, Resume};
use r3c0v3ry::saved::Saved;
use r3c0v3ry::session::{self, Done, Session, WORD};
use r3c0v3ry::system::Source;
use r3c0v3ry::update::{self, Release};
use r3c0v3ry::{loading, system};

/// Délai avant de lire l'aperçu : parcourir la liste ne doit pas lire chaque
/// fichier traversé.
const PREVIEW_DELAY: Duration = Duration::from_millis(200);
/// Lignes sautées par Page haut et Page bas.
const PAGE: isize = 15;

pub const SORTS: [(SortKey, &str); 6] = [
    (SortKey::Name, "Nom"),
    (SortKey::Path, "Chemin"),
    (SortKey::Type, "Type"),
    (SortKey::Size, "Taille"),
    (SortKey::Modified, "Modifié"),
    (SortKey::Health, "État"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Sources,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    RestoreTo,
    SaveAs,
    Open,
    Mark,
}

impl Ask {
    pub fn title(self) -> &'static str {
        match self {
            Ask::RestoreTo => "Restaurer dans le dossier (sur un autre disque)",
            Ask::SaveAs => "Enregistrer l'analyse dans le fichier",
            Ask::Open => "Ouvrir l'analyse",
            Ask::Mark => "Fichier à détruire à la fermeture",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Search,
    Prompt {
        ask: Ask,
        text: String,
    },
    Help,
    /// Avertissement avant de télécharger la mise à jour.
    ConfirmUpdate,
    /// Le fichier d'analyse existe déjà.
    ConfirmOverwrite {
        path: PathBuf,
    },
    /// Confirmation avant de détruire, à la fermeture.
    ConfirmDestroy {
        typed: String,
        /// Premier fichier montré de la liste.
        scroll: usize,
    },
    Destroying,
}

/// Ce que seule la boucle principale peut faire.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Quit,
    Elevate,
    Update,
}

enum Message {
    Scanned(Done),
    Status(String),
    Opened(PathBuf, std::io::Result<(Saved, std::io::Result<()>)>),
    Previewed(u64, loading::Shown),
    Checked(bool, std::io::Result<Option<Release>>),
    /// Un travail s'est arrêté sur une erreur interne.
    Failed,
}

#[derive(Default)]
pub struct Destruction {
    pub lines: Vec<String>,
    pub finished: bool,
}

pub struct Tui {
    pub session: Session,
    pub pane: Pane,
    pub mode: Mode,
    pub source_cursor: usize,
    /// Rang dans `session.visible`.
    pub cursor: usize,
    /// Première ligne affichée de la liste.
    pub offset: usize,
    pub panel: Panel<Picture>,
    /// Aperçu demandé, à lire après le délai.
    wanted: Option<(usize, Instant)>,
    pub release: Option<Release>,
    /// Première ligne montrée de l'aperçu d'un texte.
    pub preview_scroll: usize,
    pub destruction: Arc<Mutex<Destruction>>,
    pub destroy_progress: Arc<Progress>,
    pub ticks: u32,
    sender: Sender<Message>,
    receiver: Receiver<Message>,
}

impl Tui {
    pub fn new(sources: Vec<Source>) -> Self {
        let (sender, receiver) = channel();
        Tui {
            session: Session {
                sources,
                ..Session::default()
            },
            pane: Pane::Sources,
            mode: Mode::Normal,
            source_cursor: 0,
            cursor: 0,
            offset: 0,
            panel: Panel::default(),
            wanted: None,
            release: None,
            preview_scroll: 0,
            destruction: Arc::default(),
            destroy_progress: Arc::default(),
            ticks: 0,
            sender,
            receiver,
        }
    }

    /// Indice, dans les entrées, de la ligne sous le curseur.
    pub fn current(&self) -> Option<usize> {
        self.session.visible.get(self.cursor).copied()
    }

    fn spawn(&self, work: impl FnOnce() -> Message + Send + 'static) {
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            // Un travail qui panique ne doit pas laisser le programme occupé.
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            // Échec seulement si le programme se ferme.
            let _ = sender.send(done.unwrap_or(Message::Failed));
        });
    }

    /// Reçoit les résultats des travaux en cours.
    pub fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        while let Ok(message) = self.receiver.try_recv() {
            self.receive(message);
        }
        if let Some((index, when)) = self.wanted
            && when.elapsed() >= PREVIEW_DELAY
        {
            self.wanted = None;
            self.load_preview(index);
        }
    }

    fn receive(&mut self, message: Message) {
        match message {
            Message::Scanned(done) => {
                self.session.finish(done);
                self.cursor = 0;
                self.offset = 0;
                self.refresh();
                if !self.session.visible.is_empty() {
                    self.pane = Pane::Files;
                }
                // La partition retrouvée est déjà choisie : y placer le curseur.
                if let Some(at) = self
                    .session
                    .sources
                    .iter()
                    .position(|s| Some(s) == self.session.source.as_ref())
                {
                    self.source_cursor = at;
                }
            }
            Message::Status(status) => {
                self.session.busy = false;
                self.session.status = status;
            }
            Message::Opened(path, result) => {
                self.session.busy = false;
                match result {
                    Ok((saved, check)) => {
                        self.panel.clear();
                        self.session.show_saved(path, saved, check);
                        self.cursor = 0;
                        self.pane = Pane::Files;
                        self.refresh();
                    }
                    Err(e) => self.session.status = format!("Ouverture impossible : {e}"),
                }
            }
            Message::Previewed(request, shown) => self.panel.finish(request, shown),
            Message::Checked(asked, result) => self.checked(asked, result),
            Message::Failed => {
                self.session.busy = false;
                self.session.scanning = None;
                self.session.status =
                    "L'opération a échoué sur une erreur interne (contenu abîmé ?).".into();
            }
        }
    }

    /// Garde le curseur et l'aperçu cohérents avec la liste affichée.
    fn refresh(&mut self) {
        self.cursor = self
            .cursor
            .min(self.session.visible.len().saturating_sub(1));
        if self
            .panel
            .index()
            .is_some_and(|i| !self.session.visible.contains(&i))
        {
            self.panel.clear();
        }
        self.follow_preview();
    }

    fn filtered(&mut self) {
        self.session.apply_filter();
        self.refresh();
    }

    fn follow_preview(&mut self) {
        self.wanted = match self.current() {
            Some(index) if self.panel.open && self.panel.index() != Some(index) => {
                Some((index, Instant::now()))
            }
            _ => None,
        };
    }

    fn load_preview(&mut self, index: usize) {
        let (Some(source), Some(entry)) = (
            self.session.scanned.clone(),
            self.session.entries.get(index),
        ) else {
            return;
        };
        let entry = entry.clone();
        let request = self.panel.start(index);
        self.preview_scroll = 0;
        let cancel = self.panel.cancel_flag();
        let Some(kind) = Kind::of(&entry.name) else {
            let message = "Aperçu non disponible pour ce type de fichier.";
            self.panel
                .finish(request, loading::Shown::Message(message.into()));
            return;
        };
        self.spawn(move || {
            // Un décodeur qui panique sur des données abîmées ne doit pas
            // emporter l'application.
            let shown = std::panic::catch_unwind(|| loading::load(&source, &entry, kind, &cancel))
                .unwrap_or_else(|_| Err("Contenu illisible.".into()))
                .unwrap_or_else(loading::Shown::Message);
            Message::Previewed(request, shown)
        });
    }

    fn scan(&mut self) {
        let Some((job, progress)) = self.session.start() else {
            return;
        };
        self.panel.clear();
        self.refresh();
        self.spawn(move || Message::Scanned(job.run(&progress)));
    }

    pub fn resume(&mut self, choices: Resume) {
        self.session.deep = choices.deep;
        self.session.restorable_only = choices.restorable_only;
        self.session.sort = choices.sort;
        self.session.filter = choices.filter;
        self.session.filters = choices.filters;
        if !choices.file.is_empty() {
            self.open(choices.file.into());
            return;
        }
        let found = self
            .session
            .sources
            .iter()
            .position(|s| resume::key(s) == choices.source);
        if let Some(at) = found {
            self.source_cursor = at;
            self.session.source = Some(self.session.sources[at].clone());
            self.scan();
        }
    }

    /// Les choix à transmettre au programme relancé en administrateur.
    pub fn resume_arguments(&self) -> String {
        let session = &self.session;
        let choices = Resume {
            source: session.source.as_ref().map(resume::key).unwrap_or_default(),
            deep: session.deep,
            restorable_only: session.restorable_only,
            sort: session.sort,
            widths: Default::default(),
            filter: session.filter.clone(),
            filters: session.filters,
            file: session
                .loaded
                .as_ref()
                .and_then(|p| p.to_str())
                .unwrap_or_default()
                .to_string(),
        };
        format!("{} {}", resume::FLAG, choices.encode())
    }

    /// Suite de la demande de droits ; `true` : le programme doit se fermer, sa
    /// relance prenant la suite.
    pub fn elevated(&mut self, granted: std::io::Result<bool>) -> bool {
        match granted {
            Ok(true) => return true,
            // Accès accordé sans relance : reprendre où l'on en était.
            Ok(false) => {
                self.session.needs_admin = false;
                if let Some(path) = self.session.loaded.clone() {
                    self.open(path);
                } else {
                    self.scan();
                }
            }
            Err(e) => {
                self.session.status = format!(
                    "Relance impossible : {e}. Sinon, lancez ce programme en administrateur."
                );
            }
        }
        false
    }

    fn open(&mut self, path: PathBuf) {
        if self.session.busy {
            return;
        }
        self.session.busy = true;
        self.session.status = "Lecture de l'analyse enregistrée…".into();
        self.spawn(move || {
            let result = session::read_saved(&path);
            Message::Opened(path, result)
        });
    }

    fn answer(&mut self, ask: Ask, text: &str) {
        let path = expand(text);
        match ask {
            Ask::RestoreTo => {
                let Some(source) = self.session.scanned.clone() else {
                    return;
                };
                let entries = self.session.entries.clone();
                let selected: Vec<usize> = self.session.selected.iter().copied().collect();
                self.session.busy = true;
                self.session.status = format!("Restauration de {} fichier(s)…", selected.len());
                self.spawn(move || {
                    Message::Status(
                        session::restore(&source, &entries, &selected, &path)
                            .unwrap_or_else(|e| format!("Restauration impossible : {e}")),
                    )
                });
            }
            Ask::SaveAs if path.exists() => self.mode = Mode::ConfirmOverwrite { path },
            Ask::SaveAs => self.save(path),
            Ask::Open => self.open(path),
            Ask::Mark => self.session.add_marks(session::check_marks(&[path])),
        }
    }

    fn save(&mut self, path: PathBuf) {
        let job = self.session.save_job();
        self.session.busy = true;
        self.spawn(move || {
            Message::Status(match job.write(&path) {
                Ok(()) => format!(
                    "Analyse enregistrée dans {}. Elle contient les noms et le contenu \
                     des très petits fichiers.",
                    path.display()
                ),
                Err(e) => format!("Enregistrement impossible : {e}"),
            })
        });
    }

    pub fn check_update(&mut self, asked: bool) {
        if asked {
            self.session.status = "Recherche d'une mise à jour…".into();
        }
        self.spawn(move || Message::Checked(asked, update::check()));
    }

    fn checked(&mut self, asked: bool, result: std::io::Result<Option<Release>>) {
        let message = match result {
            Ok(Some(release)) => {
                let message = format!(
                    "La version {} est disponible (u pour l'installer).",
                    release.version
                );
                self.release = Some(release);
                Some(message)
            }
            Ok(None) => asked.then(|| {
                format!(
                    "Aucune mise à jour signée plus récente que la version {}.",
                    update::CURRENT
                )
            }),
            Err(e) => asked.then(|| format!("Recherche de mise à jour impossible : {e}")),
        };
        // Ne pas couvrir le compte rendu d'une opération en cours.
        if let Some(message) = message.filter(|_| asked || !self.session.busy) {
            self.session.status = message;
        }
    }

    fn ask_update(&mut self) {
        if self.release.is_none() {
            self.check_update(true);
        } else if self.session.busy || !self.session.plan.is_empty() {
            self.session.status = "Terminez l'opération en cours et retirez les marques de \
                                   destruction avant de mettre à jour."
                .into();
        } else {
            self.mode = Mode::ConfirmUpdate;
        }
    }

    /// Télécharge et installe ; bloque, le terminal étant rendu à `pkexec`.
    pub fn apply_update(&mut self) -> Result<(), String> {
        let release = self.release.take().ok_or("aucune mise à jour")?;
        update::apply(&release).map(drop).map_err(|e| e.to_string())
    }

    pub fn updated(&mut self, outcome: Result<(), String>) {
        self.session.status = match outcome {
            Ok(()) => "Mise à jour installée : quittez (q) puis relancez.".into(),
            Err(e) => format!("Mise à jour impossible : {e}"),
        };
    }

    /// Demande à fermer : avec des fichiers marqués, la confirmation d'abord.
    fn quit(&mut self) -> Option<Action> {
        // Couper une restauration laisserait des fichiers tronqués.
        if self.session.busy && self.session.scanning.is_none() {
            self.session.status = "Attendez la fin de l'opération avant de fermer.".into();
            return None;
        }
        if self.session.plan.is_empty() {
            self.session.cancel();
            return Some(Action::Quit);
        }
        if self.session.busy {
            self.session.status = "Attendez la fin de l'opération avant de fermer.".into();
        } else {
            self.mode = Mode::ConfirmDestroy {
                typed: String::new(),
                scroll: 0,
            };
        }
        None
    }

    fn destroy(&mut self) {
        let plan = std::mem::take(&mut self.session.plan);
        let progress = Arc::new(Progress::default());
        self.destroy_progress = progress.clone();
        let report = self.destruction.clone();
        self.mode = Mode::Destroying;
        std::thread::spawn(move || {
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                session::destroy(&plan, &progress, &mut |line| {
                    report.lock().expect("rapport").lines.push(line);
                });
            }));
            let mut report = report.lock().expect("rapport");
            if done.is_err() {
                report
                    .lines
                    .push("Arrêt sur une erreur interne : vérifiez les fichiers.".into());
            }
            report.finished = true;
        });
    }

    pub fn key(&mut self, key: KeyEvent) -> Option<Action> {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && key.code == KeyCode::Char('c') {
            return match self.mode {
                Mode::Destroying => self.destroying_key(KeyCode::Esc),
                // Une seconde fois : quitter sans détruire.
                Mode::ConfirmDestroy { .. } => Some(Action::Quit),
                _ => self.quit(),
            };
        }
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => return self.normal_key(key.code),
            Mode::Search => self.search_key(key.code),
            Mode::Prompt { ask, text } => self.prompt_key(ask, text, key.code),
            Mode::Help => {}
            Mode::ConfirmUpdate => {
                if matches!(key.code, KeyCode::Char('o' | 'O') | KeyCode::Enter) {
                    return Some(Action::Update);
                }
            }
            Mode::ConfirmOverwrite { path } => {
                if matches!(key.code, KeyCode::Char('o' | 'O')) {
                    self.save(path);
                }
            }
            Mode::ConfirmDestroy { typed, scroll } => {
                return self.confirm_key(typed, scroll, key.code);
            }
            Mode::Destroying => {
                self.mode = Mode::Destroying;
                return self.destroying_key(key.code);
            }
        }
        None
    }

    fn destroying_key(&mut self, code: KeyCode) -> Option<Action> {
        if self.destruction.lock().expect("rapport").finished {
            return matches!(code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q'))
                .then_some(Action::Quit);
        }
        if code == KeyCode::Esc {
            // Annuler proprement au lieu de couper une écriture.
            self.destroy_progress.cancel.store(true, Ordering::Relaxed);
        }
        None
    }

    fn confirm_key(
        &mut self,
        mut typed: String,
        mut scroll: usize,
        code: KeyCode,
    ) -> Option<Action> {
        match code {
            KeyCode::Up => scroll = scroll.saturating_sub(1),
            KeyCode::Down => {
                scroll = (scroll + 1).min(self.session.plan.files.len().saturating_sub(1));
            }
            KeyCode::Esc => return None,
            // Quitter en gardant les fichiers.
            KeyCode::Tab => return Some(Action::Quit),
            KeyCode::Enter if typed.eq_ignore_ascii_case(WORD) => {
                self.destroy();
                return None;
            }
            KeyCode::Backspace => {
                typed.pop();
            }
            KeyCode::Char(c) => typed.push(c),
            _ => {}
        }
        self.mode = Mode::ConfirmDestroy { typed, scroll };
        None
    }

    fn search_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Enter => return,
            KeyCode::Esc => {
                self.session.filter.clear();
                self.filtered();
                return;
            }
            KeyCode::Backspace => {
                self.session.filter.pop();
                self.filtered();
            }
            KeyCode::Char(c) => {
                self.session.filter.push(c);
                self.filtered();
            }
            _ => {}
        }
        self.mode = Mode::Search;
    }

    fn prompt_key(&mut self, ask: Ask, mut text: String, code: KeyCode) {
        match code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                if !text.trim().is_empty() {
                    self.answer(ask, text.trim());
                }
                return;
            }
            KeyCode::Tab => text = complete(&text),
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) => text.push(c),
            _ => {}
        }
        self.mode = Mode::Prompt { ask, text };
    }

    fn prompt(&mut self, ask: Ask) {
        let home = || {
            let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            std::env::var_os(variable).map_or_else(PathBuf::new, PathBuf::from)
        };
        let text = match ask {
            Ask::SaveAs => home().join("analyse.r3c").display().to_string(),
            _ => String::new(),
        };
        self.mode = Mode::Prompt { ask, text };
    }

    fn move_by(&mut self, step: isize) {
        match self.pane {
            Pane::Sources => {
                let last = self.session.sources.len().saturating_sub(1);
                self.source_cursor = self.source_cursor.saturating_add_signed(step).min(last);
            }
            Pane::Files => {
                let last = self.session.visible.len().saturating_sub(1);
                self.cursor = self.cursor.saturating_add_signed(step).min(last);
                self.follow_preview();
            }
        }
    }

    fn choose_source(&mut self) {
        // Changer de lecteur pendant une analyse mêlerait les résultats.
        if !self.session.busy {
            self.session.source = self.session.sources.get(self.source_cursor).cloned();
        }
    }

    fn normal_key(&mut self, code: KeyCode) -> Option<Action> {
        match code {
            KeyCode::Char('q') => return self.quit(),
            KeyCode::Char('?' | 'h') => self.mode = Mode::Help,
            KeyCode::Tab => {
                self.pane = match self.pane {
                    Pane::Sources => Pane::Files,
                    Pane::Files => Pane::Sources,
                }
            }
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-PAGE),
            KeyCode::PageDown => self.move_by(PAGE),
            KeyCode::Home => self.move_by(isize::MIN + 1),
            KeyCode::End => self.move_by(isize::MAX),
            KeyCode::Enter if self.pane == Pane::Sources => {
                self.choose_source();
                self.scan();
            }
            KeyCode::Char(' ') if self.pane == Pane::Sources => self.choose_source(),
            KeyCode::Char(' ') | KeyCode::Enter => {
                if let Some(index) = self.current() {
                    self.session.toggle(index);
                    self.move_by(1);
                }
            }
            KeyCode::Char('a') => {
                if self.pane == Pane::Sources {
                    self.choose_source();
                }
                self.scan();
            }
            KeyCode::Esc => self.session.cancel(),
            KeyCode::Char('p') => self.session.deep = !self.session.deep,
            KeyCode::Char('/') => {
                self.pane = Pane::Files;
                self.mode = Mode::Search;
            }
            KeyCode::Char('o') => {
                self.session.restorable_only = !self.session.restorable_only;
                self.filtered();
            }
            KeyCode::Char('t') => self.session.toggle_all(),
            KeyCode::Char(c @ '1'..='3') => {
                match c {
                    '1' => self.session.filters.next_category(),
                    '2' => self.session.filters.next_age(),
                    _ => self.session.filters.next_size(),
                }
                self.filtered();
            }
            KeyCode::Char('c') => {
                let next = match self.session.sort {
                    None => 0,
                    Some(Sort { key, .. }) => {
                        let at = SORTS.iter().position(|(k, _)| *k == key).unwrap_or(0);
                        (at + 1) % SORTS.len()
                    }
                };
                self.session.sort_by(SORTS[next].0);
                self.refresh();
            }
            KeyCode::Char('i') => {
                if let Some(Sort { key, .. }) = self.session.sort {
                    self.session.sort_by(key);
                    self.refresh();
                }
            }
            KeyCode::Char('v') => {
                self.panel.open = !self.panel.open;
                if !self.panel.open {
                    self.panel.clear();
                }
                self.follow_preview();
            }
            KeyCode::Char('l') => self.panel.toggle_sound(),
            KeyCode::Char('J') => self.preview_scroll += PAGE as usize / 2,
            KeyCode::Char('K') => {
                self.preview_scroll = self.preview_scroll.saturating_sub(PAGE as usize / 2);
            }
            KeyCode::Char('r') => {
                if self.session.selected.is_empty() {
                    self.session.status = "Cochez d'abord des fichiers (Espace).".into();
                } else if !self.session.busy && self.session.scanned.is_some() {
                    self.prompt(Ask::RestoreTo);
                }
            }
            KeyCode::Char('e') => {
                if self.session.can_save() {
                    self.prompt(Ask::SaveAs);
                }
            }
            KeyCode::Char('w') => {
                if !self.session.busy {
                    self.prompt(Ask::Open);
                }
            }
            KeyCode::Char('m') => self.prompt(Ask::Mark),
            KeyCode::Char('M') => self.session.plan = Default::default(),
            KeyCode::Char('u') => self.ask_update(),
            KeyCode::Char('g') if self.session.needs_admin => {
                // La relance perdrait les marques : on les croirait détruits.
                if cfg!(windows) && !self.session.plan.is_empty() {
                    self.session.status = "Retirez d'abord les marques de destruction (M), \
                                               relancez en administrateur, puis marquez à \
                                               nouveau."
                        .into();
                } else {
                    return Some(Action::Elevate);
                }
            }
            _ => {}
        }
        None
    }

    /// Ce qui décrit le lecteur choisi, pour l'affichage.
    pub fn is_chosen(&self, source: &Source) -> bool {
        self.session.source.as_ref() == Some(source)
    }

    pub fn is_disk(source: &Source) -> bool {
        source.kind != system::Kind::Volume
    }
}

/// `~` désigne le dossier personnel ; un chemin relatif part du dossier courant.
pub fn expand(text: &str) -> PathBuf {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let path = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            let mut home = std::env::var_os(variable).map_or_else(PathBuf::new, PathBuf::from);
            let rest = rest.trim_start_matches(['/', '\\']);
            if !rest.is_empty() {
                home.push(rest);
            }
            home
        }
        _ => PathBuf::from(text),
    };
    std::path::absolute(&path).unwrap_or(path)
}

/// Complète le dernier nom d'un chemin saisi, jusqu'au préfixe commun.
pub fn complete(text: &str) -> String {
    let cut = text.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let (folder, start) = text.split_at(cut);
    let place = if folder.is_empty() {
        PathBuf::from(".")
    } else {
        expand(folder)
    };
    let Ok(entries) = std::fs::read_dir(place) else {
        return text.to_string();
    };
    let found: Vec<(String, bool)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.starts_with(start)
                .then(|| (name, Path::new(&e.path()).is_dir()))
        })
        .collect();
    let Some((first, is_dir)) = found.first() else {
        return text.to_string();
    };
    let mut common = first.clone();
    for (name, _) in &found[1..] {
        let shared = common
            .chars()
            .zip(name.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        common.truncate(shared);
    }
    let mut result = format!("{folder}{common}");
    if found.len() == 1 && *is_dir {
        result.push(std::path::MAIN_SEPARATOR);
    }
    result
}
