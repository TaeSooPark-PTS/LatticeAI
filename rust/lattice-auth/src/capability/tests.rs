use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::{Clock, TrustLabel};

const ALICE: Caller<'static> = Caller {
    principal: "alice",
    workspace: "home",
    holder: "agent",
};
const CHILD: Caller<'static> = Caller {
    holder: "plugin",
    ..ALICE
};
const LIMIT: Budget = Budget {
    calls: 10,
    sent_bytes: 1_000,
    written_bytes: 1_000,
    model_tokens: 1_000,
};
const MINUTE: Duration = Duration::from_secs(60);

struct Desk {
    authority: Authority,
    clock: Clock,
    folder: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let clock = Clock::frozen(1_800_000_000.0);
        let folder = tempfile::tempdir().unwrap();
        for name in ["notes", "notes/deep", "notes-old", "out"] {
            std::fs::create_dir(folder.path().join(name)).unwrap();
        }
        std::fs::write(folder.path().join("notes/a.md"), "a").unwrap();
        Self {
            authority: Authority::with_clock(7, clock.clone()).unwrap(),
            clock,
            folder,
        }
    }

    fn at(&self, name: &str) -> std::path::PathBuf {
        self.folder.path().join(name)
    }

    fn scope(&self) -> Scope {
        Scope::default()
            .tool("read_file")
            .and_then(|scope| scope.tool("web_fetch"))
            .and_then(|scope| scope.read(&self.at("notes")))
            .and_then(|scope| scope.write(&self.at("out")))
            .and_then(|scope| scope.host("*.example.com", 443))
            .unwrap()
            .budget(LIMIT)
            .delegations(2)
    }

    fn narrow(&self) -> Scope {
        Scope::default()
            .tool("read_file")
            .and_then(|scope| scope.read(&self.at("notes/deep")))
            .unwrap()
            .budget(Budget {
                calls: 3,
                ..Budget::default()
            })
            .delegations(1)
    }

    fn issue(&self, scope: Scope) -> CapabilityToken {
        self.authority
            .issue(TrustLabel::UserDirect, grant(scope))
            .unwrap()
    }

    fn delegate(&self, token: &CapabilityToken, scope: Scope) -> Result<CapabilityToken, Refusal> {
        self.authority.delegate(token, &ALICE, to_child(scope))
    }

    fn call(
        &self,
        token: &CapabilityToken,
        caller: &Caller<'_>,
        touches: &[Touch<'_>],
    ) -> Result<Allowed, Refusal> {
        self.authority.authorize(
            token,
            caller,
            &Request {
                tool: "read_file",
                touches,
                cost: Cost::default(),
            },
        )
    }
}

fn grant(scope: Scope) -> Grant {
    Grant {
        principal: "alice".into(),
        workspace: "home".into(),
        holder: "agent".into(),
        scope,
        ttl: MINUTE,
    }
}

fn to_child(scope: Scope) -> Delegation {
    Delegation {
        holder: "plugin".into(),
        scope,
        ttl: None,
    }
}

#[test]
fn a_token_allows_what_it_names_and_nothing_else() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let note = desk.at("notes/a.md");
    let allowed = desk.call(&token, &ALICE, &[Touch::Read(&note)]).unwrap();
    assert_eq!(allowed.files, [note.canonicalize().unwrap()]);
    assert_eq!(allowed.left.calls, 9);

    let secret = desk.at("notes-old/x");
    let up = desk.at("notes/../notes-old/x");
    let host = |host, port| Touch::Connect { host, port };
    for (touch, refusal) in [
        (Touch::Read(&secret), Refusal::Read),
        (Touch::Write(&note), Refusal::Write),
        (Touch::Read(&up), Refusal::Path),
        (Touch::Read(Path::new("notes/a.md")), Refusal::Path),
        (host("example.com", 443), Refusal::Network),
        (host("notexample.com", 443), Refusal::Network),
        (host("api.example.com", 80), Refusal::Network),
        (host("api.example.com.evil.net", 443), Refusal::Network),
        (host("*.example.com", 443), Refusal::Network),
    ] {
        assert_eq!(
            desk.call(&token, &ALICE, &[Touch::Read(&note), touch]),
            Err(refusal),
            "{touch:?}"
        );
    }
    desk.call(&token, &ALICE, &[host("API.Example.com.", 443)])
        .unwrap();
    let other_tool = Request {
        tool: "read_files",
        touches: &[],
        cost: Cost::default(),
    };
    assert_eq!(
        desk.authority.authorize(&token, &ALICE, &other_tool),
        Err(Refusal::Tool)
    );
    let left = desk.authority.verify(&token, &ALICE).unwrap().left;
    assert_eq!(left.calls, 8, "a refused call costs nothing");
}

