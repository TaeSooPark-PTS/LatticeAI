//! The routes that the owner uses on this computer.

use std::sync::Arc;

use axum::extract::{Path as Parameter, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use lattice_plugin_api::types::{ErrorCode, PackError};
use serde::Deserialize;
use serde_json::{json, Value};

use super::super::{blocking, done, own_run, Admin, Api, PacksState};
use super::io;
use crate::gateway::devices::picture;

const MOST_FRAGMENT: usize = 700;

pub fn router() -> Router<PacksState> {
    Router::new()
        .route("/api/packs/nearby", get(overview))
        .route("/api/packs/nearby/on", post(start))
        .route("/api/packs/nearby/off", post(stop))
        .route("/api/packs/nearby/authority", get(authority))
        .route("/api/packs/nearby/links", post(link))
        .route("/api/packs/nearby/boxes/{box_id}", delete(remove))
        .route(
            "/api/packs/nearby/boxes/{box_id}/items/{item}",
            post(take).delete(remove_item),
        )
}

async fn overview(State(state): State<PacksState>, _: Admin) -> Api<Json<Value>> {
    let on = state.open()?.nearby.shown();
    let boxes = blocking(&state, |open| open.nearby.boxes.list()).await?;
    Ok(Json(json!({"on": on, "boxes": boxes})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    pack: String,
    minutes: u64,
}

async fn start(
    State(state): State<PacksState>,
    _: Admin,
    Json(wanted): Json<Start>,
) -> Api<Json<Value>> {
    let open = Arc::clone(state.open()?);
    let shown = open
        .nearby
        .start(&open.packs, wanted.pack, wanted.minutes)
        .await?;
    Ok(Json(json!({"on": shown})))
}

async fn stop(State(state): State<PacksState>, _: Admin) -> Api<Json<Value>> {
    state.open()?.nearby.stop();
    Ok(done())
}

/// The authority for the owner's other devices, and how to check that it is the right one.
async fn authority(State(state): State<PacksState>, _: Admin) -> Api<Json<Value>> {
    let answer = blocking(&state, |open| {
        let own = (open.nearby.own)()?;
        let fingerprint = open.nearby.authority(&own.name)?.fingerprint();
        let page = open.nearby.shown().map(|on| {
            let url = format!("{}/authority.crt", on.numeric);
            json!({"url": url, "qr": picture(&url)})
        });
        Ok(json!({"name": own.name, "fingerprint": fingerprint, "page": page}))
    })
    .await?;
    Ok(Json(answer))
}

/// A sealed result of a run that other devices may fetch.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Share {
    run: String,
    index: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    #[serde(rename = "box")]
    id: String,
    /// What only the other device gets to know. It is never sent to an address.
    #[serde(default)]
    fragment: String,
    #[serde(default)]
    label: String,
    share: Option<Share>,
}

/// Opens a box and gives the address that another device scans.
async fn link(
    State(state): State<PacksState>,
    Admin(caller): Admin,
    Json(link): Json<Link>,
) -> Api<Json<Value>> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.~=&".contains(c);
    if link.fragment.len() > MOST_FRAGMENT || !link.fragment.chars().all(plain) {
        return Err(PackError::invalid("the fragment has other characters")
            .at("fragment")
            .into());
    }
    let on = state
        .open()?
        .nearby
        .shown()
        .ok_or_else(|| PackError::new(ErrorCode::Conflict, "switch the page on first"))?;
    let shared = match &link.share {
        Some(share) => {
            let run = own_run(&state, &caller, &share.run)?;
            let file = run.file(share.index).filter(|_| run.pack == on.pack);
            let missing = || PackError::new(ErrorCode::NotFound, "no such result");
            Some(file.ok_or_else(missing)?.path)
        }
        None => None,
    };
    let url = format!(
        "{}/page/{}/index.html#box={}&{}",
        on.origin, on.pack, link.id, link.fragment
    );
    let (id, pack) = (link.id, on.pack);
    blocking(&state, move |open| {
        open.nearby.boxes.open(&id, &pack, &link.label)?;
        shared.map_or(Ok(()), |path| open.nearby.boxes.share(&id, &path))
    })
    .await?;
    Ok(Json(json!({"url": url, "qr": picture(&url)})))
}

async fn remove(
    State(state): State<PacksState>,
    _: Admin,
    Parameter(id): Parameter<String>,
) -> Api<StatusCode> {
    blocking(&state, move |open| open.nearby.boxes.remove(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Hands one thing that another device sent to the person who asks, as a file for a run.
async fn take(
    State(state): State<PacksState>,
    Admin(caller): Admin,
    Parameter((id, item)): Parameter<(String, String)>,
) -> Api<Json<Value>> {
    let name = format!("{item}.sealed");
    let path = blocking(&state, move |open| open.nearby.boxes.item(&id, &item)).await?;
    let kind = "application/octet-stream".to_owned();
    let uploads = &state.open()?.uploads;
    let (file, size) = uploads
        .copy(caller, name, kind, &path)
        .await
        .map_err(|error| io(format!("{error:?}")))?;
    Ok(Json(json!({"file": file, "size": size})))
}

async fn remove_item(
    State(state): State<PacksState>,
    _: Admin,
    Parameter((id, item)): Parameter<(String, String)>,
) -> Api<StatusCode> {
    blocking(&state, move |open| {
        open.nearby.boxes.remove_item(&id, &item)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
