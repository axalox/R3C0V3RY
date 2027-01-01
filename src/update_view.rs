//! Bouton de mise à jour et ses actions. Rien n'est téléchargé sans un second
//! clic : écrire sur le disque de l'application peut détruire des fichiers à
//! récupérer.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use gpui::{Context, IntoElement, prelude::*};

use crate::app::Recovery;
use crate::update::{self, Release};
use crate::view::button;

/// Délai pendant lequel la nouvelle version doit rester en vie.
const TRIAL: Duration = Duration::from_secs(4);

#[derive(Default)]
pub enum Update {
    #[default]
    Idle,
    Checking,
    Available(Release),
    /// L'avertissement est affiché : le prochain clic télécharge.
    Confirm(Release),
    Installing,
}

impl Recovery {
    pub fn update_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, active) = match &self.update {
            Update::Idle => ("Rechercher les mises à jour".to_string(), false),
            Update::Checking => ("Recherche…".to_string(), false),
            Update::Available(r) => (format!("Mettre à jour vers {}", r.version), true),
            Update::Confirm(r) => (
                format!("Confirmer le téléchargement ({} Mo)", r.size >> 20),
                true,
            ),
            Update::Installing => ("Mise à jour…".to_string(), false),
        };
        button("update", label, active)
            .on_click(cx.listener(|this, _, _, cx| this.update_clicked(cx)))
    }

    fn update_clicked(&mut self, cx: &mut Context<Self>) {
        match std::mem::take(&mut self.update) {
            Update::Idle => self.check_update(true, cx),
            Update::Available(release) => {
                let place = std::env::current_exe()
                    .ok()
                    .and_then(|p| Some(p.components().next()?.as_os_str().to_owned()))
                    .unwrap_or_default();
                self.status = format!(
                    "La mise à jour écrit sur le disque {} où se trouve l'application : n'y \
                     touchez pas si vous voulez y récupérer des fichiers. La liste affichée \
                     sera perdue (enregistrez-la d'abord).",
                    place.to_string_lossy()
                );
                self.update = Update::Confirm(release);
            }
            Update::Confirm(release) => self.install_update(release, cx),
            busy => self.update = busy,
        }
        cx.notify();
    }

    /// `asked` : demandée par l'utilisateur, qui attend alors une réponse.
    pub fn check_update(&mut self, asked: bool, cx: &mut Context<Self>) {
        self.update = Update::Checking;
        let work = cx.background_executor().spawn(async { update::check() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            // Échec seulement si la fenêtre est fermée : rien à afficher.
            let _ = this.update(cx, |this, cx| {
                let idle = !this.busy;
                let message = match result {
                    Ok(Some(release)) => {
                        let message = format!("La version {} est disponible.", release.version);
                        this.update = Update::Available(release);
                        Some(message)
                    }
                    Ok(None) => {
                        this.update = Update::Idle;
                        asked.then(|| {
                            format!(
                                "Aucune mise à jour signée plus récente que la version {}.",
                                update::CURRENT
                            )
                        })
                    }
                    Err(e) => {
                        this.update = Update::Idle;
                        asked.then(|| format!("Recherche de mise à jour impossible : {e}"))
                    }
                };
                // Ne pas couvrir le compte rendu d'une opération en cours.
                if let Some(message) = message.filter(|_| asked || idle) {
                    this.status = message;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_update(&mut self, release: Release, cx: &mut Context<Self>) {
        // La relance perdrait l'opération en cours ou les marques de destruction.
        if self.busy || !self.plan.is_empty() {
            self.status = "Terminez l'opération en cours et retirez les marques de destruction \
                           avant de mettre à jour."
                .into();
            self.update = Update::Available(release);
            return;
        }
        self.busy = true;
        self.update = Update::Installing;
        self.status = format!("Téléchargement de la version {}…", release.version);
        let wanted = release.clone();
        let work = cx.background_executor().spawn(async move {
            let exe = std::env::current_exe()?;
            let data = update::download(&wanted)?;
            update::install(&exe, &data)?;
            Ok::<PathBuf, std::io::Error>(exe)
        });
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let outcome = match work.await {
                Ok(exe) => match Command::new(&exe).spawn() {
                    Ok(mut child) => {
                        timer.timer(TRIAL).await;
                        match child.try_wait() {
                            // Même une sortie « propre » : la fenêtre ne s'est pas ouverte.
                            Ok(Some(_)) => Err(undo(&exe)),
                            _ => Ok(()),
                        }
                    }
                    Err(_) => Err(undo(&exe)),
                },
                Err(e) => Err(format!("Mise à jour impossible : {e}")),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(()) if this.plan.is_empty() => cx.quit(),
                    Ok(()) => {
                        this.update = Update::Idle;
                        this.status = "Mise à jour installée : fermez cette fenêtre.".into();
                    }
                    Err(message) => {
                        this.update = Update::Available(release);
                        this.status = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn undo(exe: &std::path::Path) -> String {
    match update::roll_back(exe) {
        Ok(()) => "La nouvelle version ne démarre pas : l'ancienne a été remise.".into(),
        Err(e) => format!("La nouvelle version ne démarre pas, et l'ancienne reste en .old : {e}"),
    }
}
