use super::dimension::{Dimension, NamedBase, BASES};
use super::ratio::Ratio;

/// A unit as an exact factor to the coherent base unit of its dimension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub symbol: String,
    pub factor: Ratio,
    /// Zero point in kelvin for temperature scales that do not start at absolute zero.
    pub offset: Option<Ratio>,
    pub dimension: Dimension,
    /// The symbol has more than one accepted size, such as `KB`.
    pub ambiguous: bool,
}

type Row = (&'static [&'static str], i128, i128, [i8; BASES]);

const LENGTH: [i8; BASES] = [1, 0, 0, 0, 0, 0, 0, 0, 0];
const AREA: [i8; BASES] = [2, 0, 0, 0, 0, 0, 0, 0, 0];
const VOLUME: [i8; BASES] = [3, 0, 0, 0, 0, 0, 0, 0, 0];
const MASS: [i8; BASES] = [0, 1, 0, 0, 0, 0, 0, 0, 0];
const TIME: [i8; BASES] = [0, 0, 1, 0, 0, 0, 0, 0, 0];
const SPEED: [i8; BASES] = [1, 0, -1, 0, 0, 0, 0, 0, 0];
const FORCE: [i8; BASES] = [1, 1, -2, 0, 0, 0, 0, 0, 0];
const PRESSURE: [i8; BASES] = [-1, 1, -2, 0, 0, 0, 0, 0, 0];
const ENERGY: [i8; BASES] = [2, 1, -2, 0, 0, 0, 0, 0, 0];
const POWER: [i8; BASES] = [2, 1, -3, 0, 0, 0, 0, 0, 0];
const DATA: [i8; BASES] = [0, 0, 0, 0, 0, 0, 0, 1, 0];
const ANGLE: [i8; BASES] = [0, 0, 0, 0, 0, 0, 0, 0, 1];
const NONE: [i8; BASES] = [0; BASES];

const PREFIXED: &[Row] = &[
    (&["m"], 1, 1, LENGTH),
    (&["g"], 1, 1000, MASS),
    (&["s"], 1, 1, TIME),
    (&["A"], 1, 1, [0, 0, 0, 1, 0, 0, 0, 0, 0]),
    (&["K"], 1, 1, [0, 0, 0, 0, 1, 0, 0, 0, 0]),
    (&["mol"], 1, 1, [0, 0, 0, 0, 0, 1, 0, 0, 0]),
    (&["cd"], 1, 1, [0, 0, 0, 0, 0, 0, 1, 0, 0]),
    (&["L", "l", "ℓ"], 1, 1000, VOLUME),
    (&["N"], 1, 1, FORCE),
    (&["Pa"], 1, 1, PRESSURE),
    (&["bar"], 100_000, 1, PRESSURE),
    (&["J"], 1, 1, ENERGY),
    (&["Wh"], 3600, 1, ENERGY),
    (&["cal"], 523, 125, ENERGY),
    (&["W"], 1, 1, POWER),
    (&["Hz"], 1, 1, [0, 0, -1, 0, 0, 0, 0, 0, 0]),
    (&["C"], 1, 1, [0, 0, 1, 1, 0, 0, 0, 0, 0]),
    (&["Ah"], 3600, 1, [0, 0, 1, 1, 0, 0, 0, 0, 0]),
    (&["V"], 1, 1, [2, 1, -3, -1, 0, 0, 0, 0, 0]),
    (
        &["Ω", "\u{2126}", "ohm"],
        1,
        1,
        [2, 1, -3, -2, 0, 0, 0, 0, 0],
    ),
    (&["S"], 1, 1, [-2, -1, 3, 2, 0, 0, 0, 0, 0]),
    (&["F"], 1, 1, [-2, -1, 4, 2, 0, 0, 0, 0, 0]),
    (&["H"], 1, 1, [2, 1, -2, -2, 0, 0, 0, 0, 0]),
    (&["Wb"], 1, 1, [2, 1, -2, -1, 0, 0, 0, 0, 0]),
    (&["T"], 1, 1, [0, 1, -2, -1, 0, 0, 0, 0, 0]),
];

