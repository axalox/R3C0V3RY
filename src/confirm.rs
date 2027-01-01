//! Marquage des fichiers à détruire et confirmation à la fermeture.

use std::io::{self, Write};
use std::process::{Command, Stdio};

use gpui::{AnyElement, Context, KeyDownEvent, PathPromptOptions, div, prelude::*, rgb};

use crate::app::Recovery;
use crate::view::{BACKGROUND, BORDER, DANGER, MUTED, PANEL, TEXT, button};
use crate::wipe;

const WORD: &str = "DETRUIRE";

fn launch(input: &str) -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--destroy")
        .stdin(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdin.take().expect("entrée demandée en tube");
    pipe.write_all(input.as_bytes())
}

impl Recovery {
    /// Avec des fichiers marqués, la fermeture passe par la confirmation.
    pub fn allow_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.plan.is_empty() {
            return true;
        }
        if self.busy {
            self.status = "Attendez la fin de l'opération avant de fermer.".into();
        } else {
            self.confirming = true;
            self.typed.clear();
            self.launch_error.clear();
        }
        cx.notify();
        false
    }

    fn add_files(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Marquer pour destruction".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match prompt.await {
                Ok(Ok(paths)) => Ok(paths),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let paths = match chosen {
                Ok(Some(paths)) => paths,
                Ok(None) => return,
                Err(e) => {
                    // Échec seulement si la fenêtre est fermée.
                    let _ = this.update(cx, |this, cx| {
                        this.status = format!("Choix des fichiers impossible : {e}");
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                let mut refused = Vec::new();
                for path in paths {
                    match wipe::mark(&path) {
                        Ok(target) => this.plan.add(target),
                        Err(e) => refused.push(format!("{} : {e}", path.display())),
                    }
                }
                if let Some(first) = refused.first() {
                    this.status = format!("{} fichier(s) refusé(s), dont {first}.", refused.len());
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn destroy_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let add = button("mark", "Ajouter des fichiers à détruire", false)
            .on_click(cx.listener(|this, _, _, cx| this.add_files(cx)));
        let summary = format!("À la fermeture : {} fichier(s)", self.plan.files.len());
        div()
            .flex()
            .gap_2()
            .items_center()
            .child(add)
            .when(!self.plan.is_empty(), |d| {
                d.child(div().flex_1().text_color(rgb(DANGER)).child(summary))
                    .child(
                        button("unmark", "Retirer les marques", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.plan = Default::default();
                                cx.notify();
                            },
                        )),
                    )
            })
    }

    pub fn confirmation(&self, cx: &mut Context<Self>) -> AnyElement {
        let files = self
            .plan
            .files
            .iter()
            .map(|t| div().child(t.path.display().to_string()));
        let typed = div()
            .id("word")
            .track_focus(&self.focus)
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .focus(|s| s.border_color(rgb(DANGER)))
            .on_click(cx.listener(|this, _, window, cx| this.focus.focus(window, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let key = &event.keystroke;
                if key.key == "backspace" {
                    this.typed.pop();
                } else if let Some(text) = &key.key_char {
                    this.typed.extend(text.chars().filter(|c| !c.is_control()));
                }
                cx.notify();
            }))
            .child(format!("Cliquez ici et tapez {WORD} : {}▏", self.typed));
        let ready = self.typed.eq_ignore_ascii_case(WORD);
        let destroy = button("destroy", "Détruire et fermer", false)
            .when(ready, |b| b.bg(rgb(DANGER)))
            .when(!ready, |b| b.text_color(rgb(MUTED)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !ready {
                    return;
                }
                match launch(&this.plan.encode()) {
                    Ok(()) => cx.quit(),
                    Err(e) => {
                        this.launch_error = format!("Destruction impossible à lancer : {e}");
                    }
                }
                cx.notify();
            }));
        let keep = button("keep", "Fermer sans détruire", false)
            .on_click(cx.listener(|_, _, _, cx| cx.quit()));
        let back = button("back", "Revenir", true).on_click(cx.listener(|this, _, _, cx| {
            this.confirming = false;
            cx.notify();
        }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_sm()
            .child("Détruire définitivement avant de fermer ? Aucun retour en arrière possible.")
            .child(
                div()
                    .id("doomed")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(files),
            )
            .child(div().text_color(rgb(MUTED)).child(if cfg!(windows) {
                "Sur SSD ou clé USB, l'effacement physique n'est pas garanti. Des copies \
                     peuvent subsister (OneDrive, points de restauration, sauvegardes). Les noms \
                     des fichiers peuvent rester lisibles."
            } else {
                "Sur SSD ou clé USB, l'effacement physique n'est pas garanti. Des copies \
                     peuvent subsister (synchronisation, instantanés, sauvegardes). Les noms des \
                     fichiers peuvent rester lisibles."
            }))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child(self.launch_error.clone()),
            )
            .child(typed)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .justify_end()
                    .child(back)
                    .child(keep)
                    .child(destroy),
            )
            .into_any_element()
    }
}
