use super::*;

fn scope(url: &str) -> EgressScope {
    EgressScope::of(
        HttpPurpose::ModelProvider,
        &Url::parse(url).expect("address"),
    )
    .expect("scope")
}

fn desk() -> PermitDesk {
    PermitDesk::new(7).expect("desk")
}

const TTL: Duration = Duration::from_secs(30);

#[test]
fn a_permit_pays_for_its_origin_until_its_bytes_are_spent() {
    let desk = desk();
    let cloud = scope("https://api.example.com/v1");
    let permit = desk.issue(cloud.clone(), 100, TTL).expect("permit");
    assert_eq!(permit.policy_epoch(), 7);
    assert!(desk.charge(&permit, &cloud, 60).is_ok());
    assert_eq!(
        desk.charge(&permit, &cloud, 41).err(),
        Some(PermitRefusal::OverBytes)
    );
    assert!(desk.charge(&permit, &cloud, 40).is_ok());
    assert_eq!(
        desk.charge(&permit, &cloud, u64::MAX).err(),
        Some(PermitRefusal::OverBytes)
    );
}

#[test]
fn a_permit_is_worthless_for_another_origin_or_purpose() {
    let desk = desk();
    let cloud = scope("https://api.example.com/v1");
    let permit = desk.issue(cloud, 100, TTL).expect("permit");
    for other in [
        "https://api.example.com:8443/",
        "http://api.example.com/",
        "https://evil.example/",
    ] {
        assert_eq!(
            desk.charge(&permit, &scope(other), 1).err(),
            Some(PermitRefusal::Scope),
            "{other}"
        );
    }
    let fetch = EgressScope::of(
        HttpPurpose::WebFetch,
        &Url::parse("https://api.example.com/").expect("address"),
    )
    .expect("scope");
    assert_eq!(
        desk.charge(&permit, &fetch, 1).err(),
        Some(PermitRefusal::Scope)
    );
}

#[test]
fn a_changed_or_foreign_permit_is_forged() {
    let desk = desk();
    let cloud = scope("https://api.example.com/");
    let permit = desk.issue(cloud.clone(), 100, TTL).expect("permit");
    let changed = [
        EgressPermit {
            max_bytes: 1_000_000,
            ..permit.clone()
        },
        EgressPermit {
            expires_ms: u64::MAX,
            ..permit.clone()
        },
        EgressPermit {
            policy_epoch: 8,
            ..permit.clone()
        },
        EgressPermit {
            generation: 2,
            ..permit.clone()
        },
        EgressPermit {
            id: 99,
            ..permit.clone()
        },
        EgressPermit {
            scope: scope("https://evil.example/"),
            ..permit
        },
        PermitDesk::new(7)
            .expect("other desk")
            .issue(cloud, 100, TTL)
            .expect("permit"),
    ];
    for forged in changed {
        assert_eq!(
            desk.charge(&forged, forged.scope(), 1).err(),
            Some(PermitRefusal::Forged),
            "{forged:?}"
        );
    }
}

#[test]
fn a_permit_ends_with_its_life() {
    let desk = desk();
    let cloud = scope("https://api.example.com/");
    for life in [Duration::ZERO, MAX_PERMIT_TTL + Duration::from_nanos(1)] {
        assert_eq!(
            desk.issue(cloud.clone(), 1, life).err(),
            Some(PermitRefusal::Lifetime)
        );
    }
    let permit = desk.issue(cloud.clone(), 100, TTL).expect("permit");
    desk.clock.catch_up(permit.expires_ms - 1);
    let mut book = PermitBook::new(desk.terms().key, 7, 1);
    let last = permit.expires_ms - 1;
    assert_eq!(book.charge(&permit, &cloud, 1, last), Ok(()));
    assert_eq!(
        book.charge(&permit, &cloud, 1, last + 1),
        Err(PermitRefusal::Expired)
    );
    desk.clock.catch_up(permit.expires_ms);
    assert_eq!(
        desk.charge(&permit, &cloud, 1).err(),
        Some(PermitRefusal::Expired)
    );
}

