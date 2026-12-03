//! Embeds the app icon into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/zipix.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        // Resource ID 1, which is also what GPUI loads for the window/taskbar icon.
        res.set_icon("assets/zipix.ico");
        res.compile().expect("embed Windows icon");
    }
}
