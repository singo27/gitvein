//! Build script for `gitvein-app`.
//!
//! On Windows targets, embeds `assets/icon/GitVein.ico` and `VS_VERSION_INFO`
//! into `gitvein.exe` via `embed-resource` (without defining `RT_MANIFEST`,
//! which `gpui`'s `windows-manifest` feature already provides).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_icon();
    }
}

fn embed_windows_icon() {
    use std::path::PathBuf;

    let manifest_dir = PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR should be set"),
    );
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("gitvein-app lives under <repo>/crates/gitvein-app");
    let rc_path = repo_root.join("assets").join("windows").join("gitvein.rc");
    let icon_dir = repo_root.join("assets").join("icon");
    let ico_path = icon_dir.join("GitVein.ico");

    println!("cargo:rerun-if-changed={}", rc_path.display());
    println!("cargo:rerun-if-changed={}", ico_path.display());

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let mut parts = version
        .split(['.', '-'])
        .map(|p| p.parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(1);
    let patch = parts.next().unwrap_or(0);

    let macros = [
        format!("GITVEIN_VER_MAJOR={major}"),
        format!("GITVEIN_VER_MINOR={minor}"),
        format!("GITVEIN_VER_PATCH={patch}"),
        format!("GITVEIN_VER_STR=\"{version}\""),
    ];
    let include_dirs = [icon_dir];

    embed_resource::compile(
        &rc_path,
        embed_resource::ParamsMacrosAndIncludeDirs(macros, include_dirs),
    )
    .manifest_required()
    .unwrap();
}
