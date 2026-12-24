use super::catalog::{ends_korean_word, lookup, parse_unit, Unit};
use super::ratio::Ratio;
use crate::numeric::{parse_numbers, Decimal};

const NUMBER_WINDOW: usize = 64;

/// A number as written, with the size of its last written digit.
#[derive(Debug, Clone)]
pub struct Literal {
    pub value: Ratio,
    pub step: Ratio,
    pub unit: Option<Unit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
}

#[derive(Debug, Clone)]
pub enum TokenKind {
    Literal(Box<Literal>),
    Operator(Operator),
    Equals { approximate: bool },
    Open,
    Close,
    Approximately,
    Arrow,
    Break,
    Word,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
    pub spaced: bool,
}

struct Number {
    value: Decimal,
    step: Ratio,
    length: usize,
}

fn magnitude(ch: char) -> Option<i128> {
    Some(match ch {
        '십' => 10,
        '백' => 100,
        '천' => 1_000,
        '만' => 10_000,
        '억' => 100_000_000,
        '조' => 1_000_000_000_000,
        _ => return None,
    })
}

fn written_step(text: &str) -> Option<(Ratio, i128)> {
    let mut decimals = 0;
    let mut multiplier = 1i128;
    let mut fraction = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            if multiplier != 1 {
                (decimals, multiplier, fraction) = (0, 1, false);
            }
            decimals += i32::from(fraction);
        } else if ch == '.' {
            fraction = true;
        } else if let Some(size) = magnitude(ch) {
            multiplier = multiplier.checked_mul(size)?;
            fraction = false;
        }
    }
    let step = Ratio::power_of_ten(-decimals)?.mul(Ratio::integer(multiplier))?;
    Some((step, multiplier))
}

fn number_at(text: &str) -> Option<Number> {
    let window = text
        .char_indices()
        .take(NUMBER_WINDOW)
        .take_while(|(_, ch)| {
            ch.is_ascii_digit() || matches!(ch, ',' | '.' | ' ') || magnitude(*ch).is_some()
        })
        .last()
        .map(|(at, ch)| at + ch.len_utf8())?;
    let mentions = parse_numbers(&text[..window]);
    let first = mentions.first().filter(|mention| mention.start == 0)?;
    let (mut step, multiplier) = written_step(&text[..first.end])?;
    let (mut value, mut length) = (first.value, first.end);
    if let Some(rest) = mentions.get(1).filter(|_| multiplier > 1) {
        let written = &text[rest.start..rest.end];
        if rest.start <= first.end + 1
            && written.contains(',')
            && written.chars().all(|ch| magnitude(ch).is_none())
            && rest.value < Decimal::new(multiplier, 0)
        {
            value = value.checked_add(rest.value)?;
            step = written_step(written)?.0;
            length = rest.end;
        }
    }
    if length >= NUMBER_WINDOW {
        return None;
    }
    Some(Number {
        value,
        step,
        length,
    })
}

fn scientific_exponent(text: &str) -> Option<(i32, usize)> {
    let rest = text.strip_prefix(['e', 'E'])?;
    let sign = usize::from(rest.starts_with(['+', '-']));
    let digits = rest[sign..].bytes().take_while(u8::is_ascii_digit).count();
    let value = rest[..sign + digits].parse().ok()?;
    (digits != 0).then_some((value, 1 + sign + digits))
}

fn word_multiplier(text: &str, money: bool) -> Option<(Ratio, usize)> {
    let trimmed = text.trim_start_matches(' ');
    let gap = text.len() - trimmed.len();
    let end = trimmed
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .unwrap_or(trimmed.len());
    let exponent = match &trimmed[..end] {
        "thousand" => 3,
        "million" => 6,
        "billion" => 9,
        "trillion" => 12,
        "K" | "k" if money && gap == 0 => 3,
        "M" if money && gap == 0 => 6,
        "B" if money && gap == 0 => 9,
        "T" if money && gap == 0 => 12,
        _ => return None,
    };
    (gap <= 1).then_some((Ratio::power_of_ten(exponent)?, gap + end))
}

