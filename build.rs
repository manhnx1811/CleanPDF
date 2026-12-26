//! Embeds the icon, version and application manifest into the Windows program.
fn main() {
    println!("cargo:rerun-if-changed=assets/windows");
    println!("cargo:rerun-if-changed=packaging/CleanPDF.ico");
    let part = |name: &str| std::env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap_or_default();
    let numbers = format!("{},{},{},0", part("MAJOR"), part("MINOR"), part("PATCH"));
    let macros = [
        format!("VERSION_NUMBERS={numbers}"),
        format!("VERSION_TEXT={}", env!("CARGO_PKG_VERSION")),
    ];
    embed_resource::compile("assets/windows/cleanpdf.rc", macros)
        .manifest_required()
        .expect("Embed Windows resources");
}
