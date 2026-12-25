//! Answers questions of another organisation with noisy totals, after the owner approved each one.

mod shelf;

use std::collections::BTreeSet;

use federated_query::budget::Budget;
use federated_query::message::{hex, is_key, open, public, seal, Answer, Question};
use federated_query::noise::{Bits, System};
use federated_query::table::Table;
use federated_query::total::{Measure, Total};
use federated_query::Milli;
use lattice_pack_sdk::{
    input, read_all, Blob, Confidentiality, EffectRequest, ErrorCode, Host, Outcome, Pack,
    PackError, PackResult, Request, StoreOp,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::shelf::{all, get, key, put, Asked, Holding, Partner};

const MOST_TABLE: u64 = 32 * 1024 * 1024;
const MOST_FILE: u64 = 1024 * 1024;
const RELEASE: &str = "answer.release";

/// The pack.
#[derive(Debug, Default)]
pub struct FederatedQuery;

#[derive(Deserialize)]
struct PairInput {
    name: String,
    key: String,
    limit: Milli,
}

#[derive(Deserialize)]
struct KeyInput {
    key: String,
}

#[derive(Deserialize)]
struct PublishInput {
    table: String,
    limit: Milli,
    totals: Vec<Total>,
}

#[derive(Deserialize)]
struct TableInput {
    table: String,
}

#[derive(Deserialize)]
struct AskInput {
    to: String,
    total: String,
    cost: Milli,
}

#[derive(Serialize)]
struct Offer<'a> {
    total: String,
    title: &'a str,
    measure: &'a Measure,
    /// Usual distance from the truth when an answer costs 100 thousandths.
    within_at_100: u64,
}

fn wrong(error: impl std::fmt::Display) -> PackError {
    PackError::invalid(error.to_string())
}

fn denied(error: impl std::fmt::Display) -> PackError {
    PackError::denied(error.to_string())
}

fn broken(error: impl std::fmt::Display) -> PackError {
    PackError::internal(error.to_string())
}

fn missing(what: &str) -> PackError {
    PackError::new(ErrorCode::NotFound, what)
}

fn blob<'a>(request: &'a Request, slot: &str) -> PackResult<&'a Blob> {
    request
        .blob(slot)
        .ok_or_else(|| PackError::invalid("a file is missing").at(format!("/inputs/{slot}")))
}

fn name_of(text: &str, field: &str) -> PackResult<()> {
    let valid = |letter: char| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_');
    if text.is_empty() || text.len() > 60 || !text.chars().all(valid) {
        let hint = "use 1 to 60 letters, digits, `-` and `_`";
        return Err(PackError::invalid(hint).at(field));
    }
    Ok(())
}

fn identity(host: &dyn Host) -> PackResult<Outcome> {
    Ok(Outcome::json(json!({"key": public(&key(host)?)})))
}

fn pair(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: PairInput = input(request)?;
    if !is_key(&input.key) {
        return Err(PackError::invalid("this is not the key of an organisation").at("/key"));
    }
    if input.key == public(&key(host)?) {
        return Err(PackError::invalid("this is your own key").at("/key"));
    }
    let partner = Partner {
        name: input.name,
        limit: input.limit,
    };
    host.store_apply(&[put(&format!("partner/{}", input.key), &partner, None)?])?;
    status(host)
}

fn unpair(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: KeyInput = input(request)?;
    let place = format!("partner/{}", input.key);
    if host.store_get(&place)?.is_none() {
        return Err(missing("there is no partner with this key").at("/key"));
    }
    host.store_apply(&[StoreOp::Delete {
        key: place,
        expected: None,
    }])?;
    status(host)
}

