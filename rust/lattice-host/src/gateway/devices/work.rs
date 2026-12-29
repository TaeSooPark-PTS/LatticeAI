//! Letting a paired computer embed the texts of a workspace that both share.
//!
//! Only this one kind of work ever leaves, only for knowledge that the other device may read
//! anyway, and only when it was measured to be faster. Everything else stays here by design.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_auth::audit::record_in_chain;
use lattice_auth::AuditRisk;
use lattice_egress::text_models::{
    ModelFuture, TextEmbedder, TextModelError, TextModelSource, TextModels, TextPurpose,
    TextReranker,
};
use lattice_graph_store::graph_write::device_sync::shareable_in;
use lattice_sync::jobs::{self, Latencies, Payload, Plan, Receipt};
use lattice_sync::ledger::Ledger;
use lattice_sync::link::{Link, Message};
use lattice_sync::{Error, Id, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::{Semaphore, SemaphorePermit};

use super::service::{held, Devices};

const EMBEDDING: &str = "embedding";
const MOST_TEXTS: usize = 64;
const LIMIT: Duration = Duration::from_secs(20);
/// How long a device waits for its turn while this one still works for another request.
const TURN: Duration = Duration::from_secs(5);
/// How often another device is measured with texts that say nothing.
const PROBES: usize = 5;
const PROBE_TEXTS: usize = 8;
const PROBE_LIFE: Duration = Duration::from_secs(600);

#[derive(Serialize, Deserialize)]
struct Ask {
    model: String,
    dimensions: usize,
    texts: Vec<String>,
}

#[derive(Default)]
struct Measured {
    local: Latencies,
    remote: HashMap<Id, (Latencies, Instant)>,
    done_elsewhere: u64,
}

/// What this device knows about who is faster, and the one place where it works for others.
pub struct Desk {
    measured: Mutex<Measured>,
    visitors: Semaphore,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            measured: Mutex::default(),
            visitors: Semaphore::new(1),
        }
    }
}

/// Time for one text, so that batches of different sizes can be compared.
fn per_text(took: Duration, texts: usize) -> u64 {
    let micros = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
    micros / u64::try_from(texts.max(1)).unwrap_or(1)
}

fn plan(measured: &Measured, device: Id, allowed: bool) -> Plan {
    let local = measured.local.p95();
    let remote = measured.remote.get(&device);
    Plan {
        payload: Payload::Embedding,
        privacy_allowed: allowed,
        remote_p95: remote
            .filter(|(_, at)| at.elapsed() < PROBE_LIFE)
            .and_then(|(latencies, _)| latencies.p95()),
        local_p95: local,
        // WHY: a small gain is not worth a round trip that may fail.
        margin: local.unwrap_or(0) / 5,
    }
}

impl Desk {
    fn record_local(&self, took: Duration, texts: usize) {
        held(&self.measured).local.record(per_text(took, texts));
    }

    fn record_remote(&self, device: Id, took: Duration, texts: usize) {
        let mut measured = held(&self.measured);
        let entry = measured.remote.entry(device);
        let (latencies, at) = entry.or_insert_with(|| (Latencies::default(), Instant::now()));
        latencies.record(per_text(took, texts));
        *at = Instant::now();
    }

    /// The turn to work here, one request after the other. Refused when it takes too long.
    async fn turn(&self, patience: Duration) -> Result<SemaphorePermit<'_>> {
        let turn = tokio::time::timeout(patience, self.visitors.acquire()).await;
        turn.map_err(|_| Error::Denied)?.map_err(|_| Error::Denied)
    }

    /// Never asks this device again before it was measured anew.
    fn forget(&self, device: Id) {
        held(&self.measured).remote.remove(&device);
    }

    pub fn describe(&self) -> Value {
        let measured = held(&self.measured);
        let remote: Map<String, Value> = measured
            .remote
            .iter()
            .map(|(id, (latencies, _))| (lattice_sync::hex_id(*id), json!(latencies.p95())))
            .collect();
        json!({
            "here_micros": measured.local.p95(),
            "there_micros": remote,
            "done_elsewhere": measured.done_elsewhere,
        })
    }
}

