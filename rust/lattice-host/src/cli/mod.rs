mod backup;
mod bundle;
mod chat;
mod doctor;
mod doctor_repair;
mod ingest;
mod mcp_stdio;
mod models;
mod open;
mod org;
mod search;
mod serve;
mod stream;

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::time::Duration;

use lattice_egress::{Client, Method, RequestBuilder, Response, Url};
use serde_json::Value;

type Result<T = ()> = std::result::Result<T, Error>;

struct Error(u8, String);

fn usage(message: impl Into<String>) -> Error {
    Error(2, message.into())
}

fn failure(message: impl ToString) -> Error {
    Error(1, message.to_string())
}

struct Args {
    positionals: Vec<String>,
    options: BTreeMap<String, String>,
}

impl Args {
    fn parse(raw: Vec<String>, flags: &[&str], values: &[&str]) -> Result<Self> {
        let mut args = Self {
            positionals: Vec::new(),
            options: BTreeMap::new(),
        };
        let mut iter = raw.into_iter().peekable();
        while let Some(arg) = iter.next() {
            if arg == "--" {
                args.positionals.extend(iter);
                break;
            }
            if !arg.starts_with('-') {
                args.positionals.push(arg);
                continue;
            }
            let (flag, inline) = arg
                .split_once('=')
                .map_or((arg.as_str(), None), |(key, value)| (key, Some(value)));
            let value = if ["--host", "--port"].contains(&flag) || values.contains(&flag) {
                inline
                    .map(str::to_string)
                    .or_else(|| iter.next_if(|next| !next.starts_with("--")))
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| usage(format!("{flag} needs a value")))?
            } else if flags.contains(&flag) && inline.is_none() {
                String::new()
            } else {
                return Err(usage(format!("unknown option {arg}")));
            };
            args.options.insert(flag.to_owned(), value);
        }
        Ok(args)
    }

    fn get(&self, flag: &str) -> Option<&str> {
        self.options.get(flag).map(String::as_str)
    }

    fn has(&self, flag: &str) -> bool {
        self.options.contains_key(flag)
    }
}

struct Gateway {
    client: Client,
    origin: Url,
    token: Option<String>,
}

fn discovered() -> Option<lattice_host::gateway::discovery::HostDiscovery> {
    let path = lattice_host::gateway::discovery::discovery_path()?;
    lattice_host::gateway::discovery::read(&path)
}

impl Gateway {
    fn new(args: &Args) -> Result<Self> {
        let discovery = discovered();
        let explicit_target = args.has("--host")
            || args.has("--port")
            || env("LATTICEAI_HOST").is_some()
            || env("LATTICEAI_HOST_PORT").is_some()
            || env("LATTICEAI_PORT").is_some();
        let host = args
            .get("--host")
            .map(str::to_owned)
            .or_else(|| env("LATTICEAI_HOST"))
            .unwrap_or_else(|| "127.0.0.1".into());
        let host = match host.as_str() {
            "0.0.0.0" => "127.0.0.1".into(),
            "::" => "[::1]".into(),
            input if input.parse::<std::net::Ipv6Addr>().is_ok() => format!("[{input}]"),
            _ => host,
        };
        if host.contains(['/', '\\', '?', '#', '@', '%']) || host.chars().any(char::is_whitespace) {
            return Err(usage("host must be a bare host"));
        }
        let port = args
            .get("--port")
            .map(str::to_owned)
            .or_else(|| env("LATTICEAI_HOST_PORT"))
            .or_else(|| env("LATTICEAI_PORT"))
            .or_else(|| {
                discovery
                    .as_ref()
                    .filter(|_| !explicit_target)
                    .map(|record| record.port.to_string())
            })
            .unwrap_or_else(|| lattice_host::supervisor::DEFAULT_PORT.to_string());
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| usage("port must be a number from 1 to 65535"))?;
        let origin = Url::parse(&format!("http://{host}:{port}"))
            .map_err(|_| usage("host must be a bare host"))?;
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .refuse_redirects()
        .bypass_proxy()
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(120))
        .build()
        .map_err(failure)?
        .for_origin(origin.as_str());
        let discovered_token = discovery
            .filter(|record| {
                record.port == port
                    && Url::parse(&record.origin)
                        .ok()
                        .is_some_and(|known| known.host_str() == origin.host_str())
            })
            .and_then(|record| record.token);
        Ok(Self {
            client,
            origin,
            token: env("LATTICEAI_API_TOKEN").or(discovered_token),
        })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let url = self.origin.join(path).expect("known gateway route");
        self.at(method, url)
    }

    fn at(&self, method: Method, url: Url) -> RequestBuilder {
        let request = self
            .client
            .request(method, url)
            .header(lattice_auth::csrf::CLIENT_HEADER, "cli");
        match &self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response> {
        let response = request.send().await.map_err(|_| {
            Error(
                3,
                format!(
                    "Cannot reach Lattice AI at {}",
                    self.origin.origin().ascii_serialization()
                ),
            )
        })?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        if status.is_redirection() {
            return Err(Error(
                3,
                format!(
                    "Lattice AI gateway sent a redirect (HTTP {})",
                    status.as_u16()
                ),
            ));
        }
        let detail = response
            .bytes()
            .await
            .ok()
            .and_then(|body| serde_json::from_slice::<Value>(&body).ok())
            .and_then(|body| {
                body.get("detail").and_then(|detail| {
                    detail
                        .as_str()
                        .or_else(|| detail.get(0)?.get("msg")?.as_str())
                        .map(str::to_owned)
                })
            })
            .unwrap_or_default();
        if matches!(status.as_u16(), 401 | 403) {
            let hint = if self.token.is_some() {
                "the access token was rejected"
            } else {
                "Set LATTICEAI_API_TOKEN, or start the host with `ltcai serve` so ~/.ltcai/host.json names its token"
            };
            let detail = self.redact(&detail);
            return Err(Error(
                4,
                format!(
                    "Authentication failed (HTTP {}). {hint}. {detail}",
                    status.as_u16()
                ),
            ));
        }
        Err(failure(format!(
            "Lattice AI request failed (HTTP {}): {}",
            status.as_u16(),
            self.redact(&detail)
        )))
    }

    fn redact(&self, text: &str) -> String {
        match &self.token {
            Some(token) => text.replace(token, "[redacted]"),
            None => text.to_string(),
        }
    }

    async fn json(&self, request: RequestBuilder) -> Result<Value> {
        let bytes = self.send(request).await?.bytes().await.map_err(failure)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| failure("the gateway did not answer with Lattice AI JSON"))
    }
}

