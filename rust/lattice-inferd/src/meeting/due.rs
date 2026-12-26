use serde::{Deserialize, Serialize};

const WEEKDAYS_KO: [&str; 7] = [
    "월요일",
    "화요일",
    "수요일",
    "목요일",
    "금요일",
    "토요일",
    "일요일",
];
const WEEKDAYS_EN: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const MONTHS_EN: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
/// Endings that make a time a deadline, the longest first.
const LIMITS_KO: [&str; 12] = [
    "전까지는",
    "전까지",
    "까지는",
    "까지만",
    "까지",
    "까진",
    "안으로",
    "안에",
    "중으로",
    "중에",
    "내로",
    "에",
];
const PLAIN_KO: [&str; 21] = [
    "이번",
    "다음",
    "이번주",
    "다음주",
    "주",
    "주말",
    "이번달",
    "다음달",
    "달",
    "월말",
    "연말",
    "분기말",
    "말",
    "오전",
    "오후",
    "아침",
    "점심",
    "저녁",
    "정오",
    "자정",
    "퇴근",
];
const PLAIN_EN: [&str; 21] = [
    "next",
    "this",
    "week",
    "month",
    "quarter",
    "year",
    "end",
    "of",
    "the",
    "day",
    "noon",
    "midnight",
    "eod",
    "eow",
    "morning",
    "afternoon",
    "evening",
    "night",
    "am",
    "pm",
    "at",
];
/// Words that are a time without any other word.
const ALONE_EN: [&str; 7] = [
    "today", "tonight", "tomorrow", "eod", "eow", "noon", "midnight",
];

/// A time after one of these is over.
const PAST: [&str; 8] = [
    "지난",
    "지난주",
    "지난달",
    "지지난주",
    "저번",
    "저번주",
    "last",
    "past",
];

/// A calendar day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day {
    pub year: i64,
    pub month: u32,
    pub day: u32,
}

impl Day {
    /// Reads `2027-03-05`, and ignores what follows it.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.get(..10)?.split('-');
        let day = Self {
            year: parts.next()?.parse().ok()?,
            month: parts.next()?.parse().ok()?,
            day: parts.next()?.parse().ok()?,
        };
        day.exists().then_some(day)
    }

    fn exists(self) -> bool {
        self.month >= 1
            && self.month <= 12
            && self.day >= 1
            && Self::from_number(self.number()) == self
    }

    /// Days since the first of January 1970, after Howard Hinnant's algorithm.
    fn number(self) -> i64 {
        let year = self.year - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let month = i64::from((self.month + 9) % 12);
        let day_of_year = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year
            - 719_468
    }

    fn from_number(number: i64) -> Self {
        let shifted = number + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted_month = (5 * day_of_year + 2) / 153;
        let month = (shifted_month + 2) % 12 + 1;
        Self {
            year: year_of_era + era * 400 + i64::from(month <= 2),
            month: u32::try_from(month).unwrap_or(1),
            day: u32::try_from(day_of_year - (153 * shifted_month + 2) / 5 + 1).unwrap_or(1),
        }
    }

    fn later(self, days: i64) -> Self {
        Self::from_number(self.number() + days)
    }

    /// Monday is 0.
    fn weekday(self) -> i64 {
        (self.number() + 3).rem_euclid(7)
    }

    /// The next day with this month and day, this year or the next.
    fn next(self, month: u32, day: u32) -> Option<Self> {
        [self.year, self.year + 1]
            .into_iter()
            .map(|year| Self { year, month, day })
            .find(|each| each.exists() && *each >= self)
    }
}

impl std::fmt::Display for Day {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02}",
            self.year, self.month, self.day
        )
    }
}

/// When something is to be ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Due {
    /// As it was said.
    pub said: String,
    /// The day, when the words leave no doubt about it.
    pub on: Option<String>,
}

fn number_before<'a>(word: &'a str, unit: &str) -> Option<(u32, &'a str)> {
    let digits = word.find(|letter: char| !letter.is_ascii_digit())?;
    let value = word[..digits].parse().ok()?;
    word[digits..].strip_prefix(unit).map(|rest| (value, rest))
}

fn bare_korean(word: &str) -> &str {
    let word = word.trim_matches(|letter: char| !letter.is_alphanumeric());
    LIMITS_KO
        .iter()
        .find_map(|limit| word.strip_suffix(limit).filter(|rest| !rest.is_empty()))
        .unwrap_or(word)
}

