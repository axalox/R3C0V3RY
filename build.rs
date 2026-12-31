//! Incorpore l'icône de l'application dans l'exécutable Windows.

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // GPUI charge la ressource 1 pour la fenêtre et la barre des tâches.
        embed_resource::compile(
            "assets/app.rc",
            embed_resource::ParamsIncludeDirs(["assets"]),
        )
        .manifest_required()
        .expect("compilation de l'icône");
    }
}