/// Whether a unit after a space is really an ordinary word, as in `5 in 2024`.
fn reads_as_word(symbol: &str, gap: usize, rest: &str) -> bool {
    gap == 1
        && matches!(symbol, "in" | "d" | "A" | "K" | "T")
        && rest.starts_with(' ')
        && rest
            .trim_start()
            .starts_with(|ch: char| ch.is_alphanumeric())
}

fn literal_at(text: &str, prefix: Option<Unit>) -> Option<(Literal, usize)> {
    if text.starts_with("0x") {
        return None;
    }
    let number = number_at(text)?;
    let mut value = Ratio::try_from(number.value).ok()?;
    let mut step = number.step;
    let mut at = number.length;
    let scale = scientific_exponent(&text[at..])
        .and_then(|(exponent, length)| Some((Ratio::power_of_ten(exponent)?, length)))
        .or_else(|| word_multiplier(&text[at..], prefix.is_some()));
    if let Some((scale, length)) = scale {
        value = value.mul(scale)?;
        step = step.mul(scale)?;
        at += length;
    }
    if prefix.is_none() {
        let rest = &text[at..];
        let gap = usize::from(rest.starts_with(' '));
        let named = parse_unit(&rest[gap..]).filter(|_| !rest[gap..].starts_with('$'));
        if let Some((unit, length)) = named {
            let end = at + gap + length;
            let fraction = unit.symbol == "분" && text[end..].starts_with("의 ");
            if !fraction && !reads_as_word(&unit.symbol, gap, &text[end..]) {
                return Some((
                    Literal {
                        value,
                        step,
                        unit: Some(unit),
                    },
                    end,
                ));
            }
        }
    }
    let mut prefix = prefix;
    if let Some(currency) = prefix.as_ref().filter(|_| text[at..].starts_with('/')) {
        let rate: String = currency
            .symbol
            .chars()
            .chain(text[at..].chars().take(NUMBER_WINDOW))
            .collect();
        if let Some((unit, length)) = parse_unit(&rate) {
            at += length - currency.symbol.len();
            prefix = Some(unit);
        }
    }
    let rest = &text[at..];
    let attached = rest.starts_with(|ch: char| {
        ch.is_ascii_alphabetic() && !rest.starts_with("x ") && !x_before_digit(rest)
    }) || rest.starts_with(['_', '#', '!'])
        || rest.starts_with(|ch: char| ('₀'..='₉').contains(&ch))
        || [".", ":"].iter().any(|mark| {
            rest.strip_prefix(mark)
                .is_some_and(|after| after.starts_with(|ch: char| ch.is_ascii_digit()))
        })
        || rest.starts_with(",") && rest[1..].starts_with(|ch: char| ch.is_ascii_digit())
        || !ends_korean_word(rest)
        || rest.starts_with("분의");
    (!attached).then_some((
        Literal {
            value,
            step,
            unit: prefix,
        },
        at,
    ))
}

fn x_before_digit(text: &str) -> bool {
    text.strip_prefix(['x', 'X']).is_some_and(|rest| {
        rest.trim_start()
            .starts_with(|ch: char| ch.is_ascii_digit())
    })
}

fn currency_prefix(text: &str) -> Option<(Unit, usize)> {
    [
        "US$", "$", "₩", "￦", "€", "£", "¥", "USD", "KRW", "EUR", "JPY", "GBP",
    ]
    .into_iter()
    .find_map(|symbol| {
        let rest = text.strip_prefix(symbol)?;
        let gap = usize::from(rest.starts_with(' ') && symbol.len() == 3 && symbol != "US$");
        rest[gap..]
            .starts_with(|ch: char| ch.is_ascii_digit())
            .then_some((lookup(symbol)?, symbol.len() + gap))
    })
}

