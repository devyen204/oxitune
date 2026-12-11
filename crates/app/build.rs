//! Gives the Windows executable its icon.

fn main() {
    println!("cargo:rerun-if-changed=../../packaging/oxitune.ico");
    // The target, not the machine doing the build.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("../../packaging/oxitune.ico")
            .compile()
            .expect("could not embed the application icon");
    }
}
