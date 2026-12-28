//! Adds icon, version and manifest to the program.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=../../assets/app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // The setup program runs in the folder for downloads. Whatever else lies there must not
        // be loaded in place of a library of Windows.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/icon.ico")
        .set_manifest_file("../../assets/app.manifest")
        .set("ProductName", "Lu Wallpaper")
        .set("FileDescription", "Lu Wallpaper");
    if let Err(e) = resource.compile() {
        println!("cargo:warning=resources: {e}");
    }
}
