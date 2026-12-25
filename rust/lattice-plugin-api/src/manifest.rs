//! `pack.json`: what a pack is, what it offers and everything it may ask for.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::schema::{check_schema, validate, SchemaError};
use crate::types::{StreamProtocol, PROTOCOL_MAJOR, PROTOCOL_MINOR};

/// Format name of this manifest generation.
pub const MANIFEST_FORMAT: &str = "lattice.pack.v1";

/// Largest `pack.json`.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;

/// HTTP methods that only read. Every other method needs the declared effect `http.send`.
pub const READ_METHODS: &[&str] = &["GET", "HEAD", "OPTIONS", "PROPFIND", "REPORT"];

const WRITE_METHODS: &[&str] = &["POST", "PUT", "PATCH", "DELETE", "MKCALENDAR"];

/// Effect that covers HTTP requests which change something.
pub const HTTP_SEND: &str = "http.send";

/// Effect that covers opening a device.
pub const DEVICE_OPEN: &str = "device.open";

/// Languages that every text for people has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    pub en: String,
    pub ko: String,
}

impl Text {
    fn check(&self, path: &str, longest: usize) -> Result<(), SchemaError> {
        for (language, text) in [("en", &self.en), ("ko", &self.ko)] {
            let characters = text.trim().chars().count();
            if characters == 0 || characters > longest {
                return problem(
                    &format!("{path}/{language}"),
                    format!("needs 1 to {longest} characters"),
                );
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackKind {
    /// A component that runs inside the plugin host process.
    Wasm,
    /// A program that runs in its own sandboxed process.
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Protocol {
    pub major: u32,
    pub minor: u32,
}

/// Worker pool of a native pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pool {
    Data,
    Media,
}

/// Ceilings for one invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub memory_mib: u32,
    pub timeout_ms: u32,
    pub output_mib: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_mib: 64,
            timeout_ms: 5_000,
            output_mib: 16,
        }
    }
}

/// Network access through the egress process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpCapability {
    pub methods: Vec<String>,
    /// Exact host names, or `*.` and a domain for its subdomains.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// The owner may add hosts, for example a calendar server of their own.
    #[serde(default)]
    pub user_hosts: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Durability {
    /// Belongs to the owner: part of backups, removed only when they say so.
    Authoritative,
    /// Can be rebuilt: dropped when space runs out.
    Derived,
}

/// The pack's own records, separate for every workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreCapability {
    pub durability: Durability,
    pub max_mib: u32,
    /// Encrypts values at rest, for example ledgers and contracts.
    #[serde(default)]
    pub encrypted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Device {
    Serial,
    Usb,
}

/// A program on this computer that packs can join through its own local socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalApp {
    Blender,
}

/// What only a native pack can have. Its sandbox is built from these.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NativeCapabilities {
    /// Devices it may open, each time after the effect `device.open` is approved. The sandbox
    /// opens only a device whose full name is in the field `port` or `device` of the input.
    pub devices: Vec<Device>,
    /// Programs that are open on this computer and that it may join.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<LocalApp>,
    /// Connections to programs on this computer.
    pub loopback: bool,
    /// Outside connections that the egress process opens.
    pub streams: Vec<StreamProtocol>,
    /// Programs it may start, by file name.
    pub child_processes: Vec<String>,
    pub gpu: bool,
    /// Models it may run in the shared inference process, by name.
    pub inference: Vec<String>,
}

/// A page for other devices of the owner on the same network. It is served only while the owner
/// has it switched on, from an address of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NearbyCapability {
    /// Folder inside `ui` that has the page.
    pub page: String,
}

/// Everything the pack may ask the application for. What is absent is denied.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Capabilities {
    /// Search and read the knowledge graph with the caller's own access.
    pub graph: bool,
    /// Stages of extracted documents it may open, for example `text` or `tables`.
    pub documents: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http: Option<HttpCapability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<StoreCapability>,
    /// Ask the local chat model.
    pub model: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nearby: Option<NearbyCapability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeCapabilities>,
}

/// Files that an action takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSlot {
    pub slot: String,
    /// Media types, or a type and `/*`.
    pub media_types: Vec<String>,
    #[serde(default)]
    pub required: bool,
    /// Accepts more than one file.
    #[serde(default)]
    pub many: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub name: String,
    pub title: Text,
    pub description: Text,
    /// JSON Schema of the input object.
    pub input: Value,
    /// JSON Schema of the output.
    pub output: Value,
    #[serde(default)]
    pub inputs: Vec<InputSlot>,
    /// Kinds of effects this action may ask for.
    #[serde(default)]
    pub effects: Vec<String>,
}

