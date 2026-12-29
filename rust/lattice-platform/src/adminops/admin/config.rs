use std::path::Path;

use lattice_base::pyjson::OrderedMap;
use lattice_base::store::tables::state_files;
use serde_json::{json, Map, Value};

use super::internal::now_iso;

const DEFAULT_WORKSPACE_ID: &str = "personal";
const SSO_CALLBACK_PATH: &str = "/auth/sso/callback";

pub fn load_chat_history(data_dir: &Path) -> Vec<Value> {
    let path = data_dir.join(state_files::CHAT_HISTORY);
    let Ok(text) = lattice_vault::files::read_to_string(&path) else {
        return Vec::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(items)) => items,
        Ok(Value::Object(map)) => ["messages", "items", "history"]
            .iter()
            .find_map(|k| map.get(*k).and_then(Value::as_array).cloned())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

pub fn matches_workspace_scope(item: &Value, workspace_id: Option<&str>) -> bool {
    let Some(scope) = workspace_id.filter(|s| !s.is_empty()) else {
        return true;
    };
    let item_scope = item
        .get("workspace_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if item_scope.is_empty() && scope == DEFAULT_WORKSPACE_ID {
        return true;
    }
    item_scope == scope
}

pub fn default_vpc_config() -> OrderedMap {
    let mut cfg = OrderedMap::new();
    cfg.insert("provider", json!("AWS"));
    cfg.insert("region", json!("ap-northeast-2"));
    cfg.insert("cidr_block", json!("10.42.0.0/16"));
    cfg.insert("private_subnets", json!(["10.42.10.0/24", "10.42.20.0/24"]));
    cfg.insert("endpoint", json!("ltcai-private.local"));
    cfg.insert("vpn_status", json!("standby"));
    cfg.insert("peering_status", json!("not_configured"));
    cfg.insert(
        "notes",
        json!("로컬 MLX 브릿지를 프라이빗 서브넷 또는 VPN 뒤에서 운영할 때 쓰는 네트워크 프로필입니다."),
    );
    cfg.insert("updated_at", Value::Null);
    cfg
}

pub fn load_vpc_config(data_dir: &Path) -> OrderedMap {
    let path = data_dir.join(state_files::VPC_CONFIG);
    let mut cfg = default_vpc_config();
    let Ok(text) = lattice_base::store::local_state::read(&path) else {
        return cfg;
    };
    let Ok(stored) = serde_json::from_str::<Map<String, Value>>(&text) else {
        return cfg;
    };
    for (key, value) in stored {
        cfg.insert(key, value);
    }
    cfg
}

pub fn vpc_for_update(data_dir: &Path) -> std::io::Result<OrderedMap> {
    let stored = crate::settings::read_for_update(&data_dir.join(state_files::VPC_CONFIG))?;
    let mut cfg = default_vpc_config();
    for (key, value) in stored.iter() {
        cfg.insert(key, value.clone());
    }
    Ok(cfg)
}

pub fn save_vpc_config(data_dir: &Path, mut cfg: OrderedMap) -> std::io::Result<()> {
    cfg.insert("updated_at", json!(now_iso()));
    let path = data_dir.join(state_files::VPC_CONFIG);
    crate::settings::save(&path, &cfg)
}

pub fn default_sso_redirect(port: u16) -> String {
    format!("http://localhost:{port}{SSO_CALLBACK_PATH}")
}

pub fn load_sso_config(data_dir: &Path, port: u16) -> OrderedMap {
    let path = data_dir.join(state_files::SSO_CONFIG);
    let stored = lattice_base::store::local_state::read(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    sso_config(port, &stored)
}

fn sso_config(port: u16, stored: &OrderedMap) -> OrderedMap {
    let mut cfg = OrderedMap::new();
    cfg.insert("enabled", json!(false));
    cfg.insert("provider_name", json!("SSO"));
    cfg.insert("discovery_url", json!(""));
    cfg.insert("client_id", json!(""));
    cfg.insert("client_secret", json!(""));
    cfg.insert("redirect_uri", json!(default_sso_redirect(port)));
    cfg.insert("scopes", json!("openid email profile"));

    for (key, value) in stored.iter() {
        if !value.is_null() {
            cfg.insert(key, value.clone());
        }
    }
    let provider = cfg
        .get("provider_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("SSO")
        .to_string();
    cfg.insert("provider_name", json!(provider));
    for key in ["discovery_url", "client_id", "client_secret"] {
        let text = cfg
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        cfg.insert(key, json!(text));
    }
    let redirect = cfg
        .get("redirect_uri")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_sso_redirect(port));
    cfg.insert("redirect_uri", json!(redirect));
    let scopes = cfg
        .get("scopes")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("openid email profile")
        .to_string();
    cfg.insert("scopes", json!(scopes));
    let enabled = cfg.get("enabled").and_then(Value::as_bool).unwrap_or(false)
        && !cfg
            .get("discovery_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
        && !cfg
            .get("client_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
        && !cfg
            .get("client_secret")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty();
    cfg.insert("enabled", json!(enabled));
    cfg
}

pub fn public_sso_config(cfg: &OrderedMap, port: u16) -> OrderedMap {
    let mut out = OrderedMap::new();
    out.insert(
        "enabled",
        json!(cfg.get("enabled").and_then(Value::as_bool).unwrap_or(false)),
    );
    out.insert(
        "provider_name",
        json!(cfg
            .get("provider_name")
            .and_then(Value::as_str)
            .unwrap_or("")),
    );
    out.insert(
        "discovery_url",
        json!(cfg
            .get("discovery_url")
            .and_then(Value::as_str)
            .unwrap_or("")),
    );
    out.insert(
        "client_id",
        json!(cfg.get("client_id").and_then(Value::as_str).unwrap_or("")),
    );
    out.insert(
        "redirect_uri",
        json!(cfg
            .get("redirect_uri")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| default_sso_redirect(port))),
    );
    out.insert(
        "scopes",
        json!(cfg
            .get("scopes")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("openid email profile")),
    );
    out.insert(
        "secret_configured",
        json!(!cfg
            .get("client_secret")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()),
    );
    out
}

pub fn save_sso_config(
    data_dir: &Path,
    port: u16,
    update: Map<String, Value>,
) -> std::io::Result<OrderedMap> {
    let path = data_dir.join(state_files::SSO_CONFIG);
    let mut current = sso_config(port, &crate::settings::read_for_update(&path)?);
    let mut update = update;
    if update.get("client_secret").and_then(Value::as_str) == Some("") {
        update.remove("client_secret");
    }
    for (key, value) in update {
        if !value.is_null() {
            current.insert(key, value);
        }
    }
    let enabled = current
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && !current
            .get("discovery_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
        && !current
            .get("client_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
        && !current
            .get("client_secret")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty();
    current.insert("enabled", json!(enabled));
    crate::settings::save(&path, &current)?;
    Ok(current)
}
