//! Dessin de l'écran.

use std::sync::atomic::Ordering;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use r3c0v3ry::session::WORD;
use r3c0v3ry::volume::Health;
use r3c0v3ry::{format, list, loading};

use crate::app::{Mode, Pane, SORTS, Tui};
use crate::picture;

const HELP: &str = "\
Tab            passer des lecteurs aux fichiers
↑ ↓ PgUp PgDn  se déplacer (Début, Fin)
Entrée Espace  lecteurs : analyser, choisir · fichiers : cocher
a              analyser (sur un disque : partitions effacées)
p Échap        analyse approfondie · annuler l'analyse
/              rechercher (Échap : effacer)
o              récupérables seulement
1 2 3          filtres type, date, taille
c i            trier par la colonne suivante, inverser
t              tout cocher ou décocher
v J K          aperçu, le faire défiler
l              lire ou mettre en pause un son
r              restaurer les fichiers cochés
e w            enregistrer, ouvrir une analyse
m M            marquer un fichier à détruire, retirer les marques
g              lire en administrateur
u q            mise à jour, quitter

Dans une saisie de chemin, Tab complète le nom.";

fn accent() -> Style {
    Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
}

fn muted() -> Style {
    Style::new().fg(Color::DarkGray)
}

/// Les noms et contenus viennent du disque analysé : aucun caractère de
/// contrôle ne doit atteindre le terminal.
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\t' => ' ',
            // Les marques d'orientation inverseraient le nom affiché.
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '?',
            c if c.is_control() => '?',
            c => c,
        })
        .collect()
}

/// Bordure d'un volet, accentuée s'il reçoit les touches.
fn pane(title: String, active: bool) -> Block<'static> {
    Block::new()
        .borders(Borders::ALL)
        .border_style(if active { accent() } else { muted() })
        .title(title)
}

/// Largeur à partir de laquelle l'aperçu se place à droite de la liste.
const WIDE: u16 = 120;
/// Largeur laissée au nom avant de masquer une colonne.
const NAME_MIN: usize = 24;

/// Largeurs des colonnes nom, chemin, type, taille, date et état dans `width` ;
/// 0 : colonne masquée. Les moins utiles disparaissent les premières.
fn columns(width: usize) -> [usize; 6] {
    let mut widths = [0, 0, 7, 10, 11, 12];
    let free = |w: &[usize; 6]| width.saturating_sub(4 + w.iter().sum::<usize>());
    for hidden in [2, 4, 3] {
        if free(&widths) >= NAME_MIN {
            break;
        }
        widths[hidden] = 0;
    }
    let rest = free(&widths);
    // Le chemin n'apparaît que si le nom garde sa place.
    widths[1] = if rest >= NAME_MIN + 12 {
        rest * 2 / 5
    } else {
        0
    };
    widths[0] = rest - widths[1];
    widths
}