/// How an effect is approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectGrade {
    /// A draft or change inside the owner's own data, approved by a rule or by hand.
    A3,
    /// Reaches other people, money or devices, or cannot be undone: the owner confirms every time.
    A4,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub kind: String,
    pub grade: EffectGrade,
    pub title: Text,
}

/// Approval that a call of an action needs, computed from the manifest and never declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    /// Works only on what it is given.
    A0,
    /// Reads the owner's workspace or keeps its own records.
    A1,
    /// Reads from the network, or touches programs on this computer.
    A2,
    A3,
    A4,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Address of the JSON Schema, for editors.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub json_schema: Option<String>,
    pub schema: String,
    pub id: String,
    pub version: String,
    pub kind: PackKind,
    pub protocol: Protocol,
    pub name: Text,
    pub description: Text,
    pub license: String,
    /// Shows how packs are made. Releases leave it out.
    #[serde(default)]
    pub example: bool,
    /// Still has to prove its worth against a measured target. Releases leave it out, and the
    /// application marks it as experimental.
    #[serde(default)]
    pub labs: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<Pool>,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub capabilities: Capabilities,
    pub actions: Vec<Action>,
    #[serde(default)]
    pub effects: Vec<Effect>,
}

impl Manifest {
    /// Reads and checks a manifest. A manifest that this returns needs no further checks.
    pub fn parse(bytes: &[u8]) -> Result<Self, SchemaError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return problem("", format!("is larger than {MAX_MANIFEST_BYTES} bytes"));
        }
        let manifest: Self = serde_json::from_slice(bytes).map_err(|error| SchemaError {
            path: "/".into(),
            message: error.to_string(),
        })?;
        manifest.check()?;
        Ok(manifest)
    }

    pub fn action(&self, name: &str) -> Option<&Action> {
        self.actions.iter().find(|action| action.name == name)
    }

    pub fn effect(&self, kind: &str) -> Option<&Effect> {
        self.effects.iter().find(|effect| effect.kind == kind)
    }

    /// Path of the entry file inside a bundle.
    pub fn entry(&self, target: &str) -> String {
        match self.kind {
            PackKind::Wasm => "pack.wasm".into(),
            PackKind::Native if target.contains("windows") => {
                format!("bin/{target}/{}.exe", self.id)
            }
            PackKind::Native => format!("bin/{target}/{}", self.id),
        }
    }

    /// Approval that calling an action needs.
    pub fn approval(&self, action: &Action) -> Approval {
        let declared = action
            .effects
            .iter()
            .filter_map(|kind| self.effect(kind))
            .map(|effect| match effect.grade {
                EffectGrade::A3 => Approval::A3,
                EffectGrade::A4 => Approval::A4,
            })
            .max();
        let capabilities = &self.capabilities;
        let native = capabilities.native.as_ref();
        let outward = capabilities.http.is_some()
            || native.is_some_and(|native| {
                native.loopback
                    || !native.streams.is_empty()
                    || !native.devices.is_empty()
                    || !native.apps.is_empty()
                    || !native.child_processes.is_empty()
            });
        let inward = capabilities.graph
            || capabilities.model
            || capabilities.store.is_some()
            || !capabilities.documents.is_empty();
        let from_capabilities = if outward {
            Approval::A2
        } else if inward {
            Approval::A1
        } else {
            Approval::A0
        };
        declared.map_or(from_capabilities, |grade| grade.max(from_capabilities))
    }

    /// Checks one call before it starts: the action, its input and its files.
    pub fn check_call<'a>(
        &self,
        action: &str,
        input: &Value,
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<&Action, SchemaError> {
        let Some(action) = self.action(action) else {
            return problem(
                "/action",
                format!("`{action}` is not an action of {}", self.id),
            );
        };
        validate(&action.input, input).map_err(|error| SchemaError {
            path: if error.path == "/" {
                "/input".into()
            } else {
                format!("/input{}", error.path)
            },
            message: error.message,
        })?;
        let mut counts = vec![0_usize; action.inputs.len()];
        for (slot, media_type) in files {
            let Some(index) = action.inputs.iter().position(|input| input.slot == slot) else {
                return problem("/inputs", format!("`{slot}` is not a slot of this action"));
            };
            let accepted = &action.inputs[index];
            if !accepted
                .media_types
                .iter()
                .any(|pattern| media_type_matches(pattern, media_type))
            {
                return problem(
                    &format!("/inputs/{slot}"),
                    format!("does not accept `{media_type}`"),
                );
            }
            counts[index] += 1;
            if counts[index] > 1 && !accepted.many {
                return problem(&format!("/inputs/{slot}"), "accepts one file only");
            }
        }
        for (accepted, count) in action.inputs.iter().zip(counts) {
            if accepted.required && count == 0 {
                return problem(&format!("/inputs/{}", accepted.slot), "is required");
            }
        }
        Ok(action)
    }

    fn check(&self) -> Result<(), SchemaError> {
        if self.schema != MANIFEST_FORMAT {
            return problem("/schema", format!("must be `{MANIFEST_FORMAT}`"));
        }
        if self.protocol.major != PROTOCOL_MAJOR || self.protocol.minor > PROTOCOL_MINOR {
            return problem(
                "/protocol",
                format!(
                    "needs protocol {}.{}; this application offers {PROTOCOL_MAJOR}.{PROTOCOL_MINOR}",
                    self.protocol.major, self.protocol.minor
                ),
            );
        }
        if !is_pack_id(&self.id) {
            return problem(
                "/id",
                "must be 1 to 48 lowercase letters and digits, joined by single hyphens",
            );
        }
        if !is_version(&self.version) {
            return problem("/version", "must be three numbers such as `1.0.0`");
        }
        self.name.check("/name", 60)?;
        self.description.check("/description", 400)?;
        if self.license.trim().is_empty() || self.license.len() > 100 {
            return problem("/license", "must be an SPDX expression");
        }
        self.check_kind()?;
        self.check_limits()?;
        self.check_capabilities()?;
        self.check_effects()?;
        self.check_actions()
    }

    fn check_kind(&self) -> Result<(), SchemaError> {
        match self.kind {
            PackKind::Wasm => {
                if self.pool.is_some() {
                    return problem("/pool", "belongs to native packs only");
                }
                if self.capabilities.native.is_some() {
                    return problem("/capabilities/native", "belongs to native packs only");
                }
            }
            PackKind::Native => {
                if self.pool.is_none() {
                    return problem("/pool", "is required for a native pack");
                }
            }
        }
        Ok(())
    }

    fn check_limits(&self) -> Result<(), SchemaError> {
        let (memory, timeout) = match self.kind {
            PackKind::Wasm => (256, 60_000),
            PackKind::Native => (8_192, 3_600_000),
        };
        for (field, value, most) in [
            ("memory_mib", self.limits.memory_mib, memory),
            ("timeout_ms", self.limits.timeout_ms, timeout),
            ("output_mib", self.limits.output_mib, 1_024),
        ] {
            if value == 0 || value > most {
                return problem(&format!("/limits/{field}"), format!("must be 1 to {most}"));
            }
        }
        Ok(())
    }

    fn check_capabilities(&self) -> Result<(), SchemaError> {
        let capabilities = &self.capabilities;
        unique(
            "/capabilities/documents",
            capabilities.documents.iter().map(String::as_str),
            is_name,
        )?;
        if let Some(store) = &capabilities.store {
            if store.max_mib == 0 || store.max_mib > 4_096 {
                return problem("/capabilities/store/max_mib", "must be 1 to 4096");
            }
        }
        if let Some(http) = &capabilities.http {
            self.check_http(http)?;
        }
        if let Some(nearby) = &capabilities.nearby {
            if !is_name(&nearby.page) {
                return problem("/capabilities/nearby/page", "must be the name of a folder");
            }
        }
        if let Some(native) = &capabilities.native {
            unique(
                "/capabilities/native/child_processes",
                native.child_processes.iter().map(String::as_str),
                is_program_name,
            )?;
            unique(
                "/capabilities/native/inference",
                native.inference.iter().map(String::as_str),
                is_model_name,
            )?;
            if !native.devices.is_empty()
                && self
                    .effect(DEVICE_OPEN)
                    .is_none_or(|effect| effect.grade != EffectGrade::A4)
            {
                return problem(
                    "/capabilities/native/devices",
                    format!("needs the effect `{DEVICE_OPEN}` with grade a4"),
                );
            }
        }
        Ok(())
    }

    fn check_http(&self, http: &HttpCapability) -> Result<(), SchemaError> {
        unique(
            "/capabilities/http/methods",
            http.methods.iter().map(String::as_str),
            |method| READ_METHODS.contains(&method) || WRITE_METHODS.contains(&method),
        )?;
        if http.methods.is_empty() {
            return problem("/capabilities/http/methods", "needs at least one method");
        }
        let writes = http
            .methods
            .iter()
            .any(|method| WRITE_METHODS.contains(&method.as_str()));
        if writes
            && self
                .effect(HTTP_SEND)
                .is_none_or(|effect| effect.grade != EffectGrade::A4)
        {
            return problem(
                "/capabilities/http/methods",
                format!(
                    "a method that changes something needs the effect `{HTTP_SEND}` with grade a4"
                ),
            );
        }
        unique(
            "/capabilities/http/hosts",
            http.hosts.iter().map(String::as_str),
            is_host_pattern,
        )?;
        if http.hosts.is_empty() && !http.user_hosts {
            return problem("/capabilities/http/hosts", "needs a host, or `user_hosts`");
        }
        Ok(())
    }

    fn check_effects(&self) -> Result<(), SchemaError> {
        unique(
            "/effects",
            self.effects.iter().map(|effect| effect.kind.as_str()),
            is_effect_kind,
        )?;
        for (index, effect) in self.effects.iter().enumerate() {
            effect.title.check(&format!("/effects/{index}/title"), 80)?;
            if !self
                .actions
                .iter()
                .any(|action| action.effects.contains(&effect.kind))
            {
                return problem(&format!("/effects/{index}"), "is used by no action");
            }
        }
        Ok(())
    }

    fn check_actions(&self) -> Result<(), SchemaError> {
        if self.actions.is_empty() || self.actions.len() > 32 {
            return problem("/actions", "needs 1 to 32 actions");
        }
        unique(
            "/actions",
            self.actions.iter().map(|action| action.name.as_str()),
            is_name,
        )?;
        for (index, action) in self.actions.iter().enumerate() {
            let here = format!("/actions/{index}");
            action.title.check(&format!("{here}/title"), 60)?;
            action
                .description
                .check(&format!("{here}/description"), 600)?;
            for (field, schema) in [("input", &action.input), ("output", &action.output)] {
                check_schema(schema).map_err(|error| SchemaError {
                    path: format!("{here}/{field}{}", error.path),
                    message: error.message,
                })?;
            }
            if action.input.get("type").and_then(Value::as_str) != Some("object") {
                return problem(&format!("{here}/input/type"), "must be `object`");
            }
            unique(
                &format!("{here}/inputs"),
                action.inputs.iter().map(|input| input.slot.as_str()),
                is_name,
            )?;
            for (slot, input) in action.inputs.iter().enumerate() {
                if input.media_types.is_empty()
                    || !input
                        .media_types
                        .iter()
                        .all(|media| is_media_pattern(media))
                {
                    return problem(
                        &format!("{here}/inputs/{slot}/media_types"),
                        "needs media types such as `text/csv` or `image/*`",
                    );
                }
            }
            for kind in &action.effects {
                if self.effect(kind).is_none() {
                    return problem(
                        &format!("{here}/effects"),
                        format!("`{kind}` is not declared under `effects`"),
                    );
                }
            }
        }
        Ok(())
    }
}

