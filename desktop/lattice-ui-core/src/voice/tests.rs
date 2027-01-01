use super::*;

#[test]
fn free_listening_needs_proof() {
    for unproven in [Cancellation::None, Cancellation::Requested] {
        let microphone = Microphone::new(unproven);
        assert_eq!(microphone.echo(), Echo::PushToTalk);
        assert!(!microphone.sends_sound());
    }
    assert!(Microphone::new(Cancellation::Confirmed).sends_sound());
}

#[test]
fn the_key_opens_and_every_way_out_closes() {
    let mut microphone = Microphone::new(Cancellation::None);
    assert_eq!(microphone.hold(true), Some(Ask::TalkKey { down: true }));
    assert_eq!(microphone.hold(true), None, "a repeated key");
    assert!(microphone.sends_sound());
    assert_eq!(microphone.lose_focus(), Some(Ask::TalkKey { down: false }));
    assert!(!microphone.sends_sound());
    assert_eq!(microphone.hold(false), None);
}

#[test]
fn another_device_must_prove_itself_again() {
    let mut microphone = Microphone::new(Cancellation::Confirmed);
    assert_eq!(microphone.reopened(Cancellation::None), None);
    assert!(!microphone.sends_sound());
}

#[test]
fn the_host_gets_the_words_it_knows() {
    let listen = Ask::Listen {
        activity: "a".into(),
        recognizer: None,
        language: Some("ko".into()),
        echo: Echo::of(Cancellation::None),
    };
    assert_eq!(
        serde_json::to_value(listen).unwrap(),
        serde_json::json!({"type": "listen", "activity": "a", "recognizer": null,
            "language": "ko", "echo": "push_to_talk"})
    );
    assert_eq!(
        serde_json::to_value(Ask::TalkKey { down: true }).unwrap(),
        serde_json::json!({"type": "talk_key", "down": true})
    );
}

mod conversation;
