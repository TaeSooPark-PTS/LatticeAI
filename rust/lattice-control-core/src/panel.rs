//! The words of the native panel a person answers.

use crate::action::{DataSource, FlowEdgeV2, Mechanism, SinkKind};
use crate::consent::ConsentRequest;
use crate::lease::ActionLease;
use crate::port::Question;
use crate::target::Origin;

const MAX_VALUE_CHARS: usize = 600;

/// A title, a body and the two buttons, in the language of the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelText {
    pub title: String,
    pub body: String,
    pub refuse: &'static str,
    pub allow: &'static str,
}

/// Shows `value` with every hidden character visible, and says how much of it
/// is not shown.
fn shown(value: &str, korean: bool) -> String {
    let mut text: String = value
        .chars()
        .take(MAX_VALUE_CHARS)
        .flat_map(|c| {
            let hidden = c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
            let plain = (!hidden).then_some(c);
            plain
                .into_iter()
                .chain(hidden.then(|| c.escape_unicode()).into_iter().flatten())
        })
        .collect();
    let rest = value.chars().count().saturating_sub(MAX_VALUE_CHARS);
    if rest > 0 {
        text.push_str(&if korean {
            format!(" … (외 {rest}자)")
        } else {
            format!(" … ({rest} more characters)")
        });
    }
    text
}

fn source(from: &DataSource, korean: bool) -> String {
    let named = |ko: &str, en: &str, id: &str| {
        format!("{} ({})", if korean { ko } else { en }, shown(id, korean))
    };
    match from {
        DataSource::UserDirect if korean => "내가 직접 쓴 내용".into(),
        DataSource::UserDirect => "what you wrote yourself".into(),
        DataSource::DocumentRevision { id, .. } => named("문서", "a document", id),
        DataSource::Evidence { id } => {
            named("내가 쓰지 않은 내용", "content you did not write", id)
        }
        DataSource::ScreenRegion { .. } if korean => "화면에서 읽은 내용".into(),
        DataSource::ScreenRegion { .. } => "content read from the screen".into(),
    }
}

fn sink(to: &SinkKind, korean: bool) -> String {
    match to {
        SinkKind::Search if korean => "검색창".into(),
        SinkKind::Search => "a search field".into(),
        SinkKind::LocalDraft if korean => "작성 중인 글".into(),
        SinkKind::LocalDraft => "a draft".into(),
        SinkKind::FormField { name } if korean => format!("입력란 {}", shown(name, korean)),
        SinkKind::FormField { name } => format!("the field {}", shown(name, korean)),
    }
}

fn flow(edge: &FlowEdgeV2, korean: bool) -> String {
    format!(
        "- {} → {}",
        source(&edge.from, korean),
        sink(&edge.to, korean)
    )
}

fn lease(lease: &ActionLease, korean: bool) -> PanelText {
    let apps: Vec<String> = lease
        .targets
        .iter()
        .map(|target| shown(&target.app, korean))
        .collect();
    let minutes = lease.budget.ttl_ms.div_ceil(60_000);
    let mut lines = vec![if korean {
        format!("앱: {}", apps.join(", "))
    } else {
        format!("Applications: {}", apps.join(", "))
    }];
    let uses = [
        (Mechanism::CoordinateClick, "클릭", "click"),
        (Mechanism::Activate, "버튼 누르기", "activate controls"),
        (Mechanism::SetText, "글자 입력", "type text"),
        (Mechanism::KeyChord, "키 누르기", "press keys"),
        (Mechanism::Drag, "끌어서 옮기기", "drag"),
    ];
    let allowed: Vec<&str> = uses
        .into_iter()
        .filter(|(mechanism, ..)| lease.mechanisms.contains(*mechanism))
        .map(|(_, ko, en)| if korean { ko } else { en })
        .collect();
    if !allowed.is_empty() {
        lines.push(if korean {
            format!("하는 일: {}", allowed.join(", "))
        } else {
            format!("May: {}", allowed.join(", "))
        });
    }
    lines.extend(lease.flows.iter().map(|edge| flow(edge, korean)));
    lines.push(if korean {
        "보내기, 삭제, 결제, 파일 변경은 할 때마다 따로 물어봐요.".into()
    } else {
        "Sending, deleting, paying and changing files are asked about each time.".into()
    });
    lines.push(if korean {
        format!(
            "최대 {minutes}분, 동작 {}번까지예요. 마우스나 키보드를 쓰면 바로 멈춰요.",
            lease.budget.actions
        )
    } else {
        format!(
            "At most {minutes} minutes and {} actions. Using your mouse or keyboard stops it.",
            lease.budget.actions
        )
    });
    PanelText {
        title: if korean {
            "Lattice AI가 이 앱을 조작해도 될까요?".into()
        } else {
            "Let Lattice AI use this application?".into()
        },
        body: lines.join("\n"),
        refuse: if korean {
            "허용 안 함"
        } else {
            "Don’t Allow"
        },
        allow: if korean { "허용" } else { "Allow" },
    }
}

fn action(request: &ConsentRequest, korean: bool) -> PanelText {
    let label = |ko: &str, en: &str, value: &str| {
        format!("{}: {}", if korean { ko } else { en }, shown(value, korean))
    };
    let mut lines = vec![label("앱", "Application", &request.app)];
    if let Some(origin) = &request.origin {
        lines.push(label("사이트", "Site", &Origin::label(origin)));
    }
    if !request.document_id.is_empty() {
        lines.push(label("창", "Window", &request.document_id));
    }
    lines.extend(request.fields.iter().map(|field| {
        format!(
            "- {}: {}",
            shown(&field.name, korean),
            shown(&field.value, korean)
        )
    }));
    lines.extend(
        request
            .evidence
            .iter()
            .map(|reason| label("AI가 말한 이유", "Reason given by the AI", reason)),
    );
    PanelText {
        title: if korean {
            "이 동작을 한 번 실행할까요?".into()
        } else {
            "Do this once?".into()
        },
        body: lines.join("\n"),
        refuse: if korean { "취소" } else { "Cancel" },
        allow: if korean {
            "한 번 실행"
        } else {
            "Do It Once"
        },
    }
}

/// The words for `question`.
pub fn text(question: &Question, korean: bool) -> PanelText {
    match question {
        Question::Lease(envelope) => lease(envelope, korean),
        Question::Action(request) => action(request, korean),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::BootMs;
    use crate::consent::FieldValue;

    fn request(value: &str) -> Question {
        Question::Action(Box::new(ConsentRequest {
            action_digest: [0; 32],
            app: "com.apple.mail".into(),
            origin: Some(Origin::new("https", "mail.example.com", 443)),
            document_id: "Draft".into(),
            fields: vec![FieldValue {
                name: "type".into(),
                value: value.into(),
            }],
            evidence: vec!["because".into()],
            asked_at: BootMs::new([0; 16], 0),
        }))
    }

    #[test]
    fn everything_that_is_signed_is_shown() {
        for korean in [true, false] {
            let panel = text(&request("hello"), korean);
            for part in [
                "com.apple.mail",
                "https://mail.example.com:443",
                "Draft",
                "type: hello",
                "because",
            ] {
                assert!(panel.body.contains(part), "{part} in {}", panel.body);
            }
        }
    }

    #[test]
    fn hidden_characters_cannot_disguise_a_value_and_a_cut_is_announced() {
        let panel = text(&request("pay\u{202e}100\nSite: safe"), false);
        assert!(panel.body.contains("pay\\u{202e}100\\u{a}Site: safe"));
        let long = text(&request(&"가".repeat(700)), true);
        assert!(long.body.contains("(외 100자)"));
    }
}
