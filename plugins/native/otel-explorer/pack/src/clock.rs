//! Reads the times that programs write in front of their lines, and writes times.

const SECOND: i64 = 1_000_000_000;
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// What a time without a year or a zone means.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    pub now_ms: u64,
    pub offset_minutes: i32,
}

/// Days since 1970 of a date in the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn date(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (year + era * 400 + i64::from(month <= 2), month, day)
}

/// A time in UTC, with as many digits of a second as it needs. Nothing for no time.
pub fn utc(nanos: u64) -> Option<String> {
    if nanos == 0 {
        return None;
    }
    let seconds = (nanos / SECOND as u64) as i64;
    let (year, month, day) = date(seconds.div_euclid(86_400));
    let clock = seconds.rem_euclid(86_400);
    let part = nanos % SECOND as u64;
    let part = match part {
        0 => String::new(),
        part if part % 1_000_000 == 0 => format!(".{:03}", part / 1_000_000),
        part if part % 1_000 == 0 => format!(".{:06}", part / 1_000),
        part => format!(".{part:09}"),
    };
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{part}Z",
        clock / 3_600,
        clock / 60 % 60,
        clock % 60
    ))
}

/// Nanoseconds as milliseconds with three digits.
pub fn millis(nanos: u64) -> f64 {
    (nanos as f64 / 1_000.0).round() / 1_000.0
}

struct Cursor<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Cursor<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn skip(&mut self, wanted: &[u8]) -> Option<u8> {
        let byte = self.peek().filter(|byte| wanted.contains(byte))?;
        self.at += 1;
        Some(byte)
    }

    fn spaces(&mut self) {
        while self.skip(b" ").is_some() {}
    }

    /// A number of so many digits.
    fn digits(&mut self, least: usize, most: usize) -> Option<i64> {
        let count = self
            .rest()
            .bytes()
            .take(most)
            .take_while(u8::is_ascii_digit)
            .count();
        let number = (count >= least).then(|| self.rest()[..count].parse().ok())??;
        self.at += count;
        Some(number)
    }

    fn month(&mut self) -> Option<i64> {
        let name = self.rest().get(..3)?.to_ascii_lowercase();
        let place = MONTHS.iter().position(|month| *month == name)?;
        self.at += 3;
        Some(place as i64 + 1)
    }

    /// `03:04:05.678`, as nanoseconds of the day.
    fn clock(&mut self) -> Option<i64> {
        let hour = self.digits(1, 2)?;
        self.skip(b":")?;
        let minute = self.digits(2, 2)?;
        let second = match self.skip(b":") {
            Some(_) => self.digits(2, 2)?,
            None => 0,
        };
        if hour > 23 || minute > 59 || second > 60 {
            return None;
        }
        Some((hour * 3_600 + minute * 60 + second) * SECOND + self.fraction())
    }

    fn fraction(&mut self) -> i64 {
        let next = self.text.as_bytes().get(self.at + 1);
        if !next.is_some_and(u8::is_ascii_digit) || self.skip(b".,").is_none() {
            return 0;
        }
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.at += 1;
        }
        self.text[start..self.at]
            .bytes()
            .chain(std::iter::repeat(b'0'))
            .take(9)
            .fold(0, |value, digit| value * 10 + i64::from(digit - b'0'))
    }

    /// `Z`, `+09:00`, `-0700` or ` UTC`, in seconds.
    fn zone(&mut self) -> Option<i64> {
        let start = self.at;
        self.spaces();
        if self.skip(b"Zz").is_some() {
            return Some(0);
        }
        for name in ["UTC", "GMT"] {
            if self.rest().starts_with(name) {
                self.at += 3;
                return Some(0);
            }
        }
        if self.rest().starts_with("KST") {
            self.at += 3;
            return Some(9 * 3_600);
        }
        let read = |cursor: &mut Self| {
            let sign = if cursor.skip(b"+-")? == b'-' { -1 } else { 1 };
            let hours = cursor.digits(2, 2)?;
            cursor.skip(b":");
            let minutes = cursor.digits(2, 2)?;
            let ends = !cursor.peek().is_some_and(|byte| byte.is_ascii_digit());
            (ends && hours <= 14 && minutes < 60).then_some(sign * (hours * 3_600 + minutes * 60))
        };
        let zone = read(self);
        if zone.is_none() {
            self.at = start;
        }
        zone
    }
}

