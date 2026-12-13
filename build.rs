//! Embeds version information in networkquality.exe (Properties → Details,
//! Task Manager).

fn main() {
    // The resources come from Cargo.toml alone. Without these lines, cargo
    // would rerun this script whenever any file changes.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");

    // Needs the resource compiler from the Windows SDK, which MSVC builds
    // already require. Other targets build without the resources.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set(
            "FileDescription",
            "networkquality - responsiveness and bufferbloat test",
        )
        .set("ProductName", "networkquality")
        .set("InternalName", "networkquality")
        .set("OriginalFilename", "networkquality.exe")
        .set(
            "LegalCopyright",
            "Copyright (c) 2026 Metin Ata YETER. MIT License.",
        );
    if let Err(e) = resource.compile() {
        panic!("failed to embed Windows resources: {e}");
    }
}
