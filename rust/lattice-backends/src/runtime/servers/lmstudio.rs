use super::*;

pub fn lmstudio_native_base(env: EnvLookup<'_>) -> String {
    let base = endpoint("lmstudio", env, None)
        .map(|endpoint| endpoint.base_url)
        .unwrap_or_else(|| "http://localhost:1234/v1".into());
    base.strip_suffix("/v1").map(str::to_string).unwrap_or(base)
}

pub(super) fn lmstudio_auth(env: EnvLookup<'_>) -> String {
    format!(
        "Bearer {}",
        env("LMSTUDIO_API_KEY")
            .filter(|key| !key.is_empty())
            .unwrap_or_else(|| "lmstudio".into())
    )
}

fn candidate_keys(model: &str) -> Vec<String> {
    let raw = model.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    let slug = raw
        .rsplit('/')
        .next()
        .unwrap_or(raw)
        .to_ascii_lowercase()
        .replace("-gguf", "")
        .replace("-awq", "");
    let parts: Vec<&str> = slug.split('-').filter(|part| !part.is_empty()).collect();
    let mut out = vec![raw.to_ascii_lowercase(), slug.clone()];
    if !parts.is_empty() {
        out.push(parts[..parts.len().min(4)].join("-"));
    }
    let mut seen = Vec::new();
    for item in out {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    seen
}

pub fn find_lmstudio_key(model: &str, models: &[Value]) -> Option<String> {
    let keys = candidate_keys(model);
    let mut exact = None;
    let mut fuzzy = None;
    for item in models {
        let key = item
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let display = item
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let lowered = key.to_ascii_lowercase();
        if keys.contains(&lowered) {
            exact.get_or_insert(key);
            continue;
        }
        if keys.iter().any(|candidate| {
            !candidate.is_empty()
                && (lowered.contains(candidate.as_str()) || display.contains(candidate.as_str()))
        }) {
            fuzzy.get_or_insert(key);
        }
    }
    exact.or(fuzzy)
}

pub(super) type LmStudioCache = Arc<Mutex<Option<(Instant, Vec<Value>)>>>;
