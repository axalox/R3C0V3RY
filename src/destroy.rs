//! Mode `--destroy` : exécute le plan reçu et affiche le résultat.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Context, Window, div, prelude::*, px, relative, rgb};

use crate::app::Progress;
use crate::plan::Plan;
use crate::view::{BACKGROUND, BORDER, GOOD, MUTED, TEXT, button};
use crate::wipe::{self, Outcome};

#[derive(Default)]
struct Report {
    lines: Vec<String>,
    finished: bool,
}

pub struct Destroyer {
    progress: Arc<Progress>,
    report: Arc<Mutex<Report>>,
}

fn add(report: &Mutex<Report>, line: String) {
    report.lock().expect("rapport").lines.push(line);
}

fn run(plan: Plan, progress: &Progress, report: &Mutex<Report>) {
    progress
        .total
        .store(plan.files.len() as u64, Ordering::Relaxed);
    for (done, target) in plan.files.iter().enumerate() {
        progress.done.store(done as u64, Ordering::Relaxed);
        if progress.cancel.load(Ordering::Relaxed) {
            add(
                report,
                "Annulé : les fichiers restants sont conservés.".into(),
            );
            break;
        }
        let path = target.path.display();
        add(
            report,
            match wipe::destroy(target) {
                Ok(Outcome::Destroyed) => format!("Détruit : {path}"),
                Ok(Outcome::BestEffort) => {
                    format!("Supprimé au mieux (compressé, creux ou chiffré) : {path}")
                }
                Err(e) => format!("NON détruit : {path} ({e})"),
            },
        );
    }
    report.lock().expect("rapport").finished = true;
}

impl Destroyer {
    pub fn new(plan: Plan, cx: &mut Context<Self>) -> Self {
        let progress = Arc::new(Progress::default());
        let report = Arc::new(Mutex::new(Report::default()));
        let (shared_progress, shared_report) = (progress.clone(), report.clone());
        cx.background_executor()
            .spawn(async move { run(plan, &shared_progress, &shared_report) })
            .detach();
        let watched = report.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let finished = watched.lock().expect("rapport").finished;
                if this.update(cx, |_, cx| cx.notify()).is_err() || finished {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
            }
        })
        .detach();
        Destroyer { progress, report }
    }

    /// Fermer en cours de route annule proprement au lieu de couper une écriture.
    pub fn allow_close(&mut self) -> bool {
        let finished = self.report.lock().expect("rapport").finished;
        if !finished {
            self.progress.cancel.store(true, Ordering::Relaxed);
        }
        finished
    }
}

impl Render for Destroyer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let report = self.report.lock().expect("rapport");
        let fraction = if report.finished {
            1.
        } else {
            let done = self.progress.done.load(Ordering::Relaxed);
            let total = self.progress.total.load(Ordering::Relaxed).max(1);
            (done as f32 / total as f32).min(1.)
        };
        let bar = div()
            .w_full()
            .h(px(8.))
            .flex_none()
            .bg(rgb(BORDER))
            .child(div().h_full().w(relative(fraction)).bg(rgb(GOOD)));
        let action = if report.finished {
            button("close", "Fermer", true).on_click(cx.listener(|_, _, _, cx| cx.quit()))
        } else {
            button("stop", "Annuler", false).on_click(cx.listener(|this, _, _, _| {
                this.progress.cancel.store(true, Ordering::Relaxed);
            }))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(if report.finished {
                "Destruction terminée."
            } else {
                "Destruction en cours, ne débranchez rien."
            })
            .child(
                div()
                    .id("report")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_color(rgb(MUTED))
                    .children(report.lines.iter().map(|line| div().child(line.clone()))),
            )
            .child(bar)
            .child(div().flex().justify_end().child(action))
    }
}
