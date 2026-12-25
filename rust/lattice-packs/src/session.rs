//! One run, from the side of the application: answers what the pack asks for.
//!
//! Every answer passes the manifest and the owner's decisions here, for WASM and native packs
//! alike. A native pack has no other gate.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::host::{Host, MAX_BLOB_READ};
use lattice_plugin_api::manifest::{
    host_matches, Action, Manifest, NativeCapabilities, HTTP_SEND, READ_METHODS,
};
use lattice_plugin_api::types::{
    Blob, BlobId, Completion, CompletionRequest, EffectRequest, ErrorCode, Grant, GraphNode,
    HttpRequest, HttpResponse, InferenceRequest, LogLevel, PackError, PackResult, Power,
    StoreEntry, StoreOp, StreamId, StreamRequest, Subgraph, Tensor, TrustLabel,
};
use serde_json::{json, Value};

use crate::approvals::{Approvals, Question};
use crate::records::{Records, Shelf};
use crate::runs::Run;
use crate::services::{Caller, Services};
use crate::{lock, now_ms};

/// How long an approval of an effect is good for.
const GRANT_MS: u64 = 60_000;
const MOST_BLOBS: usize = 1_024;

pub(crate) struct Session<'a> {
    pub manifest: &'a Manifest,
    pub action: &'a Action,
    pub run: &'a Arc<Run>,
    pub services: &'a dyn Services,
    pub records: &'a Records,
    pub approvals: &'a Approvals,
    /// Hosts that the owner named for a pack with `user_hosts`.
    pub hosts: &'a [String],
    /// Readable bytes, by blob number.
    pub blobs: Mutex<Vec<PathBuf>>,
    /// The run has seen something of the owner's.
    pub private: AtomicBool,
    /// What the documents that this run opened ask for, together with its files.
    pub label: Mutex<TrustLabel>,
    /// Streams this run opened and has to close.
    pub streams: Mutex<Vec<StreamId>>,
}

/// Host and port of an address, in lower case.
fn host_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let known = ["https", "http", "wss"];
    if !known.iter().any(|name| scheme.eq_ignore_ascii_case(name)) {
        return None;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    if authority.contains('@') {
        return None;
    }
    Some(host_part(authority))
}

fn host_part(authority: &str) -> String {
    let host = match authority.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    host.trim_end_matches('.').to_ascii_lowercase()
}

impl Session<'_> {
    fn caller(&self) -> &Caller {
        &self.run.caller
    }

    fn saw_private(&self) {
        self.private.store(true, Ordering::Release);
    }

    fn needs(&self, granted: bool, what: &str) -> PackResult<()> {
        if self.run.is_cancelled() {
            return Err(PackError::new(
                ErrorCode::Cancelled,
                "the run was cancelled",
            ));
        }
        if granted {
            Ok(())
        } else {
            Err(PackError::denied(format!(
                "{} does not ask for {what} in its manifest",
                self.manifest.id
            )))
        }
    }

    fn native(&self) -> Option<&NativeCapabilities> {
        self.manifest.capabilities.native.as_ref()
    }

    fn shelf(&self) -> PackResult<Shelf<'_>> {
        let rules = self.manifest.capabilities.store.as_ref();
        self.needs(rules.is_some(), "a store")?;
        rules
            .map(|rules| Shelf {
                workspace: &self.caller().workspace,
                pack: &self.manifest.id,
                rules,
            })
            .ok_or_else(|| PackError::denied("no store"))
    }

    /// Asks the owner, unless the action may not have this effect at all.
    fn approve(&self, kind: &str, summary: &str, payload: Value) -> PackResult<Grant> {
        let declared = self
            .manifest
            .effect(kind)
            .filter(|_| self.action.effects.iter().any(|allowed| allowed == kind));
        let Some(effect) = declared else {
            return Err(PackError::denied(format!(
                "`{kind}` is not an effect of `{}`",
                self.action.name
            )));
        };
        let question = Question {
            id: String::new(),
            run: self.run.id.clone(),
            pack: self.manifest.id.clone(),
            kind: kind.into(),
            grade: effect.grade,
            summary: summary.chars().take(2_000).collect(),
            payload,
            asked_at_ms: 0,
            caller: self.caller().clone(),
        };
        let approved = self.approvals.ask(question, || self.run.is_cancelled())?;
        self.services
            .decided(self.caller(), &self.manifest.id, kind, approved)?;
        if !approved {
            return Err(PackError::denied("the owner refused"));
        }
        Ok(Grant {
            id: crate::runs::random_id()?,
            expires_at_ms: now_ms() + GRANT_MS,
        })
    }

    fn allowed_host(&self, declared: &[String], user_hosts: bool, host: &str) -> PackResult<()> {
        let public = |host: &str| {
            host.rsplit_once('.').is_some_and(|(_, end)| {
                end.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
                    && !["local", "localhost", "internal", "lan", "arpa"].contains(&end)
            })
        };
        let named = (public(host) && declared.iter().any(|pattern| host_matches(pattern, host)))
            || (user_hosts && self.hosts.iter().any(|pattern| host_matches(pattern, host)));
        if named {
            return Ok(());
        }
        Err(PackError::denied(if user_hosts {
            format!("add `{host}` to the addresses of this pack first")
        } else {
            format!("`{host}` is not in the manifest")
        }))
    }

    /// Closes what the run left open.
    pub fn close(&self) {
        for stream in std::mem::take(&mut *lock(&self.streams)) {
            if let Err(error) = self.services.stream_close(stream) {
                tracing::debug!("a stream of {} did not close: {error}", self.manifest.id);
            }
        }
    }

    fn own_stream(&self, stream: StreamId) -> PackResult<()> {
        if lock(&self.streams).contains(&stream) {
            Ok(())
        } else {
            Err(PackError::denied("this run has no such stream"))
        }
    }
}

