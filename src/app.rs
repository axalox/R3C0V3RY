//! État de l'application et actions (scan, restauration).

use std::ops::{Deref, DerefMut};
use std::time::Duration;

use gpui::{Context, FocusHandle, PathPromptOptions, UniformListScrollHandle};

use crate::columns::{Resize, Widths};
use crate::preview_view::Panel;
pub use crate::progress::Progress;
use crate::resume::{self, Resume};
use crate::session::{self, Session};
use crate::system;
use crate::update_view::Update;

pub struct Recovery {
    /// Ce que la fenêtre partage avec le terminal.
    pub session: Session,
    /// Rafraîchissements depuis le début de l'analyse (clignotement).
    pub ticks: u32,
    pub focus: FocusHandle,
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

impl Deref for Recovery {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.session
    }
}

impl DerefMut for Recovery {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.session
    }
}

impl Recovery {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            session: Session {
                sources: system::sources(),
                ..Session::default()
            },
            ticks: 0,
            focus: cx.focus_handle(),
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
        self.session.apply_filter();
        // Après une nouvelle analyse, l'indice désignerait un autre fichier.
        if let Some(index) = self.panel.index()
            && !self.session.visible.contains(&index)
        {
            self.panel.clear();
        }
    }

    pub fn sort_by(&mut self, key: crate::list::SortKey) {
        self.session.sort_by(key);
        self.apply_filter();
    }

    pub fn scan(&mut self, cx: &mut Context<Self>) {
        let Some((job, progress)) = self.session.start() else {
            return;
        };
        self.ticks = 0;
        self.apply_filter();
        let work = cx
            .background_executor()
            .spawn(async move { job.run(&progress) });
        watch_progress(cx);
        cx.spawn(async move |this, cx| {
            let done = work.await;
            // Échec seulement si la fenêtre est fermée : rien à afficher.
            let _ = this.update(cx, |this, cx| {
                this.session.finish(done);
                this.apply_filter();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
                            session::restore(&source, &entries, &selected, &folder)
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
