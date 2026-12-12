// SPDX-License-Identifier: GPL-3.0-only
// What Windows shows about each Super Voice executable: its icon, and the
// version resource Explorer's Details tab, Task Manager and code signing
// read. Each crate's `build.rs` brings this in with `include!` and calls
// `windows_resource`.

/// Embed `brand/icon/windows/super-voice.ico` as icon 1, which Explorer, the
/// taskbar and Alt+Tab show, and a version resource naming the product
/// "Super Voice" at the crate's version, with `description` as the file's
/// description, which Task Manager lists the process by. `manifest`, when
/// given, is embedded as the application manifest.
///
/// Only when building for Windows on Windows: the resource compiler is the
/// Windows SDK's. A check from another host (`--target
/// x86_64-pc-windows-msvc`) builds no resources, which a check does not need.
fn windows_resource(description: &str, manifest: Option<&str>) {
    let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("brand")
        .join("icon")
        .join("windows")
        .join("super-voice.ico");
    let icon = icon.to_str().expect("the repository's path is UTF-8");
    println!("cargo:rerun-if-changed={icon}");
    let for_windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let on_windows = std::env::var("HOST").is_ok_and(|host| host.contains("windows"));
    if !(for_windows && on_windows) {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(icon)
        .set("ProductName", "Super Voice")
        .set("FileDescription", description);
    if let Some(manifest) = manifest {
        resource.set_manifest(manifest);
    }
    if let Err(e) = resource.compile() {
        panic!("cannot embed the Windows resources: {e}");
    }
}
