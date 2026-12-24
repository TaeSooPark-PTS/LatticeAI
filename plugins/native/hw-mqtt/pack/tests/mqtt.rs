//! The pack against a small broker on this computer.

mod broker;

use broker::{broker, message, seen, State, Wired};
use lattice_pack_sdk::{ErrorCode, Outcome, PackError, PackResult};
use serde_json::{json, Value};

type Checked = Result<(), Box<dyn std::error::Error>>;

fn refused(result: PackResult<Outcome>) -> PackError {
    match result {
        Err(error) => error,
        Ok(outcome) => panic!("it was not refused: {}", outcome.output),
    }
}

fn allowing(host: &Wired) -> PackResult<()> {
    host.run(
        "allow",
        json!({"broker": "우리 집", "address": host.address.to_string(),
            "read": ["집/+/온도"], "commands": ["집/명령"], "write": ["집/거실/전등"]}),
    )
    .map(|_| ())
}

fn collected(host: &Wired) -> PackResult<Value> {
    host.run("collect", json!({"broker": "우리 집", "seconds": 1}))
        .map(|outcome| outcome.output)
}

fn verdicts(output: &Value) -> Vec<&str> {
    let commands = output["commands"].as_array();
    commands
        .into_iter()
        .flatten()
        .filter_map(|command| command["verdict"].as_str())
        .collect()
}

