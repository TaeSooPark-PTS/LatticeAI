//! Two organisations that ask and answer, each with an application of its own.

use federated_query_pack::FederatedQuery;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Host, Outcome, PackResult};
use serde_json::{json, Value};

const STAFF: &str = "who,team,days,note\na,red,3,private\nb,blue,4,private\nc,red,5,private\n";

/// An organisation. Its records live from run to run, and files only during one.
struct Side {
    host: MemoryHost,
    approves: bool,
}

type File<'a> = (&'a str, &'a str, &'a [u8]);

impl Side {
    fn new() -> PackResult<Self> {
        Ok(Self {
            host: MemoryHost::for_pack::<FederatedQuery>()?,
            approves: true,
        })
    }

    fn give(&mut self, action: &str, input: Value, file: Option<File<'_>>) -> PackResult<Outcome> {
        let mut next = MemoryHost::for_pack::<FederatedQuery>()?;
        if let Some((slot, media, bytes)) = file {
            next = next.file(slot, slot, media, bytes);
        }
        if !self.approves {
            next = next.refusing();
        }
        self.host = self
            .host
            .store_scan("", None, 1_000)?
            .into_iter()
            .fold(next, |next, entry| next.record(&entry.key, &entry.value.0));
        self.host.run::<FederatedQuery>(action, input)
    }

    fn run(&mut self, action: &str, input: Value) -> PackResult<Outcome> {
        self.give(action, input, None)
    }

    fn json(&mut self, action: &str, slot: &str, bytes: &[u8]) -> PackResult<Outcome> {
        self.give(action, json!({}), Some((slot, "application/json", bytes)))
    }

    fn publish(&mut self, offer: Value) -> PackResult<Outcome> {
        self.give(
            "publish",
            offer,
            Some(("table", "text/csv", STAFF.as_bytes())),
        )
    }

    fn key(&mut self) -> PackResult<Value> {
        Ok(self.run("identity", json!({}))?.output["key"].clone())
    }

    fn ask(&mut self, owner: &mut Self, total: &str, cost: u32) -> PackResult<Vec<u8>> {
        let input = json!({"to": owner.key()?, "total": total, "cost": cost});
        Ok(file(&self.run("ask", input)?))
    }
}

fn file(outcome: &Outcome) -> Vec<u8> {
    match outcome.files.first().map(|file| &file.content) {
        Some(Content::Inline(bytes)) => bytes.0.clone(),
        _ => Vec::new(),
    }
}

fn offer(limit: u32) -> Value {
    json!({"table": "staff", "limit": limit, "totals": [
        {"id": "people", "title": "People", "person": "who", "measure": {"kind": "count"}},
        {"id": "teams", "title": "By team", "person": "who",
         "measure": {"kind": "groups", "column": "team", "groups": ["red", "blue"]}},
    ]})
}

/// An organisation with a table, and one that is paired with it.
fn both(limit: u32) -> PackResult<(Side, Side)> {
    let (mut owner, mut asker) = (Side::new()?, Side::new()?);
    let (ours, theirs) = (owner.key()?, asker.key()?);
    assert_ne!(ours, theirs);
    assert_eq!(owner.key()?, ours);
    owner.run(
        "pair",
        json!({"name": "Asker", "key": theirs, "limit": 300}),
    )?;
    asker.run("pair", json!({"name": "Owner", "key": ours, "limit": 1}))?;
    owner.publish(offer(limit))?;
    Ok((owner, asker))
}

fn code(result: PackResult<Outcome>) -> Option<ErrorCode> {
    result.err().map(|error| error.code)
}

#[test]
fn an_answer_has_totals_and_no_records() -> PackResult<()> {
    let (mut owner, mut asker) = both(500)?;
    let kept = owner.host.stored("table/staff").unwrap_or_default();
    assert!(!String::from_utf8_lossy(&kept).contains("private"));

    let asked = asker.ask(&mut owner, "staff/teams", 200)?;
    let look = owner.json("review", "question", &asked)?.output;
    assert_eq!(
        (&look["partner"], &look["problem"]),
        (&json!("Asker"), &Value::Null)
    );
    assert!(owner.host.authorized().is_empty());

    let first = owner.json("answer", "question", &asked)?;
    assert_eq!(first.output["left"], 300);
    assert_eq!(owner.host.authorized().len(), 1);
    let again = owner.json("answer", "question", &asked)?;
    assert_eq!(
        (&again.output["cost"], &again.output["left"]),
        (&json!(0), &json!(300))
    );
    assert_eq!(file(&first), file(&again));

    let figures = asker.json("read", "answer", &file(&first))?.output["figures"].clone();
    assert_eq!(figures[0]["group"], "red");
    assert_eq!(figures.as_array().map(Vec::len), Some(2));
    assert!(Side::new()?.json("read", "answer", &file(&first)).is_err());
    Ok(())
}

#[test]
fn a_spent_budget_ends_the_answers_for_good() -> PackResult<()> {
    let (mut owner, mut asker) = both(250)?;
    for (cost, expected) in [(200, None), (100, Some(ErrorCode::Denied)), (50, None)] {
        let asked = asker.ask(&mut owner, "staff/people", cost)?;
        let answered = owner.json("answer", "question", &asked);
        assert_eq!(code(answered), expected, "{cost}");
    }
    let mut renamed = offer(250);
    renamed["table"] = json!("staff2");
    owner.run("withdraw", json!({"table": "staff"}))?;
    assert_eq!(code(owner.publish(renamed)), Some(ErrorCode::Conflict));
    let shown = owner.publish(offer(250))?.output;
    assert_eq!(shown["budgets"][0]["left"], 0);
    Ok(())
}

#[test]
fn nobody_else_gets_an_answer() -> PackResult<()> {
    let (mut owner, mut asker) = both(500)?;
    let asked = asker.ask(&mut owner, "staff/people", 100)?;
    owner.approves = false;
    let refused = owner.json("answer", "question", &asked);
    assert_eq!(code(refused), Some(ErrorCode::Denied));
    assert_eq!(
        owner.run("status", json!({}))?.output["budgets"][0]["left"],
        500
    );

    owner.approves = true;
    owner.run("unpair", json!({"key": asker.key()?}))?;
    let unpaired = owner.json("answer", "question", &asked);
    assert_eq!(code(unpaired), Some(ErrorCode::Denied));
    let (mut other, _) = both(500)?;
    assert!(other.json("answer", "question", &asked).is_err());
    Ok(())
}

#[test]
fn an_unknown_total_or_key_is_refused() -> PackResult<()> {
    let (mut owner, mut asker) = both(500)?;
    let asked = asker.ask(&mut owner, "staff/pay", 100)?;
    let looked = owner.json("review", "question", &asked);
    assert_eq!(code(looked), Some(ErrorCode::NotFound));
    let own = json!({"name": "Me", "key": owner.key()?, "limit": 1});
    assert_eq!(code(owner.run("pair", own)), Some(ErrorCode::InvalidInput));
    let nobody = json!({"to": "0".repeat(64), "total": "a/b", "cost": 1});
    assert_eq!(code(asker.run("ask", nobody)), Some(ErrorCode::NotFound));
    Ok(())
}
