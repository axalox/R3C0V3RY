//! Rendu GPUI.

use std::ops::Range;
use std::sync::atomic::Ordering;

use gpui::{
    Context, ElementId, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    SharedString, Stateful, Window, canvas, div, fill, point, prelude::*, px, relative, rgb, size,
    uniform_list,
};

use crate::app::Recovery;
use crate::columns::{Column, Resize};
use crate::format;
use crate::list::{self, SortKey};
use crate::preview_view;
use crate::scrollbar;
use crate::system::{Kind, Source};
use crate::volume::Health;

pub const BACKGROUND: u32 = 0x0f1115;
pub const PANEL: u32 = 0x1a1d24;
pub const BORDER: u32 = 0x2a2f3a;
pub const TEXT: u32 = 0xe6e6e6;
pub const MUTED: u32 = 0x8b93a3;
const ACCENT: u32 = 0x2f6fed;
/// Fond d'une ligne ou d'une option cochée.
const SELECTED: u32 = 0x1e2b4a;
const WARNING: u32 = 0xe0a030;
pub const DANGER: u32 = 0xe05050;
pub const GOOD: u32 = 0x4ec27a;

const CHECK_WIDTH: f32 = 20.;
/// Espace entre deux colonnes : c'est là qu'on saisit la bordure.
const GAP: f32 = 12.;
const BAR_WIDTH: f32 = 12.;
/// Largeur de fenêtre qui n'est ni aux colonnes redimensionnables ni à « Chemin » :
/// marges, bordures, case à cocher et six espaces.
const FIXED_WIDTH: f32 = 50. + CHECK_WIDTH + 6. * GAP + BAR_WIDTH;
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

/// Boutons d'analyse : plus grands, en gras, à contour coloré.
fn large(id: &'static str, label: impl Into<SharedString>, active: bool) -> Stateful<gpui::Div> {
    button(id, label, active)
        .px_5()
        .py_2()
        .border_2()
        .border_color(rgb(ACCENT))
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
}

fn check_label(checked: bool, label: &str) -> String {
    format!("{} {label}", if checked { "☑" } else { "☐" })
}

/// Place pour les colonnes redimensionnables et « Chemin ».
fn room(window: &Window, panel: f32) -> f32 {
    f32::from(window.viewport_size().width) - FIXED_WIDTH - panel
}

