use std::sync::Arc;

use image::{Rgba, RgbaImage};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;

use r3c0v3ry::preview::Picture;
use r3c0v3ry::volume::{Content, Entry, Health};
use r3c0v3ry::wipe::{self, Target};

use crate::app::{Action, Ask, Mode, Pane, Tui, complete};
use crate::{picture, ui};

fn entry(name: &str, health: Health) -> Entry {
    Entry {
        name: name.into(),
        path: "\\".into(),
        modified: 0,
        health,
        content: Content::Resident(vec![1, 2, 3]),
    }
}

fn with_files(names: &[(&str, Health)]) -> Tui {
    let mut tui = Tui::new(Vec::new());
    tui.session.entries = Arc::new(names.iter().map(|&(n, h)| entry(n, h)).collect());
    tui.session.apply_filter();
    tui.pane = Pane::Files;
    tui
}

fn press(tui: &mut Tui, code: KeyCode) -> Option<Action> {
    tui.key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn write(tui: &mut Tui, text: &str) {
    for c in text.chars() {
        press(tui, KeyCode::Char(c));
    }
}

fn screen(tui: &mut Tui) -> String {
    let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
    terminal.draw(|frame| ui::draw(frame, tui)).unwrap();
    let cells = terminal.backend().buffer().content();
    cells.iter().map(|c| c.symbol()).collect()
}

#[test]
fn space_checks_the_file_under_the_cursor() {
    let mut tui = with_files(&[("a.txt", Health::Good), ("b.txt", Health::Good)]);

    press(&mut tui, KeyCode::Char(' '));

    assert_eq!(
        tui.session.selected.iter().copied().collect::<Vec<_>>(),
        [0]
    );
    assert_eq!(tui.cursor, 1, "le curseur passe au fichier suivant");
}

#[test]
fn searching_unchecks_the_files_it_hides() {
    let mut tui = with_files(&[("rapport.txt", Health::Good), ("photo.png", Health::Good)]);
    press(&mut tui, KeyCode::Char('t'));
    assert_eq!(tui.session.selected.len(), 2);

    press(&mut tui, KeyCode::Char('/'));
    write(&mut tui, "photo");

    assert_eq!(tui.session.visible.len(), 1);
    assert_eq!(tui.session.selected.len(), 1);
}

#[test]
fn restoring_without_a_checked_file_asks_nothing() {
    let mut tui = with_files(&[("a.txt", Health::Good)]);

    press(&mut tui, KeyCode::Char('r'));

    assert_eq!(tui.mode, Mode::Normal);
    assert!(tui.session.status.contains("Cochez"));
}

#[test]
fn quitting_with_marked_files_asks_first_and_a_wrong_word_destroys_nothing() {
    let folder = std::env::temp_dir().join(format!("r3-tui-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("a-garder.txt");
    std::fs::write(&file, b"contenu").unwrap();
    let mut tui = Tui::new(Vec::new());
    press(&mut tui, KeyCode::Char('m'));
    write(&mut tui, &file.display().to_string());
    press(&mut tui, KeyCode::Enter);
    assert_eq!(tui.session.plan.files.len(), 1, "{}", tui.session.status);

    assert_eq!(press(&mut tui, KeyCode::Char('q')), None);
    write(&mut tui, "DETRUIR");
    press(&mut tui, KeyCode::Enter);

    assert!(matches!(tui.mode, Mode::ConfirmDestroy { .. }));
    assert!(file.exists());
    assert_eq!(press(&mut tui, KeyCode::Tab), Some(Action::Quit));
    assert!(file.exists(), "quitter sans détruire garde le fichier");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn quitting_without_marks_is_immediate() {
    let mut tui = Tui::new(Vec::new());

    assert_eq!(press(&mut tui, KeyCode::Char('q')), Some(Action::Quit));
}

#[test]
fn the_screen_shows_the_files_without_their_control_characters() {
    let mut tui = with_files(&[("mal\u{1b}[2Jin.txt", Health::Good)]);

    let shown = screen(&mut tui);

    assert!(shown.contains("mal?[2Jin.txt"), "{shown}");
    assert!(!shown.contains('\u{1b}'));
    assert!(shown.contains("1 affiché(s) sur 1"));
}

#[test]
fn the_help_and_every_dialog_are_drawn() {
    let mut tui = with_files(&[("a.txt", Health::Good)]);
    press(&mut tui, KeyCode::Char('?'));
    assert!(screen(&mut tui).contains("filtres type, date, taille"));
    press(&mut tui, KeyCode::Esc);
    press(&mut tui, KeyCode::Char('w'));
    assert!(screen(&mut tui).contains("Ouvrir l'analyse"));
}

#[test]
fn a_tiny_terminal_does_not_panic() {
    let mut tui = with_files(&[("a.txt", Health::Good)]);
    tui.panel.open = true;
    let mut terminal = Terminal::new(TestBackend::new(8, 4)).unwrap();

    terminal.draw(|frame| ui::draw(frame, &mut tui)).unwrap();
}

#[test]
fn a_picture_uses_two_pixels_per_character_and_keeps_its_shape() {
    let mut pixels = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 255, 255]));
    // Ligne du bas en bleu (BGRA).
    for x in 0..4 {
        pixels.put_pixel(x, 3, Rgba([255, 0, 0, 255]));
    }
    let picture = Picture {
        pixels,
        width: 4,
        height: 4,
    };

    let lines = picture::lines(&picture, 40, 10, true);

    assert_eq!((lines.len(), lines[0].spans.len()), (2, 4));
    assert_eq!(lines[0].spans[0].style.fg, Some(Color::Rgb(255, 0, 0)));
    assert_eq!(lines[1].spans[0].style.bg, Some(Color::Rgb(0, 0, 255)));
}

#[test]
fn a_path_is_completed_up_to_what_the_names_share() {
    let folder = std::env::temp_dir().join(format!("r3-complete-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("sauvegarde-a")).unwrap();
    std::fs::create_dir_all(folder.join("sauvegarde-b")).unwrap();
    let start = format!("{}{}sau", folder.display(), std::path::MAIN_SEPARATOR);

    let completed = complete(&start);

    assert!(completed.ends_with("sauvegarde-"), "{completed}");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn saving_over_a_file_asks_first() {
    let folder = std::env::temp_dir().join(format!("r3-ecrase-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("analyse.r3c");
    std::fs::write(&file, b"ancien").unwrap();
    let mut tui = with_files(&[("a.txt", Health::Good)]);
    tui.mode = Mode::Prompt {
        ask: Ask::SaveAs,
        text: file.display().to_string(),
    };

    press(&mut tui, KeyCode::Enter);
    press(&mut tui, KeyCode::Char('n'));

    assert_eq!(tui.mode, Mode::Normal);
    assert_eq!(std::fs::read(&file).unwrap(), b"ancien");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_word_to_type_stays_visible_with_many_long_paths() {
    let mut tui = Tui::new(Vec::new());
    let file = std::env::temp_dir().join(format!("r3-longs-{}", std::process::id()));
    std::fs::write(&file, b"x").unwrap();
    for i in 0..40 {
        // Seul le chemin affiché compte ici : rien n'est détruit.
        tui.session.plan.add(Target {
            path: format!("/tmp/{}/{i}", "long".repeat(40)).into(),
            ..wipe::mark(&file).unwrap()
        });
    }
    std::fs::remove_file(file).unwrap();
    press(&mut tui, KeyCode::Char('q'));

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| ui::draw(frame, &mut tui)).unwrap();
    let cells = terminal.backend().buffer().content();
    let shown: String = cells.iter().map(|c| c.symbol()).collect();

    assert!(shown.contains("Tapez DETRUIRE"), "{shown}");
    assert!(shown.contains("40 fichiers"));
}

#[test]
fn the_whole_help_fits_a_small_terminal() {
    let mut tui = Tui::new(Vec::new());
    press(&mut tui, KeyCode::Char('?'));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| ui::draw(frame, &mut tui)).unwrap();
    let cells = terminal.backend().buffer().content();
    let shown: String = cells.iter().map(|c| c.symbol()).collect();

    assert!(shown.contains("Tab complète le nom"), "{shown}");
}

#[test]
fn file_names_stay_readable_on_a_narrow_terminal_with_the_preview_open() {
    let mut tui = with_files(&[("vacances-2026.png", Health::Good)]);
    tui.panel.open = true;
    for (width, height) in [(80, 24), (130, 34)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| ui::draw(frame, &mut tui)).unwrap();
        let cells = terminal.backend().buffer().content();
        let shown: String = cells.iter().map(|c| c.symbol()).collect();

        assert!(shown.contains("vacances-2026.png"), "{width} : {shown}");
        assert!(shown.contains("Bon"), "{width} : {shown}");
    }
}