#[test]
fn an_empty_scope_allows_nothing() {
    let desk = Desk::new();
    let token = desk.issue(Scope::default());
    assert_eq!(desk.call(&token, &ALICE, &[]), Err(Refusal::Tool));
    let no_budget = desk.issue(desk.scope().budget(Budget::default()));
    assert_eq!(desk.call(&no_budget, &ALICE, &[]), Err(Refusal::Budget));
}

#[test]
fn an_expired_token_is_refused_everywhere() {
    let began = std::time::Instant::now();
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let child = desk.delegate(&token, desk.narrow()).unwrap();
    desk.clock.advance(50.0);
    desk.call(&token, &ALICE, &[]).unwrap();
    // WHY: the token also counts real time, so a slow start moves its end by that much.
    let slow_start = began.elapsed().as_secs_f64();
    desk.clock.advance(10.0 + slow_start);
    for (token, caller) in [(&token, &ALICE), (&child, &CHILD)] {
        assert_eq!(desk.call(token, caller, &[]), Err(Refusal::Expired));
        assert_eq!(
            desk.authority.verify(token, caller).unwrap_err(),
            Refusal::Expired
        );
        assert_eq!(
            desk.authority
                .delegate(token, caller, to_child(Scope::default()))
                .unwrap_err(),
            Refusal::Expired
        );
    }
}

#[test]
fn turning_the_clock_back_revives_nothing() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    desk.clock.advance(61.0);
    assert_eq!(desk.call(&token, &ALICE, &[]), Err(Refusal::Expired));
    desk.clock.advance(-3_600.0);
    assert_eq!(desk.call(&token, &ALICE, &[]), Err(Refusal::Expired));
}

#[test]
fn a_new_policy_epoch_ends_every_token() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let child = desk.delegate(&token, desk.narrow()).unwrap();
    desk.authority.advance_epoch(7);
    desk.authority.advance_epoch(3);
    desk.call(&token, &ALICE, &[]).unwrap();
    desk.authority.advance_epoch(8);
    assert_eq!(desk.call(&token, &ALICE, &[]), Err(Refusal::OldEpoch));
    assert_eq!(desk.call(&child, &CHILD, &[]), Err(Refusal::OldEpoch));
    assert_eq!(
        desk.delegate(&token, desk.narrow()).unwrap_err(),
        Refusal::OldEpoch
    );
    desk.call(&desk.issue(desk.scope()), &ALICE, &[]).unwrap();
}

#[test]
fn another_boot_and_any_changed_byte_are_refused() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let text = token.expose();
    let read_back = CapabilityToken::parse(&text).unwrap();
    desk.call(&read_back, &ALICE, &[]).unwrap();

    let other = Authority::with_clock(7, desk.clock.clone()).unwrap();
    assert_eq!(
        other.verify(&token, &ALICE).unwrap_err(),
        Refusal::BadSignature
    );
    for at in 0..token.blocks[0].len() {
        let mut changed = token.clone();
        changed.blocks[0][at] ^= 1;
        assert_eq!(
            desk.authority.verify(&changed, &ALICE).unwrap_err(),
            Refusal::BadSignature
        );
    }
    let mut changed = token.clone();
    changed.tag[31] ^= 1;
    assert_eq!(
        desk.authority.verify(&changed, &ALICE).unwrap_err(),
        Refusal::BadSignature
    );
}

#[test]
fn a_child_cannot_be_cut_back_to_its_parent_or_moved_to_another() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let child = desk.delegate(&token, desk.narrow()).unwrap();
    let mut cut = child.clone();
    cut.blocks.pop();
    assert_eq!(
        desk.authority.verify(&cut, &ALICE).unwrap_err(),
        Refusal::BadSignature
    );
    let mut moved = child;
    moved.blocks[0] = desk.issue(desk.scope()).blocks.remove(0);
    assert_eq!(
        desk.authority.verify(&moved, &CHILD).unwrap_err(),
        Refusal::BadSignature
    );
}

