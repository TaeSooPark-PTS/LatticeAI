//! Sharing a graph and comparing space with a plane, as the pages do it.

use std::error::Error;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{
    Confidentiality, Content, ErrorCode, GraphEdge, GraphNode, Integrity, Outcome, TrustLabel,
};
use serde_json::{json, Value};
use webxr_spatial_pack::scene::{place, questions, Scene};
use webxr_spatial_pack::{seal, WebxrSpatial};

type Checked<T = ()> = Result<T, Box<dyn Error>>;

fn node(id: usize, confidentiality: Confidentiality) -> GraphNode {
    GraphNode {
        id: format!("n{id}"),
        kind: if id < 10 { "topic" } else { "note" }.to_string(),
        title: format!("Orchard {id}"),
        summary: "what must not leave with the title".to_string(),
        properties: json!({}),
        label: TrustLabel {
            integrity: Integrity::UserDirect,
            confidentiality,
            origins: Vec::new(),
        },
        evidence: Vec::new(),
    }
}

/// Each node hangs on the one at half its number, and on its neighbor by three.
fn host() -> Checked<MemoryHost> {
    let secret = |id| match id {
        7 => Confidentiality::LocalOnly,
        _ => Confidentiality::Workspace,
    };
    let nodes = (0..40).map(|id| node(id, secret(id))).collect();
    let edge = |one: usize, other: usize| GraphEdge {
        source: format!("n{one}"),
        target: format!("n{other}"),
        relation: "mentions".to_string(),
        properties: Value::Null,
    };
    let edges = (1..40).map(|id| edge(id, id / 2));
    let edges = edges.chain((3..40).step_by(3).map(|id| edge(id, id - 3)));
    let host = MemoryHost::for_pack::<WebxrSpatial>()?;
    Ok(host.graph(nodes, edges.collect()))
}

fn file(outcome: &Outcome) -> Checked<Vec<u8>> {
    let first = outcome.files.first().ok_or("no file")?;
    match &first.content {
        Content::Inline(data) => Ok(data.0.clone()),
        _ => Err("a file on disk".into()),
    }
}

fn secret(output: &Value) -> Checked<Vec<u8>> {
    let fragment = output["nearby"]["fragment"].as_str().unwrap_or_default();
    let secret = fragment.strip_prefix("secret=").ok_or("no secret")?;
    Ok(URL_SAFE_NO_PAD.decode(secret)?)
}

fn shared(host: &MemoryHost) -> Checked<(Value, Scene, Vec<u8>)> {
    let outcome = host.run::<WebxrSpatial>("share", json!({"query": "orchard", "nodes": 40}))?;
    let secret = secret(&outcome.output)?;
    let sealed = file(&outcome)?;
    let text = seal::open(&secret, &sealed, seal::SCENE)?.ok_or("cannot be opened")?;
    Ok((outcome.output, serde_json::from_slice(&text)?, sealed))
}

fn sitting(scene: &Scene, id: &str, slow: f64, wrong: usize) -> Value {
    let answers = scene.questions.iter().enumerate().map(|(at, question)| {
        let chosen = question.answer + usize::from(question.deep && at < wrong);
        json!({"question": at, "chosen": chosen, "seconds": if question.deep { slow } else { 4.0 }})
    });
    json!({"id": id, "headset": true, "answers": answers.collect::<Vec<_>>()})
}

#[test]
fn what_must_stay_here_is_not_in_the_shared_graph() -> Checked {
    let (output, scene, sealed) = shared(&host()?)?;
    assert_eq!(output["held_back"], 1);
    assert_eq!(output["nodes"], 39);
    assert_eq!(output["connections"], scene.lines.len());
    assert!(scene.lines.len() > 38);
    assert_eq!(scene.points.len(), 39);
    assert!(scene.points.iter().all(|point| point.title != "Orchard 7"));
    let text = serde_json::to_string(&scene)?;
    assert!(!text.contains("must not leave"));
    let word = b"Orchard";
    assert!(!sealed.windows(word.len()).any(|part| part == word));
    Ok(())
}

#[test]
fn a_shared_graph_opens_only_with_its_own_secret_and_use() -> Checked {
    let (output, _, mut sealed) = shared(&host()?)?;
    let mut key = secret(&output)?;
    assert!(seal::open(&key, &sealed, seal::ANSWERS)?.is_none());
    if let Some(last) = sealed.last_mut() {
        *last ^= 1;
    }
    assert!(seal::open(&key, &sealed, seal::SCENE)?.is_none());
    key[0] ^= 1;
    assert!(seal::open(&key, &sealed, seal::SCENE)?.is_none());
    assert!(seal::open(&key, b"short", seal::SCENE)?.is_none());
    Ok(())
}

