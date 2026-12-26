use std::fmt;

/// Number of measured base dimensions.
pub const BASES: usize = 9;
const BASE_SYMBOLS: [&str; BASES] = ["m", "kg", "s", "A", "K", "mol", "cd", "bit", "turn"];

/// Exponents of the base dimensions, plus named ones such as currencies and counters.
///
/// Each currency and each counter is its own dimension, so won cannot be added to dollars.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Dimension {
    base: [i8; BASES],
    named: Vec<(NamedBase, i8)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NamedBase {
    Currency(&'static str),
    Counter(&'static str),
    PercentagePoint,
    CalendarMonth,
}

impl NamedBase {
    fn symbol(self) -> &'static str {
        match self {
            Self::Currency(name) | Self::Counter(name) => name,
            Self::PercentagePoint => "%p",
            Self::CalendarMonth => "month",
        }
    }
}

impl Dimension {
    pub fn measured(base: [i8; BASES]) -> Self {
        Self {
            base,
            named: Vec::new(),
        }
    }

    pub fn named(name: NamedBase) -> Self {
        Self {
            base: [0; BASES],
            named: vec![(name, 1)],
        }
    }

    pub fn is_dimensionless(&self) -> bool {
        self.named.is_empty() && self.base.iter().all(|exponent| *exponent == 0)
    }

    pub fn combine(&self, other: &Self, sign: i8) -> Option<Self> {
        let mut base = self.base;
        for (left, right) in base.iter_mut().zip(other.base) {
            *left = left.checked_add(right.checked_mul(sign)?)?;
        }
        let mut named = self.named.clone();
        for (name, exponent) in &other.named {
            let exponent = exponent.checked_mul(sign)?;
            match named.iter_mut().find(|(known, _)| known == name) {
                Some((_, known)) => *known = known.checked_add(exponent)?,
                None => named.push((*name, exponent)),
            }
        }
        named.retain(|(_, exponent)| *exponent != 0);
        named.sort_unstable();
        Some(Self { base, named })
    }

    pub fn power(&self, exponent: i8) -> Option<Self> {
        let mut result = Self::default();
        for _ in 0..exponent.unsigned_abs() {
            result = result.combine(self, exponent.signum())?;
        }
        Some(result)
    }

    pub fn has_calendar_month(&self) -> bool {
        self.named
            .iter()
            .any(|(name, _)| matches!(name, NamedBase::CalendarMonth))
    }

    /// Whether this counts money or things rather than measuring them.
    pub fn is_countable(&self) -> bool {
        self.named
            .iter()
            .any(|(name, _)| matches!(name, NamedBase::Currency(_) | NamedBase::Counter(_)))
    }

    fn has_counter(&self) -> bool {
        self.named
            .iter()
            .any(|(name, _)| matches!(name, NamedBase::Counter(_)))
    }

    fn without_counters(&self) -> Self {
        let mut result = self.clone();
        result
            .named
            .retain(|(name, _)| !matches!(name, NamedBase::Counter(_)));
        result
    }

    /// Whether this is a span of time, to any power.
    fn is_time(&self) -> bool {
        const SECOND: usize = 2;
        self.named.is_empty()
            && self.base[SECOND] != 0
            && self
                .base
                .iter()
                .enumerate()
                .all(|(index, exponent)| index == SECOND || *exponent == 0)
    }

    fn shares_a_base(&self, other: &Self) -> bool {
        self.base
            .iter()
            .zip(other.base)
            .any(|(left, right)| *left != 0 && right != 0)
            || self
                .named
                .iter()
                .any(|(name, _)| other.named.iter().any(|(known, _)| known == name))
    }

    /// Whether `self`, the product of `factors`, is `stated` with a "per" left out of the text.
    ///
    /// `10,000원 × 8시간 = 80,000원` means won per hour, and `100 km ÷ 50 km = 2시간` divides by
    /// kilometres per hour. Only prices, counts and rates over time are written this way.
    pub fn leaves_out_a_rate(&self, factors: &[Self], stated: &Self) -> bool {
        if factors.len() < 2 || stated.is_dimensionless() {
            return false;
        }
        if self.is_dimensionless() {
            return stated.is_time();
        }
        let stated = stated.without_counters();
        let Some(extra) = self.without_counters().combine(&stated, -1) else {
            return false;
        };
        !extra.is_dimensionless()
            && !stated.is_dimensionless()
            && !extra.shares_a_base(&stated)
            && (stated.is_countable() || extra.is_time())
            && factors
                .iter()
                .any(|factor| factor.without_counters() == stated)
    }

    /// Whether two results may be compared.
    ///
    /// A counter may be left out on one side, as in `3개 × 1,000원 = 3,000원`. Two different
    /// counters never match.
    pub fn comparable(&self, other: &Self) -> bool {
        self == other
            || (self.has_counter() != other.has_counter()
                && self.without_counters() == other.without_counters())
    }
}

impl fmt::Display for Dimension {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        let measured = BASE_SYMBOLS.iter().copied().zip(self.base);
        let named = self
            .named
            .iter()
            .map(|(name, exponent)| (name.symbol(), *exponent));
        for (symbol, exponent) in measured.chain(named).filter(|(_, exponent)| *exponent != 0) {
            if !first {
                formatter.write_str("·")?;
            }
            first = false;
            formatter.write_str(symbol)?;
            if exponent != 1 {
                write!(formatter, "^{exponent}")?;
            }
        }
        if first {
            formatter.write_str("1")?;
        }
        Ok(())
    }
}
