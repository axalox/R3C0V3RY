//! Rendu GPUI.

use std::ops::Range;
use std::sync::atomic::Ordering;

use gpui::{
    Context, ElementId, KeyDownEvent, SharedString, Stateful, Window, div, prelude::*, px,
    relative, rgb, uniform_list,
};

use crate::app::Recovery;
use crate::format;
use crate::list::{self, SortKey};
use crate::volume::Health;

pub const BACKGROUND: u32 = 0x0f1115;
pub const PANEL: u32 = 0x1a1d24;
pub const BORDER: u32 = 0x2a2f3a;
pub const TEXT: u32 = 0xe6e6e6;
pub const MUTED: u32 = 0x8b93a3;
const ACCENT: u32 = 0x2f6fed;
const WARNING: u32 = 0xe0a030;
pub const DANGER: u32 = 0xe05050;
pub const GOOD: u32 = 0x4ec27a;

const CHECK_WIDTH: f32 = 20.;
const NAME_WIDTH: f32 = 260.;
const TYPE_WIDTH: f32 = 60.;
const SIZE_WIDTH: f32 = 90.;
const DATE_WIDTH: f32 = 90.;
const HEALTH_WIDTH: f32 = 80.;
/// Demi-période du clignotement, en rafraîchissements de 150 ms.
const BLINK_TICKS: u32 = 4;

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(if active { ACCENT } else { PANEL }))
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(ACCENT)))
        .child(label.into())
}

fn cell(width: f32, text: impl Into<SharedString>) -> gpui::Div {
    div().w(px(width)).flex_none().truncate().child(text.into())
}

