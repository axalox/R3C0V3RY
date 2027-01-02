//! Filtres, analyses enregistrées et leurs actions.

use std::io;
use std::path::PathBuf;

use gpui::{Context, PathPromptOptions, div, prelude::*, rgb};

use crate::app::Recovery;
use crate::saved::Saved;
use crate::session;
use crate::view::{MUTED, button};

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
        let can_save = self.can_save();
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

    fn save_scan(&mut self, cx: &mut Context<Self>) {
        if !self.can_save() {
            return;
        }
        self.busy = true;
        let job = self.save_job();
        let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = std::env::var_os(variable).map_or_else(PathBuf::new, PathBuf::from);
        let prompt = cx.prompt_for_new_path(&home, Some("analyse.r3c"));
        cx.spawn(async move |this, cx| {
            let outcome = match prompt.await {
                Ok(Ok(Some(path))) => {
                    let work = cx.background_executor().spawn(async move {
                        job.write(&path)?;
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
        let work = cx
            .background_executor()
            .spawn(async move { session::read_saved(&file) });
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
        self.panel.clear();
        self.session.show_saved(path, saved, check);
    }
}
