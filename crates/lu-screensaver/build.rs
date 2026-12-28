//! Windows shows the description as name of the screen saver.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/icon.ico")
        .set("ProductName", "Lu Wallpaper")
        .set("FileDescription", "Lu Wallpaper")
        // String resource 1 is the name in the settings dialog.
        .append_rc_content("STRINGTABLE\nBEGIN\n    1 \"Lu Wallpaper\"\nEND\n");
    if let Err(e) = resource.compile() {
        println!("cargo:warning=resources: {e}");
    }
}