pub fn draw(frame: &mut Frame, tui: &mut Tui) {
    if tui.mode == Mode::Destroying {
        destruction(frame, tui);
        return;
    }
    let sources = (tui.session.sources.len() as u16 + 2).clamp(3, 8);
    let [top, middle, status, keys] = Layout::vertical([
        Constraint::Length(sources),
        Constraint::Min(5),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    draw_sources(frame, tui, top);
    if tui.panel.open {
        // Côte à côte si la liste reste lisible, sinon l'un sous l'autre.
        let layout = if middle.width >= WIDE {
            Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
        } else {
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
        };
        let [files, preview] = layout.areas(middle);
        draw_files(frame, tui, files);
        draw_preview(frame, tui, preview);
    } else {
        draw_files(frame, tui, middle);
    }
    draw_status(frame, tui, status);
    let hint = match tui.mode {
        Mode::Search => "Tapez la recherche · Entrée : garder · Échap : effacer",
        _ => "? aide · a analyser · v aperçu · r restaurer · e enregistrer · q quitter",
    };
    frame.render_widget(Paragraph::new(hint).style(muted()), keys);
    draw_dialog(frame, tui);
}

fn draw_sources(frame: &mut Frame, tui: &Tui, area: Rect) {
    let rows = usize::from(area.height.saturating_sub(2));
    let first = tui.source_cursor.saturating_sub(rows.saturating_sub(1));
    let lines: Vec<Line> = tui
        .session
        .sources
        .iter()
        .enumerate()
        .skip(first)
        .take(rows)
        .map(|(at, source)| {
            let mark = if tui.is_chosen(source) { "●" } else { "○" };
            let group = if Tui::is_disk(source) {
                "partitions effacées · "
            } else {
                ""
            };
            let line = Line::from(vec![
                Span::raw(format!("{mark} ")),
                Span::styled(group, muted()),
                Span::raw(clean(&source.label)),
            ]);
            if at == tui.source_cursor && tui.pane == Pane::Sources {
                line.style(Style::new().add_modifier(Modifier::REVERSED))
            } else {
                line
            }
        })
        .collect();
    let deep = if tui.session.deep { "☑" } else { "☐" };
    let title = format!(" Lecteurs · {deep} Analyse approfondie (p) ");
    frame.render_widget(
        Paragraph::new(lines).block(pane(title, tui.pane == Pane::Sources)),
        area,
    );
}

/// `text` sur `width` colonnes exactement, coupé par « … » s'il dépasse.
fn fit(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        format!("{text}{}", " ".repeat(width - count))
    } else {
        let kept: String = text.chars().take(width.saturating_sub(1)).collect();
        format!("{kept}…")
    }
}

fn health_colour(health: Health) -> Color {
    match health {
        Health::Good => Color::Green,
        Health::Partial | Health::Uncertain => Color::Yellow,
        Health::Overwritten | Health::Unsupported => Color::Red,
    }
}

fn draw_files(frame: &mut Frame, tui: &mut Tui, area: Rect) {
    let session = &tui.session;
    let [category, age, size] = session.filters.labels();
    let only = if session.restorable_only {
        "☑"
    } else {
        "☐"
    };
    let title = format!(
        " {} affiché(s) sur {} · {} coché(s) · 1 {category} · 2 {age} · 3 {size} · o {only} \
         récupérables ",
        session.visible.len(),
        session.entries.len(),
        session.selected.len(),
    );
    let search = if session.filter.is_empty() && tui.mode != Mode::Search {
        String::new()
    } else {
        format!(" Recherche : {} ", clean(&session.filter))
    };
    let block = pane(title, tui.pane == Pane::Files).title_bottom(search);
    let inside = block.inner(area);
    frame.render_widget(block, area);

    let widths = columns(usize::from(inside.width));
    let [name, path, kind, size, modified, state] = widths;
    let header: String = SORTS
        .iter()
        .zip(widths)
        .filter(|&(_, width)| width > 0)
        .map(|((key, label), width)| {
            let arrow = match session.sort {
                Some(sort) if sort.key == *key && sort.descending => "▼",
                Some(sort) if sort.key == *key => "▲",
                _ => "",
            };
            format!("{} ", fit(&format!("{label}{arrow}"), width - 1))
        })
        .collect();
    let mut lines = vec![Line::styled(
        format!("    {header}"),
        Style::new().add_modifier(Modifier::BOLD),
    )];

    // Ne construire que les lignes visibles : la liste peut être immense.
    let rows = usize::from(inside.height.saturating_sub(1));
    if tui.cursor < tui.offset {
        tui.offset = tui.cursor;
    } else if rows > 0 && tui.cursor >= tui.offset + rows {
        tui.offset = tui.cursor + 1 - rows;
    }
    for (at, &index) in session
        .visible
        .iter()
        .enumerate()
        .skip(tui.offset)
        .take(rows)
    {
        let entry = &session.entries[index];
        let check = match (
            entry.health.is_restorable(),
            session.selected.contains(&index),
        ) {
            (false, _) => "    ",
            (true, true) => "[x] ",
            (true, false) => "[ ] ",
        };
        let date = if entry.modified == 0 {
            String::new()
        } else {
            format::date(entry.modified)
        };
        let cells = [
            (clean(&entry.name), name, Style::new()),
            (clean(&entry.path), path, muted()),
            (clean(&list::extension(&entry.name)), kind, Style::new()),
            (format::size(entry.content.size()), size, Style::new()),
            (date, modified, Style::new()),
            (
                entry.health.label().to_string(),
                state,
                Style::new().fg(health_colour(entry.health)),
            ),
        ];
        let mut spans = vec![Span::raw(check)];
        spans.extend(
            cells
                .into_iter()
                .filter(|&(_, width, _)| width > 0)
                // Un blanc sépare les colonnes, même quand le texte est coupé.
                .map(|(text, width, style)| {
                    Span::styled(format!("{} ", fit(&text, width - 1)), style)
                }),
        );
        let mut line = Line::from(spans);
        if at == tui.cursor && tui.pane == Pane::Files {
            line = line.style(Style::new().add_modifier(Modifier::REVERSED));
        }
        lines.push(line);
    }
    frame.render_widget(Paragraph::new(lines), inside);
}

fn draw_preview(frame: &mut Frame, tui: &mut Tui, area: Rect) {
    let name = tui
        .panel
        .index()
        .and_then(|i| tui.session.entries.get(i))
        .map_or_else(String::new, |e| clean(&e.name));
    let block = pane(format!(" Aperçu {name} "), false);
    let inside = block.inner(area);
    frame.render_widget(block, area);
    let text: Text = match tui.panel.shown() {
        None => Text::styled("Placez le curseur sur un fichier.", muted()),
        Some(loading::Shown::Loading) => Text::styled("Lecture…", muted()),
        Some(loading::Shown::Message(message)) => Text::styled(clean(message), muted()),
        Some(loading::Shown::Sound { note, .. }) => {
            Text::from(format!("{note}\n\nl : lire ou mettre en pause"))
        }
        Some(loading::Shown::Image { picture, note }) => {
            let colours = std::env::var("COLORTERM").unwrap_or_default();
            // La console de Windows 10 et suivants affiche les 24 bits.
            let exact = cfg!(windows) || colours.contains("truecolor") || colours.contains("24bit");
            let mut lines = picture::lines(
                picture,
                inside.width,
                inside.height.saturating_sub(1),
                exact,
            );
            lines.push(Line::styled(clean(note), muted()));
            Text::from(lines)
        }
        Some(loading::Shown::Text(text)) => {
            let width = usize::from(inside.width).max(1);
            let mut lines: Vec<String> = text
                .lines
                .iter()
                .flat_map(|l| wrap(&clean(l), width))
                .collect();
            if text.cut {
                lines.push("… (début seulement)".into());
            }
            let rows = usize::from(inside.height);
            let last = lines.len().saturating_sub(rows);
            tui.preview_scroll = tui.preview_scroll.min(last);
            if last > 0 {
                let hint = format!(
                    " J K : défiler · {} sur {} ",
                    tui.preview_scroll + rows,
                    lines.len()
                );
                let bottom = Rect {
                    y: area.bottom().saturating_sub(1),
                    height: 1,
                    ..inside
                };
                frame.render_widget(Paragraph::new(hint).style(muted()), bottom);
            }
            Text::from(
                lines
                    .into_iter()
                    .skip(tui.preview_scroll)
                    .take(rows)
                    .map(Line::raw)
                    .collect::<Vec<_>>(),
            )
        }
    };
    frame.render_widget(Paragraph::new(text), inside);
}

/// Coupe une ligne à la largeur du volet.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let characters: Vec<char> = text.chars().collect();
    if characters.is_empty() {
        return vec![String::new()];
    }
    characters
        .chunks(width)
        .map(|c| c.iter().collect())
        .collect()
}

