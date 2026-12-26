use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct CalendarCaldav;

export_pack!(CalendarCaldav);

use calendar_caldav as lib;
use serde_json::json;
impl Pack for CalendarCaldav {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action == "caldav" {
            let bad = || PackError::invalid("invalid CalDAV reply");
            let query = report_request(
                request.input["url"].as_str().ok_or_else(bad)?,
                request.input["etag"].as_str(),
            )?;
            let response = host.http_fetch(&query)?;
            let r = parse_report(response.status, &response.body.0)?;
            return Outcome::of(
                &json!({"result":r.events.values().map(|e|json!({"uid":e.uid,"summary":e.summary,"starts":e.starts,"ends":e.ends})).collect::<Vec<_>>(),"warnings":r.warnings}),
            );
        }

        if !matches!(request.action.as_str(), "expand" | "brief") {
            return Err(PackError::invalid("unknown action"));
        }
        let invalid = || PackError::invalid("invalid calendar-caldav input");
        let calendar = lattice_pack_sdk::read_all(
            host,
            request.blob("calendar").ok_or_else(invalid)?,
            16000000,
        )?;
        let calendar = std::str::from_utf8(&calendar).map_err(|_| invalid())?;
        let r = lib::parse_ics(calendar);

        if request.action == "brief" {
            if r.events.is_empty() {
                return Err(invalid());
            }
            let mut kg = std::collections::BTreeMap::new();
            for e in r.events.values() {
                for person in &e.people {
                    if let Some(node) = host.graph_search(person, &[], 1)?.first() {
                        let values = |key: &str| {
                            node.properties[key]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|x| x.as_str().map(str::to_owned))
                                .collect()
                        };
                        kg.insert(
                            person.clone(),
                            lib::Context {
                                name: node.title.clone(),
                                minutes: values("minutes"),
                                pending: values("pending"),
                            },
                        );
                    }
                }
            }
            let briefs = lib::briefs(
                &r.events,
                &kg,
                (request.now_ms / 1000) as i64,
                &Default::default(),
            );
            return Outcome::of(
                &json!({"result":briefs.iter().map(|(e,people)|json!({"uid":e.uid,"people":people.iter().map(|c|json!({"name":c.name,"minutes":c.minutes,"pending":c.pending})).collect::<Vec<_>>() })).collect::<Vec<_>>() }),
            );
        }
        let events=r.events.values().map(|e|json!({"uid":e.uid,"summary":e.summary,"starts":e.starts,"ends":e.ends,"all_day":e.all_day,"people":e.people})).collect::<Vec<_>>();
        Outcome::of(&json!({"result":{"events":events,"warnings":r.warnings}}))
    }
}

fn report_request(url: &str, etag: Option<&str>) -> PackResult<lattice_pack_sdk::HttpRequest> {
    let mut headers = vec![
        ("Depth".into(), "1".into()),
        ("Content-Type".into(), "application/xml".into()),
    ];
    if let Some(tag) = etag {
        if !tag.starts_with('"')
            || !tag.ends_with('"')
            || tag.len() < 2
            || tag.chars().any(char::is_control)
        {
            return Err(PackError::invalid("invalid ETag"));
        }
        headers.push(("If-Match".into(), tag.into()))
    }
    Ok(lattice_pack_sdk::HttpRequest{method:"REPORT".into(),url:url.into(),headers,body:Some(lattice_pack_sdk::Bytes(br#"<c:calendar-query xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:d="DAV:"><d:prop><d:getetag/><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"/></c:comp-filter></c:filter></c:calendar-query>"#.to_vec())),credential:None})
}
fn parse_report(status: u16, body: &[u8]) -> PackResult<lib::Report> {
    match status {
        401 | 403 => Err(PackError::denied("CalDAV authentication failed")),
        409 | 412 => Err(PackError::new(
            lattice_pack_sdk::ErrorCode::Conflict,
            "ETag conflict",
        )),
        200 | 207 => std::str::from_utf8(body)
            .ok()
            .and_then(lib::caldav_report)
            .ok_or_else(|| PackError::invalid("invalid CalDAV reply")),
        _ => Err(PackError::invalid("CalDAV report failed")),
    }
}
#[cfg(test)]
mod tests;