fn korean_time(word: &str) -> bool {
    let bare = bare_korean(word);
    WEEKDAYS_KO.contains(&bare)
        || PLAIN_KO.contains(&bare)
        || ["오늘", "내일", "모레", "글피"].contains(&bare)
        || ["월", "일", "시", "분"]
            .iter()
            .any(|unit| number_before(bare, unit).is_some_and(|(_, rest)| rest.is_empty()))
        || number_before(bare, "시").is_some_and(|(_, rest)| rest == "반")
}

fn english(word: &str) -> String {
    word.trim_matches(|letter: char| !letter.is_alphanumeric())
        .to_lowercase()
}

fn ordinal(word: &str) -> Option<u32> {
    ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|end| word.strip_suffix(end))
        .unwrap_or(word)
        .parse()
        .ok()
        .filter(|day| (1..=31).contains(day))
}

fn english_time(word: &str) -> bool {
    let word = english(word);
    let clock = word.trim_end_matches("am").trim_end_matches("pm");
    PLAIN_EN.contains(&word.as_str())
        || ALONE_EN.contains(&word.as_str())
        || WEEKDAYS_EN.contains(&word.as_str())
        || MONTHS_EN.contains(&word.as_str())
        || ordinal(clock).is_some()
}

/// Finds the first time in a sentence that was said on `today`.
pub fn due_in(sentence: &str, today: Option<Day>) -> Option<Due> {
    let words: Vec<&str> = sentence.split_whitespace().collect();
    let korean = words
        .iter()
        .any(|word| word.chars().any(|letter| ('가'..='힣').contains(&letter)));
    let is_time = |word: &&&str| {
        if korean {
            korean_time(word)
        } else {
            english_time(word)
        }
    };
    let holds = |run: &[&str]| {
        if korean {
            korean_deadline(run)
        } else {
            english_deadline(run)
        }
    };
    let mut start = 0;
    while start < words.len() {
        let length = words[start..].iter().take_while(is_time).count();
        let run = &words[start..start + length];
        let over = start > 0 && PAST.contains(&english(words[start - 1]).as_str());
        if length > 0 && !over && holds(run) {
            let said = run
                .join(" ")
                .trim_matches(|letter: char| !letter.is_alphanumeric())
                .to_owned();
            let on = today.and_then(|today| {
                if korean {
                    resolve_korean(run, today)
                } else {
                    resolve_english(run, today)
                }
            });
            return Some(Due {
                said,
                on: on.map(|day| day.to_string()),
            });
        }
        start += length + 1;
    }
    None
}

fn korean_deadline(run: &[&str]) -> bool {
    let last = run.last().copied().unwrap_or_default();
    let limited = bare_korean(last).len() < last.trim_end_matches(['.', ',', '!', '?']).len();
    let named = run.iter().any(|word| {
        let bare = bare_korean(word);
        WEEKDAYS_KO.contains(&bare)
            || ["오늘", "내일", "모레", "글피"].contains(&bare)
            || number_before(bare, "월").is_some()
            || number_before(bare, "일").is_some()
    });
    let whole = run.concat();
    named
        || limited
        || ["이번주", "다음주", "이번달", "다음달"]
            .iter()
            .any(|each| whole.starts_with(each))
}

fn english_deadline(run: &[&str]) -> bool {
    let words: Vec<String> = run.iter().map(|word| english(word)).collect();
    let named = |word: &String| {
        ALONE_EN.contains(&word.as_str())
            || WEEKDAYS_EN.contains(&word.as_str())
            || (MONTHS_EN.contains(&word.as_str()) && words.len() > 1)
    };
    let span = |pair: &[String]| {
        ["next", "this", "the"].contains(&pair[0].as_str())
            && ["week", "month", "quarter", "year"].contains(&pair[1].as_str())
    };
    let end = words.first().is_some_and(|first| first != "of")
        && words.windows(2).any(|pair| pair == ["end", "of"])
        && words.len() > 2;
    words.iter().any(named) || words.windows(2).any(|pair| span(pair) && pair[0] != "the") || end
}

fn next_weekday(today: Day, weekday: i64) -> Option<Day> {
    let ahead = (weekday - today.weekday()).rem_euclid(7);
    (ahead > 0).then(|| today.later(ahead))
}

fn weekday_of(names: &[&str], word: &str) -> Option<i64> {
    names
        .iter()
        .position(|name| *name == word)
        .and_then(|index| i64::try_from(index).ok())
}

