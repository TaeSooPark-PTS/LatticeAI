use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct FinanceLedger;

export_pack!(FinanceLedger);

use finance_ledger as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    evidence: String,
    payment: String,
    currency: String,
    rows: Vec<(String, String)>,
}
impl Pack for FinanceLedger {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        type Ledger = std::collections::BTreeMap<String, Vec<(String, String, Vec<(String, i64)>)>>;
        let invalid = || PackError::invalid("invalid ledger request");
        let id = request.input["id"].as_str().unwrap_or_default();
        let mut version = 0;
        let mut ledger = Ledger::new();

        if request.action == "journal" {
            #[derive(Deserialize)]
            struct Manual {
                evidence: String,
                postings: Vec<(String, i64)>,
            }
            let Manual { evidence, postings } = lattice_pack_sdk::input(request)?;
            let lines = postings
                .iter()
                .map(|(account, v)| lib::Posting {
                    account: account.clone(),
                    signed_cents: *v,
                })
                .collect();
            lib::Entry::balanced(evidence, lines)
                .ok_or_else(|| PackError::invalid("unbalanced postings"))?;
            return Outcome::of(&json!({"result":postings}));
        }

        if request.action != "balance" {
            if let Some(row) = host.store_get("journal")? {
                version = row.version;
                ledger = serde_json::from_slice(&row.value.0).map_err(|_| invalid())?
            }
            match request.action.as_str() {
                "history" => {
                    return Outcome::of(&json!({"result":ledger.get(id).ok_or_else(invalid)?}))
                }
                "balances" => {
                    let mut sums = std::collections::BTreeMap::<String, i64>::new();
                    let currency = request.input["currency"]
                        .as_str()
                        .filter(|s| {
                            matches!(
                                *s,
                                "KRW"
                                    | "USD"
                                    | "JPY"
                                    | "EUR"
                                    | "VND"
                                    | "CLP"
                                    | "KWD"
                                    | "BHD"
                                    | "OMR"
                                    | "JOD"
                                    | "TND"
                                    | "GBP"
                                    | "CNY"
                                    | "CAD"
                                    | "CHF"
                                    | "AUD"
                                    | "INR"
                            )
                        })
                        .ok_or_else(invalid)?;
                    for history in ledger.values() {
                        let (_, unit, lines) = history.last().ok_or_else(invalid)?;
                        if unit == currency {
                            for (k, v) in lines {
                                let total = sums.entry(k.clone()).or_default();
                                *total = total.checked_add(*v).ok_or_else(invalid)?
                            }
                        }
                    }
                    return Outcome::of(&json!({"result":sums}));
                }
                "post"
                    if !id.trim().is_empty()
                        && request.input["revision"].as_u64()
                            == Some(ledger.get(id).map_or(0, Vec::len) as u64) => {}
                _ => return Err(invalid()),
            }
        }
        if !matches!(request.action.as_str(), "balance" | "post") {
            return Err(PackError::invalid("unknown action"));
        }
        let mut data = request.input.clone();
        if let Some(doc) = request.input["document"].as_str() {
            if data.get("rows").is_some() {
                return Err(invalid());
            }
            let blob = host.document_open(doc, "tables")?;
            data["rows"] =
                serde_json::from_slice(&lattice_pack_sdk::read_all(host, &blob, 16000000)?)
                    .map_err(|_| invalid())?;
        }
        let Input {
            evidence,
            payment,
            currency,
            rows,
        } = serde_json::from_value(data).map_err(|_| invalid())?;
        let invalid = || PackError::invalid("invalid finance-ledger input");
        let rows = rows
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect::<Vec<_>>();
        let entry =
            lib::from_currency(&evidence, &rows, &payment, &currency).ok_or_else(invalid)?;
        let postings = entry
            .authoritative_local_record()
            .1
            .iter()
            .map(|p| (&p.account, p.signed_cents))
            .collect::<Vec<_>>();

        let outcome = Outcome::of(&json!({"result":postings}))?;
        if request.action == "post" {
            ledger.entry(id.into()).or_default().push((
                evidence,
                currency,
                postings.into_iter().map(|(s, v)| (s.clone(), v)).collect(),
            ));
            host.store_apply(&[lattice_pack_sdk::StoreOp::Put {
                key: "journal".into(),
                expected: Some(version),
                value: lattice_pack_sdk::Bytes(serde_json::to_vec(&ledger).map_err(|_| invalid())?),
            }])?;
        }
        Ok(outcome)
    }
}

#[test]
fn journal() -> PackResult<()> {
    let h = lattice_pack_sdk::testing::MemoryHost::for_pack::<FinanceLedger>()?.document(
        "p",
        "tables",
        "application/json",
        r#"[["식비","12,000"],["총액","12000"]]"#.as_bytes(),
    );
    let mut x = json!({"id":"p1","document":"p","evidence":"p","payment":"현금","currency":"KRW","revision":0});
    let mut bad = x.clone();
    bad.as_object_mut()
        .ok_or_else(|| PackError::invalid("object"))?
        .remove("document");
    bad["rows"] = json!([["x", "5"], ["총액", "4"]]);
    assert!(h.run::<FinanceLedger>("post", bad).is_err());
    assert!(h.stored("journal").is_none());
    h.run::<FinanceLedger>("post", x.clone())?;
    assert!(h.run::<FinanceLedger>("post", x.clone()).is_err());
    x["revision"] = json!(1);
    h.run::<FinanceLedger>("post", x)?;
    assert_eq!(
        h.run::<FinanceLedger>("history", json!({"id":"p1"}))?
            .output["result"]
            .as_array()
            .ok_or_else(|| PackError::invalid("array"))?
            .len(),
        2
    );
    assert_eq!(
        h.run::<FinanceLedger>("balances", json!({"currency":"KRW"}))?
            .output["result"]["현금"],
        -12000
    );
    Ok(())
}
