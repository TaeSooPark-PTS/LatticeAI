use serde::{Deserialize, Serialize};

use super::{audit, totals, Finding, Reason, Verdict};

const NOTE_OPENINGS: [&str; 6] = [
    " [계산 확인",
    " [계산 오류",
    " [단위 불일치",
    " [checked",
    " [wrong",
    " [units",
];

/// How many calculations of an answer were checked, by result.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckSummary {
    pub verified: usize,
    pub wrong: usize,
    pub unit_mismatch: usize,
    /// Claims that could not be settled. They are not marked in the text.
    pub undecided: usize,
}

impl CheckSummary {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Calculations that were marked because they do not hold.
    pub fn marked(&self) -> usize {
        self.wrong + self.unit_mismatch
    }
}

/// Marks calculations that do not hold while an answer is still being written.
///
/// Every piece comes back unchanged, except that a note with the recomputed value follows each
/// calculation that is wrong or mixes units. Fenced code is left alone. Checking text that
/// already carries notes adds none.
#[derive(Debug, Default)]
pub struct AnswerChecker {
    block: String,
    fenced: bool,
    summary: CheckSummary,
}

impl AnswerChecker {
    pub fn check(&mut self, piece: &str) -> String {
        let mut out = String::with_capacity(piece.len());
        for segment in piece.split_inclusive('\n') {
            self.segment(segment, &mut out);
        }
        out
    }

    pub fn summary(&self) -> CheckSummary {
        self.summary
    }

    fn segment(&mut self, segment: &str, out: &mut String) {
        let from = self.block.len();
        self.block.push_str(segment);
        let line_start = self.block[..from]
            .rfind('\n')
            .map_or(0, |newline| newline + 1);
        let line = self.block[line_start..].trim_start();
        let fence = line.starts_with("```") || line.starts_with("~~~");
        let row = line.starts_with('|');
        let findings = if self.fenced || fence {
            Vec::new()
        } else if row && totals::is_total_row(line) {
            audit(&self.block)
        } else {
            let mut findings = audit(&self.block[line_start..]);
            for finding in &mut findings {
                finding.start += line_start;
                finding.end += line_start;
            }
            findings
        };
        self.annotate(segment, from, findings, out);
        if segment.ends_with('\n') {
            self.fenced ^= fence;
            if !row || self.fenced {
                self.block.clear();
            }
        }
    }

    fn annotate(&mut self, segment: &str, from: usize, found: Vec<Finding>, out: &mut String) {
        let mut written = 0;
        let mut fresh: Vec<Finding> = found
            .into_iter()
            .filter(|finding| finding.end > from)
            .collect();
        fresh.sort_by_key(|finding| finding.end);
        for finding in fresh {
            match finding.verdict {
                Verdict::Verified => self.summary.verified += 1,
                Verdict::Undecided => self.summary.undecided += 1,
                Verdict::Wrong => self.summary.wrong += 1,
                Verdict::UnitMismatch => self.summary.unit_mismatch += 1,
            }
            if !matches!(finding.verdict, Verdict::Wrong | Verdict::UnitMismatch) {
                continue;
            }
            let at = finding.end - from;
            let marked = NOTE_OPENINGS
                .iter()
                .any(|opening| segment[at..].starts_with(opening));
            if !marked {
                out.push_str(&segment[written..at]);
                out.push_str(&note(&finding, is_korean(&self.block)));
                written = at;
            }
        }
        out.push_str(&segment[written..]);
    }
}

/// Checks a complete answer. See [`AnswerChecker`].
pub fn check_answer(text: &str) -> (String, CheckSummary) {
    let mut checker = AnswerChecker::default();
    let checked = checker.check(text);
    (checked, checker.summary())
}

fn is_korean(text: &str) -> bool {
    text.chars().any(|ch| ('가'..='힣').contains(&ch))
}

