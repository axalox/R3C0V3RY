//! Filtres, analyses enregistrées et leurs actions.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{Context, PathPromptOptions, div, prelude::*, rgb};

use crate::app::Recovery;
use crate::format;
use crate::resume;
use crate::saved::{self, Saved};
use crate::system::{self, Kind};
use crate::view::{MUTED, button};

/// FILETIME actuel.
pub fn now() -> u64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    (seconds + 11_644_473_600) * 10_000_000
}

impl Recovery {
    pub fn tools_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let [category, age, size] = self.filters.labels();
        let change = |id: &'static str, label: String, apply: fn(&mut Recovery)| {
            button(id, label, false).on_click(cx.listener(move |this, _, _, cx| {
                apply(this);
                this.apply_filter();
                cx.notify();
            }))
        };
        let buttons = [
            change("category", category, |this| this.filters.next_category()),
            change("age", age, |this| this.filters.next_age()),
            change("size", size, |this| this.filters.next_size()),
        ];
        let idle = !self.busy;
        let can_save = idle && (!self.entries.is_empty() || self.has_lost());
        let count = format!(
            "{} affiché(s) sur {}",
            self.visible.len(),
            self.entries.len()
        );
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .children(buttons)
            .child(div().flex_1().text_color(rgb(MUTED)).child(count))
            .child(
                button("save", "Enregistrer l'analyse", false)
                    .when(!can_save, |b| b.text_color(rgb(MUTED)))
                    .on_click(cx.listener(|this, _, _, cx| this.save_scan(cx))),
            )
            .child(
                button("open", "Ouvrir une analyse", false)
                    .when(!idle, |b| b.text_color(rgb(MUTED)))
                    .on_click(cx.listener(|this, _, _, cx| this.open_scan(cx))),
            )
    }

    fn has_lost(&self) -> bool {
        self.sources
            .iter()
            .any(|s| matches!(s.kind, Kind::Lost { .. }))
    }

    fn save_scan(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.entries.is_empty() && !self.has_lost() {
            return;
        }
        self.busy = true;
        let scanned = self.scanned.clone();
        let lost: Vec<_> = self
            .sources
            .iter()
            .filter(|s| matches!(s.kind, Kind::Lost { .. }))
            .cloned()
            .collect();
        let entries = self.entries.clone();
        let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = std::env::var_os(variable).map_or_else(PathBuf::new, PathBuf::from);
        let prompt = cx.prompt_for_new_path(&home, Some("analyse.r3c"));
        cx.spawn(async move |this, cx| {
            let outcome = match prompt.await {
                Ok(Ok(Some(path))) => {
                    let work = cx.background_executor().spawn(async move {
                        // Écrire sur un disque à récupérer détruirait ses fichiers.
                        let folder = path.parent().unwrap_or(&path);
                        for source in scanned.iter().chain(&lost) {
                            system::check_destination(source, folder)?;
                        }
                        saved::write(&path, now(), scanned.as_ref(), &lost, &entries)?;
                        Ok::<_, io::Error>(path)
                    });
                    match work.await {
                        Ok(path) => format!(
                            "Analyse enregistrée dans {}. Elle contient les noms et le contenu \
                             des très petits fichiers.",
                            path.display()
                        ),
                        Err(e) => format!("Enregistrement impossible : {e}"),
                    }
                }
                Ok(Ok(None)) => "Enregistrement annulé.".to_string(),
                Ok(Err(e)) => format!("Choix du fichier impossible : {e}"),
                Err(e) => format!("Choix du fichier impossible : {e}"),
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

    fn open_scan(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Ouvrir".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match prompt.await {
                Ok(Ok(paths)) => Ok(paths.and_then(|p| p.into_iter().next())),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| match chosen {
                Ok(Some(path)) => this.load_scan(path, cx),
                Ok(None) => {}
                Err(e) => {
                    this.status = format!("Choix du fichier impossible : {e}");
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn load_scan(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = "Lecture de l'analyse enregistrée…".into();
        let file = path.clone();
        let work = cx.background_executor().spawn(async move {
            let saved = saved::read(&file)?;
            // Le disque est-il accessible, et est-ce le même ?
            let check = match &saved.scanned {
                Some(source) => system::open_source(source).map(drop),
                None => Ok(()),
            };
            Ok::<_, io::Error>((saved, check))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok((saved, check)) => this.show_saved(path, saved, check),
                    Err(e) => this.status = format!("Ouverture impossible : {e}"),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn show_saved(&mut self, path: PathBuf, saved: Saved, check: io::Result<()>) {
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
        self.panel.clear();
        self.entries = Arc::new(entries);
        self.loaded = Some(path);
        self.apply_filter();
    }
}