const PLAIN: &[Row] = &[
    (
        &["meter", "meters", "metre", "metres", "미터"],
        1,
        1,
        LENGTH,
    ),
    (
        &[
            "kilometer",
            "kilometers",
            "kilometre",
            "kilometres",
            "킬로미터",
        ],
        1000,
        1,
        LENGTH,
    ),
    (&["centimeter", "centimeters", "센티미터"], 1, 100, LENGTH),
    (&["millimeter", "millimeters", "밀리미터"], 1, 1000, LENGTH),
    (&["inch", "inches", "in", "인치"], 127, 5000, LENGTH),
    (&["ft", "foot", "feet", "피트"], 381, 1250, LENGTH),
    (&["yd", "yard", "yards", "야드"], 1143, 1250, LENGTH),
    (&["mi", "mile", "miles", "마일"], 201_168, 125, LENGTH),
    (&["nmi", "해리"], 1852, 1, LENGTH),
    (&["ha", "헥타르"], 10_000, 1, AREA),
    (&["acre", "acres", "에이커"], 316_160_658, 78_125, AREA),
    (&["평"], 400, 121, AREA),
    (&["㎡", "제곱미터"], 1, 1, AREA),
    (&["㎢"], 1_000_000, 1, AREA),
    (&["㎥", "세제곱미터"], 1, 1, VOLUME),
    (
        &["liter", "liters", "litre", "litres", "리터"],
        1,
        1000,
        VOLUME,
    ),
    (&["cc", "㎖", "밀리리터"], 1, 1_000_000, VOLUME),
    (
        &["gal", "gallon", "gallons", "갤런"],
        473_176_473,
        125_000_000_000,
        VOLUME,
    ),
    (&["㎜"], 1, 1000, LENGTH),
    (&["㎝"], 1, 100, LENGTH),
    (&["㎞"], 1000, 1, LENGTH),
    (&["gram", "grams", "그램"], 1, 1000, MASS),
    (&["㎎"], 1, 1_000_000, MASS),
    (&["㎏", "kilogram", "kilograms", "킬로그램"], 1, 1, MASS),
    (&["t", "tonne", "tonnes", "톤"], 1000, 1, MASS),
    (
        &["lb", "lbs", "pound", "pounds"],
        45_359_237,
        100_000_000,
        MASS,
    ),
    (
        &["oz", "ounce", "ounces", "온스"],
        45_359_237,
        1_600_000_000,
        MASS,
    ),
    (&["근"], 3, 5, MASS),
    (&["sec", "secs", "second", "seconds", "초"], 1, 1, TIME),
    (&["min", "mins", "minute", "minutes", "분"], 60, 1, TIME),
    (&["h", "hr", "hrs", "hour", "hours", "시간"], 3600, 1, TIME),
    (&["d", "day", "days", "일"], 86_400, 1, TIME),
    (&["week", "weeks", "주", "주일"], 604_800, 1, TIME),
    (&["kph", "km/hr"], 5, 18, SPEED),
    (&["mph"], 1397, 3125, SPEED),
    (&["knot", "knots", "kn", "노트"], 463, 900, SPEED),
    (&["kgf"], 196_133, 20_000, FORCE),
    (&["lbf"], 8_896_443_230_521, 2_000_000_000_000, FORCE),
    (&["atm"], 101_325, 1, PRESSURE),
    (&["Torr"], 20_265, 152, PRESSURE),
    (&["mmHg"], 26_664_477_483, 200_000_000, PRESSURE),
    (&["psi"], 8_896_443_230_521, 1_290_320_000, PRESSURE),
    (&["Btu", "BTU"], 52_752_792_631, 50_000_000, ENERGY),
    (&["PS", "마력"], 588_399, 800, POWER),
    (&["hp"], 37_284_993_579_113_511, 50_000_000_000_000, POWER),
    (&["bit", "bits", "비트"], 1, 1, DATA),
    (&["B", "byte", "bytes", "바이트"], 8, 1, DATA),
    (&["KiB"], 8192, 1, DATA),
    (&["MiB"], 8_388_608, 1, DATA),
    (&["GiB"], 8_589_934_592, 1, DATA),
    (&["TiB"], 8_796_093_022_208, 1, DATA),
    (&["turn", "turns", "rev", "바퀴"], 1, 1, ANGLE),
    (&["°", "deg", "degree", "degrees"], 1, 360, ANGLE),
    (&["rad"], 500_000_000_000_000, 3_141_592_653_589_793, ANGLE),
    (&["rpm", "RPM"], 1, 60, [0, 0, -1, 0, 0, 0, 0, 0, 1]),
    (&["%", "퍼센트", "프로", "percent"], 1, 100, NONE),
    (&["‰"], 1, 1000, NONE),
    (&["ppm"], 1, 1_000_000, NONE),
    (&["ppb"], 1, 1_000_000_000, NONE),
    (&["bp", "bps"], 1, 10_000, NONE),
    (&["배"], 1, 1, NONE),
];

const PREFIXES: &[(&str, i32)] = &[
    ("da", 1),
    ("Y", 24),
    ("Z", 21),
    ("E", 18),
    ("P", 15),
    ("T", 12),
    ("G", 9),
    ("M", 6),
    ("k", 3),
    ("h", 2),
    ("d", -1),
    ("c", -2),
    ("m", -3),
    ("μ", -6),
    ("µ", -6),
    ("u", -6),
    ("n", -9),
    ("p", -12),
    ("f", -15),
];

