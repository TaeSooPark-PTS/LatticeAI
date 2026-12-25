//! One language model on two computers of the same network: each holds a part of the layers, and
//! what goes between them is sealed. Measures whether that beats one computer.

pub mod line;
pub mod split;
pub mod work;

use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use lattice_pack_sdk::{input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;
use serde_json::json;
use small_model::base::files;

use crate::line::{random, Room, Wire};
use crate::split::WORTH;
use crate::work::{alone, help, Pair, Told};

const SECRET: usize = 32;

/// The pack.
#[derive(Debug, Default)]
pub struct LayerSharding;

/// What the address of an opened page says.
#[derive(Debug, PartialEq, Eq)]
pub struct Address {
    pub room: String,
    pub secret: Vec<u8>,
}

impl Address {
    /// Reads `https://computer:port/page/…#box=…&secret=…`.
    pub fn read(text: &str) -> PackResult<Self> {
        let wrong = || {
            let text = "paste the whole address that the other computer shows";
            PackError::invalid(text).at("/address")
        };
        let rest = text.trim().strip_prefix("https://").ok_or_else(wrong)?;
        let (place, fragment) = rest.split_once('#').ok_or_else(wrong)?;
        let (host, _) = place.split_once('/').ok_or_else(wrong)?;
        let part = |name: &str| {
            let mut parts = fragment.split('&').filter_map(|part| part.split_once('='));
            parts.find(|(key, _)| *key == name).map(|(_, value)| value)
        };
        let id = part("box")
            .filter(|id| id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let secret = part("secret").and_then(|secret| URL_SAFE_NO_PAD.decode(secret).ok());
        let secret = secret.filter(|secret| secret.len() == SECRET);
        let plain = |c: char| c.is_ascii_alphanumeric() || "-.:[]".contains(c);
        if host.is_empty() || !host.chars().all(plain) {
            return Err(wrong());
        }
        Ok(Self {
            room: format!("wss://{host}/room/{}", id.ok_or_else(wrong)?),
            secret: secret.ok_or_else(wrong)?,
        })
    }
}

#[derive(Deserialize)]
struct Help {
    address: String,
    #[serde(default = "minutes")]
    minutes: u64,
}

fn minutes() -> u64 {
    30
}

#[derive(Deserialize)]
struct Ask {
    address: String,
    prompts: Vec<String>,
    #[serde(default = "most")]
    most: usize,
    #[serde(default)]
    compare: bool,
}

fn most() -> usize {
    128
}

fn open() -> PackResult<Outcome> {
    let id: String = random::<32>()?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let secret = URL_SAFE_NO_PAD.encode(random::<SECRET>()?);
    Ok(Outcome::json(json!({
        "nearby": {"box": id, "fragment": format!("secret={secret}"), "label": "2"},
    })))
}

fn assist(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: Help = input(request)?;
    let address = Address::read(&input.address)?;
    let files = files(host, request, "model")?;
    let room = Room::enter(host, address.room)?;
    let idle = Duration::from_secs(input.minutes * 60);
    Outcome::of(&help(&files, &room, &address.secret, idle)?)
}

fn pace(told: &Told) -> f64 {
    told.words as f64 / told.seconds.max(1e-9)
}

fn ask(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: Ask = input(request)?;
    let address = Address::read(&input.address)?;
    let files = files(host, request, "model")?;
    let mut asked = Vec::with_capacity(input.prompts.len());
    for (at, prompt) in input.prompts.iter().enumerate() {
        let words = files.words.numbers(prompt)?;
        if words.is_empty() {
            let error = PackError::invalid("the question is empty");
            return Err(error.at(format!("/prompts/{at}")));
        }
        asked.push(words);
    }
    let room = Room::enter(host, address.room)?;
    let mut pair = Pair::meet(&files, &room, &address.secret)?;
    let costs = pair.costs;
    let cut = if input.compare {
        costs.best(asked.len())
    } else {
        pair.worth(asked.len())
    };
    let expected = costs.best(asked.len()).and_then(|cut| costs.gain(&cut));
    let both = match &cut {
        Some(cut) => Some(pair.answer(cut.own, &asked, input.most)?),
        None => None,
    };
    pair.end()?;
    let fits = costs.alone().is_some();
    if both.is_none() && !fits {
        return Err(
            PackError::invalid("this model does not fit into both computers together")
                .at("/inputs/model"),
        );
    }
    let single = if both.is_none() || (input.compare && fits) {
        Some(alone(&files, &asked, input.most, || room.stopped())?)
    } else {
        None
    };
    let same = both.as_ref().zip(single.as_ref());
    let same = same.map(|(both, single)| both.answers == single.answers);
    let gain = both.as_ref().zip(single.as_ref());
    let gain = gain.map(|(both, single)| pace(both) / pace(single));
    let told = both.as_ref().or(single.as_ref());
    let answers = told.map_or(&[][..], |told| &told.answers);
    let answers: PackResult<Vec<String>> = answers
        .iter()
        .map(|words| files.words.text(words))
        .collect();
    Ok(Outcome::json(json!({
        "answers": answers?,
        "computers": 1 + usize::from(both.is_some()),
        "own_layers": cut.map_or(costs.layers, |cut| cut.own),
        "other_layers": cut.map_or(0, |cut| costs.layers - cut.own),
        "trip_ms": costs.trip * 1e3,
        "expected_gain": expected,
        "words_per_second": told.map(pace),
        "alone_words_per_second": single.as_ref().map(pace),
        "gain": gain,
        "same": same,
        "reached": gain.map(|gain| gain >= WORTH),
    })))
}

impl Pack for LayerSharding {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "open" => open(),
            "help" => assist(host, request),
            "ask" => ask(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
