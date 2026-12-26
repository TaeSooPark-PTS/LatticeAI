use serde::{Deserialize, Serialize};

const DAY_MINUTES: i64 = 24 * 60;

/// A part of the day, in minutes after midnight. `from` after `to` runs over midnight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hours {
    pub from: u16,
    pub to: u16,
    /// Minutes east of UTC.
    #[serde(default)]
    pub utc_offset: i16,
}

impl Hours {
    fn hold(&self, now: i64) -> bool {
        let minute = (now.div_euclid(60) + i64::from(self.utc_offset)).rem_euclid(DAY_MINUTES);
        let (from, to) = (i64::from(self.from), i64::from(self.to));
        if from <= to {
            (from..to).contains(&minute)
        } else {
            minute >= from || minute < to
        }
    }
}

/// Forbids a request when every condition that it names holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DenyRule {
    /// Shown with the refusal and written to the audit log.
    pub id: String,
    /// Paths of the API. A final `*` matches any ending.
    pub paths: Vec<String>,
    /// Empty for every method.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<String>,
    /// Only these roles. A caller who did not sign in has the role `anonymous`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    /// Everybody but these roles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except_roles: Vec<String>,
    /// Only people whose address ends in one of these domains.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub email_domains: Vec<String>,
    /// Everybody but people of these domains.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except_email_domains: Vec<String>,
    /// Only people of these tenants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tenants: Vec<String>,
    /// Everybody but people of these tenants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except_tenants: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<Hours>,
}

/// Who asks for what. Everything but the path and the method comes from the account, never from
/// the request.
#[derive(Debug, Clone, Copy)]
pub struct Caller<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub role: &'a str,
    pub email: &'a str,
    pub tenant: Option<&'a str>,
    /// Seconds since 1970.
    pub now: i64,
}

fn lists(names: &[String], name: &str) -> bool {
    names
        .iter()
        .any(|listed| listed.trim().eq_ignore_ascii_case(name))
}

/// True when the condition is not named or holds.
fn holds(only: &[String], except: &[String], name: &str) -> bool {
    (only.is_empty() || lists(only, name)) && !lists(except, name)
}