impl Recovery {
    /// Une ligne de boutons de sources, avec son intitulé.
    fn sources_row(
        &self,
        title: &'static str,
        shown: fn(&Source) -> bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let buttons: Vec<_> = self
            .sources
            .iter()
            .enumerate()
            .filter(|(_, source)| shown(source))
            .map(|(index, source)| {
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
            })
            .collect();
        (!buttons.is_empty()).then(|| {
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .py_1()
                        .text_color(rgb(MUTED))
                        .child(title),
                )
                .child(div().flex_1().flex().flex_wrap().gap_2().children(buttons))
        })
    }

    fn scan_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scanning = self.scanning.is_some();
        let lit = scanning && (self.ticks / BLINK_TICKS).is_multiple_of(2);
        let ready = self.source.is_some() && !self.busy;
        // Plein quand on peut lancer, simple contour sinon ; clignote pendant le scan.
        let scan = large("scan", "▶  Analyser", ready)
            .px_8()
            .when(!ready, |b| b.text_color(rgb(MUTED)))
            .when(scanning, |b| {
                b.border_color(rgb(GOOD)).text_color(rgb(TEXT))
            })
            .when(lit, |b| b.bg(rgb(GOOD)).text_color(rgb(BACKGROUND)))
            .when(!scanning, |b| {
                b.on_click(cx.listener(|this, _, _, cx| this.scan(cx)))
            });
        let deep = large(
            "deep",
            check_label(self.deep, "Analyse approfondie (signatures)"),
            false,
        )
        .when(self.deep, |b| b.bg(rgb(SELECTED)))
        .on_click(cx.listener(|this, _, _, cx| {
            this.deep = !this.deep;
            cx.notify();
        }));
        div()
            .flex()
            .flex_wrap()
            .gap_3()
            .py_1()
            .items_center()
            .child(scan)
            .when(scanning, |d| {
                d.child(
                    large("cancel", "Annuler", false)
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
            .min_w(px(320.))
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
            .flex_wrap()
            .gap_2()
            .child(self.filter_input(cx))
            .child(
                button("preview", check_label(self.panel.open, "Aperçu"), false)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx))),
            )
            .child(
                button(
                    "restorable",
                    check_label(self.restorable_only, "Récupérables seulement"),
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.restorable_only = !this.restorable_only;
                    this.apply_filter();
                    cx.notify();
                })),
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

    /// Bordure qu'on tire pour redimensionner `column`.
    fn handle(&self, column: Column, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let group = SharedString::from(format!("edge-{}", column as usize));
        div()
            .id(("edge", column as usize))
            .group(group.clone())
            .w(px(GAP))
            .flex_none()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .child(
                div()
                    .w(px(2.))
                    .h_full()
                    .bg(rgb(BORDER))
                    .group_hover(group, |s| s.bg(rgb(ACCENT))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.resizing = Some(Resize {
                        column,
                        start_x: f32::from(event.position.x),
                        start: this.shown,
                    });
                }),
            )
    }

    /// Hauteur visible, défilement maximal, défilement actuel et haut de la liste.
    fn scroll_state(&self) -> (f32, f32, f32, f32) {
        let state = self.scroll.0.borrow();
        let handle = &state.base_handle;
        (
            f32::from(handle.bounds().size.height),
            f32::from(handle.max_offset().y),
            -f32::from(handle.offset().y),
            f32::from(handle.bounds().origin.y),
        )
    }

    fn scroll_to(&mut self, mouse: f32, grab: f32, cx: &mut Context<Self>) {
        let (track, max, _, top) = self.scroll_state();
        let target = scrollbar::scroll_for(mouse - top - grab, track, max);
        let state = self.scroll.0.borrow();
        let x = state.base_handle.offset().x;
        state.base_handle.set_offset(point(x, px(-target)));
        cx.notify();
    }

    /// Curseur saisi à l'endroit cliqué ; ailleurs, il vient se centrer là.
    fn grab_scrollbar(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let (track, max, scroll, top) = self.scroll_state();
        let Some((thumb_top, height)) = scrollbar::thumb(track, max, scroll) else {
            return;
        };
        let mouse = f32::from(event.position.y);
        let inside = mouse - top - thumb_top;
        let grab = if (0. ..=height).contains(&inside) {
            inside
        } else {
            height / 2.
        };
        self.scrolling = Some(grab);
        self.scroll_to(mouse, grab, cx);
    }

    fn scrollbar(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let handle = self.scroll.clone();
        let held = self.scrolling.is_some();
        // Dessiné après la liste : les mesures sont celles de cette image.
        let thumb = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let state = handle.0.borrow();
                let list = &state.base_handle;
                let Some((top, height)) = scrollbar::thumb(
                    f32::from(bounds.size.height),
                    f32::from(list.max_offset().y),
                    -f32::from(list.offset().y),
                ) else {
                    return;
                };
                let area = gpui::Bounds::new(
                    bounds.origin + point(px(2.), px(top)),
                    size(bounds.size.width - px(4.), px(height)),
                );
                let color = rgb(if held { ACCENT } else { MUTED });
                window.paint_quad(fill(area, color).corner_radii(px(4.)));
            },
        )
        .size_full();
        div()
            .id("scrollbar")
            .w(px(BAR_WIDTH))
            .h_full()
            .flex_none()
            .bg(rgb(PANEL))
            .child(thumb)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, _, cx| this.grab_scrollbar(event, cx)),
            )
    }

    fn drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(grab) = self.scrolling {
            if event.pressed_button == Some(MouseButton::Left) {
                self.scroll_to(f32::from(event.position.y), grab, cx);
            } else {
                self.scrolling = None;
                cx.notify();
            }
            return;
        }
        let Some(resize) = self.resizing else { return };
        // Bouton relâché hors de la fenêtre.
        if event.pressed_button != Some(MouseButton::Left) {
            self.resizing = None;
            return;
        }
        let room = room(window, preview_view::width(&self.panel));
        let dx = f32::from(event.position.x) - resize.start_x;
        self.widths = resize.start.dragged(resize.column, dx, room);
        cx.notify();
    }

    fn sized(
        &self,
        key: SortKey,
        label: &str,
        column: Column,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        self.column(key, label, cx)
            .w(px(self.shown.get(column)))
            .flex_none()
    }

    /// En-têtes, avec la même géométrie que les lignes.
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .text_color(rgb(MUTED))
            .child(cell(CHECK_WIDTH, ""))
            .child(div().w(px(GAP)).flex_none())
            .child(self.sized(SortKey::Name, "Nom", Column::Name, cx))
            .child(self.handle(Column::Name, cx))
            .child(self.column(SortKey::Path, "Chemin", cx).flex_1())
            .child(self.handle(Column::Type, cx))
            .child(self.sized(SortKey::Type, "Type", Column::Type, cx))
            .child(self.handle(Column::Size, cx))
            .child(self.sized(SortKey::Size, "Taille", Column::Size, cx))
            .child(self.handle(Column::Date, cx))
            .child(self.sized(SortKey::Modified, "Modifié", Column::Date, cx))
            .child(self.handle(Column::Health, cx))
            .child(self.sized(SortKey::Health, "État", Column::Health, cx))
            .child(div().w(px(BAR_WIDTH)).flex_none())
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
                        .when(checked, |d| d.bg(rgb(SELECTED)))
                        // Repère hors du flux : la ligne reste alignée.
                        .relative()
                        .when(self.panel.index() == Some(index), |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .bottom_0()
                                    .w(px(3.))
                                    .bg(rgb(ACCENT)),
                            )
                        })
                        .hover(|s| s.bg(rgb(BORDER)))
                        .child(
                            cell(CHECK_WIDTH, if checked { "☑" } else { "☐" })
                                .id("check")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle(index);
                                    cx.notify();
                                })),
                        )
                        .child(cell(self.shown.get(Column::Name), entry.name.clone()))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(rgb(MUTED))
                                .child(entry.path.clone()),
                        )
                        .child(cell(
                            self.shown.get(Column::Type),
                            list::extension(&entry.name),
                        ))
                        .child(cell(
                            self.shown.get(Column::Size),
                            format::size(entry.content.size()),
                        ))
                        .child(cell(
                            self.shown.get(Column::Date),
                            format::date(entry.modified),
                        ))
                        .child(
                            cell(self.shown.get(Column::Health), entry.health.label())
                                .text_color(rgb(color)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Panneau ouvert : la ligne montre, la case coche.
                            if this.panel.open {
                                this.show_preview(index, cx);
                            } else {
                                this.toggle(index);
                            }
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
                let phase = if p.partitions {
                    "disque"
                } else if p.in_deep.load(Ordering::Relaxed) {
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
            .child(div().flex_1().min_w(px(0.)).child(status))
            .when(self.needs_admin, |d| {
                d.child(
                    button(
                        "admin",
                        if cfg!(windows) {
                            "Relancer en administrateur"
                        } else {
                            "Lire en administrateur"
                        },
                        true,
                    )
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shown = self
            .widths
            .fitted(room(window, preview_view::width(&self.panel)));
        for picture in self.panel.take_stale() {
            // Une image non libérée resterait dans l'atlas jusqu'à la fermeture.
            let _ = window.drop_image(picture);
        }
        let list = uniform_list(
            "files",
            self.visible.len(),
            cx.processor(|this, range, _, cx| this.rows(range, cx)),
        )
        .track_scroll(&self.scroll)
        .size_full();
        if self.confirming {
            self.panel.pause();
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
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.resizing = None;
                    if this.scrolling.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .children(self.sources_row("Lecteurs", |s| s.letter.is_some(), cx))
            .children(self.sources_row(
                if cfg!(windows) {
                    "Partitions sans lettre"
                } else {
                    "Partitions et volumes"
                },
                |s| s.letter.is_none() && s.kind == Kind::Volume,
                cx,
            ))
            .children(self.sources_row("Partitions effacées", |s| s.kind == Kind::Disk, cx))
            .children(self.sources_row(
                "Partitions retrouvées",
                |s| matches!(s.kind, Kind::Lost { .. }),
                cx,
            ))
            .child(self.scan_bar(cx))
            .child(self.filter_bar(cx))
            .child(self.tools_bar(cx))
            .child(
                div().flex_1().min_h_0().flex().gap_2().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .flex_col()
                    .child(self.header(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(div().flex_1().min_w_0().h_full().child(list))
                            .child(self.scrollbar(cx)),
                    ),
                )
                .children(self.preview_panel(cx)),
            )
            .children(self.progress_bar())
            .child(self.footer(cx))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Analyse et restauration en lecture seule. Sur un SSD (TRIM), un fichier « Bon » peut tout de même être vide : \
                 vérifiez chaque fichier restauré.",
            ))
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .gap_2()
                    .items_start()
                    .child(div().flex_1().min_w(px(0.)).child(self.destroy_bar(cx)))
                    .child(self.update_button(cx)),
            )
            .into_any_element()
    }
}