#[test]
fn text_that_is_no_token_is_refused() {
    let desk = Desk::new();
    let text = desk.issue(desk.scope()).expose();
    let long = format!("lct1.{}", "A.".repeat(20));
    let huge = "A".repeat(300 * 1024);
    for bad in [
        "",
        "lct1",
        "lct1.",
        "lct1..",
        "lct1.AAAA",
        "lct2.AAAA.AAAA",
        &text[1..],
        &format!("{text}="),
        &format!("{text}.AAAA"),
        &long,
        &huge,
    ] {
        assert_eq!(CapabilityToken::parse(bad), Err(Refusal::Malformed));
    }
}

#[test]
fn only_the_named_holder_principal_and_workspace_may_use_or_hand_on_a_token() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    for (caller, refusal) in [
        (CHILD, Refusal::WrongHolder),
        (
            Caller {
                principal: "bob",
                ..ALICE
            },
            Refusal::WrongPrincipal,
        ),
        (
            Caller {
                workspace: "work",
                ..ALICE
            },
            Refusal::WrongWorkspace,
        ),
    ] {
        assert_eq!(desk.call(&token, &caller, &[]), Err(refusal));
        assert_eq!(
            desk.authority
                .delegate(&token, &caller, to_child(desk.narrow()))
                .unwrap_err(),
            refusal
        );
    }
    let child = desk.delegate(&token, desk.narrow()).unwrap();
    assert_eq!(desk.call(&child, &ALICE, &[]), Err(Refusal::WrongHolder));
}

#[test]
fn only_the_user_directly_can_approve_a_token() {
    let desk = Desk::new();
    for label in TrustLabel::ALL {
        let issued = desk.authority.issue(label, grant(desk.scope()));
        assert_eq!(issued.is_ok(), label == TrustLabel::UserDirect, "{label:?}");
    }
}

fn wider(desk: &Desk) -> Vec<(Scope, Dimension)> {
    let narrow = || desk.narrow();
    vec![
        (narrow().tool("shell").unwrap(), Dimension::Tool),
        (narrow().read(&desk.at("out")).unwrap(), Dimension::Read),
        (
            narrow().read(&desk.at("notes-old")).unwrap(),
            Dimension::Read,
        ),
        (narrow().write(&desk.at("notes")).unwrap(), Dimension::Write),
        (
            narrow().host("example.com", 443).unwrap(),
            Dimension::Network,
        ),
        (
            narrow().host("api.example.com", 8443).unwrap(),
            Dimension::Network,
        ),
        (
            narrow().host("*.example.org", 443).unwrap(),
            Dimension::Network,
        ),
        (
            narrow().budget(Budget { calls: 11, ..LIMIT }),
            Dimension::Budget,
        ),
        (
            narrow().budget(Budget {
                sent_bytes: 1_001,
                ..LIMIT
            }),
            Dimension::Budget,
        ),
        (narrow().delegations(2), Dimension::Delegation),
    ]
}

#[test]
fn a_delegation_that_widens_anything_is_refused() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    for (scope, dimension) in wider(&desk) {
        assert_eq!(
            desk.delegate(&token, scope).unwrap_err(),
            Refusal::Widens(dimension)
        );
    }
    for ttl in [MINUTE + MINUTE, MAX_TTL + MINUTE, Duration::MAX] {
        let longer = Delegation {
            ttl: Some(ttl),
            ..to_child(desk.narrow())
        };
        assert_eq!(
            desk.authority.delegate(&token, &ALICE, longer).unwrap_err(),
            Refusal::Widens(Dimension::Time)
        );
    }
}

#[test]
fn a_widening_block_is_refused_even_when_its_signature_is_good() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let verified = desk.authority.verify(&token, &ALICE).unwrap();
    let block = |scope: &Scope, expires_ms: u64| {
        serde_json::to_vec(&serde_json::json!({
            "nonce": "0",
            "holder": "plugin",
            "expires_ms": expires_ms,
            "scope": scope,
        }))
        .unwrap()
    };
    let soon = 1_800_000_030_000;
    let fine = desk
        .authority
        .sign_unchecked(Some(&token), &block(&desk.narrow(), soon));
    desk.call(&fine, &CHILD, &[]).unwrap();
    for (scope, dimension) in wider(&desk) {
        let forged = desk
            .authority
            .sign_unchecked(Some(&token), &block(&scope, soon));
        assert_eq!(
            desk.call(&forged, &CHILD, &[]),
            Err(Refusal::Widens(dimension))
        );
    }
    let late = desk
        .authority
        .sign_unchecked(Some(&token), &block(&desk.narrow(), soon + 60_000));
    assert_eq!(
        desk.call(&late, &CHILD, &[]),
        Err(Refusal::Widens(Dimension::Time))
    );
    let parentless = desk
        .authority
        .sign_unchecked(None, &block(&desk.narrow(), soon));
    assert_eq!(desk.call(&parentless, &CHILD, &[]), Err(Refusal::Malformed));
    let second_root = desk
        .authority
        .sign_unchecked(Some(&token), &token.blocks[0].clone());
    assert_eq!(
        desk.call(&second_root, &ALICE, &[]),
        Err(Refusal::Malformed)
    );
    assert_eq!(verified.scope, desk.scope());
}

