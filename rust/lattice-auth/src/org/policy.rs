use std::collections::BTreeMap;

use lattice_base::resource::tenants::{Amount, Quota};
use lattice_base::runtime::org_limits::OrgLimits;
use serde::{Deserialize, Serialize};

use super::rules::{Caller, DenyRule};

/// The form of the policy that this version reads.
pub const POLICY_FORMAT: u32 = 1;
const MAX_ENTRIES: usize = 512;

fn yes() -> bool {
    true
}

/// Where audit events are sent as well.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditForward {
    /// Takes a POST with a list of events. HTTPS, or a collector on this machine.
    pub url: String,
}

impl AuditForward {
    fn host(&self) -> Option<&str> {
        let (_, rest) = self.url.split_once("://")?;
        let authority = rest.split(['/', '?', '#']).next()?;
        if authority.contains(['@', '\\']) || authority.chars().any(char::is_whitespace) {
            return None;
        }
        let host = match authority.strip_prefix('[') {
            Some(literal) => literal.split_once(']')?.0,
            None => authority.split(':').next()?,
        };
        (!host.is_empty()).then_some(host)
    }

    fn is_here(&self) -> bool {
        matches!(self.host(), Some("127.0.0.1" | "::1" | "localhost"))
    }

    fn check(&self, outside: bool) -> Result<(), String> {
        let sealed = self.url.starts_with("https://");
        let plain = self.url.starts_with("http://");
        if self.host().is_none() || !(sealed || (plain && self.is_here())) {
            return Err("audit_forward needs an https address, or one on this machine".into());
        }
        if !outside && !self.is_here() {
            return Err(
                "audit_forward names another machine, and outside_network is closed".into(),
            );
        }
        Ok(())
    }
}

/// What one tenant may use of this machine at the same time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TenantShare {
    /// Answers of the models that are written at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u32>,
    /// What these answers keep in memory for their context. Weights of a model serve everybody
    /// and count for nobody.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u64>,
    /// The same on the graphics processor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_mb: Option<u64>,
    /// A tenant with weight 2 gets twice the share of one with weight 1 while both wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u32>,
}

impl TenantShare {
    fn quota(&self) -> Quota {
        let bytes = |mb: Option<u64>| mb.map_or(u64::MAX, |mb| mb.saturating_mul(1024 * 1024));
        Quota {
            most: Amount {
                requests: self.requests.map_or(u64::MAX, u64::from),
                memory: bytes(self.memory_mb),
                gpu: bytes(self.gpu_mb),
            },
            weight: self.weight.unwrap_or(1),
        }
    }
}

/// What an organization decided for the machines enrolled with its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrgPolicy {
    pub format: u32,
    pub organization_id: String,
    /// Grows with every policy of the organization, so that an older one cannot come back.
    pub sequence: u64,
    /// Seconds since 1970.
    pub issued_at: i64,
    /// Seconds since 1970. The limits stay in force after it, and the state says "expired".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default = "yes")]
    pub cloud_models: bool,
    #[serde(default = "yes")]
    pub outside_network: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside_hosts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_retention_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_forward: Option<AuditForward>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<DenyRule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tenants: BTreeMap<String, TenantShare>,
    /// Ends the organization's hold on this machine.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub release: bool,
}

impl OrgPolicy {
    /// Says what is wrong with a policy that its signer should not have signed.
    pub(super) fn check(&self) -> Result<(), String> {
        if self.format != POLICY_FORMAT {
            return Err(format!(
                "this version reads policy format {POLICY_FORMAT}, not {}",
                self.format
            ));
        }
        if self.organization_id.trim().is_empty() {
            return Err("organization_id is empty".into());
        }
        if self.sequence == 0 {
            return Err("sequence starts at 1".into());
        }
        if self.audit_retention_days == Some(0) {
            return Err("audit_retention_days must be at least 1".into());
        }
        if let Some(forward) = &self.audit_forward {
            forward.check(self.outside_network)?;
        }
        let lists = [
            self.outside_hosts.as_deref().unwrap_or_default().len(),
            self.models.as_deref().unwrap_or_default().len(),
            self.deny.len(),
            self.tenants.len(),
        ];
        if lists.into_iter().any(|entries| entries > MAX_ENTRIES) {
            return Err(format!("a list holds more than {MAX_ENTRIES} entries"));
        }
        if let Some(tenant) = self
            .tenants
            .keys()
            .find(|tenant| !crate::enterprise::is_valid_tenant_id(tenant))
        {
            return Err(format!("{tenant:?} is not a tenant id"));
        }
        if self.tenants.values().any(|share| {
            share.requests == Some(0) || share.weight == Some(0) || share.weight > Some(1000)
        }) {
            return Err("a tenant needs at least one request and a weight from 1 to 1000".into());
        }
        self.deny.iter().try_for_each(DenyRule::check)
    }

    pub fn limits(&self) -> OrgLimits {
        let collector = self.audit_forward.as_ref().and_then(AuditForward::host);
        let hosts = self.outside_hosts.clone().map(|mut hosts| {
            hosts.extend(collector.map(str::to_owned));
            hosts
        });
        OrgLimits {
            cloud_models: self.cloud_models,
            outside_network: self.outside_network,
            hosts,
            models: self.models.clone(),
        }
    }

    /// What each tenant may hold of this machine at once.
    pub fn quotas(&self) -> BTreeMap<String, Quota> {
        let tenants = self.tenants.iter();
        tenants
            .map(|(tenant, share)| (tenant.clone(), share.quota()))
            .collect()
    }

    /// The first rule that forbids this request.
    pub fn denies(&self, caller: &Caller<'_>) -> Option<&DenyRule> {
        self.deny.iter().find(|rule| rule.covers(caller))
    }

    pub fn is_expired(&self, now: i64) -> bool {
        self.expires_at.is_some_and(|end| now >= end)
    }
}
