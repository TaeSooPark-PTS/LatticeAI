use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct ResearchCitations;

export_pack!(ResearchCitations);

use research_citations as lib;
use serde_json::json;
impl Pack for ResearchCitations {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if matches!(request.action.as_str(), "network" | "compare") {
            let bad = || PackError::invalid("invalid citation data");
            let blob =
                host.document_open(request.input["document"].as_str().ok_or_else(bad)?, "text")?;
            let data = lattice_pack_sdk::read_all(host, &blob, 16000000)?;
            let text = std::str::from_utf8(&data).map_err(|_| bad())?;
            let mut catalog = std::collections::BTreeMap::new();
            let mut warnings = vec![];
            for (index, part) in text.split("\n@").enumerate() {
                let item = if index == 0 {
                    part.to_owned()
                } else {
                    format!("@{part}")
                };
                if let Some(entries) = lib::bibliography(&item) {
                    catalog.extend(entries)
                } else {
                    warnings.push(json!({"index":index,"reason":"invalid bibliography entry"}))
                }
            }
            if catalog.is_empty() {
                return Err(bad());
            }
            let mut out = if request.action == "network" {
                let mut links = vec![];
                for (index, v) in request.input["links"]
                    .as_array()
                    .ok_or_else(bad)?
                    .iter()
                    .enumerate()
                {
                    if let Some(pair) = v[0]
                        .as_str()
                        .zip(v[1].as_str())
                        .filter(|(a, b)| catalog.contains_key(*a) && catalog.contains_key(*b))
                    {
                        links.push(pair)
                    } else {
                        warnings.push(json!({"index":index,"reason":"unknown citation"}))
                    }
                }
                json!({"result":{"catalog":catalog,"edges":lib::edges(&catalog,&links)}})
            } else {
                let mut rows = vec![];
                let mut table = vec![];
                for (index, v) in request.input["rows"]
                    .as_array()
                    .ok_or_else(bad)?
                    .iter()
                    .enumerate()
                {
                    let parse = || {
                        Some(lib::Finding {
                            paper: v["paper"].as_str()?,
                            method: v["method"].as_str()?,
                            sample: v["sample"].as_str()?,
                            positive: v["positive"].as_bool()?,
                            page: u32::try_from(v["page"].as_u64()?).ok()?,
                            bbox: serde_json::from_value(v["bbox"].clone()).ok()?,
                        })
                    };
                    if let Some(row) = parse().filter(|r| {
                        catalog.contains_key(r.paper)
                            && r.bbox[0] < r.bbox[2]
                            && r.bbox[1] < r.bbox[3]
                    }) {
                        rows.push(row);
                        table.push(v)
                    } else {
                        warnings.push(json!({"index":index,"reason":"invalid finding"}))
                    }
                }
                let pairs = lib::contradictions(&catalog, &rows)
                    .iter()
                    .map(|(a, b)| (a.paper, b.paper))
                    .collect::<Vec<_>>();
                json!({"result":{"catalog":catalog,"table":table,"contradictions":pairs}})
            };
            if !warnings.is_empty() {
                out["warnings"] = json!(warnings)
            }
            return Outcome::of(&out);
        }

        if request.action != "parse" {
            return Err(PackError::invalid("unknown action"));
        }
        let invalid = || PackError::invalid("invalid research-citations input");
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let document = std::str::from_utf8(&document).map_err(|_| invalid())?;
        if let Some(paper) = paper(document) {
            return Outcome::of(&json!({"result":paper}));
        }
        if let Some(records) = lib::records(document) {
            return Outcome::of(&json!({"result":records}));
        }
        let mut records = std::collections::BTreeMap::new();
        let mut warnings = vec![];
        for (index, part) in document.split("\n@").enumerate() {
            let entry = if index == 0 {
                part.to_string()
            } else {
                format!("@{part}")
            };
            if let Some(rows) =
                lib::records(&entry).filter(|rows| rows.keys().all(|k| !records.contains_key(k)))
            {
                records.extend(rows)
            } else {
                warnings.push(json!({"index":index,"reason":"invalid or duplicate entry"}))
            }
        }
        if records.is_empty() {
            return Err(invalid());
        }
        Outcome::of(&json!({"result":records,"warnings":warnings}))
    }
}

fn paper(text: &str) -> Option<serde_json::Value> {
    let mut lines = text.lines().map(str::trim).filter(|s| !s.is_empty());
    let title = lines.next()?;
    let mut sections = vec![];
    let mut refs = vec![];
    let mut abstract_text = vec![];
    let mut heading = None;
    let mut body = vec![];
    let mut references = false;
    let mut started = false;
    for line in lines {
        let lower = line.to_lowercase();
        let label = lower.trim_end_matches([':', '：']);
        if !started {
            if let Some((key, body)) = line.split_once([':', '：']) {
                if matches!(
                    key.trim().to_lowercase().as_str(),
                    "abstract" | "초록" | "요약"
                ) {
                    started = true;
                    if !body.trim().is_empty() {
                        abstract_text.push(body.trim())
                    }
                    continue;
                }
            }
        }
        if matches!(label, "abstract" | "초록" | "요약") {
            started = true;
            continue;
        }
        if references {
            refs.push(line);
            continue;
        }
        if !started {
            continue;
        }
        if matches!(
            label,
            "references" | "bibliography" | "참고문헌" | "참고 문헌"
        ) {
            references = true;
            continue;
        }
        if matches!(
            label,
            "introduction"
                | "methods"
                | "results"
                | "discussion"
                | "conclusion"
                | "서론"
                | "연구 방법"
                | "결과"
                | "결론"
        ) || line.split_once(' ').is_some_and(|(n, _)| {
            n.strip_suffix('.').is_some_and(|roman| {
                !roman.is_empty() && roman.bytes().all(|b| b"IVXLCDM".contains(&b))
            }) || n
                .trim_end_matches('.')
                .split('.')
                .all(|v| v.parse::<u16>().is_ok())
        }) {
            if let Some(h) = heading.replace(line) {
                sections.push(json!({"heading":h,"body":body.join("\n")}));
                body.clear()
            }
        } else if heading.is_some() {
            body.push(line)
        } else {
            abstract_text.push(line)
        }
    }
    if let Some(h) = heading {
        sections.push(json!({"heading":h,"body":body.join("\n")}))
    }
    (!abstract_text.is_empty()).then(||json!({"title":title,"abstract":abstract_text.join("\n"),"sections":sections,"references":refs}))
}
