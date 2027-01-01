//! R3C0V3RY : récupération de fichiers supprimés (NTFS, FAT, exFAT, ext et autres).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
#[path = "linux/access.rs"]
mod access;
mod app;
mod blend;
mod blender;
mod carve;
mod columns;
mod confirm;
mod craft;
mod craft_text;
#[cfg_attr(windows, path = "windows/crypto.rs")]
#[cfg_attr(target_os = "linux", path = "linux/crypto.rs")]
mod crypto;
mod destroy;
mod detect;
mod ebook;
mod entry_reader;
mod exfat;
mod ext;
mod ext_scan;
mod fat;
mod filters;
mod format;
mod formats;
mod html;
#[cfg_attr(windows, path = "windows/http.rs")]
#[cfg_attr(target_os = "linux", path = "linux/http.rs")]
mod http;
mod identity;
mod journal;
mod le;
mod list;
mod loading;
mod lost;
mod markup;
mod media;
mod mesh;
mod mobi;
mod model_scene;
mod models;
mod ntfs;
mod ntfs_scan;
mod office;
mod packed;
mod partitions;
mod pdf;
mod plan;
#[cfg_attr(windows, path = "windows/player.rs")]
#[cfg_attr(target_os = "linux", path = "linux/player.rs")]
mod player;
mod preview;
mod preview_view;
mod remnants;
mod report;
mod resume;
mod rtf;
mod saved;
mod scan;
mod scribus;
mod scrollbar;
mod signatures;
mod svg;
mod system;
mod tools_view;
#[cfg(target_os = "linux")]
#[path = "linux/topology.rs"]
mod topology;
mod update;
mod update_view;
mod view;
mod volume;
#[cfg(windows)]
#[path = "windows/winrt.rs"]
mod winrt;
mod wipe;
mod xcf;

#[cfg(test)]
mod tests;

use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

/// Plan reçu sur l'entrée standard en mode `--destroy`.
fn received_plan() -> Option<plan::Plan> {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).ok()?;
    plan::Plan::decode(&text).filter(|p| !p.is_empty())
}

fn main() {
    // Assistant lancé par `pkexec` : il ouvre les disques et rien d'autre.
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(access::FLAG) {
        return access::serve();
    }
    // Mise à jour d'un paquet installé, en administrateur.
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(update::INSTALL_FLAG) {
        std::process::exit(i32::from(!update::serve_install()));
    }
    let plan = if std::env::args().nth(1).as_deref() == Some("--destroy") {
        // Sans plan valide, ne rien faire.
        let Some(plan) = received_plan() else { return };
        Some(plan)
    } else {
        None
    };
    let mut arguments = std::env::args().skip(1);
    let choices = match (arguments.next().as_deref(), arguments.next()) {
        (Some(resume::FLAG), Some(code)) => resume::Resume::decode(&code),
        _ => None,
    };
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1100.), px(700.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("R3C0V3RY".into()),
                ..Default::default()
            }),
            // Relie la fenêtre à son entrée dans le menu (Linux).
            app_id: Some("r3c0v3ry".into()),
            ..Default::default()
        };
        match plan {
            Some(plan) => open(cx, options, |window, cx| {
                let view = cx.new(|cx| destroy::Destroyer::new(plan, cx));
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |this, _| this.allow_close())
                        .unwrap_or(true)
                });
                view
            }),
            None => open(cx, options, |window, cx| {
                let view = cx.new(app::Recovery::new);
                update::clean_up();
                if std::env::var_os("R3C0V3RY_NO_MAJ").is_none() {
                    view.update(cx, |this, cx| this.check_update(false, cx));
                }
                if let Some(choices) = choices {
                    view.update(cx, |this, cx| this.resume(choices, cx));
                }
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |this, cx| this.allow_close(cx))
                        .unwrap_or(true)
                });
                view
            }),
        }
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

fn open<V: gpui::Render>(
    cx: &mut App,
    options: WindowOptions,
    build: impl FnOnce(&mut gpui::Window, &mut App) -> gpui::Entity<V> + 'static,
) {
    let window = cx.open_window(options, build);
    cx.spawn(async move |cx| {
        if let Err(error) = window.await {
            eprintln!("impossible d'ouvrir la fenêtre : {error}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}
