//! Repeatable steps that name what they act on instead of where it was.
//!
//! A [`SemanticMacro`] never holds a coordinate, a lease or an approval. Each
//! run looks at the window again, finds the one element that fits, and asks
//! for every step anew. A step that fits several elements, or none, stops.

use std::collections::{BTreeMap, BTreeSet};

use lattice_harness_api::computer::PostCondition;
use serde::{Deserialize, Serialize};

use crate::grab::sensitive_app;
use crate::outline::{Part, ScreenOutline, SeenElement};
use crate::screen::{ScreenSlots, TextRegion, TextSource};

pub const MAX_STEPS: usize = 32;
pub const MAX_PARAMETERS: usize = 16;
const MAX_NAME: usize = 80;
const MAX_TEXT: usize = 2_000;
const HIDDEN: &str = "[hidden ";

/// What a step acts on, described by what the application calls it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticTarget {
    pub app: String,
    pub role: String,
    pub label: String,
    /// The named part of the window it lies in, if that is needed to tell it
    /// from its likes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Part>,
}

/// What a step does with its target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MacroAct {
    Press,
    Write {
        text: String,
    },
    /// Keys for the element, which has to have the focus.
    Keys {
        chord: Vec<String>,
    },
    Scroll {
        #[serde(default)]
        dx: i32,
        dy: i32,
    },
}

/// What has to be true after a step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MacroCheck {
    /// The place of the target looks different.
    #[default]
    Changed,
    Exists {
        role: String,
        label: String,
    },
    Title {
        contains: String,
    },
    App {
        bundle_id: String,
    },
    Value {
        equals: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacroStep {
    pub target: SemanticTarget,
    pub act: MacroAct,
    #[serde(default)]
    pub after: MacroCheck,
}

/// Steps with places for what differs between runs, written `{{name}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticMacro {
    pub name: String,
    #[serde(default)]
    pub parameters: Vec<String>,
    pub steps: Vec<MacroStep>,
}

/// Why a macro is not usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacroError {
    Name,
    Steps,
    /// Not declared, repeated, or with an unusable name.
    Parameter(String),
    /// Without a usable value in this run.
    Value(String),
    Target(usize),
    /// Would touch an application that never takes automated input.
    OffLimits(usize),
    Secret(usize),
    Text(usize),
}

impl std::fmt::Display for MacroError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Name => write!(f, "a macro needs a name of at most {MAX_NAME} characters"),
            Self::Steps => write!(f, "a macro has between one and {MAX_STEPS} steps"),
            Self::Parameter(name) => {
                write!(
                    f,
                    "the parameter {name:?} is not declared, repeated or unusable"
                )
            }
            Self::Value(name) => write!(f, "the parameter {name:?} has no usable value"),
            Self::Target(at) => write!(f, "step {at} does not say what it acts on"),
            Self::OffLimits(at) => write!(
                f,
                "step {at} would touch an application that never takes automated input"
            ),
            Self::Secret(at) => write!(f, "step {at} holds something that looks like a secret"),
            Self::Text(at) => write!(f, "step {at} is empty or too long"),
        }
    }
}

impl std::error::Error for MacroError {}

/// What the present window has for a target.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution<'a> {
    One(&'a SeenElement),
    Missing,
    Several(Vec<&'a SeenElement>),
}

/// A label without differences that nobody sees.
pub fn fold_label(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl SemanticTarget {
    fn fits(&self, element: &SeenElement) -> bool {
        element.role == self.role && fold_label(&element.label) == fold_label(&self.label)
    }

    /// Finds the element among those that can be used now.
    pub fn resolve<'a>(&self, outline: &'a ScreenOutline) -> Resolution<'a> {
        if outline.app != self.app {
            return Resolution::Missing;
        }
        let mut found: Vec<&SeenElement> = outline
            .elements
            .iter()
            .filter(|element| self.fits(element))
            .collect();
        if let Some(part) = &self.within {
            found.retain(|element| {
                element.within.as_ref().is_some_and(|within| {
                    within.role == part.role && fold_label(&within.label) == fold_label(&part.label)
                })
            });
        }
        match found[..] {
            [] => Resolution::Missing,
            [only] => Resolution::One(only),
            _ => Resolution::Several(found),
        }
    }

    /// Describes `element` so that only it fits. Nothing is returned for one
    /// that cannot be told from its likes or has no name of its own.
    pub fn describe(outline: &ScreenOutline, element: &SeenElement) -> Option<Self> {
        if element.label.is_empty() || element.label.contains(HIDDEN) {
            return None;
        }
        let bare = Self {
            app: outline.app.clone(),
            role: element.role.clone(),
            label: element.label.clone(),
            within: None,
        };
        let placed = Self {
            within: element.within.clone(),
            ..bare.clone()
        };
        [bare, placed].into_iter().find(
            |target| matches!(target.resolve(outline), Resolution::One(one) if one.id == element.id),
        )
    }
}

