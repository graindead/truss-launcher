// Embeds the app icon (assets/truss-launcher.ico) and version details in truss-launcher.exe, so
// Explorer, shortcuts and the taskbar show them. The window's own icon is set in main.rs.

fn main() {
    println!("cargo:rerun-if-changed=assets/truss-launcher.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/truss-launcher.ico");
    // FileVersion and ProductVersion come from Cargo.toml's version.
    res.set("ProductName", "Truss Launcher");
    res.set("FileDescription", "Truss Launcher");
    res.set("OriginalFilename", "truss-launcher.exe");
    res.set("LegalCopyright", "GPL-3.0");
    if let Err(e) = res.compile() {
        println!("cargo:warning=Couldn't embed the icon: {e}");
    }
}