impl Recovery {
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let drives = self.sources.iter().enumerate().map(|(index, source)| {
            let source = source.clone();
            button(
                ("source", index),
                source.label.clone(),
                self.source.as_ref() == Some(&source),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.source = Some(source.clone());
                cx.notify();
            }))
        });
        let deep = button("deep", "Analyse approfondie (signatures)", self.deep).on_click(
            cx.listener(|this, _, _, cx| {
                this.deep = !this.deep;
                cx.notify();
            }),
        );
        let scanning = self.scanning.is_some();
        let lit = scanning && (self.ticks / BLINK_TICKS).is_multiple_of(2);
        let scan = button("scan", "Analyser", self.source.is_some() && !self.busy)
            .when(lit, |b| b.bg(rgb(GOOD)).text_color(rgb(BACKGROUND)))
            .when(!scanning, |b| {
                b.on_click(cx.listener(|this, _, _, cx| this.scan(cx)))
            });
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .children(drives)
            .child(scan)
            .when(scanning, |d| {
                d.child(
                    button("cancel", "Annuler", false)
                        .on_click(cx.listener(|this, _, _, _| this.cancel())),
                )
            })
            .child(deep)
    }

    fn filter_input(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.filter.is_empty();
        let text = if empty {
            "Rechercher : cliquez ici puis tapez un nom, un dossier, une extension…".to_string()
        } else {
            format!("{}▏", self.filter)
        };
        div()
            .id("filter")
            .track_focus(&self.focus)
            .flex_1()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .text_color(rgb(if empty { MUTED } else { TEXT }))
            .focus(|s| s.border_color(rgb(ACCENT)))
            .on_click(cx.listener(|this, _, window, cx| this.focus.focus(window, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let key = &event.keystroke;
                match key.key.as_str() {
                    "backspace" => {
                        this.filter.pop();
                    }
                    "escape" => this.filter.clear(),
                    _ if (key.modifiers.control && !key.modifiers.alt)
                        || key.modifiers.platform =>
                    {
                        return;
                    }
                    _ => match &key.key_char {
                        Some(typed) => this
                            .filter
                            .extend(typed.chars().filter(|c| !c.is_control())),
                        None => return,
                    },
                }
                this.apply_filter();
                cx.notify();
            }))
            .child(text)
    }

    fn filter_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .gap_2()
            .child(self.filter_input(cx))
            .child(
                button("restorable", "Récupérables seulement", self.restorable_only).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.restorable_only = !this.restorable_only;
                        this.apply_filter();
                        cx.notify();
                    }),
                ),
            )
            .child(
                button("all", "Tout cocher / décocher", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.toggle_all();
                        cx.notify();
                    },
                )),
            )
    }

    fn column(&self, key: SortKey, label: &str, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let arrow = match self.sort {
            Some(s) if s.key == key && s.descending => " ▼",
            Some(s) if s.key == key => " ▲",
            _ => "",
        };
        div()
            .id(("column", key as usize))
            .truncate()
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(TEXT)))
            .child(format!("{label}{arrow}"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sort_by(key);
                cx.notify();
            }))
    }

    /// En-têtes, avec la même géométrie que les lignes.
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .gap_3()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .text_color(rgb(MUTED))
            .child(cell(CHECK_WIDTH, ""))
            .child(
                self.column(SortKey::Name, "Nom", cx)
                    .w(px(NAME_WIDTH))
                    .flex_none(),
            )
            .child(self.column(SortKey::Path, "Chemin", cx).flex_1())
            .child(
                self.column(SortKey::Type, "Type", cx)
                    .w(px(TYPE_WIDTH))
                    .flex_none(),
            )
            .child(
                self.column(SortKey::Size, "Taille", cx)
                    .w(px(SIZE_WIDTH))
                    .flex_none(),
            )
            .child(
                self.column(SortKey::Modified, "Modifié", cx)
                    .w(px(DATE_WIDTH))
                    .flex_none(),
            )
            .child(
                self.column(SortKey::Health, "État", cx)
                    .w(px(HEALTH_WIDTH))
                    .flex_none(),
            )
    }

    fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<Stateful<gpui::Div>> {
        range
            .filter_map(|row| {
                let index = *self.visible.get(row)?;
                let entry = self.entries.get(index)?;
                let checked = self.selected.contains(&index);
                let color = match entry.health {
                    Health::Good => GOOD,
                    Health::Partial | Health::Uncertain => WARNING,
                    Health::Overwritten | Health::Unsupported => DANGER,
                };
                Some(
                    div()
                        .id(("row", index))
                        .w_full()
                        .flex()
                        .gap_3()
                        .px_3()
                        .h(px(26.))
                        .items_center()
                        .cursor_pointer()
                        .when(checked, |d| d.bg(rgb(0x1e2b4a)))
                        .hover(|s| s.bg(rgb(BORDER)))
                        .child(cell(CHECK_WIDTH, if checked { "☑" } else { "☐" }))
                        .child(cell(NAME_WIDTH, entry.name.clone()))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(rgb(MUTED))
                                .child(entry.path.clone()),
                        )
                        .child(cell(TYPE_WIDTH, list::extension(&entry.name)))
                        .child(cell(SIZE_WIDTH, format::size(entry.content.size())))
                        .child(cell(DATE_WIDTH, format::date(entry.modified)))
                        .child(cell(HEALTH_WIDTH, entry.health.label()).text_color(rgb(color)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle(index);
                            cx.notify();
                        })),
                )
            })
            .collect()
    }

    /// Avancement de la phase en cours, pendant l'analyse.
    fn progress_bar(&self) -> Option<impl IntoElement> {
        let p = self.scanning.as_ref()?;
        let total = p.total.load(Ordering::Relaxed).max(1);
        let fraction = (p.done.load(Ordering::Relaxed) as f32 / total as f32).min(1.);
        let done = div()
            .h_full()
            .w(relative(fraction))
            .rounded_md()
            .bg(rgb(GOOD));
        Some(
            div()
                .w_full()
                .h(px(8.))
                .flex_none()
                .rounded_md()
                .bg(rgb(BORDER))
                .child(done),
        )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let status = match &self.scanning {
            Some(p) => {
                let total = p.total.load(Ordering::Relaxed);
                let done = p.done.load(Ordering::Relaxed);
                let percent = (done * 100).checked_div(total).unwrap_or(0);
                let phase = if p.in_deep.load(Ordering::Relaxed) {
                    "signatures"
                } else {
                    "fichiers supprimés"
                };
                format!("{} {phase} {percent} %", self.status)
            }
            None => self.status.clone(),
        };
        let ready = !self.busy && !self.selected.is_empty();
        div()
            .flex()
            .gap_3()
            .items_center()
            .child(div().flex_1().child(status))
            .when(self.needs_admin, |d| {
                d.child(
                    button("admin", "Relancer en administrateur", true)
                        .on_click(cx.listener(|this, _, _, cx| this.elevate(cx))),
                )
            })
            .child(
                button(
                    "restore",
                    format!("Restaurer ({})", self.selected.len()),
                    ready,
                )
                .on_click(cx.listener(|this, _, _, cx| this.restore(cx))),
            )
    }
}

impl Render for Recovery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "files",
            self.visible.len(),
            cx.processor(|this, range, _, cx| this.rows(range, cx)),
        )
        .size_full();
        if self.confirming {
            return self.confirmation(cx);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(self.toolbar(cx))
            .child(self.destroy_bar(cx))
            .child(div().text_color(rgb(MUTED)).child(
                "Analyse et restauration en lecture seule. Sur un SSD (TRIM), un fichier « Bon » peut tout de même être vide : \
                 vérifiez chaque fichier restauré.",
            ))
            .child(self.filter_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .flex_col()
                    .child(self.header(cx))
                    .child(div().flex_1().min_h_0().child(list)),
            )
            .children(self.progress_bar())
            .child(self.footer(cx))
            .into_any_element()
    }
}
