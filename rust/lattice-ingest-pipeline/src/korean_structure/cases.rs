use std::ops::Range;

use serde::{Deserialize, Serialize};

/// Form of a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    /// 판결
    Judgment,
    /// 결정
    Decision,
    /// 명령
    Order,
    /// 심결
    TrialDecision,
}

/// A court case that a text cites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseCitation {
    /// Case number, such as `2018다12345`.
    pub number: String,
    pub year: u16,
    /// Case type, such as 다 or 헌마.
    pub code: String,
    pub serial: u32,
    pub court: Option<String>,
    /// Date of the decision as year, month and day.
    pub decided: Option<(u16, u8, u8)>,
    pub disposition: Option<Disposition>,
    /// Bytes of this case number.
    pub span: Range<usize>,
}

const CODES: [&str; 92] = [
    "가합",
    "가단",
    "가소",
    "가기",
    "나",
    "다",
    "라",
    "마",
    "그",
    "바",
    "머",
    "자",
    "차",
    "차전",
    "카합",
    "카단",
    "카기",
    "카담",
    "카확",
    "카경",
    "카불",
    "카공",
    "카명",
    "타경",
    "타채",
    "타기",
    "타배",
    "고합",
    "고단",
    "고정",
    "고약",
    "노",
    "도",
    "로",
    "모",
    "오",
    "초",
    "초기",
    "초재",
    "감고",
    "감노",
    "감도",
    "전고",
    "전노",
    "전도",
    "보",
    "구",
    "구합",
    "구단",
    "누",
    "두",
    "루",
    "무",
    "부",
    "아",
    "드",
    "드합",
    "드단",
    "르",
    "므",
    "브",
    "스",
    "으",
    "느",
    "느합",
    "느단",
    "즈합",
    "즈단",
    "허",
    "후",
    "흐",
    "헌가",
    "헌나",
    "헌다",
    "헌라",
    "헌마",
    "헌바",
    "헌사",
    "헌아",
    "회합",
    "회단",
    "간회합",
    "간회단",
    "하합",
    "하단",
    "하면",
    "개회",
    "개확",
    "푸",
    "버",
    "동고",
    "수",
];
const COURTS: [&str; 6] = [
    "대법원",
    "헌법재판소",
    "헌재",
    "고등법원",
    "지방법원",
    "지원",
];

fn known_code(code: &str) -> bool {
    let plain = code.strip_prefix('재').unwrap_or(code);
    CODES.contains(&code) || CODES.contains(&plain)
}

fn is_syllable(c: char) -> bool {
    ('가'..='힣').contains(&c)
}

struct Head {
    year: u16,
    short: bool,
    code_end: usize,
    code_start: usize,
}

/// Reads the year and the case type in front of a serial number.
fn head(text: &str, start: usize) -> Option<Head> {
    let rest = &text[start..];
    let digits = rest.find(|c: char| !c.is_ascii_digit())?;
    if digits != 2 && digits != 4 {
        return None;
    }
    let value: u16 = rest[..digits].parse().ok()?;
    let short = digits == 2;
    let year = match value {
        0..=99 if short && value >= 45 => 1900 + value,
        0..=99 if short => 2000 + value,
        1945..=2099 if !short => value,
        _ => return None,
    };
    let code_start = start + digits;
    let tail = &text[code_start..];
    let length = tail.find(|c: char| !is_syllable(c))?;
    let code = &tail[..length];
    known_code(code).then_some(Head {
        year,
        short,
        code_start,
        code_end: code_start + length,
    })
}