/// La fin d'un chemin trop long, sur une seule ligne.
fn tail(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        return text.to_string();
    }
    let kept: String = text.chars().skip(count + 1 - width).collect();
    format!("…{kept}")
}

fn draw_status(frame: &mut Frame, tui: &Tui, area: Rect) {
    let session = &tui.session;
    let mut text = clean(&session.status);
    if let Some(progress) = &session.scanning {
        let done = progress.done.load(Ordering::Relaxed);
        let total = progress.total.load(Ordering::Relaxed);
        if let Some(percent) = done.saturating_mul(100).checked_div(total) {
            let phase = if progress.in_deep.load(Ordering::Relaxed) {
                "signatures"
            } else if progress.partitions {
                "partitions"
            } else {
                "analyse"
            };
            text = format!("{percent} % ({phase}) · Échap : annuler · {text}");
        } else {
            let spinner = ['|', '/', '-', '\\'][(tui.ticks / 2 % 4) as usize];
            text = format!("{spinner} · Échap : annuler · {text}");
        }
    }
    if session.needs_admin {
        text = format!("g : lire en administrateur · {text}");
    }
    let mut title = String::new();
    if !session.plan.is_empty() {
        title = format!(
            " À la fermeture : {} fichier(s) détruit(s) · M : retirer ",
            session.plan.files.len()
        );
    }
    let block = Block::new()
        .borders(Borders::TOP)
        .border_style(muted())
        .title(Line::styled(title, Style::new().fg(Color::Red)));
    frame.render_widget(
        Paragraph::new(text).wrap(Wrap { trim: true }).block(block),
        area,
    );
}

