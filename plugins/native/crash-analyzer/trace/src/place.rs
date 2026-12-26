/// Folders of languages, systems and packages, as they stand in a path.
const SHARED: &[&str] = &[
    "/site-packages/",
    "/dist-packages/",
    "/node_modules/",
    "/.cargo/registry/",
    "/.cargo/git/",
    "/rustc/",
    "/rustlib/",
    "/go/pkg/mod/",
    "/libsanitizer/",
    "/compiler-rt/",
    "/sysdeps/",
    "/vendor/bundle/",
    "/gems/",
    "/System/Library/",
    "/Xcode.app/",
];
const SYSTEM: &[&str] = &[
    "/usr/",
    "/lib/",
    "/lib64/",
    "/opt/homebrew/",
    "/Library/Frameworks/",
    "/build/",
    "node:",
    "internal/",
    "<",
    "../sysdeps/",
    "./sysdeps/",
    "../csu/",
    "./csu/",
    "../nptl/",
    "./nptl/",
    "./stdlib/",
    "./malloc/",
    "./string/",
    "[native",
    "libc_start",
    "libfuzzer",
];
const RUNTIME: &[&str] = &[
    "runtime.",
    "testing.",
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "kotlin.",
    "scala.",
    "System.",
    "Microsoft.",
    "std::",
    "core::",
    "alloc::",
    "<alloc::",
    "<core::",
    "<std::",
    "__rust",
    "__libc_",
    "__cxa_",
    "__gnu_cxx::",
    "__asan_",
    "__interceptor_",
    "fuzzer::",
    "_start",
];

/// Whether a file belongs to the program itself, and not to a language or a package.
pub fn is_own_file(file: &str) -> bool {
    let path = file.replace('\\', "/");
    let path = path.strip_prefix("file://").unwrap_or(&path);
    let local = path.starts_with("/usr/src/app/") || path.starts_with("/usr/local/app/");
    let shared = SHARED.iter().any(|folder| path.contains(folder))
        || path.starts_with("node_modules/")
        || path.contains("/lib/python3")
        || path.to_ascii_lowercase().contains("c:/windows/");
    local || !(shared || SYSTEM.iter().any(|start| path.starts_with(start)))
}

pub fn is_own_function(function: &str) -> bool {
    !RUNTIME.iter().any(|start| function.starts_with(start))
}