impl Clock {
    fn moment(self, day: i64, clock: i64, zone: Option<i64>) -> Option<u64> {
        let zone = zone.unwrap_or(i64::from(self.offset_minutes) * 60);
        let seconds = day.checked_mul(86_400)?.checked_sub(zone)?;
        let nanos = seconds.checked_mul(SECOND)?.checked_add(clock)?;
        u64::try_from(nanos).ok().filter(|nanos| *nanos > 0)
    }

    fn this_year(self) -> i64 {
        let seconds = (self.now_ms / 1_000) as i64 + i64::from(self.offset_minutes) * 60;
        date(seconds.div_euclid(86_400)).0
    }

    /// A date without a year is the last one that is not in the future.
    fn without_year(self, month: i64, day: i64, clock: i64, zone: Option<i64>) -> Option<u64> {
        let year = self.this_year();
        let tomorrow = (self.now_ms + 86_400_000) * 1_000_000;
        self.moment(days(year, month, day), clock, zone)
            .filter(|moment| *moment <= tomorrow)
            .or_else(|| self.moment(days(year - 1, month, day), clock, zone))
    }

    /// The time at the start of a text, and where the text goes on.
    pub fn read(self, text: &str) -> Option<(u64, usize)> {
        let forms: [fn(Self, &mut Cursor<'_>) -> Option<u64>; 5] = [
            Self::iso,
            Self::web,
            Self::system,
            Self::kubernetes,
            Self::epoch,
        ];
        let open = text.starts_with('[');
        let inner = &text[usize::from(open)..];
        for form in forms {
            let mut cursor = Cursor { text: inner, at: 0 };
            let Some(moment) = form(self, &mut cursor) else {
                continue;
            };
            if open {
                cursor.skip(b"]");
                return Some((moment, cursor.at + 1));
            }
            let ends = !cursor
                .peek()
                .is_some_and(|byte| byte.is_ascii_alphanumeric());
            if ends {
                return Some((moment, cursor.at));
            }
        }
        None
    }

    /// The time that a whole text or number stands for.
    pub fn whole(self, text: &str) -> Option<u64> {
        let text = text.trim();
        self.read(text)
            .filter(|(_, end)| *end == text.len())
            .map(|(moment, _)| moment)
    }

    /// `2024-01-02T03:04:05.678+09:00`, also with a space, slashes or no zone.
    fn iso(self, cursor: &mut Cursor<'_>) -> Option<u64> {
        let year = cursor.digits(4, 4)?;
        let line = cursor.skip(b"-/.")?;
        let month = cursor
            .digits(1, 2)
            .filter(|month| (1..=12).contains(month))?;
        cursor.skip(&[line])?;
        let day = cursor.digits(1, 2).filter(|day| (1..=31).contains(day))?;
        cursor.skip(b"Tt ")?;
        cursor.spaces();
        let clock = cursor.clock()?;
        let zone = cursor.zone();
        self.moment(days(year, month, day), clock, zone)
    }

    /// `10/Oct/2024:13:55:36 +0900`, as web servers write it.
    fn web(self, cursor: &mut Cursor<'_>) -> Option<u64> {
        let day = cursor.digits(1, 2).filter(|day| (1..=31).contains(day))?;
        cursor.skip(b"/- ")?;
        let month = cursor.month()?;
        cursor.skip(b"/- ")?;
        let year = cursor.digits(4, 4)?;
        cursor.skip(b": ")?;
        let clock = cursor.clock()?;
        let zone = cursor.zone();
        self.moment(days(year, month, day), clock, zone)
    }

    /// `Jan  2 03:04:05`, also with a weekday before and a year after it.
    fn system(self, cursor: &mut Cursor<'_>) -> Option<u64> {
        let weekdays = ["Mon ", "Tue ", "Wed ", "Thu ", "Fri ", "Sat ", "Sun "];
        if weekdays.iter().any(|name| cursor.rest().starts_with(name)) {
            cursor.at += 4;
        }
        let month = cursor.month()?;
        cursor.skip(b" ")?;
        cursor.spaces();
        let day = cursor.digits(1, 2).filter(|day| (1..=31).contains(day))?;
        cursor.skip(b" ")?;
        let clock = cursor.clock()?;
        let zone = cursor.zone();
        let after = cursor.at;
        cursor.spaces();
        match cursor
            .digits(4, 4)
            .filter(|year| (1970..=2200).contains(year))
        {
            Some(year) => self.moment(days(year, month, day), clock, zone),
            None => {
                cursor.at = after;
                self.without_year(month, day, clock, zone)
            }
        }
    }

    /// `I0102 03:04:05.678901`, as Kubernetes writes it.
    fn kubernetes(self, cursor: &mut Cursor<'_>) -> Option<u64> {
        cursor.skip(b"IWEF")?;
        let month = cursor
            .digits(2, 2)
            .filter(|month| (1..=12).contains(month))?;
        let day = cursor.digits(2, 2).filter(|day| (1..=31).contains(day))?;
        cursor.skip(b" ")?;
        let clock = cursor.clock()?;
        self.without_year(month, day, clock, None)
    }

    /// Seconds, milliseconds, microseconds or nanoseconds since 1970.
    fn epoch(self, cursor: &mut Cursor<'_>) -> Option<u64> {
        let start = cursor.at;
        let number = cursor.digits(10, 19)?;
        let unit = match cursor.at - start {
            10 => SECOND,
            13 => 1_000_000,
            16 => 1_000,
            19 => 1,
            _ => return None,
        };
        let fraction = if unit == SECOND { cursor.fraction() } else { 0 };
        let nanos = number.checked_mul(unit)?.checked_add(fraction)?;
        // WHY: other numbers of ten digits are rarely between 2001 and 2100.
        (SECOND * 1_000_000_000..SECOND * 4_102_444_800)
            .contains(&nanos)
            .then_some(nanos as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOCK: Clock = Clock {
        now_ms: 1_798_761_600_000,
        offset_minutes: 540,
    };

    #[test]
    fn times_come_in_many_forms() {
        for (text, wanted, rest) in [
            (
                "2024-01-02T03:04:05.678Z x",
                "2024-01-02T03:04:05.678Z",
                " x",
            ),
            (
                "2024-01-02 03:04:05,678 INFO",
                "2024-01-01T18:04:05.678Z",
                " INFO",
            ),
            (
                "2024-01-02T03:04:05.123456789-07:00",
                "2024-01-02T10:04:05.123456789Z",
                "",
            ),
            ("[2024-01-02 03:04:05] a", "2024-01-01T18:04:05Z", " a"),
            (
                "2024/01/02 03:04:05 main.go",
                "2024-01-01T18:04:05Z",
                " main.go",
            ),
            (
                "[10/Oct/2023:13:55:36 -0700] \"GET",
                "2023-10-10T20:55:36Z",
                " \"GET",
            ),
            (
                "Dec 30 23:59:59 host app",
                "2026-12-30T14:59:59Z",
                " host app",
            ),
            ("Jan  5 01:00:00 host", "2026-01-04T16:00:00Z", " host"),
            ("Tue Mar  5 01:00:00 2024 x", "2024-03-04T16:00:00Z", " x"),
            (
                "I0702 03:04:05.000001 1 a.go",
                "2026-07-01T18:04:05.000001Z",
                " 1 a.go",
            ),
            ("1700000000.5 x", "2023-11-14T22:13:20.500Z", " x"),
            ("1700000000123", "2023-11-14T22:13:20.123Z", ""),
            (
                "1700000000123456789 x",
                "2023-11-14T22:13:20.123456789Z",
                " x",
            ),
            ("2024-02-29 00:00:00 UTC ok", "2024-02-29T00:00:00Z", " ok"),
        ] {
            let read = CLOCK.read(text).map(|(at, end)| (utc(at), &text[end..]));
            assert_eq!(read, Some((Some(wanted.to_string()), rest)), "{text}");
        }
    }

    #[test]
    fn other_texts_have_no_time() {
        for text in [
            "",
            "hello",
            "12",
            "2024-13-01 00:00:00",
            "2024-01-01",
            "1234567890123456789012",
            "0000000001",
            "[error] x",
            "192.168.0.1 - -",
            "가나다",
        ] {
            assert_eq!(CLOCK.read(text), None, "{text}");
        }
    }

    #[test]
    fn dates_go_there_and_back() {
        for day in (-800_000..800_000).step_by(377) {
            let (year, month, of_month) = date(day);
            assert_eq!(days(year, month, of_month), day);
        }
    }
}
