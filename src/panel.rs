//! Aperçu en cours : ce qui est montré, et l'abandon d'une lecture devenue
//! inutile.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::player::Player;
use crate::preview;

pub enum Shown<P> {
    Loading,
    Image { picture: P, note: String },
    Sound { player: Player, note: String },
    Text(preview::Text),
    Message(String),
}

pub struct Panel<P> {
    pub open: bool,
    /// Indice de l'entrée montrée et son aperçu.
    current: Option<(usize, Shown<P>)>,
    /// Écarte le résultat d'une lecture devenue inutile.
    request: u64,
    /// Demande d'abandon du décodage en cours.
    cancel: Arc<AtomicBool>,
    /// Images à libérer au prochain affichage.
    stale: Vec<P>,
}

impl<P> Shown<P> {
    /// Convertit l'image au format de l'interface.
    pub fn map<Q>(self, convert: impl FnOnce(P) -> Q) -> Shown<Q> {
        match self {
            Shown::Loading => Shown::Loading,
            Shown::Image { picture, note } => Shown::Image {
                picture: convert(picture),
                note,
            },
            Shown::Sound { player, note } => Shown::Sound { player, note },
            Shown::Text(text) => Shown::Text(text),
            Shown::Message(message) => Shown::Message(message),
        }
    }
}

impl<P> Default for Panel<P> {
    fn default() -> Self {
        Panel {
            open: false,
            current: None,
            request: 0,
            cancel: Arc::default(),
            stale: Vec::new(),
        }
    }
}

impl<P> Panel<P> {
    pub fn index(&self) -> Option<usize> {
        self.current.as_ref().map(|(index, _)| *index)
    }

    pub fn shown(&self) -> Option<&Shown<P>> {
        self.current.as_ref().map(|(_, shown)| shown)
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

    pub fn finish(&mut self, request: u64, shown: Shown<P>) {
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

    pub fn toggle_sound(&self) {
        if let Some(Shown::Sound { player, .. }) = self.shown() {
            player.toggle();
        }
    }

    pub fn take_stale(&mut self) -> Vec<P> {
        std::mem::take(&mut self.stale)
    }
}
