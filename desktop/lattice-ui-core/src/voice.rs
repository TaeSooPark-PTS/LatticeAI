//! When the microphone may listen while the computer speaks.
//!
//! `cpal` delivers the sound of a device as it is. Without echo cancellation the assistant hears
//! its own voice and interrupts itself, so free listening needs proof that the system cancels it.

use serde::Serialize;

/// The names that the speech session of the host understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Echo {
    System,
    PushToTalk,
}

/// What the opened input stream reported about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancellation {
    /// A plain stream, such as the one of `cpal`.
    None,
    /// The system was asked for voice processing but did not confirm it.
    Requested,
    /// The running stream says that its echo cancellation is on: `VoiceProcessingIO` on macOS,
    /// the communications category on Windows, an echo-cancel source on Linux.
    Confirmed,
}

impl Echo {
    pub const fn of(cancellation: Cancellation) -> Self {
        match cancellation {
            Cancellation::Confirmed => Self::System,
            Cancellation::None | Cancellation::Requested => Self::PushToTalk,
        }
    }
}

/// What this side tells the speech session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Ask {
    Listen {
        activity: String,
        recognizer: Option<String>,
        language: Option<String>,
        echo: Echo,
    },
    TalkKey {
        down: bool,
    },
}

/// The microphone of one conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Microphone {
    echo: Echo,
    held: bool,
}

impl Microphone {
    pub const fn new(cancellation: Cancellation) -> Self {
        Self {
            echo: Echo::of(cancellation),
            held: false,
        }
    }

    pub const fn echo(&self) -> Echo {
        self.echo
    }

    /// Whether sound may leave this process now. Without proof, only while the key is held.
    pub const fn sends_sound(&self) -> bool {
        matches!(self.echo, Echo::System) || self.held
    }

    /// The talk key moved. A key that repeats says nothing new.
    pub fn hold(&mut self, down: bool) -> Option<Ask> {
        if self.echo == Echo::System || self.held == down {
            return None;
        }
        self.held = down;
        Some(Ask::TalkKey { down })
    }

    /// The window lost the keyboard, so it will not hear the key go up.
    pub fn lose_focus(&mut self) -> Option<Ask> {
        self.hold(false)
    }

    /// The stream changed, for example because another device was plugged in.
    pub fn reopened(&mut self, cancellation: Cancellation) -> Option<Ask> {
        let released = self.hold(false);
        self.echo = Echo::of(cancellation);
        released
    }
}

#[cfg(test)]
mod tests {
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
}