fn resolve_korean(run: &[&str], today: Day) -> Option<Day> {
    let words: Vec<&str> = run.iter().map(|word| bare_korean(word)).collect();
    for (name, days) in [("오늘", 0), ("내일", 1), ("모레", 2), ("글피", 3)] {
        if words.contains(&name) {
            return Some(today.later(days));
        }
    }
    let numbered = |unit: &str| words.iter().find_map(|word| number_before(word, unit));
    if let (Some((month, _)), Some((day, _))) = (numbered("월"), numbered("일")) {
        return today.next(month, day);
    }
    let weekday = words
        .iter()
        .find_map(|word| weekday_of(&WEEKDAYS_KO, word))?;
    let whole = words.concat();
    let monday = today.later(-today.weekday());
    if whole.starts_with("다음주") {
        Some(monday.later(7 + weekday))
    } else if whole.starts_with("이번주") {
        Some(monday.later(weekday))
    } else {
        next_weekday(today, weekday)
    }
}

fn resolve_english(run: &[&str], today: Day) -> Option<Day> {
    let words: Vec<String> = run.iter().map(|word| english(word)).collect();
    for (name, days) in [("today", 0), ("tonight", 0), ("eod", 0), ("tomorrow", 1)] {
        if words.iter().any(|word| word == name) {
            return Some(today.later(days));
        }
    }
    if words.join(" ").ends_with("end of day") || words.join(" ").ends_with("end of the day") {
        return Some(today);
    }
    let month = words
        .iter()
        .find_map(|word| weekday_of(&MONTHS_EN, word))
        .and_then(|index| u32::try_from(index + 1).ok());
    if let Some(month) = month {
        let day = words.iter().find_map(|word| ordinal(word))?;
        return today.next(month, day);
    }
    if words.iter().any(|word| word == "next") {
        return None;
    }
    let weekday = words
        .iter()
        .find_map(|word| weekday_of(&WEEKDAYS_EN, word))?;
    next_weekday(today, weekday)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Thursday.
    const TODAY: &str = "2026-12-24";

    fn due(sentence: &str) -> Option<(String, Option<String>)> {
        due_in(sentence, Day::parse(TODAY)).map(|due| (due.said, due.on))
    }

    fn found(said: &str, on: Option<&str>) -> Option<(String, Option<String>)> {
        Some((said.into(), on.map(str::to_owned)))
    }

    #[test]
    fn days_count_across_months_and_leap_years() {
        let day = Day::parse("2028-02-28T10:00:00+09:00").expect("day");
        assert_eq!(day.later(1).to_string(), "2028-02-29");
        assert_eq!(day.later(2).to_string(), "2028-03-01");
        assert_eq!(day.later(-59).to_string(), "2027-12-31");
        assert_eq!(Day::parse(TODAY).map(Day::weekday), Some(3));
        assert_eq!(Day::parse("2027-02-29"), None);
        assert_eq!(Day::parse("soon"), None);
    }

    #[test]
    fn korean_deadlines_are_found_and_dated() {
        assert_eq!(
            due("제가 내일까지 초안 보낼게요."),
            found("내일까지", Some("2026-12-25"))
        );
        assert_eq!(
            due("다음 주 화요일 오전 10시까지 부탁드려요"),
            found("다음 주 화요일 오전 10시까지", Some("2026-12-29"))
        );
        assert_eq!(
            due("이번주 금요일에 배포할게요"),
            found("이번주 금요일에", Some("2026-12-25"))
        );
        assert_eq!(
            due("계약서는 1월 5일까지 검토해 주세요"),
            found("1월 5일까지", Some("2027-01-05"))
        );
        assert_eq!(due("월말까지 정리하겠습니다"), found("월말까지", None));
        assert_eq!(due("목요일까지 할게요"), found("목요일까지", None));
        assert_eq!(
            due("지난주 금요일에 못 한 건 내일 할게요"),
            found("내일", Some("2026-12-25"))
        );
        assert_eq!(due("다음 안건으로 넘어갈게요"), None);
        assert_eq!(due("제가 할게요"), None);
    }

    #[test]
    fn english_deadlines_are_found_and_dated() {
        assert_eq!(
            due("I'll send the draft by tomorrow."),
            found("tomorrow", Some("2026-12-25"))
        );
        assert_eq!(
            due("Please review it before Monday morning."),
            found("Monday morning", Some("2026-12-28"))
        );
        assert_eq!(
            due("We need to ship on January 5th"),
            found("January 5th", Some("2027-01-05"))
        );
        assert_eq!(due("I'll do it next Friday"), found("next Friday", None));
        assert_eq!(
            due("Finish by the end of the month."),
            found("the end of the month", None)
        );
        assert_eq!(due("I'll look at the 3 issues"), None);
        assert_eq!(due("I'll fix what broke last Friday"), None);
        assert_eq!(
            due("Send it by end of day."),
            found("end of day", Some(TODAY))
        );
        assert_eq!(due("You may start at the beginning of this"), None);
    }
}