/// Keeps only the columns that a total needs.
fn trimmed(table: &Table, totals: &[Total]) -> PackResult<Table> {
    let mut names: Vec<&str> = Vec::new();
    for total in totals {
        let condition = total.only.as_ref().map(|only| only.column.as_str());
        let measured = match &total.measure {
            Measure::Count => None,
            Measure::Groups { column, .. } | Measure::Sum { column, .. } => Some(column.as_str()),
        };
        for name in [Some(total.person.as_str()), condition, measured]
            .into_iter()
            .flatten()
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let places = names
        .iter()
        .map(|name| table.column(name).map_err(wrong))
        .collect::<PackResult<Vec<_>>>()?;
    Ok(Table {
        columns: names.iter().map(|name| (*name).to_owned()).collect(),
        rows: table
            .rows
            .iter()
            .map(|row| places.iter().map(|at| row[*at].trim().to_owned()).collect())
            .collect(),
    })
}

fn publish(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: PublishInput = input(request)?;
    name_of(&input.table, "/table")?;
    let file = blob(request, "table")?;
    if !matches!(
        file.label.confidentiality,
        Confidentiality::Public | Confidentiality::Workspace
    ) {
        return Err(PackError::denied(
            "this table must stay on this device, so nothing may be told about it",
        ));
    }
    let person = input.totals[0].person.clone();
    for (at, total) in input.totals.iter().enumerate() {
        name_of(&total.id, &format!("/totals/{at}/id"))?;
        if total.person != person {
            return Err(
                PackError::invalid("all totals of a table protect the same people")
                    .at(format!("/totals/{at}/person")),
            );
        }
        if input.totals[..at].iter().any(|other| other.id == total.id) {
            return Err(
                PackError::invalid("this name is used twice").at(format!("/totals/{at}/id"))
            );
        }
    }
    let text = String::from_utf8(read_all(host, file, MOST_TABLE)?)
        .map_err(|_| PackError::invalid("this table is not UTF-8 text").at("/inputs/table"))?;
    let table = trimmed(&Table::parse(&text).map_err(wrong)?, &input.totals)?;
    for (at, total) in input.totals.iter().enumerate() {
        total
            .check(&table)
            .map_err(|error| wrong(error).at(format!("/totals/{at}")))?;
    }
    let holding = Holding {
        person,
        table,
        totals: input.totals,
    };
    let mut people = holding.people(&key(host)?);
    let people_place = format!("people/{}", input.table);
    for (place, others, _) in all::<BTreeSet<String>>(host, "people/")? {
        if place == people_place {
            people.extend(others);
        } else if !people.is_disjoint(&others) {
            // WHY: two tables about the same people would give a partner two budgets for them, so
            // the marks stay even after a table is taken back.
            return Err(PackError::new(
                ErrorCode::Conflict,
                format!(
                    "`{}` is or was about some of the same people; use one table under that name",
                    place.trim_start_matches("people/")
                ),
            ));
        }
    }
    let budget_place = format!("budget/{}", input.table);
    let mut budget = Budget::new(input.limit).map_err(|error| wrong(error).at("/limit"))?;
    let mut version = 0;
    if let Some((before, number)) = get::<Budget>(host, &budget_place)? {
        // WHY: a new version of a table is still about the same people, so what was spent stays.
        budget.spent = before.spent;
        version = number;
    }
    host.store_apply(&[
        put(&budget_place, &budget, Some(version))?,
        put(&people_place, &people, None)?,
        put(&format!("table/{}", input.table), &holding, None)?,
    ])?;
    status(host)
}

fn withdraw(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: TableInput = input(request)?;
    let place = format!("table/{}", input.table);
    if host.store_get(&place)?.is_none() {
        return Err(missing("there is no such table").at("/table"));
    }
    host.store_apply(&[StoreOp::Delete {
        key: place,
        expected: None,
    }])?;
    status(host)
}

fn status(host: &dyn Host) -> PackResult<Outcome> {
    let tables = all::<Holding>(host, "table/")?;
    let budgets = all::<Budget>(host, "budget/")?;
    let mut offers = Vec::new();
    for (place, holding, _) in &tables {
        let name = place.trim_start_matches("table/");
        offers.extend(holding.totals.iter().map(|total| Offer {
            total: format!("{name}/{}", total.id),
            title: &total.title,
            measure: &total.measure,
            within_at_100: total.error(100),
        }));
    }
    let partners: Vec<_> = all::<Partner>(host, "partner/")?
        .into_iter()
        .map(|(place, partner, _)| {
            json!({
                "key": place.trim_start_matches("partner/"),
                "name": partner.name,
                "limit": partner.limit,
            })
        })
        .collect();
    let spent: Vec<_> = budgets
        .iter()
        .map(|(place, budget, _)| {
            json!({
                "table": place.trim_start_matches("budget/"),
                "limit": budget.limit,
                "left": budget.left(),
            })
        })
        .collect();
    let menu = serde_json::to_vec_pretty(&offers)?;
    let outcome = Outcome::json(json!({
        "partners": partners,
        "budgets": spent,
        "totals": offers,
    }));
    Ok(if offers.is_empty() {
        outcome
    } else {
        outcome.with_file("totals.json", "application/json", menu)
    })
}

fn ask(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: AskInput = input(request)?;
    if get::<Partner>(host, &format!("partner/{}", input.to))?.is_none() {
        return Err(missing("there is no partner with this key").at("/to"));
    }
    let id = [System.next(), System.next()]
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(broken)?;
    let question = Question {
        to: input.to,
        id: format!("{:016x}{:016x}", id[0], id[1]),
        total: input.total,
        cost: input.cost,
        at_ms: request.now_ms,
    };
    let file = seal(&question, &key(host)?).map_err(broken)?;
    let asked = Asked {
        question: question.clone(),
    };
    host.store_apply(&[put(&format!("asked/{}", question.id), &asked, Some(0))?])?;
    Ok(
        Outcome::json(json!({"id": question.id, "total": question.total, "cost": question.cost}))
            .with_file("question.json", "application/json", file),
    )
}

/// A question that may be answered, with everything that is needed for it.
struct Checked {
    from: String,
    question: Question,
    partner: Partner,
    table: String,
    holding: Holding,
    total: Total,
    budget: Budget,
    version: u64,
}

fn check(host: &dyn Host, request: &Request) -> PackResult<Checked> {
    let bytes = read_all(host, blob(request, "question")?, MOST_FILE)?;
    let (from, question) = open::<Question>(&bytes, &public(&key(host)?)).map_err(wrong)?;
    let (partner, _) = get::<Partner>(host, &format!("partner/{from}"))?
        .ok_or_else(|| denied(format!("nobody with the key {from} is paired")))?;
    let unknown = || missing("there is no such total");
    let (table, id) = question.total.split_once('/').ok_or_else(unknown)?;
    let (holding, _) = get::<Holding>(host, &format!("table/{table}"))?.ok_or_else(unknown)?;
    let total = holding.totals.iter().find(|total| total.id == id);
    let total = total.ok_or_else(unknown)?.clone();
    let (budget, version) = get::<Budget>(host, &format!("budget/{table}"))?
        .ok_or_else(|| PackError::internal("this table has no budget"))?;
    Ok(Checked {
        from,
        partner,
        table: table.into(),
        holding,
        total,
        budget,
        version,
        question,
    })
}

fn review(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let checked = check(host, request)?;
    let mut after = checked.budget.clone();
    let spent = after.spend(&checked.from, checked.partner.limit, checked.question.cost);
    Ok(Outcome::json(json!({
        "partner": checked.partner.name,
        "total": checked.question.total,
        "title": checked.total.title,
        "cost": checked.question.cost,
        "left": checked.budget.left(),
        "within": checked.total.error(checked.question.cost),
        "problem": spent.err(),
    })))
}

fn answer(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let mut checked = check(host, request)?;
    let place = format!("answered/{}/{}", checked.from, checked.question.id);
    let shown = |checked: &Checked, again: bool, file: Vec<u8>| {
        Outcome::json(json!({
            "partner": checked.partner.name,
            "total": checked.question.total,
            "cost": if again { 0 } else { checked.question.cost },
            "left": checked.budget.left(),
            "again": again,
        }))
        .with_file("answer.json", "application/json", file)
    };
    let question = hex(&serde_json::to_vec(&checked.question)?);
    if let Some((before, _)) = get::<shelf::Answered>(host, &place)? {
        if before.question != question {
            return Err(denied("this question was changed after it was answered"));
        }
        // WHY: a second answer with new noise would tell more, so the first one is given again.
        return Ok(shown(&checked, true, before.file.into_bytes()));
    }
    let (partner, cost) = (&checked.partner, checked.question.cost);
    checked
        .budget
        .spend(&checked.from, partner.limit, cost)
        .map_err(denied)?;
    host.authorize(&EffectRequest {
        kind: RELEASE.into(),
        summary: format!("{}: {}", partner.name, checked.total.title),
        payload: json!({
            "partner": partner.name,
            "key": checked.from,
            "total": checked.question.total,
            "measure": checked.total.measure,
            "cost": cost,
            "left_afterwards": checked.budget.left(),
        }),
    })?;
    // WHY: the cost is saved first. Whoever stops the program in between gets no free answer.
    host.store_apply(&[put(
        &format!("budget/{}", checked.table),
        &checked.budget,
        Some(checked.version),
    )?])?;
    let figures = checked
        .total
        .answer(&checked.holding.table, cost, &mut System)
        .map_err(broken)?;
    let body = Answer {
        to: checked.from.clone(),
        question: checked.question.id.clone(),
        total: checked.question.total.clone(),
        title: checked.total.title.clone(),
        cost,
        figures,
        at_ms: request.now_ms,
    };
    let file = seal(&body, &key(host)?).map_err(broken)?;
    let text = String::from_utf8(file.clone()).map_err(broken)?;
    let answered = shelf::Answered {
        question,
        file: text,
    };
    host.store_apply(&[put(&place, &answered, Some(0))?])?;
    Ok(shown(&checked, false, file))
}

fn read(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let bytes = read_all(host, blob(request, "answer")?, MOST_FILE)?;
    let (from, answer) = open::<Answer>(&bytes, &public(&key(host)?)).map_err(wrong)?;
    let asked = get::<Asked>(host, &format!("asked/{}", answer.question))?
        .map(|(asked, _)| asked.question)
        .filter(|question| {
            question.to == from && question.total == answer.total && question.cost == answer.cost
        })
        .ok_or_else(|| denied("this does not answer a question of yours"))?;
    Ok(Outcome::json(json!({
        "total": asked.total,
        "title": answer.title,
        "cost": answer.cost,
        "figures": answer.figures,
    })))
}

impl Pack for FederatedQuery {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "identity" => identity(host),
            "pair" => pair(host, request),
            "unpair" => unpair(host, request),
            "publish" => publish(host, request),
            "withdraw" => withdraw(host, request),
            "status" => status(host),
            "ask" => ask(host, request),
            "review" => review(host, request),
            "answer" => answer(host, request),
            "read" => read(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
