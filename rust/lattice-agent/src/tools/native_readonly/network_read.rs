use std::collections::BTreeMap;
use std::time::Duration;

use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use serde_json::{json, Value};

use super::bridge::bridge_configured;

const PUBLIC_IP_URL: &str = "https://api.ipify.org";
const PUBLIC_IP_TIMEOUT: Duration = Duration::from_secs(3);

async fn capture(program: &str, args: &[&str]) -> String {
    let Some(path) = crate::tools::exec::which(program) else {
        return String::new();
    };
    let mut command = tokio::process::Command::new(path);
    command.args(args).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(5), command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => String::new(),
    }
}

pub(super) fn parse_ifconfig(text: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut current = String::new();
    for line in text.lines() {
        if !line.is_empty() && !line.starts_with(['\t', ' ']) {
            current = line.split(':').next().unwrap_or_default().to_string();
            continue;
        }
        let mut words = line.split_whitespace();
        while let Some(word) = words.next() {
            if word == "inet" {
                if let Some(ip) = words.next() {
                    let ip = ip.trim_start_matches("addr:");
                    if ip != "127.0.0.1"
                        && !current.is_empty()
                        && ip.parse::<std::net::Ipv4Addr>().is_ok()
                    {
                        found
                            .entry(current.clone())
                            .or_insert_with(|| ip.to_string());
                    }
                }
            }
        }
    }
    found
}

fn default_route_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("8.8.8.8:80")?;
            socket.local_addr()
        })
        .map(|addr| addr.ip().to_string())
        .unwrap_or_default()
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|name| name.trim().to_string())
        .unwrap_or_default()
}

/// The address the internet sees, or nothing when the egress policy or the network says no.
async fn public_ip() -> String {
    let Ok(client) = HttpClientSpec::new(HttpPurpose::WebFetch)
        .refuse_redirects()
        .timeout(PUBLIC_IP_TIMEOUT)
        .build()
    else {
        return String::new();
    };
    let Ok(response) = client.get(PUBLIC_IP_URL).send().await else {
        return String::new();
    };
    let body = response.text().await.unwrap_or_default();
    body.trim()
        .parse::<std::net::IpAddr>()
        .map(|address| address.to_string())
        .unwrap_or_default()
}

pub async fn network_status() -> Value {
    let mut local_ips: BTreeMap<String, String> = BTreeMap::new();
    if cfg!(target_os = "macos") {
        for interface in ["en0", "en1", "bridge100"] {
            let value = capture("ipconfig", &["getifaddr", interface]).await;
            if !value.is_empty() {
                local_ips.insert(interface.into(), value);
            }
        }
    }
    let ifconfig = capture("ifconfig", &[]).await;
    for (interface, ip) in parse_ifconfig(&ifconfig) {
        local_ips.entry(interface).or_insert(ip);
    }
    let guessed = default_route_ip();
    if !guessed.is_empty() && !local_ips.values().any(|ip| *ip == guessed) {
        local_ips.insert("default_route".into(), guessed.clone());
    }
    let mut host = hostname();
    if host.is_empty() {
        host = capture("hostname", &[]).await;
    }
    let public_ip = public_ip().await;
    let wifi_info = if cfg!(target_os = "macos") {
        capture("networksetup", &["-getinfo", "Wi-Fi"]).await
    } else {
        String::new()
    };
    let primary = local_ips
        .get("en0")
        .or_else(|| local_ips.get("en1"))
        .cloned()
        .unwrap_or(guessed);
    json!({
        "hostname": host,
        "local_ip": primary,
        "local_ips": local_ips,
        "public_ip": public_ip,
        "wifi_info": wifi_info,
        "ifconfig_available": !ifconfig.is_empty(),
        "note": "local_ip은 같은 네트워크 안에서 보이는 내부 IP이고, public_ip는 인터넷에서 보이는 외부 IP입니다.",
    })
}

pub fn desktop_bridge_status() -> Value {
    let configured = bridge_configured();
    json!({
        "status": if configured { "desktop_bridge_configured" } else { "requires_desktop_bridge" },
        "bridge_configured": configured,
        "available_in_codex": true,
        "note": "Chrome and Mac UI control require the Codex desktop Computer Use/Chrome bridge, not a headless FastAPI worker.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ifconfig_blocks_yield_the_first_ipv4_per_interface() {
        let sample = "lo0: flags=8049\n\tinet 127.0.0.1 netmask 0xff000000\nen0: flags=8863\n\tinet6 fe80::1\n\tinet 192.168.1.20 netmask 0xffffff00\n\tinet 192.168.1.21 netmask 0xffffff00\neth0      Link encap:Ethernet\n          inet addr:10.0.0.5  Bcast:10.0.0.255\n";
        let parsed = parse_ifconfig(sample);
        assert_eq!(parsed.get("en0").map(String::as_str), Some("192.168.1.20"));
        assert_eq!(
            parsed.get("eth0      Link encap").map(String::as_str),
            Some("10.0.0.5")
        );
        assert!(!parsed.contains_key("lo0"));
    }
}