fn fixed_token(text: &str, after_space: bool) -> Option<(TokenKind, usize)> {
    use Operator::{Add, Divide, Multiply, Power, Subtract};
    let marks: &[(&str, TokenKind)] = &[
        ("===", TokenKind::Unknown),
        ("==", TokenKind::Unknown),
        ("=>", TokenKind::Arrow),
        ("->", TokenKind::Arrow),
        ("→", TokenKind::Arrow),
        ("=", TokenKind::Equals { approximate: false }),
        ("≈", TokenKind::Equals { approximate: true }),
        ("≒", TokenKind::Equals { approximate: true }),
        ("~", TokenKind::Approximately),
        ("약 ", TokenKind::Approximately),
        ("about ", TokenKind::Approximately),
        ("approximately ", TokenKind::Approximately),
        ("+", TokenKind::Operator(Add)),
        ("-", TokenKind::Operator(Subtract)),
        ("−", TokenKind::Operator(Subtract)),
        ("–", TokenKind::Operator(Subtract)),
        ("×", TokenKind::Operator(Multiply)),
        ("·", TokenKind::Operator(Multiply)),
        ("÷", TokenKind::Operator(Divide)),
        ("/", TokenKind::Operator(Divide)),
        ("^", TokenKind::Operator(Power)),
        ("(", TokenKind::Open),
        (")", TokenKind::Close),
    ];
    if let Some(rest) = text.strip_prefix("**") {
        let exponent = if after_space {
            rest.starts_with(' ')
        } else {
            rest.starts_with(|ch: char| ch.is_ascii_digit() || ch == '(')
        };
        return Some(if exponent {
            (TokenKind::Unknown, 2)
        } else {
            (TokenKind::Break, 2)
        });
    }
    if text.starts_with('*') {
        return Some((TokenKind::Operator(Multiply), 1));
    }
    if x_before_digit(text) {
        return Some((TokenKind::Operator(Multiply), 1));
    }
    marks
        .iter()
        .find(|(mark, _)| text.starts_with(mark))
        .map(|(mark, kind)| (kind.clone(), mark.len()))
}

fn word_length(text: &str) -> usize {
    let hangul = text.starts_with(|ch: char| ('가'..='힣').contains(&ch));
    text.find(|ch: char| {
        if hangul {
            !('가'..='힣').contains(&ch)
        } else {
            !(ch.is_alphanumeric() || ch == '_') || ('가'..='힣').contains(&ch)
        }
    })
    .unwrap_or(text.len())
}

/// Splits one line into tokens. Emphasis marks such as `**` are dropped.
pub fn tokenize(line: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut at = 0;
    let mut spaced = true;
    while let Some(ch) = line[at..].chars().next() {
        let rest = &line[at..];
        if ch.is_whitespace() {
            at += ch.len_utf8();
            spaced = true;
            continue;
        }
        let literal = if ch.is_ascii_digit() {
            Some(literal_at(rest, None))
        } else {
            currency_prefix(rest).map(|(unit, length)| {
                literal_at(&rest[length..], Some(unit))
                    .map(|(literal, end)| (literal, length + end))
            })
        };
        let (kind, length) = match literal {
            Some(Some((literal, length))) => (TokenKind::Literal(Box::new(literal)), length),
            Some(None) => {
                let length = rest
                    .find(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '.' | ',' | ':' | '_')))
                    .unwrap_or(rest.len());
                (TokenKind::Unknown, length.max(ch.len_utf8()))
            }
            None => fixed_token(rest, spaced).unwrap_or_else(|| {
                if ch.is_alphabetic() {
                    (TokenKind::Word, word_length(rest))
                } else if matches!(
                    ch,
                    ',' | '.'
                        | ':'
                        | ';'
                        | '|'
                        | '"'
                        | '\''
                        | '“'
                        | '”'
                        | '‘'
                        | '’'
                        | '['
                        | ']'
                        | '?'
                        | '!'
                        | '•'
                        | '`'
                        | '。'
                ) {
                    (TokenKind::Break, ch.len_utf8())
                } else {
                    (TokenKind::Unknown, ch.len_utf8())
                }
            }),
        };
        if !(matches!(kind, TokenKind::Break) && rest.starts_with("**")) {
            tokens.push(Token {
                kind,
                start: at,
                end: at + length,
                spaced,
            });
            spaced = false;
        }
        at += length;
    }
    tokens
}
