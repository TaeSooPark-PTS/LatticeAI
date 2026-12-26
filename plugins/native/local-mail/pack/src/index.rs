//! Mails on this computer: finding them and putting them together into conversations.

use std::collections::BTreeSet;

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult, StoreOp};
use serde::{Deserialize, Serialize};

use crate::account::{digest, from_bytes, to_bytes};
use crate::content::Mail;

const PREFIX: &str = "mail/";
const PAGE: u32 = 100;

/// One mail and where it lies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub account: String,
    pub folder: String,
    pub validity: u32,
    pub number: u32,
    pub mail: Mail,
}

pub fn id(account: &str, folder: &str, validity: u32, number: u32) -> String {
    let place = digest(&[account, folder]);
    format!("{}-{validity:010}-{number:010}", &place[..16])
}

pub fn put(entry: &Entry) -> PackResult<StoreOp> {
    Ok(StoreOp::Put {
        key: format!("{PREFIX}{}", entry.id),
        value: to_bytes(entry)?,
        expected: None,
    })
}

pub fn remove(id: &str) -> StoreOp {
    StoreOp::Delete {
        key: format!("{PREFIX}{id}"),
        expected: None,
    }
}

pub fn get(host: &dyn Host, id: &str) -> PackResult<Entry> {
    let entry = host.store_get(&format!("{PREFIX}{id}"))?;
    let entry = entry.ok_or_else(|| {
        PackError::new(ErrorCode::NotFound, format!("there is no mail `{id}` here"))
    })?;
    from_bytes(&entry.value)
}

/// Looks at every mail whose id begins with `start`.
pub fn each(host: &dyn Host, start: &str, mut look: impl FnMut(Entry)) -> PackResult<()> {
    let prefix = format!("{PREFIX}{start}");
    let mut after: Option<String> = None;
    loop {
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        let page = host.store_scan(&prefix, after.as_deref(), PAGE)?;
        let Some(last) = page.last() else {
            return Ok(());
        };
        after = Some(last.key.clone());
        for entry in &page {
            look(from_bytes(&entry.value)?);
        }
    }
}

/// Ids of the mails of one folder.
pub fn folder(host: &dyn Host, account: &str, folder: &str) -> PackResult<BTreeSet<String>> {
    let start = &digest(&[account, folder])[..16];
    let mut ids = BTreeSet::new();
    each(host, start, |entry| {
        ids.insert(entry.id);
    })?;
    Ok(ids)
}

/// How well a mail answers a search. Every word has to be somewhere.
pub fn score(mail: &Mail, words: &[String]) -> Option<u32> {
    let people = mail.from.iter().chain(&mail.to).chain(&mail.cc);
    let people: Vec<String> = people
        .map(|person| {
            format!(
                "{} {}",
                person.name.as_deref().unwrap_or(""),
                person.address
            )
        })
        .collect();
    let fields = [
        (4, mail.subject.to_lowercase()),
        (3, people.join(" ").to_lowercase()),
        (2, mail.attachments.join(" ").to_lowercase()),
        (1, mail.text.to_lowercase()),
    ];
    words.iter().try_fold(0, |sum, word| {
        let best = fields
            .iter()
            .find(|(_, text)| text.contains(word.as_str()))?;
        Some(sum + best.0)
    })
}

/// All mails of the conversation that a mail belongs to, oldest first.
pub fn conversation(host: &dyn Host, start: &Entry) -> PackResult<Vec<Entry>> {
    let mut others = Vec::new();
    each(host, "", |entry| {
        if entry.account == start.account && entry.id != start.id {
            others.push(entry);
        }
    })?;
    let names = |mail: &Mail| {
        let id = Some(&mail.message_id).filter(|id| !id.is_empty());
        id.into_iter()
            .chain(&mail.references)
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut known: BTreeSet<String> = names(&start.mail).into_iter().collect();
    let mut found = vec![start.clone()];
    loop {
        let (more, rest): (Vec<Entry>, Vec<Entry>) = others
            .into_iter()
            .partition(|entry| names(&entry.mail).iter().any(|name| known.contains(name)));
        if more.is_empty() {
            break;
        }
        known.extend(more.iter().flat_map(|entry| names(&entry.mail)));
        found.extend(more);
        others = rest;
    }
    found.sort_by(|a, b| (a.mail.sent_ms, &a.id).cmp(&(b.mail.sent_ms, &b.id)));
    // WHY: the same mail can lie in two folders, such as the inbox and an archive.
    let mut seen = BTreeSet::new();
    found.retain(|entry| {
        entry.mail.message_id.is_empty() || seen.insert(entry.mail.message_id.clone())
    });
    Ok(found)
}
