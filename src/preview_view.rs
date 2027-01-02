//! Panneau de prévisualisation : lecture en arrière-plan et affichage.

use std::sync::Arc;

use gpui::{Context, ObjectFit, RenderImage, SharedString, div, img, prelude::*, px, rgb};
use image::Frame;

use crate::app::Recovery;
use crate::loading::load;
use crate::panel;
use crate::preview::{Kind, Picture};
use crate::view::{BORDER, MUTED, PANEL, button};

const PANEL_WIDTH: f32 = 340.;
/// Espace entre la liste et le panneau.
const PANEL_GAP: f32 = 8.;

pub type Shown = panel::Shown<Arc<RenderImage>>;
pub type Panel = panel::Panel<Arc<RenderImage>>;

/// Place prise à côté de la liste.
pub fn width(panel: &Panel) -> f32 {
    if panel.open {
        PANEL_WIDTH + PANEL_GAP
    } else {
        0.
    }
}

/// Image décodée, au format de gpui.
fn rendered(picture: Picture) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![Frame::new(picture.pixels)]))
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
                .unwrap_or_else(panel::Shown::Message)
                .map(rendered)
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
