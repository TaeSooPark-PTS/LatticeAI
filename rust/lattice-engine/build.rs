fn main() {
    println!("cargo:rerun-if-env-changed=LATTICEAI_LLAMA_CPP_DIR");
    #[cfg(feature = "native-llama")]
    generate_native_bindings();
}

#[cfg(feature = "native-llama")]
fn generate_native_bindings() {
    use std::env;
    use std::path::PathBuf;

    let prefix = find_llama_prefix().unwrap_or_else(|| {
        panic!(
            "llama.cpp build 12977 not found; set LATTICEAI_LLAMA_CPP_DIR to a prefix with include/llama.h and lib/"
        )
    });
    let include_dir = prefix.join("include");
    let lib_dir = prefix.join("lib");
    let header = include_dir.join("llama.h");

    println!("cargo:rerun-if-changed={}", header.display());
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    if lib_dir.join("libllama.a").exists() {
        println!("cargo:rustc-link-lib=static=llama");
    } else {
        println!("cargo:rustc-link-lib=dylib=llama");
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib_dir.display());
    }

    let mut builder = bindgen::Builder::default()
        .header(header.to_string_lossy())
        .clang_arg(format!("-I{}", include_dir.display()));
    if let Ok(extra_inc) = env::var("LATTICEAI_GGML_INCLUDE_DIR") {
        if !extra_inc.trim().is_empty() {
            builder = builder.clang_arg(format!("-I{extra_inc}"));
        }
    }
    for fallback_inc in ["/opt/homebrew/include", "/usr/local/include"] {
        if std::path::Path::new(fallback_inc).join("ggml.h").is_file() {
            builder = builder.clang_arg(format!("-I{fallback_inc}"));
        }
    }
    let bindings = builder
        .allowlist_function("llama_backend_init")
        .prepend_enum_name(false)
        .parse_callbacks(Box::new(BindingNames))
        .allowlist_function("llama_model_default_params")
        .allowlist_function("llama_context_default_params")
        .allowlist_function("llama_model_load_from_file")
        .allowlist_function("llama_model_free")
        .allowlist_function("llama_init_from_model")
        .allowlist_function("llama_free")
        .allowlist_function("llama_model_get_vocab")
        .allowlist_function("llama_model_n_swa")
        .allowlist_function("llama_vocab_n_tokens")
        .allowlist_function("llama_tokenize")
        .allowlist_function("llama_token_to_piece")
        .allowlist_function("llama_vocab_is_eog")
        .allowlist_function("llama_batch_init")
        .allowlist_function("llama_batch_free")
        .allowlist_function("llama_decode")
        .allowlist_function("llama_get_logits_ith")
        .allowlist_function("llama_get_memory")
        .allowlist_function("llama_memory_seq_cp")
        .allowlist_function("llama_memory_seq_rm")
        .allowlist_function("llama_memory_seq_pos_min")
        .allowlist_function("llama_state_seq_save_file")
        .allowlist_function("llama_state_seq_load_file")
        .allowlist_function("llama_set_n_threads")
        .allowlist_type("llama_model")
        .allowlist_type("llama_context")
        .allowlist_type("llama_vocab")
        .allowlist_type("llama_memory_t")
        .allowlist_type("llama_model_params")
        .allowlist_type("llama_load_mode")
        .allowlist_type("llama_context_params")
        .allowlist_type("llama_batch")
        .allowlist_type("llama_token")
        .allowlist_type("llama_pos")
        .allowlist_type("llama_seq_id")
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .unwrap_or_else(|err| panic!("failed to generate llama.cpp bindings: {err}"));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    bindings
        .write_to_file(out_dir.join("llama_bindings.rs"))
        .unwrap_or_else(|err| panic!("failed to write llama_bindings.rs: {err}"));
}

#[cfg(feature = "native-llama")]
fn find_llama_prefix() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;

    let mut candidates = Vec::new();
    if let Ok(explicit) = std::env::var("LATTICEAI_LLAMA_CPP_DIR") {
        if !explicit.trim().is_empty() {
            candidates.push(PathBuf::from(explicit));
        }
    }
    candidates.push(PathBuf::from("/opt/homebrew/opt/llama.cpp"));
    candidates.push(PathBuf::from("/usr/local/opt/llama.cpp"));
    candidates.push(PathBuf::from("/opt/homebrew/Cellar/llama.cpp/1.1.1"));
    candidates.push(PathBuf::from("/opt/homebrew/Cellar/llama.cpp/9270"));
    candidates.push(PathBuf::from("/usr/local/Cellar/llama.cpp/9270"));

    candidates
        .into_iter()
        .find(|dir| dir.join("include/llama.h").is_file() && dir.join("lib").is_dir())
}

#[cfg(feature = "native-llama")]
#[derive(Debug)]
struct BindingNames;

#[cfg(feature = "native-llama")]
impl bindgen::callbacks::ParseCallbacks for BindingNames {
    fn item_name(&self, item: bindgen::callbacks::ItemInfo<'_>) -> Option<String> {
        if !matches!(item.kind, bindgen::callbacks::ItemKind::Type) {
            return None;
        }
        let mut name = String::new();
        for word in item.name.split('_') {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                name.push(first.to_ascii_uppercase());
                name.push_str(chars.as_str());
            }
        }
        Some(name)
    }

    fn enum_variant_behavior(
        &self,
        _: Option<&str>,
        name: &str,
        _: bindgen::callbacks::EnumVariantValue,
    ) -> Option<bindgen::callbacks::EnumVariantCustomBehavior> {
        (!matches!(
            name,
            "LLAMA_LOAD_MODE_MMAP_MLOCK"
                | "LLAMA_LOAD_MODE_MMAP"
                | "LLAMA_LOAD_MODE_MLOCK"
                | "LLAMA_LOAD_MODE_NONE"
        ))
        .then_some(bindgen::callbacks::EnumVariantCustomBehavior::Hide)
    }
}