fn decode(output: &[u8], texts: usize, dimensions: usize) -> Result<Vec<Vec<f64>>> {
    let vectors: Vec<Vec<f64>> = serde_json::from_slice(output).map_err(|_| Error::Invalid)?;
    let whole = vectors.len() == texts
        && vectors
            .iter()
            .all(|vector| vector.len() == dimensions && vector.iter().all(|one| one.is_finite()));
    whole.then_some(vectors).ok_or(Error::Invalid)
}

impl Devices {
    /// Embeds texts for another device, when the owner lets this one work for others.
    pub(super) async fn work_for(&self, ledger: &Ledger, message: &Message) -> Result<Message> {
        let _turn = self.work.turn(TURN).await?;
        if !self.settings().work_for_others {
            return Err(Error::Denied);
        }
        let (_, kind) = jobs::asked(message)?;
        let ask: Ask = serde_json::from_slice(message.body()).map_err(|_| Error::Invalid)?;
        if kind != EMBEDDING || ask.texts.is_empty() || ask.texts.len() > MOST_TEXTS {
            return Err(Error::Invalid);
        }
        let embedder = self.parts.models.embedder().await.ok_or(Error::Denied)?;
        if embedder.model_id() != ask.model || embedder.dimensions() != ask.dimensions {
            return Err(Error::Denied);
        }
        let vectors = embedder
            .embed(ask.texts, TextPurpose::Passage)
            .await
            .map_err(|_| Error::Invalid)?;
        let output = serde_json::to_vec(&vectors).map_err(|_| Error::Invalid)?;
        jobs::answer(ledger.key(), message, output)
    }

    async fn delegate(
        &self,
        link: &Link,
        embedder: &dyn TextEmbedder,
        texts: Vec<String>,
    ) -> Result<(Vec<Vec<f64>>, Receipt)> {
        let (count, dimensions) = (texts.len(), embedder.dimensions());
        let ask = Ask {
            model: embedder.model_id(),
            dimensions,
            texts,
        };
        let input = serde_json::to_vec(&ask).map_err(|_| Error::Invalid)?;
        let started = Instant::now();
        let (output, receipt) =
            jobs::delegate(link, &self.peers(), EMBEDDING, &input, LIMIT).await?;
        let vectors = decode(&output, count, dimensions)?;
        self.work
            .record_remote(link.peer(), started.elapsed(), count);
        Ok((vectors, receipt))
    }

    /// Measures how fast a device answers, with texts that hold nothing of the owner.
    pub(super) async fn measure(&self, link: &Link) -> Result<()> {
        let device = link.peer();
        let fresh = held(&self.work.measured)
            .remote
            .get(&device)
            .is_some_and(|(_, at)| at.elapsed() < PROBE_LIFE / 2);
        if fresh || !self.settings().ask_others {
            return Ok(());
        }
        let Some(embedder) = self.parts.models.embedder().await else {
            return Ok(());
        };
        self.work.forget(device);
        let texts = |round: usize| -> Vec<String> {
            let words = "one two three four five six seven eight nine ten ".repeat(8);
            let texts = (0..PROBE_TEXTS).map(|at| format!("{round} {at} {words}"));
            texts.collect()
        };
        for round in 0..PROBES {
            self.delegate(link, embedder.as_ref(), texts(round)).await?;
            let started = Instant::now();
            let here = embedder.embed(texts(round), TextPurpose::Passage).await;
            here.map_err(|_| Error::Invalid)?;
            self.work.record_local(started.elapsed(), PROBE_TEXTS);
        }
        Ok(())
    }

