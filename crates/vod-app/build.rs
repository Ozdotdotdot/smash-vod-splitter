fn main() {
    #[cfg(target_os = "windows")]
    embed_windows_manifest();
    #[cfg(not(target_os = "windows"))]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_manifest();
    }
}

fn embed_windows_manifest() {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../packaging/windows/vod-splitter.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=vod-splitter=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=vod-splitter=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
