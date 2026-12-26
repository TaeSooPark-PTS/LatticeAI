//! What a signed policy asks of a running gateway: keep the policy in place, remove audit
//! events that are older than it allows and hand new ones to the organization's collector.

use std::sync::Arc;
use std::time::Duration;

use lattice_auth::audit::{audit_log_path, try_prune_audit_events_before};
use lattice_auth::audit_keep::{mark_sent, prune_chain, unsent};
use lattice_auth::org::{OrgPolicy, Standing};
use lattice_auth::AuthState;
use lattice_base::resource::grid_wait;
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::proxy::OutboundProxy;
use serde_json::{json, Value};

const CHECK: Duration = Duration::from_secs(30);
const PRUNE_EVERY: i64 = 3_600;
const DAY: i64 = 86_400;
const BATCH: usize = 200;
/// Batches of one round, so that a long backlog does not hold the round forever.
const BATCHES: usize = 50;
const SEND_LIMIT: Duration = Duration::from_secs(20);

/// The duties of one gateway.
pub struct OrgDuty {
    auth: Arc<AuthState>,
    proxy: Option<Arc<OutboundProxy>>,
    pruned: Option<(u64, i64)>,
}

impl OrgDuty {
    pub fn new(auth: Arc<AuthState>) -> Self {
        Self {
            auth,
            proxy: None,
            pruned: None,
        }
    }

    /// Sends through this proxy instead of the one of the process.
    pub fn through(mut self, proxy: Arc<OutboundProxy>) -> Self {
        self.proxy = Some(proxy);
        self
    }

    pub(super) async fn run(mut self) {
        loop {
            self.round().await;
            grid_wait(CHECK).await;
        }
    }

    /// Does everything that is due once.
    pub async fn round(&mut self) {
        let auth = Arc::clone(&self.auth);
        let looked = tokio::task::spawn_blocking(move || {
            auth.org().refresh();
            auth.org().standing()
        });
        let policy = match looked.await {
            Ok(Standing::Managed(policy)) => policy,
            Ok(Standing::Free | Standing::Broken(_)) => return,
            Err(error) => {
                tracing::warn!("the organization policy could not be read: {error}");
                return;
            }
        };
        if let Some(forward) = &policy.audit_forward {
            let outcome = self.forward(&forward.url).await;
            if let Err(why) = &outcome {
                tracing::warn!("audit events could not be handed over: {why}");
            }
            self.auth.org().note_forwarding(outcome);
        }
        self.keep_to_retention(&policy).await;
    }

    async fn keep_to_retention(&mut self, policy: &OrgPolicy) {
        let Some(days) = policy.audit_retention_days else {
            return;
        };
        let now = self.auth.clock().now() as i64;
        let rested = matches!(self.pruned, Some((sequence, at))
            if sequence == policy.sequence && (0..PRUNE_EVERY).contains(&(now - at)));
        if rested {
            return;
        }
        let cutoff = lattice_auth::audit::iso_before(now, i64::from(days) * DAY);
        let data_dir = self.auth.config().data_dir.clone();
        let sent_only = policy.audit_forward.is_some();
        let done = tokio::task::spawn_blocking(move || {
            let removed = prune_chain(&data_dir, &cutoff, sent_only)?;
            try_prune_audit_events_before(&audit_log_path(&data_dir), &cutoff)?;
            Ok::<_, String>(removed)
        });
        match done.await {
            Ok(Ok(removed)) => {
                self.pruned = Some((policy.sequence, now));
                if removed > 0 {
                    tracing::info!(removed, days, "old audit events removed");
                }
            }
            Ok(Err(why)) => tracing::warn!("old audit events could not be removed: {why}"),
            Err(error) => tracing::warn!("old audit events could not be removed: {error}"),
        }
    }

    /// Sends what is new, oldest first, and says how many events the collector took.
    async fn forward(&self, url: &str) -> Result<u64, String> {
        let client = HttpClientSpec::new(HttpPurpose::AuditCollector)
            .timeout(SEND_LIMIT)
            .refuse_redirects()
            .build()
            .map_err(|error| error.to_string())?
            .for_origin(url);
        let client = match &self.proxy {
            Some(proxy) => client.through(Arc::clone(proxy)),
            None => client,
        };
        let mut sent = 0;
        for _ in 0..BATCHES {
            let data_dir = self.auth.config().data_dir.clone();
            let outbox = tokio::task::spawn_blocking(move || unsent(&data_dir, BATCH))
                .await
                .map_err(|error| error.to_string())??;
            if outbox.events.is_empty() {
                break;
            }
            let more = outbox.events.len() == BATCH;
            // WHY: each hand-over is an event itself, and must not cause the next one.
            if !outbox.events.iter().all(|event| is_own(&event["event"])) {
                let body = json!({ "format": 1, "events": outbox.events });
                let answer = client
                    .post(url)
                    .json(&body)
                    .send()
                    .await
                    .map_err(|error| error.without_url().to_string())?;
                if !answer.status().is_success() {
                    return Err(format!("the collector answered {}", answer.status()));
                }
                sent += outbox.events.len() as u64;
            }
            let data_dir = self.auth.config().data_dir.clone();
            tokio::task::spawn_blocking(move || mark_sent(&data_dir, outbox.until))
                .await
                .map_err(|error| error.to_string())??;
            if !more {
                break;
            }
        }
        Ok(sent)
    }
}

/// Whether the event only says that events were handed to the collector.
fn is_own(event: &Value) -> bool {
    event["event_type"] == "egress_send" && event["purpose"] == HttpPurpose::AuditCollector.label()
}