#[test]
fn no_scope_can_name_a_secret_or_hide_an_unknown_field() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let mut block: serde_json::Value = serde_json::from_slice(&token.blocks[0]).unwrap();
    for field in ["secrets", "secret_read"] {
        let mut changed = block.clone();
        changed["scope"][field] = serde_json::json!(["openai"]);
        let forged = desk
            .authority
            .sign_unchecked(None, &serde_json::to_vec(&changed).unwrap());
        assert_eq!(desk.call(&forged, &ALICE, &[]), Err(Refusal::Malformed));
    }
    for root in ["relative", "/a/../etc", "/a/./b", "/a//b", "/a/", "/"] {
        block["scope"]["read"] = serde_json::json!([root]);
        let forged = desk
            .authority
            .sign_unchecked(None, &serde_json::to_vec(&block).unwrap());
        assert_eq!(
            desk.call(&forged, &ALICE, &[]),
            Err(Refusal::Malformed),
            "{root}"
        );
    }
}

#[test]
fn a_token_is_handed_on_only_as_often_as_it_says() {
    let desk = Desk::new();
    let mut token = desk.issue(desk.scope().delegations(2));
    for left in [1, 0] {
        token = desk
            .authority
            .delegate(
                &token,
                &ALICE,
                Delegation {
                    holder: "agent".into(),
                    ..to_child(desk.narrow().delegations(left))
                },
            )
            .unwrap();
    }
    assert_eq!(
        desk.delegate(&token, desk.narrow().delegations(0))
            .unwrap_err(),
        Refusal::Widens(Dimension::Delegation)
    );
    let most = desk.scope().delegations(MAX_DELEGATIONS + 1);
    assert_eq!(
        desk.authority
            .issue(TrustLabel::UserDirect, grant(most))
            .unwrap_err(),
        Refusal::Scope
    );
}

#[test]
fn the_longest_chain_still_reads_back() {
    let desk = Desk::new();
    let mut token = desk.issue(desk.scope().delegations(MAX_DELEGATIONS));
    for left in (0..MAX_DELEGATIONS).rev() {
        let next = Delegation {
            holder: "agent".into(),
            ..to_child(desk.narrow().delegations(left))
        };
        token = desk.authority.delegate(&token, &ALICE, next).unwrap();
    }
    let token = CapabilityToken::parse(&token.expose()).unwrap();
    desk.call(&token, &ALICE, &[]).unwrap();
}

#[test]
fn children_share_the_budget_of_their_parent() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope().budget(Budget { calls: 4, ..LIMIT }));
    let first = desk.delegate(&token, desk.narrow()).unwrap();
    let second = desk.delegate(&token, desk.narrow()).unwrap();
    for _ in 0..3 {
        desk.call(&first, &CHILD, &[]).unwrap();
    }
    assert_eq!(desk.call(&first, &CHILD, &[]), Err(Refusal::Budget));
    assert_eq!(
        desk.authority.verify(&second, &CHILD).unwrap().left.calls,
        1
    );
    assert_eq!(desk.call(&second, &CHILD, &[]).unwrap().left.calls, 0);
    assert_eq!(desk.call(&second, &CHILD, &[]), Err(Refusal::Budget));
    assert_eq!(desk.call(&token, &ALICE, &[]), Err(Refusal::Budget));
}

