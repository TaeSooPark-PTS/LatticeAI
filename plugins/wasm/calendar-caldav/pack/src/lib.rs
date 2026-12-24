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
            let response=host.http_fetch(&lattice_pack_sdk::HttpRequest{method:"REPORT".into(),url:request.input["url"].as_str().ok_or_else(bad)?.into(),headers:vec![("Depth".into(),"1".into()),("Content-Type".into(),"application/xml".into())],body:Some(lattice_pack_sdk::Bytes(br#"<c:calendar-query xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:d="DAV:"><d:prop><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"/></c:comp-filter></c:filter></c:calendar-query>"#.to_vec())),credential:None})?;
            if !matches!(response.status, 200 | 207) {
                return Err(bad());
            }
            let r = lib::caldav_report(std::str::from_utf8(&response.body.0).map_err(|_| bad())?)
                .ok_or_else(bad)?;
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
