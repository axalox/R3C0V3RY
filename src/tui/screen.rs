//! Prendre et rendre le terminal.

use std::io;

use ratatui::DefaultTerminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{EnterAlternateScreen, enable_raw_mode};

/// Une panique du fil principal rend le terminal avant d'écrire son message.
/// Celle d'un fil de travail est rattrapée : elle ne doit rien écrire, sinon
/// l'écran serait abîmé. À appeler une seule fois.
pub fn guard_panics() {
    let report = std::panic::take_hook();
    let main = std::thread::current().id();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == main {
            ratatui::restore();
            report(info);
        }
    }));
}

pub fn enter() -> io::Result<DefaultTerminal> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    let mut terminal = DefaultTerminal::new(CrosstermBackend::new(io::stdout()))?;
    terminal.clear()?;
    Ok(terminal)
}

pub fn leave() {
    ratatui::restore();
}