fn note(finding: &Finding, korean: bool) -> String {
    if let Some(Reason::DimensionMismatch { left, right }) = &finding.reason {
        return if korean {
            format!(" [단위 불일치: {left} / {right}]")
        } else {
            format!(" [units do not match: {left} / {right}]")
        };
    }
    let Some(expected) = &finding.expected else {
        let text = if korean {
            " [계산 오류]"
        } else {
            " [wrong calculation]"
        };
        return text.to_string();
    };
    let unit = finding.unit.as_deref().unwrap_or("");
    let gap = if unit
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic())
    {
        " "
    } else {
        ""
    };
    if korean {
        format!(" [계산 확인: {expected}{gap}{unit}]")
    } else {
        format!(" [checked: {expected}{gap}{unit}]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(text: &str) -> String {
        check_answer(text).0
    }

    #[test]
    fn wrong_values_and_mixed_units_are_marked_where_they_stand() {
        for (text, expected) in [
            (
                "총 이동 거리는 60 km/h * 2 h = 130 km입니다.",
                "총 이동 거리는 60 km/h * 2 h = 130 km [계산 확인: 120 km]입니다.",
            ),
            (
                "It is 12 + 30 = 43. Next.",
                "It is 12 + 30 = 43 [checked: 42]. Next.",
            ),
            (
                "1,000원 × 3 = 4,000원",
                "1,000원 × 3 = 4,000원 [계산 확인: 3000원]",
            ),
        ] {
            assert_eq!(marked(text), expected);
        }
        let (text, summary) = check_answer("합은 5 km + 3 kg = 8 km입니다.");
        assert!(text.contains(" [단위 불일치: "), "{text}");
        assert_eq!((summary.unit_mismatch, summary.marked()), (1, 1));
    }

    #[test]
    fn right_and_unsettled_claims_and_code_stay_as_they_are() {
        for text in [
            "5 km + 300 m = 5.3 km\n",
            "```\n2 + 2 = 5\n```\n끝",
            "~~~sh\n2 + 2 = 5\n~~~\n",
            "그냥 문장입니다.",
            "시급 10,000원 × 8시간 = 80,000원입니다.",
        ] {
            assert_eq!(marked(text), text);
        }
        let (_, summary) = check_answer("12 + 30 = 42");
        assert_eq!((summary.verified, summary.marked()), (1, 0));
        assert_eq!(
            marked("```\n2 + 2 = 5\n```\n2 + 2 = 5"),
            "```\n2 + 2 = 5\n```\n2 + 2 = 5 [checked: 4]"
        );
    }

    #[test]
    fn a_table_total_is_checked_against_the_rows_before_it() {
        let table = "| 항목 | 금액 |\n|---|---|\n| A | 100원 |\n| B | 200원 |\n| 합계 | 400원 |\n";
        let (text, summary) = check_answer(table);
        assert!(
            text.contains("| 합계 | 400원 [계산 확인: 300원] |"),
            "{text}"
        );
        assert_eq!(summary.wrong, 1);
        let right = table.replace("400원", "300원");
        assert_eq!(marked(&right), right);
    }

    #[test]
    fn the_result_does_not_depend_on_where_sentences_were_cut() {
        let pieces = [
            "| 항목 | 금액 |\n",
            "|---|---|\n",
            "| A | 100원 |\n",
            "| B | 200원 |\n",
            "| 합계 | 400원 |\n",
            "\n거리는 ",
            "2 km + 3 km = 6 km입니다.",
            " 다음은 ",
            "120명 중 30명(30%)입니다.",
        ];
        let mut checker = AnswerChecker::default();
        let streamed: String = pieces.iter().map(|piece| checker.check(piece)).collect();
        let (whole, summary) = check_answer(&pieces.concat());
        assert_eq!(streamed, whole);
        assert_eq!(checker.summary(), summary);
        assert_eq!(summary.wrong, 3);
    }

    #[test]
    fn checking_twice_adds_nothing() {
        for text in [
            "2 km + 3 km = 6 km입니다.",
            "2 + 2 = 5",
            "5 km + 3 kg = 8 km",
            "5 km + 3 kg = 8 km 입니다",
        ] {
            let once = marked(text);
            assert_ne!(once, text);
            assert_eq!(marked(&once), once);
        }
    }
}
