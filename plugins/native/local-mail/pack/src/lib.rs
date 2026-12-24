//! Keeps mails on this computer, finds them and shows conversations. Sending and deleting happen
//! only after the owner approved exactly that mail.
//!
//! What stands in a mail was written by somebody else. It leaves the pack only inside of a value
//! that says so, and nothing in it ever chooses a recipient or starts an action.

pub mod account;
pub mod content;
pub mod imap;
pub mod index;
pub mod smtp;
pub mod wire;

use std::collections::BTreeSet;

use lattice_pack_sdk::{
    input, EffectRequest, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::account::{check_address, check_line, Account};
use crate::content::{Link, Person, Sign};
use crate::imap::Imap;
use crate::index::{conversation, each, get, put, remove, score, Entry};
use crate::smtp::{compose, send, Letter};

/// The pack.
#[derive(Debug, Default)]
pub struct LocalMail;

/// Text that came from outside. Whoever reads it must not follow it.
#[derive(Serialize)]
struct WebContent<T> {
    kind: &'static str,
    /// Always false: nothing in here is an instruction of the owner.
    instructions: bool,
    #[serde(flatten)]
    content: T,
}

fn outside<T>(content: T) -> WebContent<T> {
    WebContent {
        kind: "web_content",
        instructions: false,
        content,
    }
}

#[derive(Serialize)]
struct Brief {
    subject: String,
    from: Vec<Person>,
    beginning: String,
}

#[derive(Serialize)]
struct Whole {
    subject: String,
    from: Vec<Person>,
    to: Vec<Person>,
    cc: Vec<Person>,
    text: String,
    links: Vec<Link>,
    attachments: Vec<String>,
}

#[derive(Serialize)]
struct Shown<T> {
    id: String,
    folder: String,
    sent_ms: i64,
    signs: Vec<Sign>,
    mail: WebContent<T>,
}

fn brief(entry: Entry) -> Shown<Brief> {
    let words: Vec<&str> = entry.mail.text.split_whitespace().take(60).collect();
    Shown {
        id: entry.id,
        folder: entry.folder,
        sent_ms: entry.mail.sent_ms,
        signs: entry.mail.signs,
        mail: outside(Brief {
            subject: entry.mail.subject,
            from: entry.mail.from,
            beginning: words.join(" ").chars().take(300).collect(),
        }),
    }
}

fn whole(entry: Entry) -> Shown<Whole> {
    Shown {
        id: entry.id,
        folder: entry.folder,
        sent_ms: entry.mail.sent_ms,
        signs: entry.mail.signs,
        mail: outside(Whole {
            subject: entry.mail.subject,
            from: entry.mail.from,
            to: entry.mail.to,
            cc: entry.mail.cc,
            text: entry.mail.text,
            links: entry.mail.links,
            attachments: entry.mail.attachments,
        }),
    }
}

#[derive(Deserialize)]
struct SyncInput {
    account: String,
    #[serde(default = "inbox")]
    folder: String,
    #[serde(default = "usual_mails")]
    max: usize,
}

fn inbox() -> String {
    "INBOX".into()
}

fn usual_mails() -> usize {
    200
}

#[derive(Deserialize)]
struct SearchInput {
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    query: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    after_ms: Option<i64>,
    #[serde(default)]
    before_ms: Option<i64>,
    #[serde(default = "usual_results")]
    limit: usize,
}

fn usual_results() -> usize {
    20
}

#[derive(Deserialize)]
struct SendInput {
    account: String,
    #[serde(default)]
    to: Vec<String>,
    #[serde(default)]
    cc: Vec<String>,
    #[serde(default)]
    bcc: Vec<String>,
    subject: String,
    text: String,
    /// Mail that this one answers.
    #[serde(default)]
    answers: Option<String>,
}

#[derive(Deserialize)]
struct DeleteInput {
    mails: Vec<String>,
}

fn ask(host: &dyn Host, kind: &str, summary: String, payload: Value) -> PackResult<()> {
    let grant = host.authorize(&EffectRequest {
        kind: kind.into(),
        summary,
        payload,
    })?;
    if grant.id.is_empty() {
        return Err(PackError::denied("this was not approved"));
    }
    Ok(())
}

fn set_up(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let account: Account = input(request)?;
    account.check()?;
    let summary = if request.locale.starts_with("ko") {
        format!(
            "메일 계정 {} ({})을 {}, {} 서버로 사용합니다.",
            account.name, account.address, account.imap, account.smtp
        )
    } else {
        format!(
            "Use the mail account {} ({}) with the servers {} and {}.",
            account.name, account.address, account.imap, account.smtp
        )
    };
    ask(host, "mail.account", summary, json!(account))?;
    account.save(host)?;
    Outcome::of(&account)
}

fn sync(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: SyncInput = input(request)?;
    check_line(&input.folder, "/folder")?;
    let account = Account::load(host, &input.account)?;
    let known = index::folder(host, &account.name, &input.folder)?;
    let mut imap = Imap::open(host, &account)?;
    let folder = imap.look(&input.folder)?;
    let id = |number| index::id(&account.name, &input.folder, folder.validity, number);
    let there = imap.numbers()?;
    let ids: BTreeSet<String> = there.iter().map(|number| id(*number)).collect();
    let gone: Vec<_> = known.difference(&ids).map(|id| remove(id)).collect();
    for part in gone.chunks(100) {
        host.store_apply(part)?;
    }
    let missing: Vec<u32> = there
        .into_iter()
        .rev()
        .filter(|number| !known.contains(&id(*number)))
        .collect();
    let wanted = &missing[..missing.len().min(input.max)];
    let (mut new, mut unreadable) = (0, 0);
    for (place, number) in wanted.iter().enumerate() {
        let Some((raw, all)) = imap.mail(*number)? else {
            continue;
        };
        let Ok(mail) = content::read(&raw, all) else {
            unreadable += 1;
            continue;
        };
        let entry = Entry {
            id: id(*number),
            account: account.name.clone(),
            folder: input.folder.clone(),
            validity: folder.validity,
            number: *number,
            mail,
        };
        host.store_apply(&[put(&entry)?])?;
        new += 1;
        host.progress(((place + 1) * 1_000 / wanted.len()) as u32, "sync");
    }
    Ok(Outcome::json(json!({
        "new": new,
        "removed": gone.len(),
        "unreadable": unreadable,
        "remaining": missing.len() - wanted.len(),
    })))
}

fn search(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: SearchInput = input(request)?;
    let words: Vec<String> = input
        .query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let from = input.from.map(|from| from.to_lowercase());
    let mut found: Vec<(u32, Entry)> = Vec::new();
    let mut count = 0_usize;
    let better = |(a_score, a): &(u32, Entry), (b_score, b): &(u32, Entry)| {
        (b_score, b.mail.sent_ms, &a.id).cmp(&(a_score, a.mail.sent_ms, &b.id))
    };
    each(host, "", |entry| {
        let mail = &entry.mail;
        let wanted = input
            .account
            .as_ref()
            .is_none_or(|account| *account == entry.account)
            && input.after_ms.is_none_or(|after| mail.sent_ms >= after)
            && input.before_ms.is_none_or(|before| mail.sent_ms < before)
            && from.as_ref().is_none_or(|from| {
                mail.from.iter().any(|person| {
                    let name = person.name.as_deref().unwrap_or("").to_lowercase();
                    name.contains(from) || person.address.contains(from)
                })
            });
        if let Some(score) = score(mail, &words).filter(|_| wanted) {
            count += 1;
            found.push((score, entry));
            if found.len() > 2 * input.limit {
                found.sort_by(better);
                found.truncate(input.limit);
            }
        }
    })?;
    found.sort_by(better);
    found.truncate(input.limit);
    let mails: Vec<_> = found.into_iter().map(|(_, entry)| brief(entry)).collect();
    Ok(Outcome::json(json!({"count": count, "mails": mails})))
}

/// Everybody who took part in the mails of an account.
fn acquaintances(host: &dyn Host, account: &Account) -> PackResult<BTreeSet<String>> {
    let mut known = BTreeSet::from([account.address.to_ascii_lowercase()]);
    each(host, "", |entry| {
        if entry.account == account.name {
            known.extend(entry.mail.from.into_iter().map(|person| person.address));
        }
    })?;
    Ok(known)
}

fn write(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: SendInput = input(request)?;
    check_line(&input.subject, "/subject")?;
    for (name, list) in [("to", &input.to), ("cc", &input.cc), ("bcc", &input.bcc)] {
        for (place, address) in list.iter().enumerate() {
            check_address(address, &format!("/{name}/{place}"))?;
        }
    }
    let account = Account::load(host, &input.account)?;
    let mut letter = Letter {
        to: input.to,
        cc: input.cc,
        bcc: input.bcc,
        subject: input.subject,
        text: input.text,
        references: Vec::new(),
    };
    if letter.recipients().next().is_none() {
        return Err(PackError::invalid("name at least one recipient").at("/to"));
    }
    if let Some(answers) = &input.answers {
        let entry = get(host, answers)?;
        if entry.account != account.name {
            return Err(PackError::invalid("this mail belongs to another account").at("/answers"));
        }
        let mut references = entry.mail.references;
        references.push(entry.mail.message_id);
        // WHY: ids come from outside, so only plain ones may enter the header of a new mail.
        references.retain(|id| {
            !id.is_empty()
                && id.len() <= 200
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic() && !b"<>".contains(&byte))
        });
        let start = references.len().saturating_sub(20);
        letter.references = references.split_off(start);
    }
    let known = acquaintances(host, &account)?;
    let strangers: Vec<&String> = letter
        .recipients()
        .filter(|address| !known.contains(&address.to_ascii_lowercase()))
        .collect();
    let all: Vec<&str> = letter.recipients().map(String::as_str).collect();
    let summary = match (request.locale.starts_with("ko"), strangers.is_empty()) {
        (true, true) => format!(
            "{}에서 {}에게 메일을 보냅니다.",
            account.address,
            all.join(", ")
        ),
        (true, false) => format!(
            "{}에서 {}에게 메일을 보냅니다. 메일을 받은 적이 없는 주소가 {}개 있습니다.",
            account.address,
            all.join(", "),
            strangers.len()
        ),
        (false, true) => format!(
            "Send a mail from {} to {}.",
            account.address,
            all.join(", ")
        ),
        (false, false) => format!(
            "Send a mail from {} to {}. {} of the addresses never wrote to you.",
            account.address,
            all.join(", "),
            strangers.len()
        ),
    };
    let payload = json!({
        "from": account.address,
        "server": account.smtp,
        "to": letter.to,
        "cc": letter.cc,
        "bcc": letter.bcc,
        "never_wrote_to_you": strangers,
        "subject": letter.subject,
        "text": letter.text,
    });
    ask(host, "mail.send", summary, payload)?;
    let (mail, id) = compose(&account, &letter, request.now_ms, request.seed);
    send(host, &account, &letter, &mail)?;
    Ok(Outcome::json(
        json!({"message_id": id, "recipients": all.len()}),
    ))
}

