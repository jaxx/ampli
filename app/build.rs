//! Gives the Windows executable its icon and version details (shown by Explorer, shortcuts and
//! the taskbar). The icon is generated; see `assets/icons/` and the `write_icons` example.

fn main() {
    println!("cargo::rerun-if-changed=../assets/icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("../assets/icons/icon.ico")
            .set("ProductName", "ampli")
            .set("FileDescription", "ampli music player");
        if let Err(e) = resource.compile() {
            // Without the Windows resource compiler the exe still works, just with no icon.
            println!("cargo::warning=no icon in ampli.exe: {e}");
        }
    }
}
