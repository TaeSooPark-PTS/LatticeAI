//! Reads one of five movements of an open hand from pictures of the camera and forgets them.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hand_gesture_cmd::{movement, Movement, Picture};
use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;
use serde_json::json;

/// The pack.
#[derive(Debug, Default)]
pub struct HandGestureCmd;

export_pack!(HandGestureCmd);

#[derive(Deserialize)]
struct ReadInput {
    width: usize,
    height: usize,
    pictures: String,
}

fn name(movement: Movement) -> &'static str {
    match movement {
        Movement::Left => "left",
        Movement::Right => "right",
        Movement::Up => "up",
        Movement::Down => "down",
        Movement::Hold => "hold",
    }
}

fn read(request: &Request) -> PackResult<Outcome> {
    let asked: ReadInput = input(request)?;
    let bytes = STANDARD
        .decode(&asked.pictures)
        .map_err(|error| PackError::invalid(error.to_string()).at("/pictures"))?;
    let one = asked.width * asked.height * 3;
    if bytes.is_empty() || bytes.len() % one != 0 {
        return Err(PackError::invalid("the pictures are not complete").at("/pictures"));
    }
    let pictures: Vec<Picture> = bytes
        .chunks_exact(one)
        .filter_map(|rgb| Picture::new(asked.width, asked.height, rgb))
        .collect();
    Ok(Outcome::json(json!({
        "movement": movement(&pictures).map(name),
        "pictures": pictures.len(),
    })))
}

impl Pack for HandGestureCmd {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "read" => read(request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