#[test]
fn each_meter_stops_a_call_that_goes_over_it() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let spend = |cost| {
        let request = Request {
            tool: "web_fetch",
            touches: &[],
            cost,
        };
        desk.authority.authorize(&token, &ALICE, &request)
    };
    let none = Cost::default();
    for amount in [1_001, u64::MAX] {
        for cost in [
            Cost {
                sent_bytes: amount,
                ..none
            },
            Cost {
                written_bytes: amount,
                ..none
            },
            Cost {
                model_tokens: amount,
                ..none
            },
        ] {
            assert_eq!(spend(cost), Err(Refusal::Budget));
        }
    }
    let all = Cost {
        sent_bytes: 1_000,
        ..none
    };
    assert_eq!(spend(all).unwrap().left.sent_bytes, 0);
    assert_eq!(
        spend(Cost {
            sent_bytes: 1,
            ..none
        }),
        Err(Refusal::Budget)
    );
}

#[test]
fn calls_made_at_the_same_time_never_overspend() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope().budget(Budget { calls: 50, ..LIMIT }));
    let desk = Arc::new(desk);
    let allowed: usize = std::thread::scope(|threads| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                threads.spawn(|| {
                    (0..20)
                        .filter(|_| desk.call(&token, &ALICE, &[]).is_ok())
                        .count()
                })
            })
            .collect();
        workers.into_iter().map(|done| done.join().unwrap()).sum()
    });
    assert_eq!(allowed, 50);
}

#[test]
fn revoking_a_token_ends_what_was_made_from_it_and_nothing_else() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let first = desk.delegate(&token, desk.narrow()).unwrap();
    let second = desk.delegate(&token, desk.narrow()).unwrap();
    desk.authority.revoke(&first).unwrap();
    assert_eq!(desk.call(&first, &CHILD, &[]), Err(Refusal::Revoked));
    desk.call(&second, &CHILD, &[]).unwrap();
    desk.authority.revoke(&token).unwrap();
    assert_eq!(desk.call(&second, &CHILD, &[]), Err(Refusal::Revoked));
    assert_eq!(
        desk.delegate(&token, desk.narrow()).unwrap_err(),
        Refusal::Revoked
    );
}

#[test]
fn what_is_remembered_about_expired_tokens_is_dropped() {
    let desk = Desk::new();
    for _ in 0..1_500 {
        desk.call(&desk.issue(desk.scope()), &ALICE, &[]).unwrap();
    }
    assert_eq!(desk.authority.remembered(), 1_500);
    desk.clock.advance(120.0);
    for _ in 0..600 {
        desk.call(&desk.issue(desk.scope()), &ALICE, &[]).unwrap();
    }
    assert!(desk.authority.remembered() <= 600);
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_folder_is_refused() {
    use std::os::unix::fs::symlink;
    let desk = Desk::new();
    std::fs::write(desk.at("notes-old/x"), "x").unwrap();
    symlink(desk.at("notes-old"), desk.at("notes/old")).unwrap();
    symlink(desk.at("notes-old/x"), desk.at("notes/x")).unwrap();
    symlink(desk.at("notes-old/new"), desk.at("out/new")).unwrap();
    symlink(desk.at("notes/a.md"), desk.at("notes/deep/a.md")).unwrap();
    let token = desk.issue(desk.scope());
    let try_read = |name: &str| desk.call(&token, &ALICE, &[Touch::Read(&desk.at(name))]);
    assert_eq!(try_read("notes/old/x"), Err(Refusal::Read));
    assert_eq!(try_read("notes/x"), Err(Refusal::Read));
    assert_eq!(try_read("notes/a.md/below"), Err(Refusal::Path));
    assert_eq!(
        try_read("notes/deep/a.md").unwrap().files,
        [desk.at("notes/a.md").canonicalize().unwrap()]
    );
    let write = |name: &str| desk.call(&token, &ALICE, &[Touch::Write(&desk.at(name))]);
    assert_eq!(write("out/new"), Err(Refusal::Path), "dangling link");
    write("out/fresh/file").unwrap();
    let child = desk.delegate(&token, desk.narrow()).unwrap();
    assert_eq!(
        desk.call(&child, &CHILD, &[Touch::Read(&desk.at("notes/deep/a.md"))]),
        Err(Refusal::Read),
        "the child only has the folder the link is in"
    );
}

#[test]
fn names_that_are_no_host_and_lifetimes_that_are_too_long_are_refused() {
    let desk = Desk::new();
    for host in [
        "",
        "*",
        "*.",
        "*.com",
        "*.10.0.0.1",
        "a.*.com",
        "*.*.example.com",
        "exa mple.com",
        "example.com/path",
        "user@example.com",
        "-a.com",
        "a..com",
        "127.1",
        "0x7f000001",
        "2130706433",
        "예시.com",
    ] {
        assert_eq!(HostRule::new(host, 443), Err(Refusal::Scope), "{host}");
    }
    assert_eq!(HostRule::new("example.com", 0), Err(Refusal::Scope));
    let mapped = HostRule::new("[::ffff:10.0.0.1]", 1).unwrap();
    assert_eq!(mapped.host(), "10.0.0.1");
    assert_eq!(
        Scope::default().read(Path::new("/")).unwrap_err(),
        if cfg!(windows) {
            Refusal::Path
        } else {
            Refusal::Scope
        }
    );
    for ttl in [Duration::ZERO, MAX_TTL + Duration::from_secs(1)] {
        let wrong = Grant {
            ttl,
            ..grant(desk.scope())
        };
        assert_eq!(
            desk.authority
                .issue(TrustLabel::UserDirect, wrong)
                .unwrap_err(),
            Refusal::Scope
        );
    }
    for name in ["", "a\nb", &"n".repeat(MAX_NAME + 1)] {
        assert_eq!(Scope::default().tool(name).unwrap_err(), Refusal::Scope);
    }
}

#[test]
fn the_digest_follows_the_rights_and_not_the_token() {
    let desk = Desk::new();
    let digest = |token: &CapabilityToken, caller: &Caller<'_>| {
        desk.authority
            .verify(token, caller)
            .unwrap()
            .capability_digest
    };
    let first = desk.issue(desk.scope());
    let second = desk.issue(desk.scope().budget(Budget::default()));
    assert_eq!(digest(&first, &ALICE), digest(&second, &ALICE));
    let child = desk.delegate(&first, desk.narrow()).unwrap();
    assert_ne!(digest(&first, &ALICE), digest(&child, &CHILD));
}