fn hex(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// One spelling for every way to write a path, so that a rule cannot be written around.
fn plain(path: &str) -> String {
    let mut bytes = path.as_bytes().to_vec();
    for _ in 0..3 {
        let mut decoded = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            let pair = (bytes[index] == b'%')
                .then(|| {
                    let high = bytes.get(index + 1).copied().and_then(hex)?;
                    let low = bytes.get(index + 2).copied().and_then(hex)?;
                    Some(high * 16 + low)
                })
                .flatten();
            decoded.push(pair.unwrap_or(bytes[index]));
            index += if pair.is_some() { 3 } else { 1 };
        }
        if decoded == bytes {
            break;
        }
        bytes = decoded;
    }
    let text = String::from_utf8_lossy(&bytes)
        .replace('\\', "/")
        .to_lowercase();
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

impl DenyRule {
    pub(super) fn check(&self) -> Result<(), String> {
        let id = &self.id;
        if id.trim().is_empty() || self.paths.is_empty() {
            return Err("a rule needs an id and at least one path".into());
        }
        if !self.paths.iter().all(|path| path.starts_with('/')) {
            return Err(format!("the paths of rule {id:?} must start with /"));
        }
        let within = |hours: &Hours| {
            i64::from(hours.from) <= DAY_MINUTES
                && i64::from(hours.to) <= DAY_MINUTES
                && i64::from(hours.utc_offset).abs() <= DAY_MINUTES
        };
        if !self.hours.as_ref().is_none_or(within) {
            return Err(format!("the hours of rule {id:?} are outside one day"));
        }
        Ok(())
    }

    /// Whether this rule forbids the request.
    pub fn covers(&self, caller: &Caller<'_>) -> bool {
        let domain = caller
            .email
            .rsplit_once('@')
            .map_or("", |(_, domain)| domain);
        let path = plain(caller.path);
        let named = self.paths.iter().any(|rule| match rule.strip_suffix('*') {
            Some(start) if start.ends_with('/') => {
                let start = plain(start);
                start == "/"
                    || path
                        .strip_prefix(&start)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            }
            Some(start) => path.starts_with(&plain(start)),
            None => path == plain(rule),
        });
        // WHY: a HEAD request is answered by the handler of GET.
        let method = if caller.method.eq_ignore_ascii_case("HEAD") {
            "GET"
        } else {
            caller.method
        };
        named
            && holds(&self.methods, &[], method)
            && holds(&self.roles, &self.except_roles, caller.role)
            && holds(&self.email_domains, &self.except_email_domains, domain)
            && holds(
                &self.tenants,
                &self.except_tenants,
                caller.tenant.unwrap_or_default(),
            )
            && self
                .hours
                .as_ref()
                .is_none_or(|hours| hours.hold(caller.now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller<'a>(method: &'a str, path: &'a str, role: &'a str) -> Caller<'a> {
        Caller {
            method,
            path,
            role,
            email: "kim@corp.example",
            tenant: Some("sales"),
            now: 0,
        }
    }

    fn rule(change: impl FnOnce(&mut DenyRule)) -> DenyRule {
        let mut rule = DenyRule {
            id: "exports".into(),
            paths: vec!["/api/portability/*".into()],
            ..DenyRule::default()
        };
        change(&mut rule);
        rule
    }

    #[test]
    fn no_spelling_of_a_path_gets_around_a_rule() {
        let rule = rule(|_| {});
        for path in [
            "/api/portability",
            "/api/portability/",
            "/api/portability/export",
            "//api//portability/export",
            "/api/./portability/export",
            "/api/x/../portability/export",
            "/API/Portability/export",
            "/api%2Fportability/export",
            "/%61pi/portability/export",
            "/api/%2e%2e/api/portability/x",
            "/api/%2570ortability/export",
            "/api\\portability/export",
        ] {
            assert!(rule.covers(&caller("GET", path, "user")), "{path}");
        }
        for path in ["/api/portabilityx", "/api", "/", "/api/portab%zzility"] {
            assert!(!rule.covers(&caller("GET", path, "user")), "{path}");
        }
    }

    #[test]
    fn every_named_condition_has_to_hold() {
        let rule = rule(|rule| {
            rule.methods = vec!["post".into()];
            rule.except_roles = vec!["admin".into(), "owner".into()];
            rule.tenants = vec!["sales".into()];
        });
        let path = "/api/portability/export";
        assert!(rule.covers(&caller("POST", path, "user")));
        assert!(rule.covers(&caller("POST", path, "anonymous")));
        assert!(!rule.covers(&caller("GET", path, "user")));
        assert!(!rule.covers(&caller("POST", path, "admin")));
        let other = Caller {
            tenant: None,
            ..caller("POST", path, "user")
        };
        assert!(!rule.covers(&other));
    }

    #[test]
    fn people_outside_the_domain_include_those_without_an_address() {
        let rule = rule(|rule| rule.except_email_domains = vec!["corp.example".into()]);
        let path = "/api/portability/export";
        assert!(!rule.covers(&caller("GET", path, "user")));
        for email in ["", "kim@corp.example.evil", "corp.example"] {
            let caller = Caller {
                email,
                ..caller("GET", path, "user")
            };
            assert!(rule.covers(&caller), "{email}");
        }
    }

    #[test]
    fn hours_run_over_midnight_in_the_zone_of_the_rule() {
        let night = Hours {
            from: 22 * 60,
            to: 6 * 60,
            utc_offset: 9 * 60,
        };
        let at = |hour: i64| (hour - 9) * 3600;
        assert!(night.hold(at(23)));
        assert!(night.hold(at(2)));
        assert!(!night.hold(at(6)));
        assert!(!night.hold(at(12)));
    }
}
