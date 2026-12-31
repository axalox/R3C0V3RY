//! Incorpore l'icône de l'application dans l'exécutable Windows.

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Media Foundation manque aux éditions « N » : ne la charger qu'à
        // l'usage, pour que l'application démarre quand même.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
            println!("cargo:rustc-link-arg=/DELAYLOAD:mfreadwrite.dll");
            println!("cargo:rustc-link-arg=delayimp.lib");
        }
        // GPUI charge la ressource 1 pour la fenêtre et la barre des tâches.
        embed_resource::compile(
            "assets/app.rc",
            embed_resource::ParamsIncludeDirs(["assets"]),
        )
        .manifest_required()
        .expect("compilation de l'icône");
    }
}
