//! Puts `Info.plist` into the program itself. Without it macOS ends a program that runs outside
//! of a bundle as soon as it asks for the microphone.

fn main() {
    println!("cargo:rerun-if-changed=Info.plist");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let directory = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        println!(
            "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{directory}/Info.plist"
        );
    }
}
