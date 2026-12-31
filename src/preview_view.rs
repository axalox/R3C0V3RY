//! Panneau de prévisualisation : lecture en arrière-plan et affichage.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Context, ObjectFit, RenderImage, SharedString, div, img, prelude::*, px, rgb};

use crate::app::Recovery;
use crate::loading::load;
use crate::player::Player;
use crate::preview::{self, Kind};
use crate::view::{BORDER, MUTED, PANEL, button};

const PANEL_WIDTH: f32 = 340.;
/// Espace entre la liste et le panneau.
const PANEL_GAP: f32 = 8.;

pub enum Shown {
    Loading,
    Image {
        picture: Arc<RenderImage>,
        note: String,
    },
    Sound {
        player: Player,
        note: String,
    },
    Text(preview::Text),
    Message(String),
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    /// Indice de l'entrée montrée et son aperçu.
    current: Option<(usize, Shown)>,
    /// Écarte le résultat d'une lecture devenue inutile.
    request: u64,
    /// Demande d'abandon du décodage en cours.
    cancel: Arc<AtomicBool>,
    /// Images à libérer au prochain affichage.
    stale: Vec<Arc<RenderImage>>,
}

impl Panel {
    pub fn index(&self) -> Option<usize> {
        self.current.as_ref().map(|(index, _)| *index)
    }

    pub fn shown(&self) -> Option<&Shown> {
        self.current.as_ref().map(|(_, shown)| shown)
    }

    /// Place prise à côté de la liste.
    pub fn width(&self) -> f32 {
        if self.open {
            PANEL_WIDTH + PANEL_GAP
        } else {
            0.
        }
    }

    pub fn clear(&mut self) {
        self.request += 1;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        if let Some((_, Shown::Image { picture, .. })) = self.current.take() {
            self.stale.push(picture);
        }
    }

    /// Commence l'aperçu de `index` ; rend le numéro de la demande.
    pub fn start(&mut self, index: usize) -> u64 {
        self.clear();
        self.current = Some((index, Shown::Loading));
        self.request
    }

    /// Drapeau levé dès que l'aperçu demandé ne sert plus.
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    pub fn finish(&mut self, request: u64, shown: Shown) {
        if request == self.request
            && let Some((_, current)) = &mut self.current
        {
            *current = shown;
        }
    }

    /// Coupe le son sans oublier l'aperçu.
    pub fn pause(&self) {
        if let Some(Shown::Sound { player, .. }) = self.shown() {
            player.pause();
        }
    }

    fn toggle_sound(&self) {
        if let Some(Shown::Sound { player, .. }) = self.shown() {
            player.toggle();
        }
    }

    pub fn take_stale(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.stale)
    }
}

impl Recovery {
    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.panel.open = !self.panel.open;
        if !self.panel.open {
            self.panel.clear();
        }
        cx.notify();
    }

    pub fn show_preview(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.panel.index() == Some(index) {
            return;
        }
        let (Some(source), Some(entry)) = (self.scanned.clone(), self.entries.get(index)) else {
            return;
        };
        let entry = entry.clone();
        let request = self.panel.start(index);
        let cancel = self.panel.cancel_flag();
        let Some(kind) = Kind::of(&entry.name) else {
            let message = "Aperçu non disponible pour ce type de fichier.";
            self.panel.finish(request, Shown::Message(message.into()));
            return;
        };
        let work = cx.background_executor().spawn(async move {
            // Un décodeur qui panique sur des données abîmées ne doit pas
            // emporter l'application.
            std::panic::catch_unwind(|| load(&source, &entry, kind, &cancel))
                .unwrap_or_else(|_| Err("Contenu illisible.".into()))
                .unwrap_or_else(Shown::Message)
        });
        cx.spawn(async move |this, cx| {
            let shown = work.await;
            // Échec seulement si la fenêtre est fermée : rien à afficher.
            let _ = this.update(cx, |this, cx| {
                this.panel.finish(request, shown);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn preview_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.panel.open {
            return None;
        }
        let name = self
            .panel
            .index()
            .and_then(|i| self.entries.get(i))
            .map(|e| SharedString::from(e.name.clone()));
        let muted = |text: String| div().text_color(rgb(MUTED)).child(text);
        let body = match self.panel.shown() {
            None => muted("Cliquez un fichier pour le prévisualiser.".into()),
            Some(Shown::Loading) => muted("Lecture…".into()),
            Some(Shown::Message(message)) => muted(message.clone()),
            Some(Shown::Sound { note, .. }) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(muted(note.clone()))
                .child(
                    button("play", "Lire / Pause", true)
                        .on_click(cx.listener(|this, _, _, _| this.panel.toggle_sound())),
                ),
            Some(Shown::Image { picture, note }) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    // Hors du flux : l'image ne doit pas imposer sa hauteur.
                    div().flex_1().min_h_0().relative().child(
                        img(picture.clone())
                            .absolute()
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
                )
                .child(muted(note.clone())),
            Some(Shown::Text(text)) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .id(("preview-text", self.panel.index().unwrap_or(0)))
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .font_family("Consolas")
                        .text_xs()
                        .children(text.lines.iter().map(|line| {
                            // Une ligne vide garderait une hauteur nulle.
                            let line = if line.is_empty() { " " } else { line };
                            div().child(line.to_string())
                        })),
                )
                .children(text.cut.then(|| muted("Aperçu partiel.".into()))),
        };
        Some(
            div()
                .w(px(PANEL_WIDTH))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .children(name.map(|n| div().truncate().child(n)))
                .child(body),
        )
    }
}