fn problem<T>(path: &str, message: impl Into<String>) -> Result<T, SchemaError> {
    Err(SchemaError {
        path: if path.is_empty() { "/" } else { path }.to_string(),
        message: message.into(),
    })
}

fn unique<'a>(
    path: &str,
    names: impl Iterator<Item = &'a str>,
    valid: impl Fn(&str) -> bool,
) -> Result<(), SchemaError> {
    let mut seen = BTreeSet::new();
    for name in names {
        if !valid(name) {
            return problem(path, format!("`{name}` is not a valid name here"));
        }
        if !seen.insert(name) {
            return problem(path, format!("`{name}` appears twice"));
        }
    }
    Ok(())
}

/// `sheet-formula`: also the folder name, the crate name and the file name of a native pack.
pub fn is_pack_id(id: &str) -> bool {
    id.len() <= 48
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

/// `1.2.3`, without leading zeros or a suffix.
pub fn is_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            part.parse::<u32>()
                .is_ok_and(|number| number.to_string() == *part)
        })
}

fn is_name(name: &str) -> bool {
    name.len() <= 48
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn is_effect_kind(kind: &str) -> bool {
    kind.contains('.') && kind.split('.').all(is_name)
}

fn is_program_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-+".contains(&byte))
}

fn is_model_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name.split('/').all(is_program_name)
}

fn is_host_pattern(host: &str) -> bool {
    let name = host.strip_prefix("*.").unwrap_or(host);
    let labels: Vec<&str> = name.split('.').collect();
    name.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
        && labels
            .last()
            .is_some_and(|label| label.starts_with(|c: char| c.is_ascii_lowercase()))
}

fn is_media_pattern(pattern: &str) -> bool {
    let token = |text: &str| {
        !text.is_empty()
            && text.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".+-".contains(&byte)
            })
    };
    pattern
        .split_once('/')
        .is_some_and(|(family, subtype)| token(family) && (subtype == "*" || token(subtype)))
}

fn media_type_matches(pattern: &str, media_type: &str) -> bool {
    let essence = media_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match pattern.strip_suffix("/*") {
        Some(family) => essence
            .split_once('/')
            .is_some_and(|(actual, _)| actual == family),
        None => essence == pattern,
    }
}

/// True when a host name is covered by a pattern of the manifest.
pub fn host_matches(pattern: &str, host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    match pattern.strip_prefix("*.") {
        Some(domain) => host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.')),
        None => host == pattern,
    }
}
