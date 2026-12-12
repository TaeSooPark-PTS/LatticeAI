use super::*;

pub fn omlx_args(port: u16, host: &HostFacts, home: &Path, env: EnvLookup<'_>) -> Vec<String> {
    let model_size_gb = 16.1;
    let ram = host.ram_gb;
    let available = host.available_ram_gb.unwrap_or(ram * 0.75);
    let tight = ram < 32.0 || available < model_size_gb + 2.0;
    let pick = |key: &str| {
        env(key)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let guard = pick("LATTICEAI_OMLX_MEMORY_GUARD")
        .map(|value| value.to_ascii_lowercase())
        .filter(|value| matches!(value.as_str(), "off" | "safe" | "balanced" | "aggressive"))
        .unwrap_or_else(|| if tight { "safe" } else { "balanced" }.into());
    let hot = pick("LATTICEAI_OMLX_HOT_CACHE_MAX_SIZE").unwrap_or_else(|| {
        if ram < 32.0 || available < model_size_gb + 0.5 {
            "0"
        } else if tight {
            "1GB"
        } else if ram >= 48.0 {
            "4GB"
        } else {
            "2GB"
        }
        .into()
    });
    let concurrent = pick("LATTICEAI_OMLX_MAX_CONCURRENT_REQUESTS").unwrap_or_else(|| {
        if tight && ram >= 24.0 && host.available_ram_gb.is_some() {
            "1"
        } else if ram >= 48.0 {
            "4"
        } else {
            "2"
        }
        .into()
    });
    let ssd_dir = pick("LATTICEAI_OMLX_PAGED_SSD_CACHE_DIR").unwrap_or_else(|| {
        home.join(".omlx")
            .join("kv-cache")
            .to_string_lossy()
            .into_owned()
    });
    let ssd_max = pick("LATTICEAI_OMLX_PAGED_SSD_CACHE_MAX_SIZE").unwrap_or_else(|| "32GB".into());
    let blocks = pick("LATTICEAI_OMLX_INITIAL_CACHE_BLOCKS").unwrap_or_else(|| "128".into());
    [
        "serve",
        "--host",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--headless",
        "--hf-cache",
        "--memory-guard",
        &guard,
        "--hot-cache-max-size",
        &hot,
        "--paged-ssd-cache-dir",
        &ssd_dir,
        "--paged-ssd-cache-max-size",
        &ssd_max,
        "--max-concurrent-requests",
        &concurrent,
        "--initial-cache-blocks",
        &blocks,
    ]
    .iter()
    .map(|item| item.to_string())
    .collect()
}

pub(super) fn vllm_command(
    metal: Option<PathBuf>,
    binary: Option<PathBuf>,
    model_dir: Option<&Path>,
    model: &str,
) -> Result<(PathBuf, Vec<String>), ServerError> {
    let host_args = ["--host", "127.0.0.1", "--port", "8000"].map(str::to_string);
    let (program, args) = match (metal, binary, model_dir) {
        (Some(python), _, _) => (
            python,
            [
                vec![
                    "-m".into(),
                    "vllm_metal.server".into(),
                    "--model".into(),
                    model.into(),
                ],
                host_args.to_vec(),
            ]
            .concat(),
        ),
        (None, Some(binary), Some(dir)) => (
            binary,
            [
                vec![
                    "serve".into(),
                    dir.to_string_lossy().into_owned(),
                    "--served-model-name".into(),
                    model.into(),
                ],
                host_args.to_vec(),
            ]
            .concat(),
        ),
        _ => return Err(ServerError::new(500, "vLLM 모델 파일을 찾지 못했습니다.")),
    };
    Ok((program, args))
}
