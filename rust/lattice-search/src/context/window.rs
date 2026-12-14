use super::*;

pub fn approx_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

#[derive(Debug, Clone)]
pub(super) struct Section {
    pub(super) name: &'static str,
    pub(super) source: &'static str,
    pub(super) content: String,
    pub(super) provenance: Vec<Value>,
    pub(super) truncated: bool,
}

impl Section {
    pub(super) fn approx_tokens(&self) -> usize {
        approx_tokens(&self.content)
    }

    pub(super) fn measured(&self, density_aware: bool) -> usize {
        if density_aware {
            estimate_tokens(&self.content)
        } else {
            self.approx_tokens()
        }
    }

    pub(super) fn as_trace(&self, density_aware: bool) -> Value {
        let mut trace = Map::new();
        trace.insert("name".into(), Value::String(self.name.to_string()));
        trace.insert("source".into(), Value::String(self.source.to_string()));
        trace.insert(
            "approx_tokens".into(),
            Value::from(self.measured(density_aware)),
        );
        trace.insert("truncated".into(), Value::Bool(self.truncated));
        trace.insert("provenance".into(), Value::Array(self.provenance.clone()));
        Value::Object(trace)
    }
}

pub(super) fn apply_budget_with(sections: &mut [Section], budget: i64, density_aware: bool) {
    let budget = budget.max(1) as usize;
    let mut used = 0usize;
    for section in sections.iter_mut() {
        let remaining = budget.saturating_sub(used);
        if remaining == 0 {
            section.content = String::new();
            section.truncated = true;
            continue;
        }
        if section.measured(density_aware) > remaining {
            section.content = if density_aware {
                truncate_to_tokens(&section.content, remaining)
            } else {
                truncate_chars(&section.content, remaining * 4)
            };
            section.truncated = true;
        }
        used += section.measured(density_aware);
    }
}

pub(super) fn assembled_text(sections: &[Section]) -> String {
    sections
        .iter()
        .filter(|section| !section.content.trim().is_empty())
        .map(|section| format!("[{}]\n{}", section.name, section.content.trim()))
        .collect::<Vec<_>>()
        .join("\n\n")
}
