//! Adds icon and version to the program.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/icon.ico")
        .set("ProductName", "Lu Wallpaper")
        .set("FileDescription", "Lu Wallpaper");
    if let Err(e) = resource.compile() {
        println!("cargo:warning=resources: {e}");
    }
}
