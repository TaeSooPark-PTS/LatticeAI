//! The conversation by voice, as the application sees it.

use std::sync::Arc;

use iced::futures::stream;
use iced::{task, Task};
use lattice_egress::Method;
use lattice_ui_core::gateway::{Gateway, GatewayError};
use lattice_ui_core::i18n::{Language, Text};
use lattice_ui_core::voice::{converse, Choice, Echo, Link, News, NoSound, Trouble, Wish};
use tokio::sync::mpsc::{channel, unbounded_channel, Receiver, Sender, UnboundedSender};

const MODELS: &str = "/api/speech/models";
/// Wishes that may wait for the conversation.
const WISHES: usize = 16;

/// Why there is no conversation by voice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Host(GatewayError),
    /// No installed model understands this language.
    NoModel,
    Sound(NoSound),
    Ended(Trouble),
}

impl Failure {
    /// What to tell about everything that the host did not put into words.
    pub fn words(&self) -> Text {
        match self {
            Self::Host(_) => Text::HostMissing,
            Self::NoModel => Text::VoiceModels,
            Self::Sound(NoSound::Missing) => Text::VoiceNoMicrophone,
            Self::Sound(NoSound::Forbidden) => Text::VoiceForbidden,
            Self::Sound(NoSound::Failed(_)) | Self::Ended(Trouble::Start) => Text::VoiceFailed,
            Self::Ended(Trouble::Lost) => Text::VoiceLost,
            Self::Ended(Trouble::Deafened) => Text::VoiceDeafened,
            Self::Ended(Trouble::HungUp) => Text::VoiceHungUp,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    Start,
    End,
    TalkKey(bool),
    GoOn,
    News(News),
    Ended(Result<(), Failure>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Off,
    Starting,
    On(Echo),
}

/// What the screen shows, and the way to the running conversation.
#[derive(Debug, Default)]
pub struct Voice {
    pub phase: Phase,
    /// Whether the talk key is down.
    pub held: bool,
    pub hearing: bool,
    /// Whether the person stopped the work of the host by voice.
    pub stopped: bool,
    pub partial: String,
    /// How loud the microphone is.
    pub level: u8,
    pub notice: Option<Text>,
    /// Whether the next answer is read aloud.
    pub answers: bool,
    wishes: Option<Sender<Wish>>,
    _running: Option<task::Handle>,
}

async fn run(
    gateway: Arc<Gateway>,
    language: Language,
    wishes: Receiver<Wish>,
    news: UnboundedSender<News>,
) -> Result<(), Failure> {
    let models = gateway.send(Method::GET, MODELS, None).await;
    let models = models.map_err(Failure::Host)?;
    let choice = Choice::of(&models, language.code()).ok_or(Failure::NoModel)?;
    let link = Link::open(&gateway).await.map_err(Failure::Host)?;
    // WHY: the microphone comes last, so it never opens for a conversation that cannot begin.
    let sound = lattice_ui_audio::open().await.map_err(Failure::Sound)?;
    let conversation = converse(link, sound, choice, language, wishes, news);
    conversation.await.map_err(Failure::Ended)
}

impl Voice {
    pub fn start(&mut self, gateway: Arc<Gateway>, language: Language) -> Task<Event> {
        let (wishes, wished) = channel(WISHES);
        let (tell, news) = unbounded_channel();
        let run = Task::perform(run(gateway, language, wished, tell), Event::Ended);
        let news = stream::unfold(news, |mut news| async move {
            news.recv().await.map(|told| (told, news))
        });
        let (task, running) = Task::batch([run, Task::run(news, Event::News)]).abortable();
        *self = Self {
            phase: Phase::Starting,
            wishes: Some(wishes),
            _running: Some(running.abort_on_drop()),
            ..Self::default()
        };
        task
    }

    /// Closes the microphone and the connection.
    pub fn end(&mut self, notice: Option<Text>) {
        *self = Self {
            notice,
            ..Self::default()
        };
    }

    pub fn is_off(&self) -> bool {
        self.phase == Phase::Off
    }

    pub fn wish(&self, wish: Wish) {
        if let Some(wishes) = &self.wishes {
            // WHY: a conversation that does not take wishes any more is about to end.
            let _ = wishes.try_send(wish);
        }
    }

    /// The talk key moved. The window may say so more than once.
    pub fn hold(&mut self, down: bool) {
        if self.held != down && self.phase == Phase::On(Echo::PushToTalk) {
            self.held = down;
            self.wish(Wish::TalkKey(down));
        }
    }
}
