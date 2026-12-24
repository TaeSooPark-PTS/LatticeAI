//! What part of the data an action looks at.

use lattice_pack_sdk::{PackError, PackResult};
use serde::Deserialize;

use crate::clock::Clock;
use crate::model::{find, Any, Attributes, Origin};

/// A time as text, or as milliseconds since 1970.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum When {
    Millis(u64),
    Text(String),
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FilterInput {
    services: Vec<String>,
    from: Option<When>,
    to: Option<When>,
    attributes: Vec<Condition>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Condition {
    name: String,
    #[serde(default)]
    op: Op,
    #[serde(default)]
    value: serde_json::Value,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Op {
    #[default]
    Is,
    IsNot,
    Contains,
    Exists,
    Gt,
    Lt,
}

#[derive(Debug, Clone)]
pub struct Filter {
    pub services: Vec<String>,
    pub from: u64,
    pub to: u64,
    conditions: Vec<(Condition, String)>,
}

impl FilterInput {
    pub fn ready(&self, clock: Clock) -> PackResult<Filter> {
        let time = |when: &Option<When>, name: &str, other: u64| match when {
            None => Ok(other),
            Some(When::Millis(millis)) => Ok(millis.saturating_mul(1_000_000)),
            Some(When::Text(text)) => clock.whole(text).ok_or_else(|| {
                PackError::invalid("this is not a time such as 2026-01-31T09:00:00")
                    .at(format!("/filter/{name}"))
            }),
        };
        let filter = Filter {
            services: self.services.clone(),
            from: time(&self.from, "from", 0)?,
            to: time(&self.to, "to", u64::MAX)?,
            conditions: self
                .attributes
                .iter()
                .map(|condition| {
                    let value = Any::from(condition.value.clone()).to_string();
                    (condition.clone(), value)
                })
                .collect(),
        };
        if filter.from >= filter.to {
            return Err(PackError::invalid("`from` has to be before `to`").at("/filter/from"));
        }
        Ok(filter)
    }
}

impl Filter {
    pub fn in_time(&self, time: u64) -> bool {
        (self.from..self.to).contains(&time)
    }

    pub fn service(&self, origin: &Origin) -> bool {
        self.services.is_empty() || self.services.iter().any(|name| name == origin.service())
    }

    /// True when the service and all attributes fit.
    pub fn fits(&self, origin: &Origin, attributes: &Attributes) -> bool {
        self.service(origin)
            && self.conditions.iter().all(|(condition, wanted)| {
                let names = [condition.name.as_str()];
                let value = find(attributes, &names)
                    .or_else(|| find(&origin.resource, &names))
                    .or_else(|| find(&origin.scope.attributes, &names));
                condition.op.holds(value, wanted)
            })
    }
}

impl Op {
    fn holds(self, value: Option<&Any>, wanted: &str) -> bool {
        let Some(value) = value else {
            return matches!(self, Self::IsNot);
        };
        let text = value.to_string();
        let numbers = || Some((text.parse::<f64>().ok()?, wanted.parse::<f64>().ok()?));
        match self {
            Self::Is => text == wanted,
            Self::IsNot => text != wanted,
            Self::Contains => text.to_lowercase().contains(&wanted.to_lowercase()),
            Self::Exists => true,
            Self::Gt => numbers().is_some_and(|(value, wanted)| value > wanted),
            Self::Lt => numbers().is_some_and(|(value, wanted)| value < wanted),
        }
    }
}
