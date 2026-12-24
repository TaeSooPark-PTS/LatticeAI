//! The theme and layout that each person chose. A theme holds names and colors, never code.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use lattice_auth::messages::detail_error;
use lattice_auth::{atomic, AuthState};
use lattice_base::store::local_state;
use lattice_base::store::tables::state_files;
use serde::Deserialize;
use serde_json::{json, Map, Value};

pub const MOUNTED: &[(&str, &str)] = &[("GET", "/api/appearance"), ("PUT", "/api/appearance")];

const SCHEMA: &str = "lattice.theme.v1";
const LAYOUTS: &[&str] = &["standard", "focus", "inspect", "mirrored"];
const MOST_BYTES: usize = 16 * 1024;
const MOST_TOKENS: usize = 64;
const MOST_NAME_CHARS: usize = 60;

#[derive(Clone)]
pub struct AppearanceState {
    auth: Arc<AuthState>,
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl AppearanceState {
    pub fn new(auth: Arc<AuthState>, data_dir: impl AsRef<Path>) -> Self {
        Self {
            auth,
            path: data_dir.as_ref().join(state_files::APPEARANCE),
            lock: Arc::default(),
        }
    }

    fn read(&self) -> std::io::Result<Map<String, Value>> {
        match local_state::read(&self.path) {
            Ok(text) => Ok(serde_json::from_str(&text)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
            Err(error) => Err(error),
        }
    }

    fn write(&self, person: String, bundle: Value) -> std::io::Result<()> {
        let _held = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut all = self.read()?;
        all.insert(person, bundle);
        let text = serde_json::to_string_pretty(&all)?;
        local_state::write(&self.path, &text, atomic::try_write_text)
    }
}

pub fn router(state: AppearanceState) -> Router {
    Router::new()
        .route("/api/appearance", get(read).put(save))
        .layer(DefaultBodyLimit::max(MOST_BYTES))
        .with_state(state)
}

/// Whether this is `hue saturation% lightness%` and nothing else.
fn is_color(value: &Value) -> bool {
    let number = |text: &str, most: f64| {
        text.len() <= 6
            && text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && text.parse::<f64>().is_ok_and(|value| value <= most)
    };
    let percent = |text: &str| {
        text.strip_suffix('%')
            .is_some_and(|text| number(text, 100.0))
    };
    let parts: Vec<&str> = value.as_str().unwrap_or_default().split(' ').collect();
    matches!(parts[..], [hue, saturation, lightness]
        if number(hue, 360.0) && percent(saturation) && percent(lightness))
}

fn is_mode(tokens: &Value) -> bool {
    tokens.as_object().is_some_and(|tokens| {
        tokens.len() <= MOST_TOKENS
            && tokens.iter().all(|(name, color)| {
                name.len() <= 40
                    && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                    && is_color(color)
            })
    })
}

fn is_bundle(bundle: &Value) -> bool {
    let Some(fields) = bundle.as_object() else {
        return false;
    };
    fields.contains_key("schema")
        && fields.contains_key("name")
        && fields
            .iter()
            .all(|(field, value)| match (field.as_str(), value) {
                ("schema", value) => value == SCHEMA,
                ("name", Value::String(name)) => {
                    !name.trim().is_empty()
                        && name.chars().count() <= MOST_NAME_CHARS
                        && !name.chars().any(char::is_control)
                }
                ("layout", Value::String(layout)) => LAYOUTS.contains(&layout.as_str()),
                ("modes", Value::Object(modes)) => modes.iter().all(|(mode, tokens)| {
                    matches!(mode.as_str(), "dark" | "light") && is_mode(tokens)
                }),
                _ => false,
            })
}

fn broken(error: &std::io::Error) -> Response {
    tracing::warn!("the appearance could not be stored: {error}");
    detail_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the appearance could not be stored",
    )
}

async fn read(State(state): State<AppearanceState>, headers: HeaderMap) -> Response {
    let person = match state.auth.require_user(&headers) {
        Ok(identity) => identity.email,
        Err(refusal) => return refusal,
    };
    match state.read() {
        Ok(all) => {
            let bundle = all.get(&person);
            Json(json!({"chosen": bundle.is_some(), "bundle": bundle})).into_response()
        }
        Err(error) => broken(&error),
    }
}

/// Without a bundle the person goes back to the appearance that the application comes with.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    bundle: Option<Value>,
}

async fn save(
    State(state): State<AppearanceState>,
    headers: HeaderMap,
    Json(choice): Json<Choice>,
) -> Response {
    let person = match state.auth.require_user(&headers) {
        Ok(identity) => identity.email,
        Err(refusal) => return refusal,
    };
    if choice
        .bundle
        .as_ref()
        .is_some_and(|bundle| !is_bundle(bundle))
    {
        return detail_error(StatusCode::UNPROCESSABLE_ENTITY, "this is not a theme");
    }
    match state.write(person, choice.bundle.unwrap_or_default()) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => broken(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_carries_only_names_and_colors() {
        let good = json!({
            "schema": SCHEMA, "name": "저녁", "layout": "focus",
            "modes": {"dark": {"bg-elevated": "210.5 40% 12.25%"}, "light": {}},
        });
        assert!(is_bundle(&good));
        let changed = |path: &str, value: Value| {
            let mut bundle = good.clone();
            *bundle.pointer_mut(path).expect("field") = value;
            is_bundle(&bundle)
        };
        for color in [
            "red",
            "url(https://evil.example)",
            "0 0% 0%;background:url(x)",
            "361 0% 0%",
            "0 101% 0%",
            "0 0 0",
            "0  0% 0%",
            "nan 0% 0%",
            "-1 0% 0%",
        ] {
            assert!(!changed("/modes/dark/bg-elevated", json!(color)), "{color}");
        }
        assert!(!changed("/layout", json!("<script>")));
        assert!(!changed("/name", json!("a\nb")));
        assert!(!changed("/schema", json!("lattice.theme.v2")));
        for extra in ["css", "script"] {
            let mut bundle = good.clone();
            bundle[extra] = json!("x");
            assert!(!is_bundle(&bundle));
        }
        assert!(!is_bundle(&json!({"schema": SCHEMA})));
        assert!(!is_bundle(&json!([])));
    }
}
