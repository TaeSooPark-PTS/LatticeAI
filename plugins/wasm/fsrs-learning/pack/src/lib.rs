use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct FsrsLearning;

export_pack!(FsrsLearning);

use fsrs_learning as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    history: Vec<(u32, u8)>,
    retention: f64,
}
impl Pack for FsrsLearning {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let bad = || PackError::invalid("invalid card or review");
        let field = |name: &str| {
            request.input[name]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(bad)
        };
        let put = |key: String, v: &serde_json::Value, version: u64| {
            host.store_apply(&[lattice_pack_sdk::StoreOp::Put {
                key,
                value: lattice_pack_sdk::Bytes(serde_json::to_vec(v).map_err(|_| bad())?),
                expected: Some(version),
            }])
        };
        if request.action == "gap" {
            let node = host.graph_node(field("id")?)?;
            let d = lib::draft(
                &node.title,
                node.properties["correction"].as_str().ok_or_else(bad)?,
                &node.id,
            )
            .ok_or_else(bad)?;
            return Outcome::of(
                &json!({"result":{"question":d.question,"answer":d.answer,"evidence":d.evidence}}),
            );
        }
        if matches!(request.action.as_str(), "draft" | "approve") {
            let source = host.graph_node(field("evidence")?)?;
            let draft = lib::draft(field("gap")?, field("answer")?, &source.id).ok_or_else(bad)?;
            let result =
                json!({"question":draft.question,"answer":draft.answer,"evidence":draft.evidence});
            if request.action == "approve" {
                draft
                    .approve(field("owner")?, field("actor")?)
                    .ok_or_else(bad)?;
                put(
                    format!("card/{}", field("id")?),
                    &json!({"draft":result,"history":[]}),
                    0,
                )?;
            }
            return Outcome::of(&json!({"result":result}));
        }
        if request.action == "review" {
            #[derive(Deserialize)]
            struct Grade {
                day: u32,
                grade: u8,
                retention: f64,
            }
            let Grade {
                day,
                grade,
                retention,
            } = input(request)?;
            let row = host
                .store_get(&format!("card/{}", field("id")?))?
                .ok_or_else(bad)?;
            let mut data: serde_json::Value =
                serde_json::from_slice(&row.value.0).map_err(|_| bad())?;
            let history = data["history"].as_array_mut().ok_or_else(bad)?;
            history.push(json!([day, grade]));
            let reviews = serde_json::from_value::<Vec<(u32, u8)>>(json!(history))
                .map_err(|_| bad())?
                .into_iter()
                .map(|(day, grade)| lib::Review { day, grade })
                .collect::<Vec<_>>();
            let schedule = lib::schedule(&reviews, retention).ok_or_else(bad)?;
            put(row.key, &data, row.version)?;
            return Outcome::of(&json!({"result":{"due":schedule.due,"count":reviews.len()}}));
        }

        if request.action != "schedule" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { history, retention } = input(request)?;
        let invalid = || PackError::invalid("invalid fsrs-learning input");
        let rows = history
            .into_iter()
            .map(|(day, grade)| lib::Review { day, grade })
            .collect::<Vec<_>>();
        Outcome::of(&json!({"result":lib::schedule(&rows,retention).ok_or_else(invalid)?.due}))
    }
}

#[test]
fn consecutive_reviews() -> PackResult<()> {
    let host = lattice_pack_sdk::testing::MemoryHost::for_pack::<FsrsLearning>()?
        .record("card/1", br#"{"history":[]}"#);
    for day in 1..=2 {
        let out = host.run::<FsrsLearning>(
            "review",
            json!({"id":"1","day":day,"grade":3,"retention":0.9}),
        )?;
        assert_eq!(out.output["result"]["count"], day);
    }
    Ok(())
}
