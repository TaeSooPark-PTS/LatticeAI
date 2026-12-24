use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct ContractDiff;

export_pack!(ContractDiff);

use contract_diff as lib;
use serde_json::json;
impl Pack for ContractDiff {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let mut warnings = Vec::new();
        if request.action == "clauses" {
            let bad = || PackError::invalid("invalid contract");
            let bytes = lattice_pack_sdk::read_all(
                host,
                request.blob("document").ok_or_else(bad)?,
                16000000,
            )?;
            let clauses = lib::parse(
                std::str::from_utf8(&bytes).map_err(|_| bad())?,
                &mut warnings,
            )
            .ok_or_else(bad)?;
            let empty = Default::default();
            let obligations=lib::compare(&empty,&clauses).into_iter().map(|d|json!({"clause":d.clause,"obligations":d.obligations,"reminder":match d.deadline{lib::Deadline::Undecided=>"Undecided",lib::Deadline::ProposeReminder(s)=>s}})).collect::<Vec<_>>();
            let mut out =
                Outcome::of(&json!({"result":{"notice":lib::NOTICE,"review":obligations}}))?;
            for row in obligations {
                if row["reminder"] != "Undecided" {
                    out.effects.push(lattice_pack_sdk::EffectRequest {
                        kind: "reminder.draft".into(),
                        summary: "기한 알림 초안 / Deadline reminder".into(),
                        payload: row,
                    })
                }
            }
            if !warnings.is_empty() {
                out.output["warnings"] = json!(warnings);
            }
            return Ok(out);
        }

        if request.action != "compare" {
            return Err(PackError::invalid("unknown action"));
        }
        let invalid = || PackError::invalid("invalid contract-diff input");
        let base =
            lattice_pack_sdk::read_all(host, request.blob("base").ok_or_else(invalid)?, 16000000)?;
        let base = std::str::from_utf8(&base).map_err(|_| invalid())?;
        let draft =
            lattice_pack_sdk::read_all(host, request.blob("draft").ok_or_else(invalid)?, 16000000)?;
        let draft = std::str::from_utf8(&draft).map_err(|_| invalid())?;
        let a = lib::parse(base, &mut warnings).ok_or_else(invalid)?;
        let b = lib::parse(draft, &mut warnings).ok_or_else(invalid)?;
        let changes=lib::compare(&a,&b).iter().map(|d|json!({"clause":d.clause,"before":d.before,"after":d.after,"obligations":d.obligations,"notice":lib::NOTICE,"deadline":match d.deadline{lib::Deadline::Undecided=>"Undecided",lib::Deadline::ProposeReminder(s)=>s}})).collect::<Vec<_>>();
        let mut out = json!({"result":changes});
        if !warnings.is_empty() {
            out["warnings"] = json!(warnings);
        }
        Ok(Outcome::json(out))
    }
}
