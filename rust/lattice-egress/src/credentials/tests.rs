use super::*;

const CLOUD: &str = "https://api.example.com/v1";

fn inject(vault: &Vault, name: &str, purpose: HttpPurpose, url: &str) -> Result<HeaderMap, Fault> {
    let mut headers = HeaderMap::new();
    vault
        .inject(name, purpose, &Url::parse(url).expect("url"), &mut headers)
        .map(|()| headers)
}

#[test]
fn a_credential_reaches_only_its_own_origin() {
    let vault = Vault::default();
    vault.put(Credential::bearer("cloud", CLOUD, "sk-value").expect("credential"));
    let headers = inject(&vault, "cloud", HttpPurpose::ModelProvider, CLOUD).expect("headers");
    assert_eq!(headers[AUTHORIZATION], "Bearer sk-value");
    assert!(headers[AUTHORIZATION].is_sensitive());
    for elsewhere in [
        "https://evil.example/v1",
        "http://api.example.com/v1",
        "https://api.example.com:8443/v1",
    ] {
        let refused = inject(&vault, "cloud", HttpPurpose::ModelProvider, elsewhere);
        assert_eq!(
            refused.expect_err("origin").kind(),
            FaultKind::Credential,
            "{elsewhere}"
        );
    }
    assert!(inject(&vault, "other", HttpPurpose::ModelProvider, CLOUD).is_err());
    assert!(vault.remove("cloud"));
    assert!(inject(&vault, "cloud", HttpPurpose::ModelProvider, CLOUD).is_err());
}

#[test]
fn a_header_that_would_follow_a_redirect_is_not_given_to_a_download() {
    let vault = Vault::default();
    vault.put(Credential::header("key", CLOUD, "X-Api-Key", "", "value-0001").expect("credential"));
    vault.put(Credential::bearer("hub", CLOUD, "value-0001").expect("credential"));
    assert!(inject(&vault, "key", HttpPurpose::ModelProvider, CLOUD).is_ok());
    assert!(inject(&vault, "key", HttpPurpose::ModelDownload, CLOUD).is_err());
    assert!(inject(&vault, "hub", HttpPurpose::ModelDownload, CLOUD).is_ok());
}

#[test]
fn a_credential_that_could_leak_or_break_a_header_is_refused() {
    let make = |url, secret| Credential::bearer("x", url, secret).err();
    assert_eq!(
        make("http://api.example.com/", "value"),
        Some(CredentialError::Origin)
    );
    assert_eq!(
        make("not an address", "value"),
        Some(CredentialError::Origin)
    );
    assert_eq!(make(CLOUD, " "), Some(CredentialError::Empty));
    assert_eq!(make(CLOUD, "a\r\nHost: b"), Some(CredentialError::Header));
}

#[test]
fn a_debug_text_never_shows_a_secret() {
    let vault = Vault::default();
    vault.put(Credential::bearer("cloud", CLOUD, "sk-value").expect("credential"));
    let shown = format!("{vault:?}");
    assert!(shown.contains("cloud"));
    assert!(!shown.contains("sk-value"));
}

#[test]
fn a_secret_too_short_to_be_found_in_text_is_not_kept() {
    let short = Credential::bearer("hub", CLOUD, "seven77");
    assert_eq!(short.expect_err("short"), CredentialError::Short);
}

#[test]
fn a_secret_may_go_to_its_own_origin_only() {
    let vault = Vault::default();
    vault.put(Credential::bearer("hub", CLOUD, "value-0001").expect("credential"));
    let origin = policy::origin(&Url::parse(CLOUD).expect("address"));
    assert!(vault.known_in("a value-0001 b"));
    assert!(vault.may_receive("Bearer value-0001", &origin));
    assert!(!vault.may_receive("Bearer value-0001", "https://elsewhere.example"));
    assert!(vault.may_receive("Bearer other", "https://elsewhere.example"));
    assert!(!vault.redacted("a value-0001 b").contains("value-0001"));
}
