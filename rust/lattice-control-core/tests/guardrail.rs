use lattice_control_core::digest::{framed_sha256, hex};
use lattice_control_core::guardrail::PackFault;
use lattice_control_core::*;
use lattice_harness_api::computer::{InputEvent, LogicalPoint, MouseButton};

/// Stands in for Ed25519. It binds the key, the message and every byte.
struct Keys;

fn sign(key: &str, message: &[u8; 32]) -> [u8; 64] {
    let half = |part: &[u8]| framed_sha256("test", [key.as_bytes(), message.as_slice(), part]);
    let mut signature = [0; 64];
    signature[..32].copy_from_slice(&half(b"a"));
    signature[32..].copy_from_slice(&half(b"b"));
    signature
}

impl PackVerifier for Keys {
    fn verify(&self, key_id: &str, message: &[u8; 32], signature: &[u8; 64]) -> bool {
        key_id == "publisher" && sign(key_id, message) == *signature
    }
}

fn signed_by(key: &str, payload: &str) -> SignedPack {
    let signature = sign(key, &SignedPack::message(key, payload));
    let (left, right) = signature.split_at(32);
    let part = |half: &[u8]| hex(half.try_into().expect("half"));
    SignedPack {
        key_id: key.into(),
        payload: payload.into(),
        signature: format!("{}{}", part(left), part(right)),
    }
}

