use std::time::Duration;

use serde_json::Value;

use super::{json_response, send, LlmHttp};

fn tags_url(base: &str) -> String {
    let root = base.trim_end_matches('/').trim_end_matches("/v1");
    format!("{root}/api/tags")
}

pub fn cloud_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or_default();
    let (model, tag) = name.rsplit_once(':').unwrap_or((name, ""));
    model.ends_with("-cloud") || tag == "cloud" || tag.ends_with("-cloud")
}

fn canonical(model: &str) -> &str {
    model.strip_suffix(":latest").unwrap_or(model)
}

pub fn names(tags: &Value) -> impl Iterator<Item = &str> {
    entries(tags).filter_map(|entry| entry["name"].as_str().or_else(|| entry["model"].as_str()))
}

fn entries(tags: &Value) -> impl Iterator<Item = &Value> {
    tags["models"].as_array().into_iter().flatten()
}

pub fn locality(tags: &Value, requested: &str) -> Option<bool> {
    let model = canonical(requested);
    if model.is_empty() {
        return None;
    }
    let mut found = false;
    for row in entries(tags) {
        let matches = |value: &Value| value.as_str().is_some_and(|name| canonical(name) == model);
        if !matches(&row["name"]) && !matches(&row["model"]) {
            continue;
        }
        found = true;
        if cloud_name(requested)
            || ["name", "model"]
                .iter()
                .any(|key| row.get(key).is_some_and(|value| !matches(value)))
            || ["remote_host", "remote_model"]
                .iter()
                .any(|key| row.get(key).is_some_and(|value| value.as_str() != Some("")))
        {
            return Some(false);
        }
    }
    found.then_some(true)
}

async fn fetch(request: crate::RequestBuilder, timeout: Duration) -> Option<Value> {
    let response = send(request, timeout).await.ok()?;
    json_response(response, timeout).await.ok()
}

pub async fn tags(client: &crate::Client, base: &str) -> Option<Value> {
    fetch(
        client.clone().for_origin(base).get(tags_url(base)),
        Duration::from_secs(5),
    )
    .await
}

impl LlmHttp {
    pub async fn ollama_answers_here(&self, model: &str) -> bool {
        let request = self.authenticate(self.client.get(tags_url(self.endpoint.as_str())));
        fetch(request, self.headers.min(Duration::from_secs(5)))
            .await
            .and_then(|tags| locality(&tags, model))
            == Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_unambiguous_local_entries_qualify() {
        for tags in [
            Value::Null,
            json!({}),
            json!({"models":false}),
            json!({"models":[{"name":"other"}]}),
        ] {
            assert_eq!(locality(&tags, "alias"), None);
        }
        for remote in [
            json!({"name":"alias","remote_host":"https://cloud.invalid"}),
            json!({"model":"alias","remote_model":"other"}),
            json!({"name":"alias","model":"other"}),
            json!({"name":"alias","remote_model":null}),
        ] {
            let tags = json!({"models":[{"name":"alias:latest"},remote]});
            assert_eq!(locality(&tags, "alias"), Some(false));
        }
        let tags = json!({"models":[{"model":"alias:latest","remote_model":"","remote_host":""}]});
        assert_eq!(locality(&tags, "alias"), Some(true));
        assert_eq!(locality(&tags, "alias:other"), None);
    }

    #[test]
    fn cloud_tags_override_an_apparently_local_listing() {
        for name in [
            "gemma4:cloud",
            "ollama:gemma4:cloud",
            "org/test:8b-CLOUD",
            "foo-cloud",
            "foo-cloud:latest",
        ] {
            assert_eq!(
                locality(&json!({"models":[{"name":name}]}), name),
                Some(false)
            );
        }
    }
}
