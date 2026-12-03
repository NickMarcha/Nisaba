fn main() {
    // Declaring the app's commands makes each one a permission that
    // capabilities/default.json has to grant, instead of all of them being
    // open to every window.
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "desktop_state",
            "choose_folder",
            "open_vault",
            "retry_vault",
            "forget_vault",
            "set_upstream",
            "check_update",
            "install_update",
        ]),
    ))
    .expect("tauri build step");
}
