//! The few things a person says to a running task. Hearing one can stop or redirect work.
//! It can never approve an action or widen what a task may touch.

use lattice_harness_api::computer::KillSwitch;
use serde::{Deserialize, Serialize};

/// Words that stop everything when they are all that was said.
const STOP: &[&str] = &[
    "멈춰",
    "멈춰줘",
    "멈춰주세요",
    "멈추어",
    "멈췄어",
    "멈추세요",
    "멈추라고",
    "그만",
    "그만해",
    "그만해줘",
    "그만하세요",
    "중지",
    "중지해",
    "중지해줘",
    "정지",
    "스톱",
    "스탑",
    "잠깐멈춰",
    "잠깐만멈춰",
    "당장멈춰",
    "빨리멈춰",
    "stop",
    "stopit",
    "stopnow",
    "stopthat",
    "pleasestop",
    "halt",
    "abort",
    "cancelthat",
];
/// Words that are said around a correction and carry no meaning of their own.
const FILLER: &[&str] = &[
    "아니",
    "아니야",
    "아니요",
    "아니지",
    "말고",
    "그거",
    "그게",
    "거기",
    "저기",
    "잠깐",
    "잠깐만",
    "그",
    "눌러",
    "눌러줘",
    "클릭",
    "클릭해",
    "클릭해줘",
    "선택",
    "선택해",
    "선택해줘",
    "좀",
    "해줘",
    "no",
    "not",
    "that",
    "the",
    "one",
    "click",
    "press",
    "on",
    "to",
    "of",
    "please",
    "wait",
    "instead",
    "i",
    "mean",
    "it",
];
const CORRECTION: &[&str] = &[
    "아니",
    "아니야",
    "아니요",
    "아니지",
    "말고",
    "no",
    "not",
    "wait",
    "instead",
];
const PARTICLES: &[&str] = &[
    "으로", "에서", "에", "의", "을", "를", "은", "는", "이", "가", "로", "쪽",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Left,
    Right,
    Above,
    Below,
    Next,
    Previous,
}

/// What a person said to the task that is running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum VoiceCommand {
    Stop,
    /// Take another target, seen from the one that was chosen. `anchor` is what was named, and
    /// is empty when only a direction was.
    Retarget {
        anchor: String,
        relation: Relation,
    },
    /// Anything else, a yes included. It is text for the conversation and approves nothing.
    Say {
        text: String,
    },
}

fn words(text: &str) -> Vec<String> {
    text.split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn relation(word: &str) -> Option<Relation> {
    let bare = PARTICLES
        .iter()
        .find_map(|particle| word.strip_suffix(particle).filter(|rest| !rest.is_empty()))
        .unwrap_or(word);
    [word, bare, bare.strip_suffix('쪽').unwrap_or(bare)]
        .into_iter()
        .find_map(|word| match word {
            "왼" | "왼쪽" | "좌측" | "left" => Some(Relation::Left),
            "오른" | "오른쪽" | "우측" | "right" => Some(Relation::Right),
            "위" | "위쪽" | "윗" | "above" | "up" => Some(Relation::Above),
            "아래" | "아래쪽" | "아랫" | "밑" | "below" | "under" | "down" => {
                Some(Relation::Below)
            }
            "다음" | "next" => Some(Relation::Next),
            "이전" | "previous" => Some(Relation::Previous),
            _ => None,
        })
}

/// Reads what was said. A direction counts only in a correction, so that a sentence which
/// merely mentions one stays text.
pub fn parse(text: &str) -> VoiceCommand {
    let words = words(text);
    let stops = |word: &str| STOP.contains(&word);
    let again = !words.is_empty() && words.iter().all(|word| stops(word));
    if again || stops(&words.concat()) {
        return VoiceCommand::Stop;
    }
    let corrects = words
        .first()
        .is_some_and(|word| CORRECTION.contains(&word.as_str()));
    let directions: Vec<Relation> = words.iter().filter_map(|word| relation(word)).collect();
    match directions.as_slice() {
        [relation] if corrects => VoiceCommand::Retarget {
            anchor: words
                .iter()
                .filter(|word| !FILLER.contains(&word.as_str()) && self::relation(word).is_none())
                .cloned()
                .collect::<Vec<_>>()
                .join(" "),
            relation: *relation,
        },
        _ => VoiceCommand::Say {
            text: text.trim().to_owned(),
        },
    }
}

/// Carries out a stop. The switch stays on until the user turns it off by hand: a voice may
/// stop work, and never starts it again.
pub fn apply_stop(command: &VoiceCommand, switch: &dyn KillSwitch) -> bool {
    let stops = *command == VoiceCommand::Stop;
    if stops {
        switch.engage("the user said stop");
    }
    stops
}

/// A box on the screen that the task may already act on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub id: String,
    pub role: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Target {
    fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    fn named(&self, anchor: &str) -> bool {
        let known = format!("{} {}", self.name, self.role).to_lowercase();
        anchor.split_whitespace().all(|word| {
            known.contains(word)
                || matches!(word, "버튼" | "button") && known.contains("button")
                || matches!(word, "링크" | "link") && known.contains("link")
        })
    }
}

/// Finds the target that a correction means, among `allowed` and nowhere else.
///
/// The nearest box in the named direction wins. Two that are equally near give `None`, because
/// a guess would press something that the user did not mean.
pub fn retarget<'a>(
    current: &Target,
    anchor: &str,
    relation: Relation,
    allowed: &'a [Target],
) -> Option<&'a Target> {
    let others = allowed
        .iter()
        .enumerate()
        .filter(|(_, target)| target.id != current.id && target.named(anchor));
    if matches!(relation, Relation::Next | Relation::Previous) {
        let place = allowed.iter().position(|target| target.id == current.id)?;
        return match relation {
            Relation::Next => others
                .filter(|(index, _)| *index > place)
                .map(|(_, target)| target)
                .next(),
            _ => others
                .filter(|(index, _)| *index < place)
                .map(|(_, target)| target)
                .next_back(),
        };
    }
    let (from_x, from_y) = current.center();
    let mut found: Vec<(f64, &Target)> = others
        .filter_map(|(_, target)| {
            let (x, y) = target.center();
            let (along, across) = match relation {
                Relation::Left => (from_x - x, y - from_y),
                Relation::Right => (x - from_x, y - from_y),
                Relation::Above => (from_y - y, x - from_x),
                _ => (y - from_y, x - from_x),
            };
            (along > 0.0 && across.abs() <= along).then(|| (along + 2.0 * across.abs(), target))
        })
        .collect();
    found.sort_by(|left, right| left.0.total_cmp(&right.0));
    match found.as_slice() {
        [(best, _), (second, _), ..] if second - best < 1.0 => None,
        [(_, target), ..] => Some(target),
        [] => None,
    }
}