#[test]
fn stored_and_repeated_commands_are_never_handed_on() -> Checked {
    let open = r#"{"id":"문-1","op":"문 열기"}"#;
    let (address, state) = broker(State {
        retained: vec![
            ("집/명령".into(), r#"{"id":"옛날","op":"문 열기"}"#.into()),
            ("집/거실/온도".into(), "19".into()),
        ],
        script: vec![
            message("집/명령", open, 5, 0),
            message("집/명령", open, 5, 8),
            message("집/명령", open, 9, 0),
            message("집/명령", r#"{"op":"문 열기"}"#, 10, 0),
            message("집/명령", "문 열기", 11, 0),
            message("집/명령", r#"{"id":2,"op":"불 끄기"}"#, 12, 0),
        ],
        ..State::default()
    })?;
    let host = Wired::new(address)?;
    allowing(&host)?;
    let output = collected(&host)?;
    assert_eq!(
        verdicts(&output),
        [
            "retained",
            "accepted",
            "duplicate",
            "duplicate",
            "no_id",
            "no_id",
            "accepted"
        ]
    );
    let commands = &output["commands"];
    assert_eq!(commands[0].get("command"), None);
    assert_eq!(commands[1]["command"]["op"], "문 열기");
    assert_eq!(commands[2].get("command"), None);
    assert_eq!(output["ended"], "time");
    assert_eq!(output["topics"][0]["retained"], 1);
    assert_eq!(seen(&state).filters, ["집/+/온도", "집/명령"]);
    assert_eq!(seen(&state).confirmed, [5, 5, 9, 10, 11, 12]);
    let again = collected(&host)?;
    assert!(
        !verdicts(&again).contains(&"accepted"),
        "a new session repeats nothing"
    );
    assert_eq!(host.open_streams(), 0);
    Ok(())
}

#[test]
fn a_command_repeated_a_thousand_times_runs_once() -> Checked {
    let script = (0..1_000_u16)
        .map(|n| {
            let id = n % 10;
            message(
                "집/명령",
                &format!(r#"{{"id":{id}}}"#),
                n + 1,
                if n % 3 == 0 { 8 } else { 0 },
            )
        })
        .collect();
    let (address, _state) = broker(State {
        script,
        ..State::default()
    })?;
    let host = Wired::new(address)?;
    allowing(&host)?;
    let output = collected(&host)?;
    let found = verdicts(&output);
    assert_eq!(found.len(), 1_000);
    assert_eq!(
        found
            .iter()
            .filter(|verdict| **verdict == "accepted")
            .count(),
        10
    );
    Ok(())
}

#[test]
fn values_are_summed_up_and_strangers_are_dropped() -> Checked {
    let (address, _state) = broker(State {
        script: vec![
            message("집/거실/온도", "20.5", 0, 0),
            message("집/거실/온도", "22.5", 3, 0),
            message("집/방/온도", "따뜻함", 0, 0),
            message("집/방/안/온도", "1", 0, 0),
            message("이웃/온도", "99", 0, 0),
        ],
        hangs_up: true,
        ..State::default()
    })?;
    let host = Wired::new(address)?;
    allowing(&host)?;
    let done = host.run("collect", json!({"broker": "우리 집", "seconds": 5}))?;
    let output = &done.output;
    assert_eq!(output["ended"], "failed", "the broker hung up");
    assert_eq!(output["values"], 3);
    assert_eq!(output["uninvited"], 2);
    assert_eq!(
        output["topics"][0]["numbers"],
        json!({"count": 2, "least": 20.5, "most": 22.5, "mean": 21.5})
    );
    assert_eq!(output["topics"][1]["last"], "따뜻함");
    assert_eq!(done.files.len(), 1);
    assert_eq!(host.memory.events().len(), 3);
    let few = host.run("collect", json!({"broker": "우리 집", "max_messages": 2}))?;
    assert_eq!(few.output["ended"], "messages");
    assert_eq!(few.output["values"], 2);
    Ok(())
}

#[test]
fn only_allowed_topics_reach_the_broker() -> Checked {
    let (address, state) = broker(State::default())?;
    let host = Wired::new(address)?;
    for (field, topic) in [
        ("read", "#"),
        ("read", "집/#"),
        ("read", "+/온도"),
        ("read", "$SYS/uptime"),
        ("read", "$share/g/집"),
        ("commands", "집/+"),
        ("write", "집/+"),
    ] {
        let input = json!({"broker": "우리 집", "address": address.to_string(), field: [topic]});
        assert_eq!(
            refused(host.run("allow", input)).code,
            ErrorCode::InvalidInput,
            "{topic}"
        );
    }
    assert!(host.memory.authorized().is_empty());
    assert_eq!(
        refused(collected(&host).map(Outcome::json)).code,
        ErrorCode::NotFound
    );
    allowing(&host)?;
    let message = json!([{"topic": "집/현관/문", "text": "열기"}]);
    let error = refused(host.run("publish", json!({"broker": "우리 집", "messages": message})));
    assert_eq!(error.code, ErrorCode::Denied);
    assert_eq!(
        host.memory.authorized().len(),
        1,
        "only the topics were approved"
    );
    assert_eq!(seen(&state).connections, 0);
    Ok(())
}

#[test]
fn publishing_needs_an_approval_each_time() -> Checked {
    let (address, state) = broker(State::default())?;
    let host = Wired::new(address)?;
    allowing(&host)?;
    let input = json!({"broker": "우리 집", "messages": [
        {"topic": "집/거실/전등", "text": "켜기"}, {"topic": "집/거실/전등", "text": "끄기"},
    ]});
    let done = host.run("publish", input.clone())?;
    assert_eq!(done.output["arrived"], 2);
    host.run("publish", input.clone())?;
    let asked = host.memory.authorized();
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[1].kind, "mqtt.publish");
    assert_eq!(asked[1].payload["messages"][0]["text"], "켜기");
    assert_eq!(seen(&state).published.len(), 4);

    let policy =
        json!({"broker": "우리 집", "address": address.to_string(), "write": ["집/거실/전등"]});
    let mut refusing = Wired::new(address)?;
    refusing.memory = refusing.memory.refusing();
    assert_eq!(
        refused(refusing.run("allow", policy.clone())).code,
        ErrorCode::Denied
    );
    let key = format!("broker/{}", hw_mqtt_pack::policy::digest(&["우리 집"]));
    refusing.memory = refusing.memory.record(&key, policy.to_string().as_bytes());
    assert_eq!(
        refused(refusing.run("publish", input)).code,
        ErrorCode::Denied
    );
    assert_eq!(seen(&state).published.len(), 4);
    Ok(())
}

#[test]
fn answers_of_the_broker_are_not_guessed() -> Checked {
    let input =
        json!({"broker": "우리 집", "messages": [{"topic": "집/거실/전등", "text": "켜기"}]});
    for (state, action, code) in [
        (
            State {
                welcome: 5,
                ..State::default()
            },
            "collect",
            ErrorCode::Denied,
        ),
        (
            State {
                welcome: 3,
                ..State::default()
            },
            "collect",
            ErrorCode::Unavailable,
        ),
        (
            State {
                granted: 0x80,
                ..State::default()
            },
            "collect",
            ErrorCode::Denied,
        ),
        (
            State {
                deaf: true,
                ..State::default()
            },
            "publish",
            ErrorCode::TimedOut,
        ),
    ] {
        let (address, state) = broker(state)?;
        let host = Wired::new(address)?;
        allowing(&host)?;
        let error = if action == "publish" {
            refused(host.run(action, input.clone()))
        } else {
            refused(collected(&host).map(Outcome::json))
        };
        assert_eq!(error.code, code, "{error}");
        assert!(seen(&state).published.len() <= 1, "nothing is sent twice");
        assert_eq!(host.open_streams(), 0);
    }
    Ok(())
}

#[test]
fn a_command_is_noted_before_it_is_confirmed() -> Checked {
    let (address, state) = broker(State {
        script: vec![message("집/명령", r#"{"id":"a"}"#, 4, 0)],
        ..State::default()
    })?;
    let mut host = Wired::new(address)?;
    allowing(&host)?;
    host.memory = host.memory.record("commands", "망가짐".as_bytes());
    let output = collected(&host)?;
    assert_eq!(output["ended"], "failed");
    assert!(verdicts(&output).is_empty());
    assert!(seen(&state).confirmed.is_empty());
    Ok(())
}