/// Fenêtre centrée par-dessus l'écran.
fn dialog(frame: &mut Frame, title: &str, text: Text, height: u16, style: Style) {
    let area = frame.area();
    let width = area.width.saturating_sub(4).min(76);
    let height = height.min(area.height);
    let place = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, place);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_style(style)
        .title(format!(" {title} "));
    frame.render_widget(
        Paragraph::new(text).wrap(Wrap { trim: false }).block(block),
        place,
    );
}

fn draw_dialog(frame: &mut Frame, tui: &Tui) {
    match &tui.mode {
        Mode::Help => {
            let height = HELP.lines().count() as u16 + 2;
            dialog(frame, "Aide", Text::from(HELP), height, accent());
        }
        Mode::Prompt { ask, text } => {
            // La fin du chemin reste visible.
            let room = usize::from(frame.area().width.saturating_sub(8).min(72));
            let skip = text.chars().count().saturating_sub(room);
            let shown: String = text.chars().skip(skip).collect();
            let body = format!("{}▏\n\nEntrée : valider · Échap : annuler", clean(&shown));
            dialog(frame, ask.title(), Text::from(body), 5, accent());
        }
        Mode::ConfirmUpdate => {
            let release = tui.release.as_ref();
            let body = format!(
                "Version {} ({} Mo).\n\nLa mise à jour écrit sur le disque de l'application : \
                 n'y touchez pas si vous voulez y récupérer des fichiers. La liste affichée \
                 sera perdue (enregistrez-la d'abord).\n\no : télécharger · autre touche : non",
                release.map_or("", |r| r.version.as_str()),
                release.map_or(0, |r| r.size >> 20),
            );
            dialog(frame, "Mise à jour", Text::from(body), 10, accent());
        }
        Mode::ConfirmOverwrite { path } => {
            let width = usize::from(frame.area().width.saturating_sub(8).min(72));
            let body = format!(
                "{}\nexiste déjà.\n\no : le remplacer · autre touche : non",
                tail(&clean(&path.display().to_string()), width)
            );
            dialog(frame, "Enregistrer", Text::from(body), 6, accent());
        }
        Mode::ConfirmDestroy { typed, scroll } => {
            let files = &tui.session.plan.files;
            let width = usize::from(frame.area().width.saturating_sub(8).min(72));
            // La saisie reste visible : seule la liste défile.
            let rows = usize::from(frame.area().height.saturating_sub(9)).clamp(1, 10);
            let first = (*scroll).min(files.len().saturating_sub(rows));
            let mut lines: Vec<Line> = files
                .iter()
                .skip(first)
                .take(rows)
                .map(|t| Line::raw(tail(&clean(&t.path.display().to_string()), width)))
                .collect();
            let count = if files.len() > rows {
                format!("{} fichiers · ↑ ↓ : défiler", files.len())
            } else {
                format!("{} fichier(s)", files.len())
            };
            lines.extend([
                Line::styled(count, muted()),
                Line::styled(
                    "Définitif. Sur SSD, clé USB ou OneDrive : copies possibles.",
                    Style::new().fg(Color::Red),
                ),
                Line::raw(format!(
                    "Tapez {WORD} puis Entrée : {}▏",
                    tail(&clean(typed), 20)
                )),
                Line::raw("Tab : quitter sans détruire · Échap : revenir"),
            ]);
            let height = lines.len() as u16 + 2;
            dialog(
                frame,
                "Détruire à la fermeture",
                Text::from(lines),
                height,
                Style::new().fg(Color::Red),
            );
        }
        Mode::Normal | Mode::Search | Mode::Destroying => {}
    }
}

fn destruction(frame: &mut Frame, tui: &Tui) {
    let report = tui.destruction.lock().expect("rapport");
    let area = frame.area();
    let rows = usize::from(area.height.saturating_sub(4));
    let first = report.lines.len().saturating_sub(rows);
    let mut lines: Vec<Line> = report.lines[first..]
        .iter()
        .map(|l| Line::raw(clean(l)))
        .collect();
    lines.push(Line::raw(""));
    lines.push(if report.finished {
        Line::styled("Terminé. Entrée : quitter.", accent())
    } else {
        let done = tui.destroy_progress.done.load(Ordering::Relaxed);
        let total = tui.destroy_progress.total.load(Ordering::Relaxed);
        Line::raw(format!(
            "Destruction en cours : {done} sur {total} · Échap : annuler"
        ))
    });
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(pane(" Destruction ".into(), true)),
        area,
    );
}
