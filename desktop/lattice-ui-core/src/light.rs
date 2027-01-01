//! What the host does to this computer at this moment, for the dot on the icon.

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::i18n::Text;

/// How long the host holds a question until something changes. It cannot stop before it has
/// answered, so this is also how long its end can take.
const HELD: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Working,
    Listening,
    Stopped,
}

impl Mark {
    const fn colour(self) -> [u8; 4] {
        match self {
            Self::Working => [226, 54, 54, 255],
            Self::Listening => [240, 150, 30, 255],
            Self::Stopped => [128, 128, 128, 255],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Light {
    pub seq: u64,
    capture: bool,
    control: bool,
    microphone: bool,
    stopped: Option<String>,
}

impl Light {
    /// Asks for the state of this moment, or for the next one that is not `known`.
    pub fn question(known: Option<u64>) -> String {
        match known {
            None => "/api/screen/state".into(),
            Some(seq) => format!("/api/screen/state?after={seq}&wait_ms={}", HELD.as_millis()),
        }
    }

    pub fn read(answer: Value) -> Option<Self> {
        serde_json::from_value(answer).ok()
    }

    pub fn mark(&self) -> Option<Mark> {
        if self.stopped.is_some() {
            Some(Mark::Stopped)
        } else if self.control || self.capture {
            Some(Mark::Working)
        } else {
            self.microphone.then_some(Mark::Listening)
        }
    }

    pub fn words(&self) -> Text {
        if self.stopped.is_some() {
            Text::LightStopped
        } else if self.control {
            Text::LightControl
        } else if self.capture {
            Text::LightCapture
        } else if self.microphone {
            Text::LightListening
        } else {
            Text::LightIdle
        }
    }
}

/// Puts a dot into the lower right corner of an RGBA picture.
pub fn dotted(rgba: &[u8], width: u32, height: u32, mark: Option<Mark>) -> Vec<u8> {
    let mut picture = rgba.to_vec();
    let Some(mark) = mark else {
        return picture;
    };
    let radius = i64::from(width.min(height) / 4);
    let (middle_x, middle_y) = (i64::from(width) - radius, i64::from(height) - radius);
    for (pixel, at) in picture.as_chunks_mut::<4>().0.iter_mut().zip(0_i64..) {
        let (dx, dy) = (
            at % i64::from(width) - middle_x,
            at / i64::from(width) - middle_y,
        );
        if dx * dx + dy * dy < radius * radius {
            pixel.copy_from_slice(&mark.colour());
        }
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn light(on: &[&str], stopped: Option<&str>) -> Light {
        let mut body = json!({
            "seq": 7, "capture": false, "control": false, "microphone": false,
            "watching": true, "stopped": stopped, "listening_first": false,
            "recording": null, "running": false,
        });
        for name in on {
            body[*name] = json!(true);
        }
        Light::read(body).unwrap()
    }

    #[test]
    fn the_host_tells_the_mark() {
        let cases = [
            (light(&[], None), None, Text::LightIdle),
            (
                light(&["microphone"], None),
                Some(Mark::Listening),
                Text::LightListening,
            ),
            (
                light(&["capture", "microphone"], None),
                Some(Mark::Working),
                Text::LightCapture,
            ),
            (
                light(&["capture", "control"], None),
                Some(Mark::Working),
                Text::LightControl,
            ),
            (
                light(&["control"], Some("by a person")),
                Some(Mark::Stopped),
                Text::LightStopped,
            ),
        ];
        for (light, mark, words) in cases {
            assert_eq!((light.mark(), light.words()), (mark, words));
        }
        assert_eq!(Light::read(json!({"detail": "no"})), None);
    }

    #[test]
    fn the_first_question_does_not_wait() {
        assert_eq!(Light::question(None), "/api/screen/state");
        let next = Light::question(Some(7));
        assert_eq!(next, "/api/screen/state?after=7&wait_ms=5000");
    }

    #[test]
    fn the_dot_covers_only_the_corner() {
        let plain = vec![1_u8; 16 * 16 * 4];
        assert_eq!(dotted(&plain, 16, 16, None), plain);
        let dotted = dotted(&plain, 16, 16, Some(Mark::Working));
        assert_eq!(dotted.len(), plain.len());
        assert_eq!(dotted[..4], plain[..4]);
        let middle = (12 * 16 + 12) * 4;
        assert_eq!(dotted[middle..middle + 4], Mark::Working.colour());
    }
}
