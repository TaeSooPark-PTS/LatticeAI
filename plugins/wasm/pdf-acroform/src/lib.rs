use std::collections::BTreeMap;
pub enum Kind {
    Text,
    Email,
    Number,
    Checkbox,
    Signature,
}
pub struct Field<'a> {
    pub name: &'a str,
    pub required: bool,
    pub kind: Kind,
}
pub struct ChangeProposal<'a> {
    pub fields: BTreeMap<&'a str, (&'a str, &'a str)>,
    pub flatten: bool,
}
pub fn fill<'a>(
    schema: &[Field<'a>],
    values: &BTreeMap<&'a str, (&'a str, &'a str)>,
    flatten: bool,
) -> Result<ChangeProposal<'a>, &'a str> {
    let mut fields = BTreeMap::new();
    for f in schema {
        let Some(&(v, source)) = values.get(f.name) else {
            if f.required {
                return Err(f.name);
            }
            continue;
        };
        if source.trim().is_empty()
            || v.trim().is_empty()
            || !match f.kind {
                Kind::Text => true,
                Kind::Email => v.split_once('@').is_some_and(|(a, b)| {
                    !a.is_empty()
                        && b.contains('.')
                        && !b.contains('@')
                        && !v.contains(char::is_whitespace)
                }),
                Kind::Number => v.parse::<f64>().is_ok_and(f64::is_finite),
                Kind::Checkbox => matches!(v, "Yes" | "Off") && (!f.required || v == "Yes"),
                Kind::Signature => false,
            }
            || fields.insert(f.name, (v, source)).is_some()
        {
            return Err(f.name);
        }
    }
    if let Some(k) = values.keys().find(|k| !fields.contains_key(**k)) {
        return Err(k);
    }
    Ok(ChangeProposal { fields, flatten })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let f = [Field {
            name: "id",
            required: true,
            kind: Kind::Number,
        }];
        assert!(fill(&f, &BTreeMap::new(), false).is_err());
        assert!(
            fill(&f, &BTreeMap::from([("id", ("7", "p1"))]), true)
                .unwrap()
                .flatten
        );
    }
}
pub mod binary;
