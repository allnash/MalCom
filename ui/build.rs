// On macOS, build Info.plist into the program. macOS will not let a program
// ask for the microphone unless it can show the person why it wants it, and
// that sentence comes from Info.plist. The packaged app has one beside it;
// this gives the bare program (cargo run, or started from a terminal) its own.
fn main() {
    println!("cargo:rerun-if-changed=Info.plist");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let plist = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("Info.plist");
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}", plist.display());
    }
}
