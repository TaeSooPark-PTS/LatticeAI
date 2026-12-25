use protocol::types::{Confidentiality, Integrity, TrustLabel};

use super::*;

fn source(id: &str, text: &str, confidentiality: Confidentiality) -> Source {
    let sum = sha256(text.as_bytes());
    Source {
        origin: Origin {
            id: id.into(),
            kind: "Document".into(),
            title: id.into(),
            sha256: sum.clone(),
            label: Some(TrustLabel {
                integrity: Integrity::WorkspaceRecord,
                confidentiality,
                origins: vec![id.into()],
            }),
            rights: Some(Rights {
                basis: Basis::OwnWork,
                holder: "me".into(),
                reference: None,
            }),
            approval: Some(Approval {
                at_ms: 5,
                sha256: sum,
            }),
            derived_from: Vec::new(),
        },
        text: text.into(),
    }
}

fn plan(previous: Option<&Record>) -> Plan<'_> {
    Plan {
        name: "notes",
        created_at_ms: 9,
        previous,
        seed: b"seed",
        canaries: 2,
        longest: 40,
    }
}

fn two() -> Vec<Source> {
    vec![
        source(
            "a",
            "First paragraph.\n\nSecond paragraph that is long enough to be cut.",
            Confidentiality::Workspace,
        ),
        source("b", "Only here.", Confidentiality::LocalOnly),
    ]
}

#[test]
fn every_sample_has_an_origin_and_the_strictest_label_wins() -> Result<(), Refusal> {
    let (record, text) = build(&plan(None), &two())?;
    assert_eq!(record.version, 1);
    assert_eq!(record.label.confidentiality, Confidentiality::LocalOnly);
    assert_eq!(record.label.origins, ["a", "b"]);
    let samples = verify(&record, &text)?;
    assert_eq!(samples.len(), record.samples.len());
    let marked = record.samples.iter().filter(|entry| entry.source.is_none());
    assert_eq!(marked.count(), 2);
    assert_eq!(leaked(&record.canaries, &text).len(), 2);

    let (next, _) = build(&plan(Some(&record)), &two())?;
    assert_eq!((next.version, next.previous), (2, Some(record.checksum()?)));
    assert_ne!(next.canaries[0].secret, record.canaries[0].secret);
    Ok(())
}

type Break = fn(&mut Origin);

#[test]
fn one_gap_blocks_the_whole_version() {
    let breaks: [(&str, Break); 9] = [
        ("no trust label", |one| one.label = None),
        ("without an origin", |one| {
            if let Some(label) = &mut one.label {
                label.origins.clear();
            }
        }),
        ("is secret", |one| {
            if let Some(label) = &mut one.label {
                label.confidentiality = Confidentiality::Secret;
            }
        }),
        ("no rights", |one| one.rights = None),
        ("nobody is named", |one| {
            if let Some(rights) = &mut one.rights {
                rights.holder = " ".into();
            }
        }),
        ("not named", |one| {
            if let Some(rights) = &mut one.rights {
                rights.basis = Basis::Licence;
            }
        }),
        ("not approved", |one| one.approval = None),
        ("changed after", |one| one.sha256 = "0".into()),
        ("no origin here", |one| one.derived_from = vec!["c".into()]),
    ];
    for (expected, change) in breaks {
        let mut sources = two();
        change(&mut sources[1].origin);
        let told = build(&plan(None), &sources)
            .err()
            .map(|refusal| refusal.to_string())
            .unwrap_or_default();
        assert!(told.contains(expected), "{expected}: {told}");
        assert!(told.contains("`b`") && !told.contains("`a`"), "{told}");
    }
    let mut sources = two();
    sources[0].origin.derived_from = vec!["b".into()];
    assert!(build(&plan(None), &sources).is_ok());
    sources[1].origin.derived_from = vec!["a".into()];
    assert!(matches!(
        build(&plan(None), &sources),
        Err(Refusal::Gaps(gaps)) if gaps.len() == 2
    ));
    let mut sources = two();
    sources[0].text.push('!');
    assert!(build(&plan(None), &sources).is_err());
    assert_eq!(build(&plan(None), &[]).err(), Some(Refusal::Empty));
}

#[test]
fn a_version_that_was_changed_is_refused() -> Result<(), Refusal> {
    let (record, text) = build(&plan(None), &two())?;
    assert!(verify(&record, &text.replace("First", "Fist")).is_err());
    let changed = |change: fn(&mut Record)| {
        let mut copy = record.clone();
        change(&mut copy);
        verify(&copy, &text)
    };
    assert!(changed(|one| one.label.confidentiality = Confidentiality::Public).is_err());
    assert!(changed(|one| one.samples[0].source = Some("z".into())).is_err());
    assert!(changed(|one| one.samples[0].source = None).is_err());
    assert!(changed(|one| one.sources[0].approval = None).is_err());
    assert!(changed(|one| one.sources.truncate(1)).is_err());
    assert!(changed(|one| one.samples.truncate(1)).is_err());
    assert!(changed(|one| one.format.clear()).is_err());
    assert!(changed(|_| {}).is_ok());
    Ok(())
}

#[test]
fn versions_can_be_compared() -> Result<(), Refusal> {
    let (old, _) = build(&plan(None), &two())?;
    let mut sources = two();
    sources[0] = source("a", "Other text.", Confidentiality::Workspace);
    sources[1] = source("c", "New.", Confidentiality::Workspace);
    let (new, _) = build(&plan(Some(&old)), &sources)?;
    let seen = difference(&old, &new);
    assert_eq!(seen.added, ["c"]);
    assert_eq!(seen.removed, ["b"]);
    assert_eq!(seen.changed, ["a"]);
    Ok(())
}

#[test]
fn a_marker_is_found_whole_or_in_part_and_never_by_chance() {
    let canaries = canary::make(b"s", "n", 1, 3);
    let secret = &canaries[1].secret;
    assert_eq!(leaked(&canaries, &secret.to_uppercase()).len(), 1);
    let spaced: Vec<String> = secret[..14].chars().map(String::from).collect();
    assert_eq!(leaked(&canaries, &spaced.join(" ")).len(), 1);
    assert!(leaked(&canaries, &secret[..11]).is_empty());
    assert!(leaked(&canaries, "The marker 1-1 of this collection is unknown.").is_empty());
}

#[test]
fn long_and_korean_texts_are_cut_between_words() {
    assert_eq!(
        pieces("가나다 라마바 사아자", 7),
        ["가나다 라마바", "사아자"]
    );
    assert_eq!(pieces("abcdefgh", 3), ["abc", "def", "gh"]);
    assert_eq!(pieces("a\n\nb\n\nc", 4), ["a\n\nb", "c"]);
    assert!(pieces(" \n\n ", 4).is_empty());
}
