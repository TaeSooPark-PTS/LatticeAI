use serde_json::{json, Value};

use super::catalog::{self, LOCAL_SERVER_PROVIDERS};

pub type EnvLookup<'a> = &'a (dyn Fn(&str) -> Option<String> + Send + Sync);

pub const DEFAULT_OPENAI_BASE: &str = "https://api.openai.com/v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    pub fn is_mlx(&self) -> bool {
        matches!(self.provider.as_str(), "local_mlx" | "mlx" | "huggingface")
    }

    pub fn load_id(&self) -> String {
        if self.is_mlx() {
            self.model.clone()
        } else {
            format!("{}:{}", self.provider, self.model)
        }
    }
}

pub fn parse_model_ref(model_id: &str) -> ModelRef {
    let model_id = model_id.trim();
    if let Some(rest) = model_id.strip_prefix("cloud:") {
        if let Some((provider, model)) = rest.split_once(':') {
            return ModelRef {
                provider: provider.to_string(),
                model: model.to_string(),
            };
        }
    }
    if let Some((provider, model)) = model_id.split_once(':') {
        if catalog::providers().contains_key(provider) {
            return ModelRef {
                provider: provider.to_string(),
                model: model.to_string(),
            };
        }
        if matches!(provider, "local_mlx" | "mlx") {
            return ModelRef {
                provider: "local_mlx".into(),
                model: model.to_string(),
            };
        }
    }
    ModelRef {
        provider: "local_mlx".into(),
        model: model_id.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub provider: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub local_server: bool,
}

impl Endpoint {
    /// Whether the model answers on this machine.
    pub fn is_on_this_machine(&self) -> bool {
        self.local_server && is_on_this_device(&self.base_url)
    }
}

fn is_on_this_device(url: &str) -> bool {
    let Ok(url) = lattice_egress::Url::parse(url) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare == "localhost"
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn config_str<'a>(config: &'a Value, key: &str) -> Option<&'a str> {
    config
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

pub fn endpoint(provider: &str, env: EnvLookup<'_>, user_key: Option<&str>) -> Option<Endpoint> {
    let config = catalog::providers().get(provider)?;
    let base_url = config_str(config, "base_url_env")
        .and_then(env)
        .filter(|value| !value.trim().is_empty())
        .or_else(|| config_str(config, "base_url").map(str::to_string))
        .unwrap_or_else(|| {
            if provider == "openai" {
                DEFAULT_OPENAI_BASE.to_string()
            } else {
                String::new()
            }
        });
    if base_url.is_empty() {
        return None;
    }
    let api_key = user_key
        .map(str::to_string)
        .filter(|key| !key.trim().is_empty())
        .or_else(|| config_str(config, "env_key").and_then(env))
        .filter(|key| !key.trim().is_empty())
        .or_else(|| config_str(config, "api_key_fallback").map(str::to_string));
    Some(Endpoint {
        provider: provider.to_string(),
        base_url: base_url.trim_end_matches('/').to_string(),
        api_key,
        local_server: (LOCAL_SERVER_PROVIDERS.contains(&provider) && provider != "ollama")
            || provider == "omlx",
    })
}

pub fn detected_cloud_models(env: EnvLookup<'_>) -> Vec<Value> {
    let mut items = Vec::new();
    for (provider, config) in catalog::providers() {
        let env_key = config_str(config, "env_key").unwrap_or("");
        let has_key = env(env_key).is_some_and(|key| !key.trim().is_empty())
            || config_str(config, "api_key_fallback").is_some();
        let mut models = catalog::provider_models(provider);
        if models.is_empty() {
            let default = config_str(config, "default_model").unwrap_or("default");
            let title = title_case(provider);
            models.push(json!({
                "id": default,
                "name": format!("{title} · {default}"),
                "family": title,
            }));
        }
        let local_server = LOCAL_SERVER_PROVIDERS.contains(&provider.as_str());
        for model in models {
            let id = model.get("id").and_then(Value::as_str).unwrap_or_default();
            let mut item = json!({
                "id": format!("{provider}:{id}"),
                "name": model.get("name").cloned().unwrap_or_else(|| json!(format!("{} · {id}", title_case(provider)))),
                "provider": provider,
                "family": model.get("family").cloned().unwrap_or(Value::Null),
                "tag": if local_server { "local-server" } else { "cloud" },
                "available": has_key,
                "requires": if has_key { Value::Null } else { json!(env_key) },
            });
            if let (Some(target), Some(source)) = (item.as_object_mut(), model.as_object()) {
                for key in [
                    "source_country",
                    "source_company",
                    "execution_method",
                    "run_location",
                    "internet_requirement",
                    "source_display_order",
                ] {
                    if let Some(value) = source.get(key) {
                        target.insert(key.into(), value.clone());
                    }
                }
            }
            items.push(item);
        }
    }
    items
}

fn title_case(raw: &str) -> String {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_with(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn model_refs_follow_the_python_rules() {
        assert_eq!(parse_model_ref("ollama:qwen3").provider, "ollama");
        assert_eq!(parse_model_ref("cloud:openai:gpt-4o").model, "gpt-4o");
        assert_eq!(parse_model_ref("mlx:org/model").provider, "local_mlx");
        let hf = parse_model_ref("mlx-community/Qwen3-8B-4bit");
        assert!(hf.is_mlx());
        assert_eq!(hf.load_id(), "mlx-community/Qwen3-8B-4bit");
        assert_eq!(parse_model_ref("weird:thing").model, "weird:thing");
        assert_eq!(parse_model_ref("ollama:qwen3").load_id(), "ollama:qwen3");
    }

    #[test]
    fn endpoints_prefer_user_keys_then_env_then_fallbacks() {
        let env = env_with(&[
            ("OPENAI_API_KEY", "sk-env"),
            ("OLLAMA_BASE_URL", "http://127.0.0.1:9999/v1/"),
        ]);
        let openai = endpoint("openai", &env, None).expect("openai");
        assert_eq!(openai.base_url, DEFAULT_OPENAI_BASE);
        assert_eq!(openai.api_key.as_deref(), Some("sk-env"));
        assert!(!openai.local_server);
        let user = endpoint("openai", &env, Some("sk-user")).expect("user");
        assert_eq!(user.api_key.as_deref(), Some("sk-user"));
        let ollama = endpoint("ollama", &env, None).expect("ollama");
        assert_eq!(ollama.base_url, "http://127.0.0.1:9999/v1");
        assert_eq!(ollama.api_key.as_deref(), Some("ollama"));
        assert!(!ollama.is_on_this_machine());
        assert!(endpoint("nope", &env, None).is_none());
    }

    #[test]
    fn cloud_listing_marks_missing_keys() {
        let env = env_with(&[]);
        let models = detected_cloud_models(&env);
        let openai = models
            .iter()
            .find(|item| item["provider"] == "openai")
            .expect("openai listed");
        assert_eq!(openai["available"], false);
        assert_eq!(openai["requires"], "OPENAI_API_KEY");
        assert!(models.iter().any(|item| item["provider"] == "ollama"
            && item["tag"] == "local-server"
            && item["available"] == true));
    }
}