fn serial(text: &str, at: usize) -> Option<(u32, usize)> {
    let rest = &text[at..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if !(1..=7).contains(&end) {
        return None;
    }
    let value = rest[..end].parse().ok().filter(|value| *value > 0)?;
    Some((value, at + end))
}

fn number_backwards(text: &str) -> Option<(u16, &str)> {
    let text = text.trim_end().strip_suffix('.')?.trim_end();
    let start = text.rfind(|c: char| !c.is_ascii_digit()).map_or(0, |at| {
        at + text[at..].chars().next().map_or(1, char::len_utf8)
    });
    Some((text[start..].parse().ok()?, &text[..start]))
}

fn date_before(text: &str) -> Option<((u16, u8, u8), &str)> {
    let text = text.trim_end();
    let text = text.strip_suffix("자").unwrap_or(text).trim_end();
    let (day, rest) = number_backwards(text)?;
    let (month, rest) = number_backwards(rest)?;
    let (year, rest) = number_backwards(rest)?;
    let month = u8::try_from(month).ok().filter(|m| (1..=12).contains(m))?;
    let day = u8::try_from(day).ok().filter(|d| (1..=31).contains(d))?;
    (1945..=2099)
        .contains(&year)
        .then_some(((year, month, day), rest))
}

fn court_before(text: &str) -> Option<String> {
    let text = text.trim_end();
    let word = text
        .rsplit(|c: char| !is_syllable(c))
        .next()
        .filter(|word| !word.is_empty())?;
    let whole = match word {
        "지원" => text
            .trim_end_matches(word)
            .trim_end()
            .rsplit(|c: char| !is_syllable(c))
            .next()
            .filter(|parent| parent.ends_with("법원"))
            .map(|parent| format!("{parent} {word}")),
        _ => None,
    };
    let known = COURTS.iter().any(|court| word.ends_with(court))
        || matches!(word, "특허법원" | "행정법원" | "가정법원" | "회생법원")
        || (word.ends_with("법원") && word.chars().count() > 2);
    whole.or_else(|| known.then(|| word.to_string()))
}

fn disposition_after(text: &str) -> Option<Disposition> {
    let mut rest = text.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix('(').and_then(|r| r.split_once(')')) {
            rest = after.1.trim_start();
        } else if let Some(after) = rest.strip_prefix("전원합의체") {
            rest = after.trim_start();
        } else if let Some(after) = rest.strip_prefix("전원재판부") {
            rest = after.trim_start();
        } else {
            break;
        }
    }
    [
        ("판결", Disposition::Judgment),
        ("결정", Disposition::Decision),
        ("명령", Disposition::Order),
        ("심결", Disposition::TrialDecision),
    ]
    .into_iter()
    .find_map(|(word, kind)| rest.starts_with(word).then_some(kind))
}

/// Finds case numbers, including joined ones such as `2001헌가9·10`.
///
/// A two-digit year also fits a licence plate, so it needs a court, a date or
/// the form of the decision next to it.
pub fn court_cases(text: &str) -> Vec<CaseCitation> {
    let mut found: Vec<CaseCitation> = Vec::new();
    let mut group: Vec<CaseCitation> = Vec::new();
    let mut group_end = 0usize;
    let mut at = 0usize;
    while let Some(offset) = text[at..].find(|c: char| c.is_ascii_digit()) {
        let start = at + offset;
        let run = text[start..]
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len() - start);
        at = start + run;
        let attached = text[..start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-');
        let parsed = head(text, start)
            .filter(|_| !attached)
            .and_then(|head| Some((serial(text, head.code_end)?, head)));
        let Some(((value, end), head)) = parsed else {
            continue;
        };
        let code = &text[head.code_start..head.code_end];
        let joined = !group.is_empty() && is_list_gap(&text[group_end..start]);
        let before = text[..start].trim_end();
        let before = before.strip_suffix("선고").unwrap_or(before);
        let (decided, court) = match group.first().filter(|_| joined) {
            Some(first) => (first.decided, first.court.clone()),
            None => {
                let dated = date_before(before);
                let ahead = dated.map_or(before, |(_, rest)| rest);
                (dated.map(|(date, _)| date), court_before(ahead))
            }
        };
        let year_text = &text[start..head.code_start];
        let mut members = vec![(value, start..end)];
        let mut cursor = end;
        while let Some((next, stop)) = text[cursor..]
            .chars()
            .next()
            .filter(|c| matches!(c, '·' | 'ㆍ' | '・'))
            .and_then(|c| {
                let from = cursor + c.len_utf8();
                Some((from, serial(text, from)?.1))
            })
        {
            let Some((value, _)) = serial(text, next) else {
                break;
            };
            if text[stop..].chars().next().is_some_and(is_syllable) && text[next..stop].len() >= 4 {
                break;
            }
            members.push((value, next..stop));
            cursor = stop;
        }
        let disposition = disposition_after(&text[cursor..]);
        let supported = decided.is_some() || court.is_some() || disposition.is_some() || joined;
        if head.short && !supported {
            continue;
        }
        at = cursor;
        if !joined {
            found.append(&mut group);
        }
        group_end = cursor;
        group.extend(members.into_iter().map(|(serial, span)| CaseCitation {
            number: format!("{year_text}{code}{serial}"),
            year: head.year,
            code: code.to_string(),
            serial,
            court: court.clone(),
            decided,
            disposition: None,
            span,
        }));
        if disposition.is_some() {
            for case in &mut group {
                case.disposition = disposition;
            }
            found.append(&mut group);
        }
    }
    found.append(&mut group);
    found
}

fn is_list_gap(gap: &str) -> bool {
    let gap = gap.trim();
    let gap = gap.strip_prefix("(병합)").unwrap_or(gap).trim();
    matches!(gap, "," | "·" | "ㆍ" | "및")
}