#[cfg(test)]
mod tests {
    use lattice_control_core::AtomicKillSwitch;

    use super::*;

    fn target(id: &str, role: &str, name: &str, x: f64, y: f64) -> Target {
        Target {
            id: id.into(),
            role: role.into(),
            name: name.into(),
            x,
            y,
            width: 40.0,
            height: 20.0,
        }
    }

    #[test]
    fn a_stop_is_heard_in_both_languages_and_only_alone() {
        for text in [
            "멈춰.",
            "멈춰. 멈춰.",
            "멈췄어.",
            "잠깐, 멈춰!",
            "그만해 줘",
            "Stop!",
            "please stop",
        ] {
            assert_eq!(parse(text), VoiceCommand::Stop, "{text}");
        }
        for text in [
            "중지 버튼이 어디 있어?",
            "다 멈췄어?",
            "the bus stop is near",
            "",
        ] {
            assert!(matches!(parse(text), VoiceCommand::Say { .. }), "{text}");
        }
    }

    #[test]
    fn a_correction_names_a_direction_and_what_was_meant() {
        assert_eq!(
            parse("아니, 오른쪽 버튼"),
            VoiceCommand::Retarget {
                anchor: "버튼".into(),
                relation: Relation::Right
            }
        );
        assert_eq!(
            parse("아니 그 아래에 저장 눌러줘"),
            VoiceCommand::Retarget {
                anchor: "저장".into(),
                relation: Relation::Below
            }
        );
        assert_eq!(
            parse("No, the next one"),
            VoiceCommand::Retarget {
                anchor: String::new(),
                relation: Relation::Next
            }
        );
        assert!(matches!(
            parse("오른쪽 버튼은 무슨 색이야"),
            VoiceCommand::Say { .. }
        ));
    }

    #[test]
    fn a_yes_stays_text() {
        for text in ["응 승인할게", "yes, approve it", "전부 허용해", "네"] {
            assert!(matches!(parse(text), VoiceCommand::Say { .. }), "{text}");
        }
    }

    #[test]
    fn a_stop_latches_the_real_switch() {
        let switch = AtomicKillSwitch::new();
        assert!(!apply_stop(&parse("yes"), &switch));
        assert!(!switch.engaged());
        assert!(apply_stop(&parse("멈춰"), &switch));
        assert!(switch.engaged());
    }

    #[test]
    fn a_new_target_comes_from_the_allowed_ones_only() {
        let current = target("ok", "AXButton", "확인", 100.0, 100.0);
        let allowed = [
            target("left", "AXButton", "이전", 20.0, 100.0),
            current.clone(),
            target("near", "AXButton", "취소", 180.0, 100.0),
            target("text", "AXStaticText", "도움말", 150.0, 100.0),
            target("far", "AXButton", "닫기", 400.0, 100.0),
        ];
        let pick = |anchor, relation| {
            retarget(&current, anchor, relation, &allowed).map(|target| target.id.as_str())
        };
        assert_eq!(pick("버튼", Relation::Right), Some("near"));
        assert_eq!(pick("닫기", Relation::Right), Some("far"));
        assert_eq!(pick("", Relation::Left), Some("left"));
        assert_eq!(pick("", Relation::Next), Some("near"));
        assert_eq!(pick("", Relation::Previous), Some("left"));
        assert_eq!(pick("버튼", Relation::Above), None);
        assert_eq!(pick("삭제", Relation::Right), None);
    }

    #[test]
    fn two_equally_near_targets_are_not_guessed_between() {
        let current = target("a", "AXButton", "", 0.0, 0.0);
        let allowed = [
            target("up", "AXButton", "", 100.0, -30.0),
            target("down", "AXButton", "", 100.0, 30.0),
        ];
        assert!(retarget(&current, "", Relation::Right, &allowed).is_none());
    }
}
