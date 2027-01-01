//! One conversation by voice, from the microphone to the host and back to the speaker.

use tokio::sync::mpsc::{Receiver, UnboundedSender};

use super::{readable, Ask, Choice, Echo, Input, Link, Microphone, Sound, Told};
use crate::i18n::Language;

/// Pieces of perfect silence after which the microphone is not believed: two seconds.
const DEAD: usize = 200;

/// What the person wants from a running conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    TalkKey(bool),
    Speak {
        text: String,
        conversation: Option<String>,
    },
    GoOn,
}

/// What happens in a conversation, for the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// The host listens. Tells whether the talk key is needed.
    On(Echo),
    /// The person began or ended to speak. Beginning interrupts the answer.
    Hearing(bool),
    /// What was understood so far.
    Partial(String),
    Said(String),
    /// The person said stop, or lets work go on.
    Stopped(bool),
    /// An answer could not be read aloud.
    NotSpoken,
    /// Something that was said could not be understood.
    NotHeard,
    /// Nothing but perfect silence comes from the microphone.
    Dead,
}

/// Why a conversation ended without being asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The host cannot listen with these models.
    Start,
    /// The microphone is gone.
    Lost,
    /// The emergency stop is pulled.
    Deafened,
    HungUp,
}

struct Session {
    link: Link,
    sound: Sound,
    microphone: Microphone,
    choice: Choice,
    language: Language,
    news: UnboundedSender<News>,
    /// Sound from before this was interrupted.
    epoch: u64,
    answers: u64,
    silent: usize,
}

/// Runs until the person ends it by dropping `wishes`, or until it cannot go on.
pub async fn converse(
    link: Link,
    sound: Sound,
    choice: Choice,
    language: Language,
    mut wishes: Receiver<Wish>,
    news: UnboundedSender<News>,
) -> Result<(), Trouble> {
    let mut microphone = Microphone::new(sound.cancellation);
    if !choice.tells_speech {
        microphone = microphone.with_key();
    }
    let mut session = Session {
        link,
        sound,
        microphone,
        choice,
        language,
        news,
        epoch: 0,
        answers: 0,
        silent: 0,
    };
    let listen = Ask::Listen {
        activity: session.choice.activity.clone(),
        recognizer: Some(session.choice.recognizer.clone()),
        language: Some(language.code().to_owned()),
        echo: microphone.echo(),
    };
    session.ask(&listen).await?;
    loop {
        tokio::select! {
            told = session.link.next() => {
                session.told(told.ok_or(Trouble::HungUp)?)?;
            }
            wish = wishes.recv() => match wish {
                Some(wish) => session.wish(wish).await?,
                None => return Ok(()),
            },
            input = session.sound.input.recv() => match input {
                Some(Input::Piece(samples)) => session.heard(&samples).await?,
                Some(Input::Lost) | None => return Err(Trouble::Lost),
            },
        }
    }
}

impl Session {
    async fn ask(&mut self, ask: &Ask) -> Result<(), Trouble> {
        self.link.ask(ask).await.map_err(|_| Trouble::HungUp)
    }

    fn tell(&self, news: News) {
        // WHY: without a screen to tell, the conversation is about to be dropped as well.
        let _ = self.news.send(news);
    }

    async fn heard(&mut self, samples: &[i16]) -> Result<(), Trouble> {
        if samples.iter().any(|sample| *sample != 0) {
            self.silent = 0;
        } else {
            self.silent += 1;
            if self.silent == DEAD {
                self.tell(News::Dead);
            }
        }
        if !self.microphone.sends_sound() {
            return Ok(());
        }
        let sent = self.link.sound(samples).await;
        sent.map_err(|_| Trouble::HungUp)
    }

    async fn wish(&mut self, wish: Wish) -> Result<(), Trouble> {
        let ask = match wish {
            Wish::TalkKey(down) => match self.microphone.hold(down) {
                Some(ask) => ask,
                None => return Ok(()),
            },
            Wish::GoOn => Ask::GoOn,
            Wish::Speak { text, conversation } => {
                let text = readable(&text);
                let (Some(synthesizer), Some(speaker), false) = (
                    self.choice.synthesizer.clone(),
                    &self.sound.speaker,
                    text.is_empty(),
                ) else {
                    return Ok(());
                };
                self.answers += 1;
                Ask::Speak {
                    answer: format!("answer-{}", self.answers),
                    conversation_id: conversation,
                    synthesizer,
                    text,
                    language: self.language.code().to_owned(),
                    rate: speaker.rate(),
                }
            }
        };
        self.ask(&ask).await
    }

    /// Nothing from before `epoch` is played any more.
    fn cut(&mut self, epoch: Option<u64>) {
        self.epoch = epoch.unwrap_or(self.epoch);
        if let Some(speaker) = &self.sound.speaker {
            speaker.cut();
        }
    }

    fn hold(&self, held: bool) {
        if let Some(speaker) = &self.sound.speaker {
            speaker.hold(held);
        }
    }

    fn told(&mut self, told: Told) -> Result<(), Trouble> {
        let event = match told {
            Told::Sound { epoch, samples } => {
                if let Some(speaker) = self.sound.speaker.as_ref().filter(|_| epoch >= self.epoch) {
                    speaker.play(&samples);
                }
                return Ok(());
            }
            Told::Event(event) => event,
        };
        let text = |name: &str| event[name].as_str().unwrap_or_default();
        match text("event") {
            "done" if text("what") == "listen" => self.tell(News::On(self.microphone.echo())),
            "speech_started" => {
                self.cut(event["audio_epoch"].as_u64());
                self.tell(News::Hearing(true));
            }
            "speech_suspected" => self.hold(true),
            "speech_dismissed" => self.hold(false),
            "speech_ended" => self.tell(News::Hearing(false)),
            "partial" => {
                self.tell(News::Partial(text("stable").to_owned() + text("tentative")));
            }
            "segment" => {
                let said = text("text").trim();
                if event["command"]["command"] != "stop" && !said.is_empty() {
                    self.tell(News::Said(said.to_owned()));
                }
            }
            "stopped" => self.tell(News::Stopped(true)),
            "released" => self.tell(News::Stopped(false)),
            "hush" => self.cut(None),
            "revoke" => self.cut(event["audio_epoch"].as_u64()),
            "failed" => match text("what") {
                "listen" => return Err(Trouble::Start),
                "speak" => self.tell(News::NotSpoken),
                _ => self.tell(News::NotHeard),
            },
            "deafened" => return Err(Trouble::Deafened),
            "ended" => return Err(Trouble::HungUp),
            _ => {}
        }
        Ok(())
    }
}