    /// The workspace of each item, or nothing for one that has to stay here.
    async fn homes(&self, items: Vec<String>) -> Option<Vec<Option<String>>> {
        let graph = self.parts.graph.clone();
        tokio::task::spawn_blocking(move || {
            graph.store().with_read_conn(|conn| {
                let homes = items.iter().map(|id| shareable_in(conn, id));
                homes.collect::<std::result::Result<Vec<Option<String>>, _>>()
            })
        })
        .await
        .ok()?
        .ok()
    }

    /// The fastest device that is worth asking, with the places of the items it may see.
    async fn helper(&self, items: Vec<String>, texts: usize) -> Option<(Id, Vec<usize>)> {
        if !self.settings().ask_others || texts > MOST_TEXTS || items.len() != texts {
            return None;
        }
        let ledger = self.existing_ledger().ok()??;
        let homes = self.homes(items).await?;
        let spaces = ledger.spaces().ok()?;
        let visible = |device: Id| -> Vec<usize> {
            let sees = |home: &String| {
                let mut shared = spaces.iter().filter(|space| space.workspace == *home);
                shared.any(|space| space.members.contains(&device))
            };
            let places = homes.iter().enumerate();
            places
                .filter(|(_, home)| home.as_ref().is_some_and(sees))
                .map(|(at, _)| at)
                .collect()
        };
        let peers = self.peers();
        let measured = held(&self.work.measured);
        peers
            .trusted()
            .map(|device| (device, visible(device)))
            .map(|(device, seen)| (plan(&measured, device, !seen.is_empty()), device, seen))
            .filter(|(plan, _, _)| plan.worthwhile())
            .min_by_key(|(plan, _, _)| plan.remote_p95)
            .map(|(_, device, seen)| (device, seen))
    }

    /// Lets `device` embed some texts. Nothing when the work did not come back whole.
    async fn embed_elsewhere(
        &self,
        embedder: &dyn TextEmbedder,
        device: Id,
        texts: Vec<String>,
    ) -> Option<Vec<Vec<f64>>> {
        let link = self.connect(device).await.ok();
        let done = match &link {
            Some(link) => self.delegate(link, embedder, texts).await.ok(),
            None => None,
        };
        if let Some(link) = link {
            link.close();
        }
        let Some((vectors, receipt)) = done else {
            self.work.forget(device);
            return None;
        };
        self.keep_receipt(&receipt).await?;
        held(&self.work.measured).done_elsewhere += 1;
        Some(vectors)
    }

    /// Notes in the audit chain who did which work. Without the note the result is not used.
    async fn keep_receipt(&self, receipt: &Receipt) -> Option<()> {
        let data_dir = self.parts.data_dir.clone();
        let fields = match json!({"receipt": receipt, "work": EMBEDDING}) {
            Value::Object(fields) => fields,
            _ => return None,
        };
        tokio::task::spawn_blocking(move || {
            record_in_chain(&data_dir, "device_work", fields, AuditRisk::High).ok()
        })
        .await
        .ok()?
        .map(|_| ())
    }
}

/// The text models of this device with the help of paired ones for background work.
pub fn with_devices(models: &TextModels, devices: &Arc<Devices>) -> TextModels {
    TextModels::from_source(Arc::new(Source {
        models: models.clone(),
        devices: Arc::clone(devices),
    }))
}

struct Source {
    models: TextModels,
    devices: Arc<Devices>,
}

impl TextModelSource for Source {
    fn embedder(&self) -> ModelFuture<'_, Option<Arc<dyn TextEmbedder>>> {
        Box::pin(async move {
            let here = self.models.embedder().await?;
            let devices = Arc::clone(&self.devices);
            Some(Arc::new(Shared { here, devices }) as Arc<dyn TextEmbedder>)
        })
    }

    fn reranker(&self) -> ModelFuture<'_, Option<Arc<dyn TextReranker>>> {
        Box::pin(self.models.reranker())
    }
}

struct Shared {
    here: Arc<dyn TextEmbedder>,
    devices: Arc<Devices>,
}

impl TextEmbedder for Shared {
    fn provider(&self) -> String {
        self.here.provider()
    }

