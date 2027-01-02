//! R3C0V3RY dans le terminal : les mêmes fonctions que la fenêtre, sur le même
//! moteur, sans bureau ni pilote graphique.

mod app;
mod picture;
mod screen;
mod ui;

#[cfg(test)]
mod tests;

use std::io;
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyEventKind};

use app::{Action, Tui};
use r3c0v3ry::{resume, system, update};

const HELP: &str = "R3C0V3RY pour le terminal : récupération de fichiers supprimés.

usage : r3c0v3ry-tui [--help | --version]

Sans argument, ouvre l'interface en plein écran (touche ? pour l'aide).
R3C0V3RY_NO_MAJ=1 coupe la recherche de mise à jour au démarrage.";

fn main() -> io::Result<()> {
    // Le programme se remplace par le sien, jamais par la fenêtre.
    update::use_terminal_assets();
    let mut arguments = std::env::args().skip(1);
    let choices = match arguments.next().as_deref() {
        // Assistant lancé par `pkexec` : il ouvre les disques et rien d'autre.
        #[cfg(target_os = "linux")]
        Some(r3c0v3ry::access::FLAG) => {
            r3c0v3ry::access::serve();
            return Ok(());
        }
        // Mise à jour d'un paquet installé, en administrateur.
        #[cfg(target_os = "linux")]
        Some(update::INSTALL_FLAG) => std::process::exit(i32::from(!update::serve_install())),
        // Relance en administrateur : reprendre les choix faits avant.
        Some(resume::FLAG) => arguments.next().and_then(|c| resume::Resume::decode(&c)),
        Some("--version" | "-V") => {
            println!("r3c0v3ry-tui {}", update::CURRENT);
            return Ok(());
        }
        Some("--help" | "-h") => {
            println!("{HELP}");
            return Ok(());
        }
        Some(other) => {
            eprintln!("argument inconnu : {other}\n\n{HELP}");
            std::process::exit(2);
        }
        None => None,
    };
    update::clean_up();
    let mut tui = Tui::new(system::sources());
    if std::env::var_os("R3C0V3RY_NO_MAJ").is_none() {
        tui.check_update(false);
    }
    if let Some(choices) = choices {
        tui.resume(choices);
    }
    screen::guard_panics();
    let mut terminal = screen::enter()?;
    let result = run(&mut terminal, &mut tui);
    screen::leave();
    result
}

fn run(terminal: &mut ratatui::DefaultTerminal, tui: &mut Tui) -> io::Result<()> {
    loop {
        tui.tick();
        terminal.draw(|frame| ui::draw(frame, tui))?;
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        // Windows signale aussi le relâchement : chaque frappe compterait double.
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match tui.key(key) {
            Some(Action::Quit) => return Ok(()),
            // `pkexec` peut demander le mot de passe dans ce terminal : le lui
            // rendre, et ne plus lire le clavier tant qu'il n'a pas fini.
            Some(Action::Elevate) => {
                screen::leave();
                let granted = system::grant_access(&tui.resume_arguments());
                *terminal = screen::enter()?;
                if tui.elevated(granted) {
                    return Ok(());
                }
            }
            Some(Action::Update) => {
                screen::leave();
                println!("Mise à jour en cours…");
                let outcome = tui.apply_update();
                *terminal = screen::enter()?;
                tui.updated(outcome);
            }
            None => {}
        }
    }
}
