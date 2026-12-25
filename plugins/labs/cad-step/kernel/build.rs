//! Builds OpenCASCADE once per target folder and the small part in C++ that calls it.

/// Libraries that the shim needs, each before those that it uses itself.
const LIBRARIES: [&str; 19] = [
    "TKDESTEP",
    "TKXSBase",
    "TKDE",
    "TKFillet",
    "TKBool",
    "TKBO",
    "TKPrim",
    "TKShHealing",
    "TKTopAlgo",
    "TKGeomAlgo",
    "TKBRep",
    "TKGeomBase",
    "TKG3d",
    "TKG2d",
    "TKMath",
    "TKernel",
    "TKXCAF",
    "TKLCAF",
    "TKCDF",
];

fn main() {
    println!("cargo:rerun-if-changed=src/shim.cpp");
    println!("cargo:rerun-if-changed=build.rs");
    occt_sys::build_occt();
    let folder = occt_sys::occt_path();
    let library = |name: &&&str| {
        let own = [format!("lib{name}.a"), format!("{name}.lib")];
        own.iter()
            .any(|file| folder.join("lib").join(file).exists())
    };
    println!(
        "cargo:rustc-link-search=native={}",
        folder.join("lib").display()
    );
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include(folder.join("include"))
        .file("src/shim.cpp")
        .opt_level(2)
        .warnings(false)
        .compile("cad_shim");
    for name in LIBRARIES.iter().filter(library) {
        println!("cargo:rustc-link-lib=static={name}");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|own| own == "windows") {
        for name in ["ws2_32", "advapi32", "user32", "gdi32", "psapi"] {
            println!("cargo:rustc-link-lib={name}");
        }
    }
}
