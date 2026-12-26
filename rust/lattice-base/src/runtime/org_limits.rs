//! What the signed policy of an organization allows in this process.
//!
//! Crates that cannot know the policy itself ask here: the outbound proxy, the model runtime
//! and the programs that a cloud provider ships. Without a policy everything is
//! allowed, unless the machine runs in the [sovereign profile](super::sovereign).

use std::sync::{Arc, Mutex};

/// The limits that hold for everybody on this machine, whatever their role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgLimits {
    /// Whether models of a cloud provider may be used.
    pub cloud_models: bool,
    /// Whether any other machine may be reached.
    pub outside_network: bool,
    /// The hosts that may be reached, or `None` for no such list. `*.example.com` names every
    /// host below `example.com`.
    pub hosts: Option<Vec<String>>,
    /// The models that may be used, or `None` for no such list. A final `*` matches any ending.
    pub models: Option<Vec<String>>,
}

/// The process has no policy yet.
const OPEN: OrgLimits = OrgLimits {
    cloud_models: true,
    outside_network: true,
    hosts: None,
    models: None,
};

/// Hosts that answer with a model of a provider, whichever program or pack calls them.
const PROVIDER_HOSTS: [&str; 16] = [
    "api.openai.com",
    "*.openai.azure.com",
    "api.anthropic.com",
    "generativelanguage.googleapis.com",
    "aiplatform.googleapis.com",
    "openrouter.ai",
    "api.x.ai",
    "api.groq.com",
    "api.mistral.ai",
    "api.cohere.com",
    "api.deepseek.com",
    "api.together.xyz",
    "api.fireworks.ai",
    "api.perplexity.ai",
    "api-inference.huggingface.co",
    "router.huggingface.co",
];

impl Default for OrgLimits {
    fn default() -> Self {
        OPEN
    }
}

impl OrgLimits {
    /// Nothing is allowed, for a policy that is required and cannot be read.
    pub fn closed() -> Self {
        Self {
            cloud_models: false,
            outside_network: false,
            hosts: Some(Vec::new()),
            models: Some(Vec::new()),
        }
    }

    /// The same limits, without what the sovereign profile of this machine closes for good.
    fn within_profile(self) -> Self {
        if super::sovereign::is_on() {
            Self {
                cloud_models: false,
                outside_network: false,
                ..self
            }
        } else {
            self
        }
    }

    /// Whether this model may be used, by its full reference or by its name after `provider:`.
    pub fn allows_model(&self, model: &str) -> bool {
        let Some(allowed) = &self.models else {
            return true;
        };
        let asked = model.trim().to_ascii_lowercase();
        let asked = asked.split("::").next().unwrap_or_default();
        let bare = asked.split_once(':').map_or(asked, |(_, name)| name);
        !asked.is_empty()
            && allowed.iter().any(|pattern| {
                let pattern = pattern.trim().to_ascii_lowercase();
                matches(&pattern, asked) || matches(&pattern, bare)
            })
    }

    /// Whether another machine with this name may be reached.
    pub fn allows_host(&self, host: &str) -> bool {
        let host = host
            .trim_matches(['[', ']'])
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let named = |pattern: &str| match pattern.strip_prefix("*.") {
            Some(parent) => host
                .strip_suffix(parent)
                .is_some_and(|rest| rest.ends_with('.')),
            None => pattern == host,
        };
        if !self.outside_network {
            return false;
        }
        if !self.cloud_models && PROVIDER_HOSTS.into_iter().any(named) {
            return false;
        }
        match &self.hosts {
            None => true,
            Some(hosts) => hosts
                .iter()
                .any(|host| named(&host.trim().to_ascii_lowercase())),
        }
    }
}

fn matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => pattern == name,
    }
}

static CURRENT: Mutex<Option<Arc<OrgLimits>>> = Mutex::new(None);

/// The limits that hold now.
pub fn current() -> Arc<OrgLimits> {
    let mut current = super::lock(&CURRENT);
    Arc::clone(current.get_or_insert_with(|| Arc::new(OPEN.within_profile())))
}

/// Puts new limits in force. When this returns, every permit and prompt cached under the old
/// ones has ended.
///
/// They never reach beyond the sovereign profile of this machine.
pub fn enforce(limits: OrgLimits) {
    let limits = limits.within_profile();
    {
        let mut current = super::lock(&CURRENT);
        let unchanged = match &*current {
            Some(before) => **before == limits,
            None => limits == OPEN.within_profile(),
        };
        if unchanged {
            return;
        }
        *current = Some(Arc::new(limits));
    }
    super::epoch::advance_policy();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(names: &[&str]) -> OrgLimits {
        OrgLimits {
            models: Some(names.iter().map(|name| (*name).to_owned()).collect()),
            ..OPEN
        }
    }

    #[test]
    fn a_model_is_named_in_full_or_by_its_start() {
        let limits = models(&["mlx-community/Qwen3*", "ollama:llama3.2"]);
        for allowed in [
            "mlx-community/qwen3-8b",
            "mlx:mlx-community/Qwen3-8B",
            "mlx-community/Qwen3-8B::ann@example.com",
            "OLLAMA:llama3.2",
        ] {
            assert!(limits.allows_model(allowed), "{allowed}");
        }
        for refused in [
            "",
            "ollama:llama3.2-vision",
            "llama3.2",
            "/tmp/mlx-community/Qwen3-8B",
            "gpt-5",
        ] {
            assert!(!limits.allows_model(refused), "{refused}");
        }
        assert!(!models(&[]).allows_model("anything"));
        assert!(OPEN.allows_model("anything"));
    }

    #[test]
    fn a_cloud_ban_closes_provider_hosts_for_every_purpose() {
        let limits = OrgLimits {
            cloud_models: false,
            ..OPEN
        };
        for refused in ["api.openai.com", "API.OpenAI.com.", "corp.openai.azure.com"] {
            assert!(!limits.allows_host(refused), "{refused}");
        }
        assert!(limits.allows_host("openai.azure.com.example.org"));
        assert!(limits.allows_host("example.org"));
    }

    #[test]
    fn a_host_list_names_hosts_and_their_children() {
        let limits = OrgLimits {
            hosts: Some(vec!["git.corp.example".into(), "*.Siem.example".into()]),
            ..OPEN
        };
        assert!(limits.allows_host("git.corp.example"));
        assert!(limits.allows_host("a.b.siem.example"));
        for refused in ["siem.example", "evilsiem.example", "x.git.corp.example"] {
            assert!(!limits.allows_host(refused), "{refused}");
        }
        assert!(!OrgLimits::closed().allows_host("git.corp.example"));
    }
}