fn env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn body(request: RequestBuilder, value: &Value) -> RequestBuilder {
    request
        .header("content-type", "application/json")
        .body(value.to_string())
}

fn print_json(value: &Value) {
    println!("{value}");
}

fn clean(value: &str) -> String {
    value.chars().map(|ch| {
        if ch.is_control() || matches!(ch, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            ' '
        } else {
            ch
        }
    }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

pub async fn run(mut raw: Vec<String>) -> ExitCode {
    let Some(command) = raw.first().filter(|arg| !arg.starts_with('-')).cloned() else {
        return serve::entry(raw).await;
    };
    raw.remove(0);
    if command == "serve" {
        return serve::entry(raw).await;
    }
    if command == "open" {
        return open::entry(raw);
    }
    let (syntax, flags, options): (&str, &[&str], &[&str]) = match command.as_str() {
        "search" => (
            search::USAGE,
            &["--json"],
            &[
                "--mode",
                "--workspace",
                "--type",
                "--since",
                "--sort",
                "--limit",
            ],
        ),
        "chat" => (
            "chat <prompt> [--stream] [--local-only] [--json]",
            &["--stream", "--local-only", "--json"],
            &[],
        ),
        "ingest" => (
            "ingest <path> [--workspace <id>] [--private]",
            &["--private"],
            &["--workspace"],
        ),
        "models" => ("models [list|load <id>|unload <id>]", &[], &[]),
        "index" => ("index [status|drain]", &[], &[]),
        "backup" => ("backup [create|verify [path]]", &[], &[]),
        "doctor" => (
            "doctor [--json] [--repair [--apply] | --backups | --restore-upgrade <file|latest>]",
            &["--json", "--repair", "--apply", "--backups"],
            &["--restore-upgrade"],
        ),
        "org" => (org::USAGE, &[], &["--key", "--public-key"]),
        "bundle" => (bundle::USAGE, &[], &["--key", "--public-key"]),
        "mcp-stdio" => ("mcp-stdio", &[], &[]),
        "stream" => (stream::USAGE, &[], &[]),
        "stop" => ("stop", &[], &[]),
        _ => {
            eprintln!("lattice-host: unknown subcommand '{command}'");
            return ExitCode::from(2);
        }
    };
    let help = format!("USAGE:\n    ltcai {syntax} [--host <host>] [--port <port>]");
    if raw
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        println!("{help}");
        return ExitCode::SUCCESS;
    }
    match dispatch(&command, Args::parse(raw, flags, options)).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(Error(code, message)) => {
            eprintln!("lattice-host: {}", clean(&message));
            if code == 2 {
                eprintln!("{help}");
            }
            ExitCode::from(code)
        }
    }
}

/// Most commands ask the running host. The ones that read the store themselves need its keys.
fn unlock_data_folder() {
    let config = lattice_base::store::RuntimeConfig::from_env();
    if let Err(error) = lattice_host::gateway::vault::start::unlock(config.data_dir()) {
        eprintln!("lattice-host: {}", clean(&error.to_string()));
    }
}

/// Stops everything that acts for the person. A desktop can run this for a shortcut.
async fn stop(gateway: &Gateway, args: &Args) -> Result {
    if !args.positionals.is_empty() {
        return Err(usage("stop takes no words"));
    }
    gateway
        .send(gateway.request(Method::POST, "/api/screen/stop"))
        .await?;
    println!("stopped");
    Ok(())
}

async fn dispatch(command: &str, args: Result<Args>) -> Result {
    let args = args?;
    let gateway = Gateway::new(&args)?;
    if command == "stop" {
        return stop(&gateway, &args).await;
    }
    unlock_data_folder();
    match command {
        "search" => search::run(&gateway, &args).await,
        "chat" => chat::run(&gateway, &args).await,
        "ingest" => ingest::run(&gateway, &args).await,
        "models" => models::run(&gateway, &args).await,
        "index" => models::index(&gateway, &args).await,
        "backup" => backup::run(&gateway, &args).await,
        "doctor" => doctor::run(&gateway, &args).await,
        "org" => org::run(&gateway, &args).await,
        "bundle" => bundle::run(&gateway, &args).await,
        "mcp-stdio" => mcp_stdio::run(&gateway, &args).await,
        "stream" => stream::run(&gateway, &args).await,
        _ => unreachable!(),
    }
}