#[test]
fn printing_a_token_or_an_authority_shows_no_secret() {
    let desk = Desk::new();
    let token = desk.issue(desk.scope());
    let shown = format!("{token:?} {:?}", desk.authority);
    assert_eq!(
        shown,
        "CapabilityToken { blocks: 1, tag: \"[redacted]\" } \
         Authority { key: Key([redacted]), policy_epoch: 7 }"
    );
}

/// Every delegation that is accepted is tried against every call its parent refuses.
#[test]
fn no_accepted_delegation_allows_a_call_its_parent_refuses() {
    let desk = Desk::new();
    let folders = ["notes", "notes/deep", "notes-old", "out"].map(|name| desk.at(name));
    let hosts = [
        "*.example.com",
        "a.example.com",
        "*.a.example.com",
        "example.com",
    ];
    let asked = ["a.example.com", "b.a.example.com", "example.com"];
    let scopes: Vec<Scope> = (0u32..256)
        .map(|bits| {
            let on = |bit: u32| bits >> bit & 1 == 1;
            let mut scope = Scope::default().tool("read_file").unwrap();
            for (at, folder) in folders.iter().enumerate() {
                if on(at as u32) {
                    scope = scope.read(folder).unwrap();
                }
            }
            for (at, host) in hosts.iter().enumerate() {
                if on(at as u32 + 4) {
                    scope = scope.host(host, 443).unwrap();
                }
            }
            scope.budget(Budget {
                calls: 1_000,
                ..Budget::default()
            })
        })
        .collect();
    let (mut accepted, mut refused) = (0, 0);
    let files = folders.each_ref().map(|folder| folder.join("file"));
    let touches: Vec<Touch<'_>> = files
        .iter()
        .map(|file| Touch::Read(file))
        .chain(asked.iter().map(|host| Touch::Connect { host, port: 443 }))
        .collect();
    for wide in scopes.iter().step_by(5) {
        let parent = desk.issue(wide.clone().delegations(1));
        for narrow in &scopes {
            let Ok(child) = desk.delegate(&parent, narrow.clone()) else {
                refused += 1;
                continue;
            };
            accepted += 1;
            for touch in &touches {
                let touch = std::slice::from_ref(touch);
                if desk.call(&child, &CHILD, touch).is_ok() {
                    assert!(desk.call(&parent, &ALICE, touch).is_ok(), "{touch:?}");
                }
            }
        }
    }
    assert!(accepted > 500 && refused > 500, "{accepted} {refused}");
}