#[test]
fn a_new_policy_ends_every_permit_and_lease() {
    let desk = desk();
    let cloud = scope("https://api.example.com/");
    let permit = desk.issue(cloud.clone(), 100, TTL).expect("permit");
    let lease = desk.charge(&permit, &cloud, 1).expect("lease");
    assert!(!desk.apply(PolicyChange::Epoch(7)));
    assert!(!desk.apply(PolicyChange::Epoch(3)));
    assert!(lease.is_open());
    assert!(desk.apply(PolicyChange::Epoch(8)));
    assert!(!lease.is_open());
    assert_eq!(
        desk.charge(&permit, &cloud, 1).err(),
        Some(PermitRefusal::OldPolicyEpoch)
    );
    let fresh = desk.issue(cloud.clone(), 100, TTL).expect("permit");
    assert!(desk.charge(&fresh, &cloud, 1).is_ok());
    assert!(desk.apply(PolicyChange::Withdrawn));
    assert_eq!(
        desk.charge(&fresh, &cloud, 1).err(),
        Some(PermitRefusal::Revoked)
    );
}

#[test]
fn local_only_ends_permits_and_issues_none_until_it_is_lifted() {
    let desk = desk();
    let cloud = scope("https://api.example.com/");
    let permit = desk.issue(cloud.clone(), 100, TTL).expect("permit");
    assert!(desk.apply(PolicyChange::LocalOnly(true)));
    assert!(!desk.apply(PolicyChange::LocalOnly(true)));
    assert_eq!(
        desk.issue(cloud.clone(), 1, TTL).err(),
        Some(PermitRefusal::LocalOnly)
    );
    assert_eq!(
        desk.charge(&permit, &cloud, 1).err(),
        Some(PermitRefusal::LocalOnly)
    );
    assert!(!desk.apply(PolicyChange::LocalOnly(false)));
    assert_eq!(
        desk.charge(&permit, &cloud, 1).err(),
        Some(PermitRefusal::Revoked)
    );
    assert!(desk.issue(cloud, 1, TTL).is_ok());
}

#[tokio::test]
async fn a_waiting_lease_wakes_when_it_is_revoked_or_its_desk_is_gone() {
    let desk = desk();
    let cloud = scope("https://api.example.com/");
    let permit = desk.issue(cloud.clone(), 100, TTL).expect("permit");
    let lease = desk.charge(&permit, &cloud, 1).expect("lease");
    let waiting = lease.clone();
    let woken = tokio::spawn(async move { waiting.revoked().await });
    tokio::task::yield_now().await;
    assert!(!woken.is_finished());
    desk.apply(PolicyChange::Withdrawn);
    woken.await.expect("woken");
    lease.revoked().await;
    let fresh = desk.issue(cloud.clone(), 100, TTL).expect("permit");
    let orphan = desk.charge(&fresh, &cloud, 1).expect("lease");
    drop(desk);
    orphan.revoked().await;
    assert!(!orphan.is_open());
}

#[test]
fn the_daemons_clock_never_falls_behind_the_host() {
    let clock = SessionClock::starting_at(5_000);
    let first = clock.now_ms();
    assert!(first >= 5_000);
    clock.catch_up(90_000);
    assert!(clock.now_ms() >= 90_000);
    clock.catch_up(10);
    assert!(clock.now_ms() >= 90_000);
}

#[test]
fn a_permit_survives_the_way_to_the_daemon() {
    let desk = desk();
    let cloud = scope("https://api.example.com/");
    let permit = desk.issue(cloud.clone(), 10, TTL).expect("permit");
    let text = serde_json::to_string(&(permit, desk.terms())).expect("encode");
    let (permit, terms): (EgressPermit, PermitTerms) = serde_json::from_str(&text).expect("decode");
    let mut book = PermitBook::new(terms.key, terms.policy_epoch, terms.generation);
    assert_eq!(book.charge(&permit, &cloud, 10, terms.clock_ms), Ok(()));
    assert_eq!(format!("{:?}", desk.terms().key), "PermitKey");
}

#[test]
fn bytes_are_paid_from_the_oldest_permit_first() {
    let desk = desk();
    let scope = scope("https://api.example.com/v1");
    let issue = |bytes| {
        desk.issue(scope.clone(), bytes, MAX_PERMIT_TTL)
            .expect("permit")
    };
    let mut permits = VecDeque::from([issue(5), issue(5), issue(5)]);
    let mut state = lock(&desk.state);
    let now = desk.clock.now_ms();
    let mut charge = |permits: &mut VecDeque<EgressPermit>, bytes| {
        state.book.charge_all(permits, &scope, bytes, now)
    };
    assert_eq!(charge(&mut permits, 3), Ok(()));
    assert_eq!(charge(&mut permits, 4), Ok(()));
    assert_eq!(permits.len(), 2);
    assert_eq!(charge(&mut permits, 8), Ok(()));
    assert_eq!(charge(&mut permits, 1), Err(PermitRefusal::OverBytes));
}
