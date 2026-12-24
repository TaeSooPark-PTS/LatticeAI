use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct CalendarCaldav;

export_pack!(CalendarCaldav);

use calendar_caldav as lib;
use serde_json::json;
impl Pack for CalendarCaldav {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "expand" {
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
        let events=r.events.values().map(|e|json!({"uid":e.uid,"summary":e.summary,"starts":e.starts,"ends":e.ends,"all_day":e.all_day,"people":e.people})).collect::<Vec<_>>();
        Outcome::of(&json!({"result":{"events":events,"warnings":r.warnings}}))
    }
}