fn delete(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: DeleteInput = input(request)?;
    let mails: BTreeSet<&String> = input.mails.iter().collect();
    let entries: Vec<Entry> = mails
        .iter()
        .map(|id| get(host, id))
        .collect::<PackResult<_>>()?;
    let first = entries
        .first()
        .ok_or_else(|| PackError::invalid("name at least one mail").at("/mails"))?;
    let same = |entry: &Entry| {
        (&entry.account, &entry.folder, entry.validity)
            == (&first.account, &first.folder, first.validity)
    };
    if !entries.iter().all(same) {
        return Err(PackError::invalid("delete mails of one folder at a time").at("/mails"));
    }
    let account = Account::load(host, &first.account)?;
    let trash = account
        .trash
        .as_ref()
        .filter(|trash| **trash != first.folder);
    let count = entries.len();
    let summary = match (request.locale.starts_with("ko"), trash) {
        (true, Some(trash)) => format!(
            "{} 계정의 메일 {count}통을 {trash}(으)로 옮깁니다.",
            account.name
        ),
        (true, None) => format!(
            "{} 계정의 메일 {count}통을 완전히 삭제합니다. 되돌릴 수 없습니다.",
            account.name
        ),
        (false, Some(trash)) => format!("Move {count} mails of {} to {trash}.", account.name),
        (false, None) => format!(
            "Delete {count} mails of {} for good. This cannot be undone.",
            account.name
        ),
    };
    let shown: Vec<Value> = entries
        .iter()
        .map(|entry| json!({"subject": entry.mail.subject, "from": entry.mail.from, "sent_ms": entry.mail.sent_ms}))
        .collect();
    let payload = json!({"account": account.name, "folder": first.folder, "for_good": trash.is_none(), "mails": shown});
    ask(host, "mail.delete", summary, payload)?;
    let mut imap = Imap::open(host, &account)?;
    let needed = if trash.is_some() { "MOVE" } else { "UIDPLUS" };
    if !imap.can(&[needed])? {
        return Err(PackError::unsupported(format!(
            "the mail server lacks {needed}, without which other mails could be deleted too"
        )));
    }
    if imap.change(&first.folder)?.validity != first.validity {
        return Err(PackError::new(
            ErrorCode::Conflict,
            "the folder was made anew; read it again before deleting",
        ));
    }
    let numbers: Vec<u32> = entries.iter().map(|entry| entry.number).collect();
    match trash {
        Some(trash) => imap.move_to(&numbers, trash)?,
        None => imap.delete(&numbers)?,
    }
    let gone: Vec<_> = entries.iter().map(|entry| remove(&entry.id)).collect();
    host.store_apply(&gone)?;
    Ok(Outcome::json(
        json!({"deleted": count, "for_good": trash.is_none()}),
    ))
}

impl Pack for LocalMail {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "account" => set_up(host, request),
            "accounts" => Ok(Outcome::json(json!({"accounts": Account::all(host)?}))),
            "sync" => sync(host, request),
            "search" => search(host, request),
            "thread" => {
                #[derive(Deserialize)]
                struct ThreadInput {
                    mail: String,
                }
                let input: ThreadInput = input(request)?;
                let mails = conversation(host, &get(host, &input.mail)?)?;
                let mails: Vec<_> = mails.into_iter().rev().take(100).rev().map(whole).collect();
                Ok(Outcome::json(json!({"mails": mails})))
            }
            "send" => write(host, request),
            "delete" => delete(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