impl Host for Session<'_> {
    fn blob_read(&self, blob: BlobId, offset: u64, length: u32) -> PackResult<Vec<u8>> {
        self.saw_private();
        let path = lock(&self.blobs)
            .get(blob.0 as usize)
            .cloned()
            .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such blob"))?;
        let failed = |error: std::io::Error| PackError::internal(error.to_string());
        let mut file = File::open(path).map_err(failed)?;
        file.seek(SeekFrom::Start(offset)).map_err(failed)?;
        let mut bytes = Vec::new();
        file.take(u64::from(length.min(MAX_BLOB_READ)))
            .read_to_end(&mut bytes)
            .map_err(failed)?;
        Ok(bytes)
    }

    fn graph_search(
        &self,
        query: &str,
        kinds: &[String],
        limit: u32,
    ) -> PackResult<Vec<GraphNode>> {
        self.saw_private();
        self.needs(self.manifest.capabilities.graph, "the graph")?;
        self.services
            .graph_search(self.caller(), query, kinds, limit.clamp(1, 200))
    }

    fn graph_node(&self, id: &str) -> PackResult<GraphNode> {
        self.saw_private();
        self.needs(self.manifest.capabilities.graph, "the graph")?;
        self.services.graph_node(self.caller(), id)
    }

    fn graph_neighbors(&self, id: &str, relations: &[String], limit: u32) -> PackResult<Subgraph> {
        self.saw_private();
        self.needs(self.manifest.capabilities.graph, "the graph")?;
        self.services
            .graph_neighbors(self.caller(), id, relations, limit.clamp(1, 500))
    }

    fn document_open(&self, document_id: &str, stage: &str) -> PackResult<Blob> {
        self.saw_private();
        let stages = &self.manifest.capabilities.documents;
        self.needs(
            stages.iter().any(|allowed| allowed == stage),
            &format!("the stage `{stage}`"),
        )?;
        let artifact = self.services.document(self.caller(), document_id, stage)?;
        let mut blobs = lock(&self.blobs);
        if blobs.len() >= MOST_BLOBS {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "too many documents are open",
            ));
        }
        let path = self.run.folder.join(format!("document-{}", blobs.len()));
        {
            let mut label = lock(&self.label);
            *label = label.join(&artifact.label);
        }
        std::fs::write(&path, &artifact.bytes)
            .map_err(|error| PackError::internal(error.to_string()))?;
        let id = u32::try_from(blobs.len()).unwrap_or(u32::MAX);
        blobs.push(path);
        Ok(Blob {
            id: BlobId(id),
            slot: stage.into(),
            name: artifact.name,
            media_type: artifact.media_type,
            size: artifact.bytes.len() as u64,
            sha256: Checksum::of(&artifact.bytes).to_string(),
            label: artifact.label,
            path: None,
        })
    }

    fn http_fetch(&self, request: &HttpRequest) -> PackResult<HttpResponse> {
        let http = self.manifest.capabilities.http.as_ref();
        self.needs(http.is_some(), "the network")?;
        let http = http.ok_or_else(|| PackError::denied("no network"))?;
        let method = request.method.to_ascii_uppercase();
        if !http.methods.contains(&method) {
            return Err(PackError::denied(format!(
                "`{method}` is not in the manifest"
            )));
        }
        let host = host_of(&request.url)
            .ok_or_else(|| PackError::invalid("a full web address is needed").at("/url"))?;
        self.allowed_host(&http.hosts, http.user_hosts, &host)?;
        if !READ_METHODS.contains(&method.as_str()) {
            let size = request.body.as_ref().map_or(0, |body| body.0.len());
            let payload = json!({"method": method, "url": request.url, "bytes": size});
            self.approve(HTTP_SEND, &format!("{method} {}", request.url), payload)?;
        }
        self.services.http(
            self.caller(),
            &self.manifest.id,
            request,
            self.private.load(Ordering::Acquire),
        )
    }

    fn store_get(&self, key: &str) -> PackResult<Option<StoreEntry>> {
        self.saw_private();
        self.records.get(&self.shelf()?, key)
    }

    fn store_scan(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: u32,
    ) -> PackResult<Vec<StoreEntry>> {
        self.saw_private();
        self.records.scan(&self.shelf()?, prefix, after, limit)
    }

    fn store_apply(&self, operations: &[StoreOp]) -> PackResult<u64> {
        self.records.apply(&self.shelf()?, operations)
    }

    fn model_complete(&self, request: &CompletionRequest) -> PackResult<Completion> {
        self.needs(self.manifest.capabilities.model, "the model")?;
        self.services.complete(self.caller(), request)
    }

    fn cancelled(&self) -> bool {
        self.run.is_cancelled()
    }

    fn progress(&self, permille: u32, message: &str) {
        self.run.progress(permille, message);
    }

    fn log(&self, level: LogLevel, message: &str) {
        self.run.log(level, message);
    }

    fn power(&self) -> PackResult<Power> {
        self.services.power()
    }

    fn authorize(&self, effect: &EffectRequest) -> PackResult<Grant> {
        self.needs(self.native().is_some(), "effects of its own")?;
        self.approve(&effect.kind, &effect.summary, effect.payload.clone())
    }

    fn infer(&self, request: &InferenceRequest) -> PackResult<Vec<Tensor>> {
        let listed = self
            .native()
            .is_some_and(|native| native.inference.contains(&request.model));
        self.needs(listed, &format!("the model `{}`", request.model))?;
        self.services.infer(self.caller(), request)
    }

    fn stream_open(&self, request: &StreamRequest) -> PackResult<StreamId> {
        let listed = self
            .native()
            .is_some_and(|native| native.streams.contains(&request.protocol));
        self.needs(listed, "this kind of stream")?;
        let host = host_of(&request.address).unwrap_or_else(|| host_part(&request.address));
        self.allowed_host(&[], true, &host)?;
        let stream = self
            .services
            .stream_open(self.caller(), &self.manifest.id, request)?;
        lock(&self.streams).push(stream);
        Ok(stream)
    }

    fn stream_read(&self, stream: StreamId, length: u32, timeout_ms: u32) -> PackResult<Vec<u8>> {
        self.own_stream(stream)?;
        self.services
            .stream_read(stream, length.min(MAX_BLOB_READ), timeout_ms.min(30_000))
    }

    fn stream_write(&self, stream: StreamId, bytes: &[u8]) -> PackResult<()> {
        self.own_stream(stream)?;
        self.services.stream_write(stream, bytes)
    }

    fn stream_close(&self, stream: StreamId) -> PackResult<()> {
        self.own_stream(stream)?;
        lock(&self.streams).retain(|open| *open != stream);
        self.services.stream_close(stream)
    }

    fn emit(&self, topic: &str, payload: &Value) -> PackResult<()> {
        self.needs(true, "events")?;
        self.run.event(topic, payload);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_web_addresses_have_a_host() {
        for (url, host) in [
            ("https://Example.com/a?b", Some("example.com")),
            ("https://example.com.:8443", Some("example.com")),
            ("http://[::1]:80/", Some("::1")),
            ("https://good.com\\@evil.com/", Some("good.com")),
            ("https://good.com@evil.com/", None),
            ("file:///etc/passwd", None),
            ("example.com", None),
        ] {
            assert_eq!(host_of(url).as_deref(), host, "{url}");
        }
    }
}