const DATA_SIZES: &[(&str, i32)] = &[
    ("kB", 3),
    ("KB", 3),
    ("MB", 6),
    ("GB", 9),
    ("TB", 12),
    ("PB", 15),
];

const CURRENCIES: &[(&[&str], &str, i128, i128)] = &[
    (&["원", "KRW", "₩", "￦", "won"], "KRW", 1, 1),
    (
        &["달러", "불", "USD", "$", "US$", "dollar", "dollars"],
        "USD",
        1,
        1,
    ),
    (&["센트", "cent", "cents", "¢"], "USD", 1, 100),
    (&["유로", "EUR", "€", "euro", "euros"], "EUR", 1, 1),
    (&["엔", "JPY", "¥", "yen"], "JPY", 1, 1),
    (&["위안", "CNY", "RMB", "yuan"], "CNY", 1, 1),
    (&["파운드", "GBP", "£"], "GBP", 1, 1),
];

const COUNTERS: &[(&[&str], &str)] = &[
    (&["명", "인", "people", "persons"], "명"),
    (&["개", "ea", "EA", "items"], "개"),
    (&["건"], "건"),
    (&["대"], "대"),
    (&["회", "번", "times"], "회"),
    (&["장"], "장"),
    (&["권"], "권"),
    (&["병"], "병"),
    (&["마리"], "마리"),
    (&["세트", "sets"], "세트"),
    (&["박스", "상자", "boxes"], "박스"),
    (&["주식"], "주식"),
];

fn unit(symbol: &str, factor: Ratio, dimension: Dimension) -> Unit {
    Unit {
        symbol: symbol.to_string(),
        factor,
        offset: None,
        dimension,
        ambiguous: false,
    }
}

fn from_rows(symbol: &str, rows: &[Row]) -> Option<Unit> {
    let (_, num, den, base) = rows.iter().find(|(names, ..)| names.contains(&symbol))?;
    Some(unit(
        symbol,
        Ratio::new(*num, *den)?,
        Dimension::measured(*base),
    ))
}

fn temperature(symbol: &str) -> Option<Unit> {
    let kelvin = from_rows("K", PREFIXED)?.dimension;
    let (factor, offset) = match symbol {
        "°C" | "℃" | "섭씨" => (Ratio::ONE, Ratio::new(27_315, 100)?),
        "°F" | "℉" | "화씨" => (Ratio::new(5, 9)?, Ratio::new(45_967, 180)?),
        _ => return None,
    };
    Some(Unit {
        offset: Some(offset),
        ..unit(symbol, factor, kelvin)
    })
}

/// Looks up one unit symbol, including SI prefixes. The lookup is case-sensitive.
pub fn lookup(symbol: &str) -> Option<Unit> {
    if let Some(found) = temperature(symbol)
        .or_else(|| from_rows(symbol, PLAIN))
        .or_else(|| from_rows(symbol, PREFIXED))
    {
        return Some(found);
    }
    if let Some((_, code, num, den)) = CURRENCIES
        .iter()
        .find(|(names, ..)| names.contains(&symbol))
    {
        let dimension = Dimension::named(NamedBase::Currency(code));
        return Some(unit(symbol, Ratio::new(*num, *den)?, dimension));
    }
    if let Some((_, name)) = COUNTERS.iter().find(|(names, _)| names.contains(&symbol)) {
        let dimension = Dimension::named(NamedBase::Counter(name));
        return Some(unit(symbol, Ratio::ONE, dimension));
    }
    if let Some((_, exponent)) = DATA_SIZES.iter().find(|(name, _)| *name == symbol) {
        let factor = Ratio::power_of_ten(*exponent)?.mul(Ratio::integer(8))?;
        return Some(Unit {
            ambiguous: true,
            ..unit(symbol, factor, Dimension::measured(DATA))
        });
    }
    match symbol {
        "%p" | "%P" | "%포인트" | "퍼센트포인트" => {
            let dimension = Dimension::named(NamedBase::PercentagePoint);
            return Some(unit(symbol, Ratio::ONE, dimension));
        }
        "개월" | "달" | "month" | "months" => {
            let dimension = Dimension::named(NamedBase::CalendarMonth);
            return Some(unit(symbol, Ratio::ONE, dimension));
        }
        "년" | "year" | "years" | "yr" => {
            let dimension = Dimension::named(NamedBase::CalendarMonth);
            return Some(unit(symbol, Ratio::integer(12), dimension));
        }
        _ => {}
    }
    PREFIXES.iter().find_map(|(prefix, exponent)| {
        let rest = symbol.strip_prefix(prefix)?;
        let mut found = from_rows(rest, PREFIXED)?;
        found.factor = found.factor.mul(Ratio::power_of_ten(*exponent)?)?;
        found.symbol = symbol.to_string();
        Some(found)
    })
}