#[test]
fn answers_add_up_until_they_say_something() -> Checked {
    let first = host()?;
    let (output, scene, _) = shared(&first)?;
    let key = secret(&output)?;
    assert_eq!(scene.questions.len(), 16);
    let close = |value: &Value| seal::close(&key, value.to_string().as_bytes(), seal::ANSWERS);
    let mut host = first;
    for person in 0..5 {
        let id = format!("{person:032x}");
        let name = format!("{person}.sealed");
        let sealed = close(&sitting(&scene, &id, 3.0, 0))?;
        host = host.file("answers", &name, "application/octet-stream", &sealed);
    }
    let foreign = seal::close(&[9; 32], b"{}", seal::ANSWERS)?;
    let host = host.file("answers", "x.sealed", "application/octet-stream", &foreign);
    for _ in 0..2 {
        let outcome = host.run::<WebxrSpatial>("compare", json!({}))?;
        assert_eq!(outcome.output["verdict"], "not_behind");
        assert_eq!(outcome.output["sittings"], 5);
        assert_eq!(outcome.output["refused"], 1);
        assert_eq!(outcome.output["space"]["answers"], 40);
        assert_eq!(outcome.output["space"]["seconds"], 3.0);
        assert_eq!(outcome.output["plane"]["seconds"], 4.0);
    }
    Ok(())
}

#[test]
fn slower_or_less_right_is_behind() -> Checked {
    for (slow, wrong) in [(5.0, 0), (3.0, 4)] {
        let mut host = host()?;
        let (output, scene, _) = shared(&host)?;
        let key = secret(&output)?;
        for person in 0..5 {
            let text = sitting(&scene, &format!("{person:032x}"), slow, wrong).to_string();
            let sealed = seal::close(&key, text.as_bytes(), seal::ANSWERS)?;
            let name = format!("{person}.sealed");
            host = host.file("answers", &name, "application/octet-stream", &sealed);
        }
        let outcome = host.run::<WebxrSpatial>("compare", json!({}))?;
        assert_eq!(outcome.output["verdict"], "behind");
    }
    Ok(())
}

#[test]
fn an_ended_graph_takes_no_more_answers() -> Checked {
    let first = host()?;
    let (output, scene, _) = shared(&first)?;
    let text = sitting(&scene, &"a".repeat(32), 3.0, 0).to_string();
    let sealed = seal::close(&secret(&output)?, text.as_bytes(), seal::ANSWERS)?;
    let ended = first.run::<WebxrSpatial>("end", json!({}))?;
    assert_eq!(ended.output["ended"], 1);
    let host = first.file("answers", "a.sealed", "application/octet-stream", &sealed);
    let outcome = host.run::<WebxrSpatial>("compare", json!({}))?;
    assert_eq!(outcome.output["refused"], 1);
    assert_eq!(outcome.output["sittings"], 0);
    Ok(())
}

#[test]
fn nothing_found_is_said_plainly() -> Checked {
    let error = host()?.run::<WebxrSpatial>("share", json!({"query": "submarine", "nodes": 40}));
    assert_eq!(
        error.err().map(|error| error.code),
        Some(ErrorCode::NotFound)
    );
    Ok(())
}

#[test]
fn pictures_are_the_same_each_time_and_questions_have_one_answer() {
    let lines: Vec<_> = (1..400).map(|id| [id / 2, id]).collect();
    for flat in [false, true] {
        let points = place(400, &lines, flat);
        assert_eq!(points, place(400, &lines, flat));
        assert!(points.iter().flatten().all(|part| part.abs() <= 1.001));
        assert!(!flat || points.iter().all(|point| point[2] == 0.0));
    }
    let asked = questions(400, &lines, 3);
    assert_eq!(asked.iter().filter(|question| question.deep).count(), 8);
    for question in asked {
        let near = |one: usize, other: usize| {
            lines.contains(&[one, other]) || lines.contains(&[other, one])
        };
        let both = |at: usize| question.from.iter().all(|from| near(*from, at));
        assert_eq!(
            (0..400).filter(|at| both(*at)).collect::<Vec<_>>(),
            [question.answer]
        );
    }
}
