fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-env-changed=HERMES_FORK_BUILD_ID");
        println!("cargo:rerun-if-changed=packaging/pantheon.rc");
        println!("cargo:rerun-if-changed=assets/brand/pantheon-gpui.ico");
        let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
        let icon = root
            .join("assets/brand/pantheon-gpui.ico")
            .canonicalize()
            .unwrap();
        let icon = icon.to_string_lossy();
        let icon = icon
            .strip_prefix(r"\\?\")
            .unwrap_or(&icon)
            .replace('\\', "/");
        let build = std::env::var("HERMES_FORK_BUILD_ID").unwrap_or_else(|_| "0.1.0".into());
        assert!(
            build
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
            "invalid build ID"
        );
        let resource = include_str!("packaging/pantheon.rc")
            .replace("PANTHEON_ICON", &icon)
            .replace("PANTHEON_VERSION", &build);
        let output =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("pantheon.rc");
        std::fs::write(&output, resource).unwrap();
        embed_resource::compile(output, embed_resource::NONE)
            .manifest_required()
            .expect("Pantheon Windows resources");
    }
}
