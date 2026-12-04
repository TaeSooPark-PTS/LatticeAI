use super::providers::EnvLookup;

pub const MIN_CONTEXT_TOKENS: u32 = 512;

pub fn ram_default_context(ram_gb: f64) -> u32 {
    if ram_gb >= 48.0 {
        32_768
    } else if ram_gb >= 24.0 {
        16_384
    } else {
        8_192
    }
}

pub fn planned_context(provider: &str, ram_gb: f64, env: EnvLookup<'_>) -> u32 {
    let key = format!(
        "LATTICEAI_{}_CTX_SIZE",
        provider.trim().to_ascii_uppercase()
    );
    env(&key)
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|tokens| *tokens >= MIN_CONTEXT_TOKENS)
        .unwrap_or_else(|| ram_default_context(ram_gb))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_win_only_when_they_parse_to_a_usable_size() {
        let none = |_: &str| None;
        assert_eq!(planned_context("lmstudio", 64.0, &none), 32_768);
        assert_eq!(planned_context("ollama", 32.0, &none), 16_384);
        assert_eq!(planned_context("llamacpp", 8.0, &none), 8_192);
        let set = |key: &str| (key == "LATTICEAI_LMSTUDIO_CTX_SIZE").then(|| " 6144 ".to_string());
        assert_eq!(planned_context("lmstudio", 8.0, &set), 6_144);
        assert_eq!(planned_context("ollama", 8.0, &set), 8_192);
        let tiny = |_: &str| Some("16".to_string());
        assert_eq!(planned_context("llamacpp", 64.0, &tiny), 32_768);
        let junk = |_: &str| Some("lots".to_string());
        assert_eq!(planned_context("llamacpp", 24.0, &junk), 16_384);
    }
}
