//! Windows builds get the F-corong icon and version info embedded in the exe
//! (Explorer, taskbar, Alt-Tab). Regenerate the icon with `make icons`.

fn main() {
    println!("cargo:rerun-if-changed=../../packaging/windows/funnel.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../packaging/windows/funnel.ico")
        .set("ProductName", "Funnel")
        .set("FileDescription", "Funnel — API client for gRPC, REST and WebSocket")
        .set("CompanyName", "FUNXD OFFICIAL");
    if let Err(e) = res.compile() {
        // On Windows (and CI) a missing icon is a real error; elsewhere it only
        // means the resource compiler isn't installed (e.g. a quick type-check).
        if cfg!(windows) {
            panic!("Couldn't embed the app icon: {e}");
        }
        println!("cargo:warning=Funnel.exe built without its icon: {e}");
    }
}
