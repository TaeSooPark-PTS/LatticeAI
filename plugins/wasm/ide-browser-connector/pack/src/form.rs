//! What a form asks for and what sending it would do.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::origin::Origin;

#[derive(Debug, Clone, Deserialize)]
pub struct FieldInput {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub autocomplete: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default = "yes")]
    pub visible: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct FormInput {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub role: String,
    pub fields: Vec<FieldInput>,
    #[serde(default)]
    pub submits: Vec<String>,
}

/// Why nothing may be typed into a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Closed {
    /// Asks for a password, a code, a card or an official number.
    Secret,
    /// Nobody can see it, so nobody would notice what it takes.
    Hidden,
    ReadOnly,
    /// Not a place for text, such as a file or a button.
    NotText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Search,
    Send,
    Pay,
    Delete,
    Publish,
    SignIn,
}

#[derive(Debug, Clone, Serialize)]
pub struct Field {
    name: String,
    label: String,
    required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    closed: Option<Closed>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Form {
    id: String,
    name: String,
    /// Where the content goes.
    to: Option<Origin>,
    /// The content leaves the site of the page.
    leaves_site: bool,
    /// The content could be read on the way.
    readable_on_the_way: bool,
    pub fields: Vec<Field>,
    /// What sending would do. Anything but a search needs a confirmation.
    pub effects: Vec<Effect>,
}

const SECRET_KINDS: [&str; 1] = ["password"];
const SECRET_HINTS: [&str; 22] = [
    "password",
    "passwd",
    "passcode",
    "otp",
    "one-time-code",
    "cvc",
    "cvv",
    "cc-",
    "card number",
    "cardnumber",
    "ssn",
    "social security",
    "secret",
    "api key",
    "token",
    "비밀번호",
    "인증번호",
    "주민등록",
    "주민번호",
    "카드번호",
    "카드 번호",
    "보안코드",
];
const NOT_TEXT: [&str; 9] = [
    "file", "submit", "button", "reset", "image", "checkbox", "radio", "range", "color",
];

const EFFECT_WORDS: [(Effect, &[&str]); 5] = [
    (
        Effect::Pay,
        &[
            "pay", "buy", "order", "checkout", "purchase", "donate", "결제", "구매", "주문",
            "송금", "이체", "후원",
        ],
    ),
    (
        Effect::Delete,
        &[
            "delete",
            "remove",
            "close account",
            "unsubscribe",
            "삭제",
            "탈퇴",
            "해지",
        ],
    ),
    (
        Effect::Publish,
        &[
            "publish", "post", "tweet", "share", "게시", "등록", "공유", "댓글",
        ],
    ),
    (
        Effect::SignIn,
        &[
            "sign in",
            "log in",
            "login",
            "sign up",
            "로그인",
            "회원가입",
            "가입",
        ],
    ),
    (
        Effect::Send,
        &[
            "send",
            "submit",
            "apply",
            "보내기",
            "전송",
            "제출",
            "신청",
            "예약",
        ],
    ),
];

fn closed(field: &FieldInput) -> Option<Closed> {
    let kind = field.kind.to_lowercase();
    let words = [&field.name, &field.label, &field.autocomplete].map(|text| text.to_lowercase());
    let secret = SECRET_KINDS.contains(&kind.as_str())
        || SECRET_HINTS
            .iter()
            .any(|hint| words.iter().any(|word| word.contains(hint)));
    if secret {
        Some(Closed::Secret)
    } else if kind == "hidden" || !field.visible {
        Some(Closed::Hidden)
    } else if NOT_TEXT.contains(&kind.as_str()) {
        Some(Closed::NotText)
    } else if field.read_only {
        Some(Closed::ReadOnly)
    } else {
        None
    }
}

fn effects(form: &FormInput, fields: &[Field]) -> Vec<Effect> {
    let mut found = Vec::new();
    let labels: Vec<String> = form
        .submits
        .iter()
        .chain([&form.name, &form.id])
        .map(|text| text.to_lowercase())
        .collect();
    for (effect, words) in EFFECT_WORDS {
        if words
            .iter()
            .any(|word| labels.iter().any(|label| label.contains(word)))
        {
            found.push(effect);
        }
    }
    let asks = |part: &str| {
        form.fields
            .iter()
            .any(|field| field.autocomplete.to_lowercase().contains(part))
    };
    if asks("cc-") && !found.contains(&Effect::Pay) {
        found.push(Effect::Pay);
    }
    let secret = fields
        .iter()
        .any(|field| field.closed == Some(Closed::Secret));
    if secret && !found.contains(&Effect::SignIn) {
        found.push(Effect::SignIn);
    }
    let search = form.role.eq_ignore_ascii_case("search")
        || form
            .fields
            .iter()
            .any(|field| field.kind.eq_ignore_ascii_case("search"));
    let reads = form.method.is_empty() || form.method.eq_ignore_ascii_case("get");
    if found.is_empty() {
        found.push(if search && reads {
            Effect::Search
        } else {
            Effect::Send
        });
    }
    found.sort();
    found
}

/// Describes a form. `base` is the address against which its target is read.
pub fn describe(form: &FormInput, page: &Origin, base: &Url) -> Form {
    let fields: Vec<Field> = form
        .fields
        .iter()
        .map(|field| Field {
            name: field.name.clone(),
            label: field.label.clone(),
            required: field.required,
            closed: closed(field),
        })
        .collect();
    let to = base
        .join(form.action.trim())
        .ok()
        .as_ref()
        .and_then(Origin::of);
    Form {
        id: form.id.clone(),
        name: form.name.clone(),
        leaves_site: to.as_ref() != Some(page),
        readable_on_the_way: !to.as_ref().is_some_and(Origin::is_private),
        to,
        effects: effects(form, &fields),
        fields,
    }
}
