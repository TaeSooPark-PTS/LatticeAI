//! Approval of one consequential action, outside every web view.

use serde::{Deserialize, Serialize};

use crate::clock::BootMs;
use crate::digest::framed_sha256;
use crate::physical::InputOrigin;
use crate::target::Origin;

/// How long a question stays open.
pub const CONSENT_TTL_MS: u64 = 60_000;

/// One field that would be submitted, exactly as it would be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldValue {
    pub name: String,
    pub value: String,
}

/// What a person is asked to confirm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsentRequest {
    pub action_digest: [u8; 32],
    pub app: String,
    pub origin: Option<Origin>,
    pub document_id: String,
    pub fields: Vec<FieldValue>,
    pub evidence: Vec<String>,
    pub asked_at: BootMs,
}

impl ConsentRequest {
    /// `H(origin ‖ document ‖ every field)`, bound to the action.
    pub fn submission_digest(&self) -> [u8; 32] {
        let origin = self.origin.as_ref().map(Origin::label).unwrap_or_default();
        let mut parts: Vec<&[u8]> = vec![
            &self.action_digest,
            self.app.as_bytes(),
            origin.as_bytes(),
            self.document_id.as_bytes(),
        ];
        for field in &self.fields {
            parts.push(field.name.as_bytes());
            parts.push(field.value.as_bytes());
        }
        framed_sha256("lattice.consent.a4.v1", parts)
    }
}

/// How the panel was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsentAnswer {
    pub approved: bool,
    pub submission_digest: [u8; 32],
    pub input: InputOrigin,
    pub at: BootMs,
}

/// Why an answer does not count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentRefusal {
    Declined,
    Synthetic,
    Expired,
    Changed,
}

/// Accepts an answer only when a person gave it, in time, to this question.
/// The result is the action digest a grounding needs to pass grade A4.
pub fn accept(
    request: &ConsentRequest,
    answer: &ConsentAnswer,
) -> Result<[u8; 32], ConsentRefusal> {
    if answer.input == InputOrigin::Own {
        return Err(ConsentRefusal::Synthetic);
    }
    if !answer.approved {
        return Err(ConsentRefusal::Declined);
    }
    if !answer.at.is_before(request.asked_at.plus(CONSENT_TTL_MS))
        || answer.at.since(request.asked_at).is_none()
    {
        return Err(ConsentRefusal::Expired);
    }
    if answer.submission_digest != request.submission_digest() {
        return Err(ConsentRefusal::Changed);
    }
    Ok(request.action_digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> ConsentRequest {
        ConsentRequest {
            action_digest: [7; 32],
            app: "Browser".into(),
            origin: Some(Origin::new("https", "shop.example", 443)),
            document_id: "doc".into(),
            fields: vec![FieldValue {
                name: "amount".into(),
                value: "10".into(),
            }],
            evidence: vec!["invoice".into()],
            asked_at: BootMs::new([1; 16], 1_000),
        }
    }

    #[test]
    fn only_a_person_can_approve_in_time_and_unchanged() {
        let request = request();
        let answer = ConsentAnswer {
            approved: true,
            submission_digest: request.submission_digest(),
            input: InputOrigin::Foreign,
            at: BootMs::new([1; 16], 2_000),
        };
        assert_eq!(accept(&request, &answer), Ok([7; 32]));
        let refused = |change: fn(&mut ConsentAnswer)| {
            let mut answer = answer;
            change(&mut answer);
            accept(&request, &answer).unwrap_err()
        };
        assert_eq!(
            refused(|a| a.input = InputOrigin::Own),
            ConsentRefusal::Synthetic
        );
        assert_eq!(refused(|a| a.approved = false), ConsentRefusal::Declined);
        assert_eq!(refused(|a| a.at.ms = 61_000), ConsentRefusal::Expired);
        assert_eq!(refused(|a| a.at.ms = 999), ConsentRefusal::Expired);
        assert_eq!(refused(|a| a.at.boot_id = [2; 16]), ConsentRefusal::Expired);
        assert_eq!(
            refused(|a| a.submission_digest = [0; 32]),
            ConsentRefusal::Changed
        );
    }

    #[test]
    fn changing_any_shown_part_changes_the_digest() {
        let base = request().submission_digest();
        let mut amount = request();
        amount.fields[0].value = "1000".into();
        let mut site = request();
        site.origin = Some(Origin::new("https", "evil.example", 443));
        let mut split = request();
        split.fields[0].name = "amoun".into();
        split.fields[0].value = "t10".into();
        for other in [amount, site, split] {
            assert_ne!(other.submission_digest(), base);
        }
    }
}
