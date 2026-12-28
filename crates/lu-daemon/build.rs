//! Adds icon, version and manifest to the program.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=../../assets/app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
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
