//! Two computers in one process, with a room between them that sees and may change every frame.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use layer_sharding_pack::line::{Line, Side, Wire};
use layer_sharding_pack::work::{alone, help, Helped, Pair};
use layer_sharding_pack::{Address, LayerSharding};
use small_model::base::{files, Files};

const CONFIG: &[u8] = include_bytes!("../../../small-model/tests/toy/config.json");
const WEIGHTS: &[u8] = include_bytes!("../../../small-model/tests/toy/model.safetensors");
const SECRET: &[u8] = &[7; 32];
const SHORT: Duration = Duration::from_millis(1_500);

struct End<'a> {
    send: Sender<Vec<u8>>,
    receive: Receiver<Vec<u8>>,
    stop: &'a AtomicBool,
    /// Changes the frame with this number.
    change: Option<usize>,
    count: Cell<usize>,
    tap: Option<Sender<Vec<u8>>>,
}

fn gone<E>(_: E) -> PackError {
    PackError::new(ErrorCode::Unavailable, "the room closed")
}

impl Wire for End<'_> {
    fn send(&self, frame: &[u8]) -> PackResult<()> {
        let mut frame = frame.to_vec();
        if self.change == Some(self.count.replace(self.count.get() + 1)) {
            if let Some(last) = frame.last_mut() {
                *last ^= 1;
            }
        }
        if let Some(tap) = &self.tap {
            tap.send(frame.clone()).map_err(gone)?;
        }
        self.send.send(frame).map_err(gone)
    }

    fn receive(&self, wait: Duration) -> PackResult<Option<Vec<u8>>> {
        match self.receive.recv_timeout(wait) {
            Ok(frame) => Ok(Some(frame)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(error) => Err(gone(error)),
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

fn room(stop: &AtomicBool) -> (End<'_>, End<'_>) {
    let (one, two) = (channel(), channel());
    let end = |send, receive| End {
        send,
        receive,
        stop,
        change: None,
        count: Cell::new(0),
        tap: None,
    };
    (end(one.0, two.1), end(two.0, one.1))
}

fn computer(weights: &[u8]) -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<LayerSharding>()?
        .file("model", "config.json", "application/json", CONFIG)
        .file(
            "model",
            "model.safetensors",
            "application/octet-stream",
            weights,
        ))
}

/// Runs `lead` with the files of one computer while another one helps.
fn beside<T: Send>(
    theirs: &[u8],
    ends: (End<'_>, End<'_>),
    lead: impl FnOnce(&Files<'_>, &End<'_>) -> PackResult<T>,
) -> PackResult<(T, PackResult<Helped>)> {
    let (own, other) = (computer(WEIGHTS)?, computer(theirs)?);
    let request = own.request("ask", serde_json::json!({}));
    let helping = other.request("help", serde_json::json!({}));
    let (near, far) = ends;
    std::thread::scope(|scope| {
        let (other, helping) = (&other, &helping);
        let helper = scope.spawn(move || {
            let files = files(other, helping, "model")?;
            help(&files, &far, SECRET, SHORT)
        });
        let told = lead(&files(&own, &request, "model")?, &near);
        let helped = helper
            .join()
            .map_err(|_| PackError::internal("the helper panicked"))?;
        Ok((told?, helped))
    })
}

fn questions(files: &Files<'_>) -> PackResult<Vec<Vec<u32>>> {
    let long = "x".repeat(70);
    [
        "copy bako>",
        "first a b>",
        "copy zu>",
        "first q r>",
        "copy lima>",
        &long,
    ]
    .iter()
    .map(|text| files.words.numbers(text))
    .collect()
}

#[test]
fn both_computers_give_the_answers_of_one_for_every_cut() -> PackResult<()> {
    let stop = AtomicBool::new(false);
    let (one, helped) = beside(WEIGHTS, room(&stop), |files, wire| {
        let asked = questions(files)?;
        let one = alone(files, &asked, 12, || false)?;
        assert!(files.words.text(&one.answers[0])?.starts_with("bako\n"));
        let mut pair = Pair::meet(files, wire, SECRET)?;
        assert_eq!(pair.costs.layers, files.config.layers);
        for own in 1..files.config.layers {
            let both = pair.answer(own, &asked, 12)?;
            assert_eq!(both.answers, one.answers, "{own}");
            assert_eq!(both.words, one.words);
        }
        pair.end()?;
        Ok(one)
    })?;
    let helped = helped?;
    assert_eq!(helped.visits, 1);
    assert!(helped.words >= one.words);
    Ok(())
}

#[test]
fn another_model_is_refused_on_both_sides() -> PackResult<()> {
    let stop = AtomicBool::new(false);
    let mut other = WEIGHTS.to_vec();
    if let Some(last) = other.last_mut() {
        *last ^= 1;
    }
    let (told, _) = beside(&other, room(&stop), |files, wire| {
        Ok(Pair::meet(files, wire, SECRET).map(|_| ()))
    })?;
    let why = told.err().map(|error| error.message).unwrap_or_default();
    assert!(why.contains("different models"), "{why}");
    Ok(())
}

#[test]
fn a_changed_frame_ends_the_work_and_no_word_shows_on_the_way() -> PackResult<()> {
    let stop = AtomicBool::new(false);
    let (mut near, far) = room(&stop);
    near.change = Some(30);
    let (tap, seen) = channel();
    near.tap = Some(tap);
    let (told, _) = beside(WEIGHTS, (near, far), |files, wire| {
        let mut pair = Pair::meet(files, wire, SECRET)?;
        Ok(pair.answer(1, &questions(files)?, 12).map(|_| ()))
    })?;
    assert!(told.is_err());
    let frames: Vec<Vec<u8>> = seen.try_iter().collect();
    assert!(frames.len() > 30);
    for frame in &frames {
        assert!(std::str::from_utf8(frame).is_err());
        for word in [&b"bako"[..], b"sha256", b"hold"] {
            assert!(!frame.windows(word.len()).any(|part| part == word));
        }
    }
    Ok(())
}

#[test]
fn only_the_same_secret_meets_and_old_frames_say_nothing() -> PackResult<()> {
    let stop = AtomicBool::new(false);
    let (near, far) = room(&stop);
    let (lead, helper) = std::thread::scope(|scope| {
        let helper =
            scope.spawn(move || Line::meet(&far, &[8; 32], Side::Help, SHORT, SHORT).map(|_| ()));
        let lead = Line::meet(&near, SECRET, Side::Lead, SHORT, SHORT).map(|_| ());
        (lead, helper.join())
    });
    // WHY: whichever side gives up first closes the room for the other.
    assert!(
        lead.is_err_and(|error| matches!(error.code, ErrorCode::TimedOut | ErrorCode::Unavailable))
    );
    assert!(matches!(helper, Ok(Err(_))));

    let (tap, seen) = channel();
    let (mut near, far) = room(&stop);
    near.tap = Some(tap);
    std::thread::scope(|scope| {
        let helper = scope.spawn(move || {
            let mut line = Line::meet(&far, SECRET, Side::Help, SHORT, SHORT)?;
            let first = line.receive()?;
            Ok::<_, PackError>((first, line.receive()))
        });
        let mut line = Line::meet(&near, SECRET, Side::Lead, SHORT, SHORT)?;
        let large = vec![9; 200_000];
        line.send(&large)?;
        for frame in seen.try_iter().collect::<Vec<_>>() {
            near.send(&frame)?;
        }
        let heard = helper
            .join()
            .map_err(|_| PackError::internal("the helper panicked"))??;
        assert_eq!(heard.0, large);
        assert!(heard.1.is_err());
        Ok(())
    })
}

#[test]
fn an_address_is_whole_or_refused() -> PackResult<()> {
    let id = "ab".repeat(32);
    let secret = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";
    let address =
        format!("https://192.168.0.5:4855/page/layer-sharding/index.html#box={id}&secret={secret}");
    let read = Address::read(&address)?;
    assert_eq!(read.room, format!("wss://192.168.0.5:4855/room/{id}"));
    assert_eq!(read.secret, SECRET);
    for wrong in [
        address.replace("https", "http"),
        address.replace("box", "bax"),
        address.replace(&id, "../x"),
        address.replace(secret, "BwcH"),
        address.replace("192.168.0.5", "a@b"),
    ] {
        assert!(Address::read(&wrong).is_err(), "{wrong}");
    }
    Ok(())
}

#[test]
fn opening_makes_a_new_secret_each_time() -> PackResult<()> {
    let open = || -> PackResult<_> {
        let host = MemoryHost::for_pack::<LayerSharding>()?;
        Ok(host
            .run::<LayerSharding>("open", serde_json::json!({}))?
            .output)
    };
    let (one, two) = (open()?, open()?);
    assert_ne!(one["nearby"]["box"], two["nearby"]["box"]);
    assert_ne!(one["nearby"]["fragment"], two["nearby"]["fragment"]);
    Ok(())
}