fn payload(revision: u64, rules: &str) -> String {
    format!(r#"{{"format":1,"id":"notes","revision":{revision},"rules":[{rules}]}}"#)
}

fn rule(id: &str, from: &str, below: &str, effects: &str) -> String {
    format!(
        r#"{{"bundle_id":"com.example.notes","from":"{from}","below":"{below}","role":"AXButton","id":"{id}","effects":[{effects}]}}"#
    )
}

fn open(payload: &str) -> Result<AppGuardrailPack, PackFault> {
    AppGuardrailPack::open(&signed_by("publisher", payload), &Keys)
}

fn packs() -> GuardrailPacks {
    let rules = [
        rule("bold", "1.0", "3", r#""local_ui""#),
        rule("trash", "1.0", "2.0", r#""delete""#),
        rule("trash", "2.0", "3.0", r#""local_ui","send""#),
    ]
    .join(",");
    let mut packs = GuardrailPacks::default();
    packs
        .install(open(&payload(3, &rules)).expect("pack"))
        .expect("installed");
    packs
}

fn key<'a>(id: &'a str, version: &'a str) -> ElementKey<'a> {
    ElementKey {
        bundle_id: "com.example.notes",
        version,
        role: "AXButton",
        id: Some(id),
    }
}

fn action(event: InputEvent, mechanism: Mechanism) -> PreparedAction {
    PreparedAction {
        surface: SurfacePin::Native {
            process: ProcessIdentity {
                pid: 1,
                started: 1,
                signature: "a".into(),
            },
            window: 1,
            element: [0; 32],
        },
        mechanism,
        event: Some(event),
        effects: EffectSet::EMPTY.with(Effect::LocalUi),
        evidence: EffectEvidence::AccessibilityRole {
            role: "AXButton".into(),
        },
        flow: None,
        host: HostClass::Ordinary,
        protected_surface: false,
    }
}

fn ax(name: &str) -> InputEvent {
    InputEvent::AxAction {
        element_id: "e".into(),
        action: name.into(),
    }
}

fn click(button: MouseButton, count: u8) -> InputEvent {
    InputEvent::Click {
        at: LogicalPoint { x: 1.0, y: 1.0 },
        button,
        count,
    }
}

#[test]
fn a_registered_control_gets_its_reviewed_effect() {
    let packs = packs();
    let press = |id, version| {
        packs.judge(
            action(ax("AXPress"), Mechanism::Activate),
            &key(id, version),
        )
    };
    let bold = press("bold", "2.4.1");
    assert_eq!(bold.grade(), ActionGrade::A2);
    assert_eq!(
        bold.evidence,
        EffectEvidence::AppPack {
            id: "notes@3".into()
        }
    );
    assert_eq!(press("trash", "1.9").grade(), ActionGrade::A4);
    assert_eq!(
        press("trash", "1.9").effects,
        EffectSet::EMPTY.with(Effect::Delete)
    );
    assert_eq!(
        packs.effect_of(&key("trash", "2.0.0")),
        ActionEffect::Known(EffectSet::EMPTY.with(Effect::LocalUi).with(Effect::Send))
    );
    let mut declared = action(ax("AXPress"), Mechanism::Activate);
    declared.effects = EffectSet::EMPTY.with(Effect::Delete);
    assert_eq!(
        packs.judge(declared, &key("bold", "2")).grade(),
        ActionGrade::A4
    );
}

#[test]
fn nothing_unregistered_runs_below_a4() {
    let packs = packs();
    let base = key("bold", "2.0");
    let unknown = [
        key("erase", "2.0"),
        key("Bold", "2.0"),
        key("", "2.0"),
        key("bold", "0.9"),
        key("bold", "3"),
        key("bold", "3.0.0"),
        key("bold", "2.0-beta"),
        key("bold", "2..0"),
        key("bold", ""),
        key("bold", "2.0.0.0.0.0.1"),
        key("bold", "99999999999999999999999"),
        ElementKey { id: None, ..base },
        ElementKey {
            role: "AXCheckBox",
            ..base
        },
        ElementKey {
            bundle_id: "com.example.other",
            ..base
        },
    ];
    let presses = [
        (ax("AXPress"), Mechanism::Activate),
        (ax("AXPress"), Mechanism::Focus),
        (ax("AXPress"), Mechanism::Hover),
        (click(MouseButton::Left, 1), Mechanism::CoordinateClick),
        (click(MouseButton::Left, 1), Mechanism::Scroll),
    ];
    let claims = [
        EffectEvidence::ModelClaim,
        EffectEvidence::AppPack {
            id: "notes@3".into(),
        },
        EffectEvidence::AccessibilityRole {
            role: "AXCheckBox".into(),
        },
    ];
    for element in &unknown {
        assert_eq!(
            packs.effect_of(element),
            ActionEffect::UnknownEffect,
            "{element:?}"
        );
        for (event, mechanism) in &presses {
            for evidence in &claims {
                let claimed = PreparedAction {
                    evidence: evidence.clone(),
                    ..action(event.clone(), *mechanism)
                };
                let judged = packs.judge(claimed, element);
                assert_eq!(judged.grade(), ActionGrade::A4, "{element:?} {event:?}");
                assert!(judged.is_consistent());
            }
        }
    }
    let empty = GuardrailPacks::default();
    assert_eq!(empty.effect_of(&base), ActionEffect::UnknownEffect);
}

#[test]
fn a_rule_only_describes_one_plain_press() {
    let packs = packs();
    for (event, mechanism) in [
        (ax("AXShowMenu"), Mechanism::Activate),
        (ax("AXDelete"), Mechanism::Focus),
        (click(MouseButton::Right, 1), Mechanism::CoordinateClick),
        (click(MouseButton::Left, 2), Mechanism::CoordinateClick),
    ] {
        let judged = packs.judge(action(event, mechanism), &key("bold", "2.0"));
        assert_eq!(judged.grade(), ActionGrade::A4);
    }
    let chord = action(
        InputEvent::Key {
            chord: vec!["cmd".into(), "delete".into()],
        },
        Mechanism::KeyChord,
    );
    let claimed = PreparedAction {
        evidence: EffectEvidence::ModelClaim,
        ..chord
    };
    let judged = packs.judge(claimed.clone(), &key("bold", "2.0"));
    assert_eq!(judged, claimed);
    assert_eq!(judged.grade(), ActionGrade::A4);
}

#[test]
fn only_the_exact_signed_bytes_are_accepted() {
    let text = payload(1, &rule("bold", "1", "2", r#""local_ui""#));
    let good = signed_by("publisher", &text);
    assert!(AppGuardrailPack::open(&good, &Keys).is_ok());
    let mut spaced = good.clone();
    spaced.payload.push(' ');
    let mut edited = good.clone();
    edited.payload = edited.payload.replace("bold", "wipe");
    let mut renamed = good.clone();
    renamed.key_id = "other".into();
    let mut short = good.clone();
    short.signature.pop();
    let mut letters = good.clone();
    letters.signature.replace_range(0..2, "é");
    let mut flipped = good.clone();
    let digit = if flipped.signature.starts_with('0') {
        "1"
    } else {
        "0"
    };
    flipped.signature.replace_range(0..1, digit);
    let stranger = signed_by("stranger", &text);
    for bad in [spaced, edited, renamed, short, letters, flipped, stranger] {
        assert_eq!(
            AppGuardrailPack::open(&bad, &Keys),
            Err(PackFault::BadSignature)
        );
    }
    let unreadable = SignedPack {
        payload: "not json".into(),
        ..good
    };
    assert_eq!(
        AppGuardrailPack::open(&unreadable, &Keys),
        Err(PackFault::BadSignature)
    );
}

#[test]
fn signed_but_unclear_tables_are_refused() {
    let invalid = |rules: String| open(&payload(1, &rules)).err();
    let ui = r#""local_ui""#;
    for bad in [
        rule("", "1", "2", ui),
        rule("*", "1", "2", ui),
        rule(" bold", "1", "2", ui),
        rule("bold", "2", "2.0", ui),
        rule("bold", "1", "", ui),
        rule("bold", "1", "2", ""),
        rule("bold", "1", "2", r#""none","delete""#),
    ] {
        assert_eq!(
            invalid(bad.clone()),
            Some(PackFault::InvalidRule(0)),
            "{bad}"
        );
    }
    let twice = [
        rule("bold", "1", "3", ui),
        rule("bold", "2.9", "4", r#""delete""#),
    ]
    .join(",");
    assert!(matches!(invalid(twice), Some(PackFault::Conflict { .. })));
    let unknown = rule("bold", "1", "2", r#""harmless""#);
    assert!(matches!(invalid(unknown), Some(PackFault::Malformed(_))));
    let extra = payload(1, "").replace("\"rules\"", "\"note\":1,\"rules\"");
    assert!(matches!(open(&extra), Err(PackFault::Malformed(_))));
    let newer = payload(1, "").replace("\"format\":1", "\"format\":2");
    assert_eq!(open(&newer), Err(PackFault::UnsupportedFormat(2)));
    assert_eq!(open(&" ".repeat((1 << 20) + 1)), Err(PackFault::TooLarge));
}

#[test]
fn revisions_only_move_forward_and_packs_add_up() {
    let mut packs = packs();
    let older = open(&payload(2, "")).expect("pack");
    assert_eq!(
        packs.install(older),
        Err(PackFault::Rollback { installed: 3 })
    );
    let same = open(&payload(3, "")).expect("pack");
    assert_eq!(
        packs.install(same),
        Err(PackFault::Rollback { installed: 3 })
    );
    let other = payload(1, &rule("bold", "1", "9", r#""publish""#))
        .replace("notes\",\"rev", "extra\",\"rev");
    packs
        .install(open(&other).expect("pack"))
        .expect("installed");
    let judged = packs.judge(
        action(ax("AXPress"), Mechanism::Activate),
        &key("bold", "2.0"),
    );
    assert_eq!(judged.grade(), ActionGrade::A4);
    assert_eq!(
        judged.evidence,
        EffectEvidence::AppPack {
            id: "notes@3+extra@1".into()
        }
    );
    packs
        .install(open(&payload(4, "")).expect("pack"))
        .expect("newer");
    assert_eq!(
        packs.effect_of(&key("trash", "2.0")),
        ActionEffect::UnknownEffect
    );
}

#[test]
fn the_reviewed_calculator_table_leaves_what_it_does_not_name_to_a_person() {
    let pack = open(include_str!("../guardrails/apple-calculator.json")).expect("table");
    let mut packs = GuardrailPacks::default();
    packs.install(pack).expect("installed");
    let effect = |version: &str, id: Option<&str>| {
        packs.effect_of(&ElementKey {
            bundle_id: "com.apple.calculator",
            version,
            role: "AXButton",
            id,
        })
    };
    let ui = ActionEffect::Known(EffectSet::EMPTY.with(Effect::LocalUi));
    for id in ["Seven", "Equals", "Delete", "AllClear"] {
        assert_eq!(effect("12.0", Some(id)), ui, "{id}");
        assert_eq!(effect("12.1", Some(id)), ActionEffect::UnknownEffect);
    }
    let mode = "Mode: basic; unitConversion: false";
    for unnamed in [None, Some(mode), Some("ClearHistory")] {
        assert_eq!(effect("12.0", unnamed), ActionEffect::UnknownEffect);
    }
}