fn is_symbol_char(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || matches!(
            ch,
            '°' | '℃'
                | '℉'
                | '%'
                | '‰'
                | 'μ'
                | 'µ'
                | 'Ω'
                | '\u{2126}'
                | 'ℓ'
                | '¢'
                | '$'
                | '€'
                | '£'
                | '¥'
                | '₩'
                | '￦'
        )
        || ('㎀'..='㏿').contains(&ch)
}

fn is_hangul(ch: char) -> bool {
    ('가'..='힣').contains(&ch)
}

const PARTICLES: &[&str] = &[
    "이", "가", "은", "는", "을", "를", "의", "에", "으", "로", "와", "과", "입", "인", "도", "만",
    "까", "부", "보", "씩", "당", "정", "쯤", "중", "짜", "대비", "였", "임", "으로",
];

/// Whether `rest` can follow a finished Korean word: a particle, or no Hangul at all.
pub(super) fn ends_korean_word(rest: &str) -> bool {
    !rest.starts_with(is_hangul) || PARTICLES.iter().any(|particle| rest.starts_with(particle))
}

fn symbol_at(text: &str) -> Option<(Unit, usize)> {
    if text.starts_with(is_hangul) {
        let ends: Vec<usize> = text
            .char_indices()
            .take_while(|(_, ch)| is_hangul(*ch))
            .map(|(at, ch)| at + ch.len_utf8())
            .take(6)
            .collect();
        return ends.iter().rev().find_map(|end| {
            let found = lookup(&text[..*end])?;
            ends_korean_word(&text[*end..]).then_some((found, *end))
        });
    }
    for special in ["%포인트", "%p", "%P"] {
        if text.starts_with(special) {
            return Some((lookup(special)?, special.len()));
        }
    }
    if text.starts_with(['%', '‰']) {
        let end = text.chars().next().map_or(0, char::len_utf8);
        return Some((lookup(&text[..end])?, end));
    }
    let end = text
        .find(|ch| !is_symbol_char(ch) || matches!(ch, '%' | '‰'))
        .unwrap_or(text.len());
    let found = lookup(text.get(..end).filter(|name| !name.is_empty())?)?;
    let digit_follows = text[end..].starts_with(|ch: char| ch.is_ascii_digit());
    (!digit_follows).then_some((found, end))
}

fn exponent_at(text: &str) -> (i8, usize) {
    for (mark, exponent) in [
        ("⁻¹", -1),
        ("⁻²", -2),
        ("⁻³", -3),
        ("²", 2),
        ("³", 3),
        ("⁴", 4),
    ] {
        if text.starts_with(mark) {
            return (exponent, mark.len());
        }
    }
    let Some(rest) = text.strip_prefix('^') else {
        return (1, 0);
    };
    let (sign, digits) = match rest.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, rest),
    };
    match digits.bytes().next() {
        Some(digit @ b'1'..=b'9') if !digits[1..].starts_with(|ch: char| ch.is_ascii_digit()) => {
            let length = text.len() - digits.len() + 1;
            (sign * i8::try_from(digit - b'0').unwrap_or(1), length)
        }
        _ => (1, 0),
    }
}

/// Reads the longest unit expression at the start of `text`, such as `kg·m/s²` or `원/kg`.
///
/// Returns the unit and the number of bytes read. Units joined by operators must have no spaces
/// between them, because a spaced `/` or `*` is an operator between two quantities.
pub fn parse_unit(text: &str) -> Option<(Unit, usize)> {
    let (mut result, mut at) = symbol_at(text)?;
    let (exponent, length) = exponent_at(&text[at..]);
    if length != 0 {
        result.factor = result.factor.pow(i32::from(exponent))?;
        result.dimension = result.dimension.power(exponent)?;
        result.offset = None;
        at += length;
    }
    while let Some(operator) = text[at..].chars().next() {
        let sign = match operator {
            '/' => -1,
            '·' | '⋅' | '*' => 1,
            _ => break,
        };
        let start = at + operator.len_utf8();
        let Some((next, length)) = symbol_at(&text[start..]) else {
            break;
        };
        let (exponent, exponent_length) = exponent_at(&text[start + length..]);
        let factor = next.factor.pow(i32::from(exponent))?;
        result.factor = if sign < 0 {
            result.factor.div(factor)?
        } else {
            result.factor.mul(factor)?
        };
        result.dimension = result
            .dimension
            .combine(&next.dimension.power(exponent)?, sign)?;
        result.offset = None;
        result.ambiguous |= next.ambiguous;
        at = start + length + exponent_length;
    }
    result.symbol = text[..at].to_string();
    Some((result, at))
}
