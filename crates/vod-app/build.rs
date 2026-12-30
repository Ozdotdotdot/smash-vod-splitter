fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=resources/windows/app.rc");
    println!("cargo:rerun-if-changed=../../packaging/icons/app.ico");

    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let icons_dir = std::path::Path::new("../../packaging/icons");
            embed_resource::compile(
                "resources/windows/app.rc",
                embed_resource::ParamsIncludeDirs([icons_dir]),
            )
            .manifest_optional()
            .unwrap();
        }
    }
}