fn names_in(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some((_, after)) = rest.split_once("{{") {
        let Some((name, left)) = after.split_once("}}") else {
            break;
        };
        names.push(name.trim());
        rest = left;
    }
    names
}

fn fill(text: &str, values: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("{{") {
        out.push_str(before);
        match after.split_once("}}") {
            Some((name, left)) => {
                out.push_str(values.get(name.trim()).map_or("", String::as_str));
                rest = left;
            }
            None => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 40
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn holds_secret(text: &str) -> bool {
    let region = TextRegion {
        text: text.to_string(),
        frame: lattice_harness_api::computer::LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        window: 0,
        source: TextSource::Accessibility,
        secure: false,
    };
    text.contains(HIDDEN) || !ScreenSlots::scan(&[region]).masks().is_empty()
}

impl MacroStep {
    fn texts_mut(&mut self) -> Vec<&mut String> {
        let mut texts = vec![&mut self.target.label];
        if let Some(part) = &mut self.target.within {
            texts.push(&mut part.label);
        }
        if let MacroAct::Write { text } = &mut self.act {
            texts.push(text);
        }
        match &mut self.after {
            MacroCheck::Changed | MacroCheck::App { .. } => {}
            MacroCheck::Exists { label, .. } => texts.push(label),
            MacroCheck::Title { contains } => texts.push(contains),
            MacroCheck::Value { equals } => texts.push(equals),
        }
        texts
    }

    fn texts(&self) -> Vec<String> {
        let mut own = self.clone();
        own.texts_mut().into_iter().map(std::mem::take).collect()
    }

    fn check(&self, at: usize) -> Result<(), MacroError> {
        let target = &self.target;
        if [&target.app, &target.role, &target.label]
            .iter()
            .any(|part| part.trim().is_empty())
        {
            return Err(MacroError::Target(at));
        }
        let next = match &self.after {
            MacroCheck::App { bundle_id } => Some(bundle_id),
            _ => None,
        };
        if sensitive_app(&target.app) || next.is_some_and(|app| sensitive_app(app)) {
            return Err(MacroError::OffLimits(at));
        }
        let empty = match &self.act {
            MacroAct::Press => false,
            MacroAct::Write { text } => text.is_empty(),
            MacroAct::Keys { chord } => {
                chord.is_empty() || chord.len() > 5 || chord.iter().any(|key| key.trim().is_empty())
            }
            MacroAct::Scroll { dx, dy } => (*dx, *dy) == (0, 0),
        };
        let texts = self.texts();
        if empty || texts.iter().any(|text| text.chars().count() > MAX_TEXT) {
            return Err(MacroError::Text(at));
        }
        if texts.iter().any(|text| holds_secret(text)) {
            return Err(MacroError::Secret(at));
        }
        Ok(())
    }

    /// The condition the control process checks after the step on `element`.
    pub fn post(&self, element: &SeenElement) -> PostCondition {
        match self.after.clone() {
            MacroCheck::Changed => PostCondition::ScreenChanged {
                region: element.frame,
            },
            MacroCheck::Exists { role, label } => PostCondition::ElementExists { role, label },
            MacroCheck::Title { contains } => PostCondition::WindowTitleContains { text: contains },
            MacroCheck::App { bundle_id } => PostCondition::AppFrontmost { bundle_id },
            MacroCheck::Value { equals } => PostCondition::ElementValue {
                element_id: element.id.clone(),
                equals,
            },
        }
    }
}

impl SemanticMacro {
    /// Refuses a macro that is unclear, too long, off limits or keeps a secret.
    pub fn validate(&self) -> Result<(), MacroError> {
        if self.name.trim().is_empty() || self.name.chars().count() > MAX_NAME {
            return Err(MacroError::Name);
        }
        if self.steps.is_empty() || self.steps.len() > MAX_STEPS {
            return Err(MacroError::Steps);
        }
        let mut declared = BTreeSet::new();
        for name in &self.parameters {
            if !is_name(name) || !declared.insert(name.as_str()) || declared.len() > MAX_PARAMETERS
            {
                return Err(MacroError::Parameter(name.clone()));
            }
        }
        for (at, step) in self.steps.iter().enumerate() {
            step.check(at + 1)?;
            for text in step.texts() {
                if let Some(name) = names_in(&text)
                    .into_iter()
                    .find(|name| !declared.contains(name))
                {
                    return Err(MacroError::Parameter(name.to_string()));
                }
            }
        }
        Ok(())
    }

    /// Puts the values of this run into the steps. The result is validated
    /// again, so a value cannot bring in what the macro itself may not hold.
    pub fn bind(&self, values: &BTreeMap<String, String>) -> Result<Vec<MacroStep>, MacroError> {
        self.validate()?;
        for name in &self.parameters {
            let usable = values.get(name).is_some_and(|value| {
                !value.trim().is_empty()
                    && value.chars().count() <= MAX_TEXT
                    && !value.chars().any(char::is_control)
            });
            if !usable {
                return Err(MacroError::Value(name.clone()));
            }
        }
        let mut steps = self.steps.clone();
        for (at, step) in steps.iter_mut().enumerate() {
            for text in step.texts_mut() {
                *text = fill(text, values);
            }
            step.check(at + 1)?;
        }
        Ok(steps)
    }

    /// Makes a macro of steps that were done once. What was typed becomes a
    /// parameter and is not kept.
    pub fn recorded(name: &str, mut steps: Vec<MacroStep>) -> Result<Self, MacroError> {
        let mut parameters: Vec<String> = Vec::new();
        for step in &mut steps {
            let MacroAct::Write { text } = &mut step.act else {
                continue;
            };
            let stem: String = step
                .target
                .label
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '_' })
                .take(30)
                .collect();
            let stem = stem.trim_matches('_').to_lowercase();
            let stem = if stem.is_empty() { "text".into() } else { stem };
            let mut own = stem.clone();
            let mut number = 2;
            while parameters.contains(&own) {
                own = format!("{stem}_{number}");
                number += 1;
            }
            *text = format!("{{{{{own}}}}}");
            step.after = match std::mem::take(&mut step.after) {
                MacroCheck::Value { .. } => MacroCheck::Value {
                    equals: text.clone(),
                },
                other => other,
            };
            parameters.push(own);
        }
        let made = Self {
            name: name.trim().to_string(),
            parameters,
            steps,
        };
        made.validate()?;
        Ok(made)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outline::tests::{element, outline};

    fn target(role: &str, label: &str) -> SemanticTarget {
        SemanticTarget {
            app: "com.example.notes".into(),
            role: role.into(),
            label: label.into(),
            within: None,
        }
    }

    fn write(label: &str, text: &str) -> MacroStep {
        MacroStep {
            target: target("AXTextField", label),
            act: MacroAct::Write { text: text.into() },
            after: MacroCheck::Value {
                equals: text.into(),
            },
        }
    }

    fn a_macro(steps: Vec<MacroStep>, parameters: &[&str]) -> SemanticMacro {
        SemanticMacro {
            name: "Weekly note".into(),
            parameters: parameters.iter().map(|p| (*p).to_string()).collect(),
            steps,
        }
    }

    #[test]
    fn the_same_element_is_found_after_everything_moved() {
        let before = outline(vec![
            element("1", "AXButton", "Save", 10.0, 10.0),
            element("2", "AXTextField", "Title", 10.0, 50.0),
        ]);
        let saved = SemanticTarget::describe(&before, &before.elements[0]).expect("described");
        assert_eq!(saved, target("AXButton", "Save"));
        let after = outline(vec![
            element("9", "AXTextField", "Title", 700.0, 500.0),
            element("8", "AXButton", " save ", 600.0, 700.0),
        ]);
        assert!(matches!(saved.resolve(&after), Resolution::One(e) if e.id == "8"));
    }

    #[test]
    fn likes_are_told_apart_by_their_part_or_not_at_all() {
        let mut left = element("left", "AXGroup", "Draft", 0.0, 0.0);
        left.children = vec!["a".into()];
        let mut right = element("right", "AXGroup", "Sent", 400.0, 0.0);
        right.children = vec!["b".into()];
        let seen = outline(vec![
            left,
            right,
            element("a", "AXCheckBox", "Done", 0.0, 30.0),
            element("b", "AXCheckBox", "Done", 400.0, 30.0),
            element("c", "AXCheckBox", "Star", 0.0, 60.0),
            element("d", "AXCheckBox", "Star", 0.0, 90.0),
        ]);
        let find = |id: &str| seen.elements.iter().find(|e| e.id == id).expect("seen");
        let placed = SemanticTarget::describe(&seen, find("b")).expect("described");
        assert_eq!(
            placed.within.as_ref().map(|p| p.label.as_str()),
            Some("Sent")
        );
        assert!(SemanticTarget::describe(&seen, find("c")).is_none());
        let both = target("AXCheckBox", "Star");
        assert!(matches!(both.resolve(&seen), Resolution::Several(e) if e.len() == 2));
        assert_eq!(
            target("AXCheckBox", "Gone").resolve(&seen),
            Resolution::Missing
        );
        let elsewhere = SemanticTarget {
            app: "com.example.mail".into(),
            ..placed
        };
        assert_eq!(elsewhere.resolve(&seen), Resolution::Missing);
    }

    #[test]
    fn values_fill_the_places_and_are_checked_again() {
        let made = a_macro(vec![write("Title", "Report {{week}}")], &["week"]);
        let values = |value: &str| BTreeMap::from([("week".to_string(), value.to_string())]);
        let steps = made.bind(&values("52")).expect("bound");
        assert_eq!(
            steps[0].act,
            MacroAct::Write {
                text: "Report 52".into()
            }
        );
        let element = &outline(vec![element("t", "AXTextField", "Title", 0.0, 0.0)]).elements[0];
        assert_eq!(
            steps[0].post(element),
            PostCondition::ElementValue {
                element_id: "t".into(),
                equals: "Report 52".into()
            }
        );
        for bad in ["", "  ", "a\nb"] {
            assert_eq!(
                made.bind(&values(bad)),
                Err(MacroError::Value("week".into()))
            );
        }
        assert_eq!(
            made.bind(&values("4111 1111 1111 1111")),
            Err(MacroError::Secret(1))
        );
        assert_eq!(
            made.bind(&BTreeMap::new()),
            Err(MacroError::Value("week".into()))
        );
        assert_eq!(
            made.bind(&values("{{week}}")).expect("bound")[0].act,
            MacroAct::Write {
                text: "Report {{week}}".into()
            }
        );
    }

    #[test]
    fn unusable_macros_are_refused() {
        let press = |app: &str| MacroStep {
            target: SemanticTarget {
                app: app.into(),
                ..target("AXButton", "OK")
            },
            act: MacroAct::Press,
            after: MacroCheck::Changed,
        };
        assert_eq!(a_macro(vec![], &[]).validate(), Err(MacroError::Steps));
        assert_eq!(
            a_macro(vec![press("com.agilebits.1password")], &[]).validate(),
            Err(MacroError::OffLimits(1))
        );
        assert_eq!(
            a_macro(vec![write("Title", "{{gone}}")], &[]).validate(),
            Err(MacroError::Parameter("gone".into()))
        );
        assert_eq!(
            a_macro(vec![write("Title", "x")], &["a", "a"]).validate(),
            Err(MacroError::Parameter("a".into()))
        );
        assert_eq!(
            a_macro(vec![write("", "x")], &[]).validate(),
            Err(MacroError::Target(1))
        );
        let mut many = a_macro(vec![press("com.example.notes"); MAX_STEPS + 1], &[]);
        assert_eq!(many.validate(), Err(MacroError::Steps));
        many.steps.truncate(1);
        assert_eq!(many.validate(), Ok(()));
        many.name = " ".into();
        assert_eq!(many.validate(), Err(MacroError::Name));
        let written = serde_json::json!({
            "name": "x", "steps": [{
                "target": {"app": "a", "role": "AXButton", "label": "OK", "x": 3},
                "act": {"kind": "press"}
            }]
        });
        assert!(serde_json::from_value::<SemanticMacro>(written).is_err());
    }

    #[test]
    fn typed_text_becomes_a_parameter_and_is_not_kept() {
        let made = SemanticMacro::recorded(
            " Note ",
            vec![write("Title", "my private words"), write("Title", "more")],
        )
        .expect("recorded");
        assert_eq!(made.parameters, ["title", "title_2"]);
        let written = serde_json::to_string(&made).expect("json");
        assert!(!written.contains("private"), "{written}");
        let values = BTreeMap::from([
            ("title".to_string(), "one".to_string()),
            ("title_2".to_string(), "two".to_string()),
        ]);
        let steps = made.bind(&values).expect("bound");
        assert_eq!(steps[1], write("Title", "two"));
    }
}