    fn model_id(&self) -> String {
        self.here.model_id()
    }

    fn dimensions(&self) -> usize {
        self.here.dimensions()
    }

    fn embed(
        &self,
        texts: Vec<String>,
        purpose: TextPurpose,
    ) -> ModelFuture<'_, std::result::Result<Vec<Vec<f64>>, TextModelError>> {
        self.here.embed(texts, purpose)
    }

    fn embed_items(
        &self,
        items: Vec<String>,
        texts: Vec<String>,
        purpose: TextPurpose,
    ) -> ModelFuture<'_, std::result::Result<Vec<Vec<f64>>, TextModelError>> {
        Box::pin(async move {
            let helper = match purpose {
                TextPurpose::Passage => self.devices.helper(items, texts.len()).await,
                TextPurpose::Query => None,
            };
            let Some((device, places)) = helper else {
                return self.embed_here(texts, purpose).await;
            };
            let shown: Vec<String> = places.iter().map(|at| texts[*at].clone()).collect();
            let elsewhere = self.devices.embed_elsewhere(&*self.here, device, shown);
            let Some(done) = elsewhere.await else {
                return self.embed_here(texts, purpose).await;
            };
            let mut vectors: Vec<Option<Vec<f64>>> = vec![None; texts.len()];
            for (at, vector) in places.into_iter().zip(done) {
                vectors[at] = Some(vector);
            }
            let kept: Vec<usize> = (0..texts.len())
                .filter(|at| vectors[*at].is_none())
                .collect();
            if !kept.is_empty() {
                let own = kept.iter().map(|at| texts[*at].clone()).collect();
                for (at, vector) in kept.into_iter().zip(self.embed_here(own, purpose).await?) {
                    vectors[at] = Some(vector);
                }
            }
            Ok(vectors.into_iter().map(Option::unwrap_or_default).collect())
        })
    }
}

impl Shared {
    async fn embed_here(
        &self,
        texts: Vec<String>,
        purpose: TextPurpose,
    ) -> std::result::Result<Vec<Vec<f64>>, TextModelError> {
        let (count, started) = (texts.len(), Instant::now());
        let vectors = self.here.embed(texts, purpose).await?;
        if vectors.len() != count {
            return Err(TextModelError::failed("a vector is missing", false));
        }
        self.devices.work.record_local(started.elapsed(), count);
        Ok(vectors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_counts_only_when_it_is_whole() {
        let good = b"[[0.5,1.0],[0.25,0.0]]";
        assert_eq!(decode(good, 2, 2).unwrap()[1], [0.25, 0.0]);
        assert!(decode(good, 3, 2).is_err());
        assert!(decode(good, 2, 3).is_err());
        assert!(decode(b"[[null,1.0]]", 1, 2).is_err());
    }

    #[test]
    fn work_leaves_only_after_both_devices_were_measured() {
        let desk = Desk::default();
        let device = [1; 32];
        let worthwhile = |allowed| plan(&held(&desk.measured), device, allowed).worthwhile();
        assert!(!worthwhile(true));
        desk.record_local(Duration::from_millis(80), 8);
        assert!(!worthwhile(true));
        desk.record_remote(device, Duration::from_millis(72), 8);
        assert!(!worthwhile(true), "less than a fifth faster");
        desk.forget(device);
        desk.record_remote(device, Duration::from_millis(8), 8);
        assert!(worthwhile(true));
        assert!(!worthwhile(false));
        assert_eq!(desk.describe()["here_micros"], 10_000);
    }

    #[tokio::test]
    async fn a_request_waits_for_the_one_before_it() {
        let desk = Desk::default();
        let first = desk.turn(TURN).await.unwrap();
        let soon = Duration::from_millis(20);
        assert!(matches!(desk.turn(soon).await, Err(Error::Denied)));
        let (second, ()) = tokio::join!(desk.turn(TURN), async {
            tokio::time::sleep(soon).await;
            drop(first);
        });
        assert!(second.is_ok());
    }
}
