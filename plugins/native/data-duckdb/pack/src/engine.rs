//! The locked database.

use duckdb::{Config, Connection};
use lattice_pack_sdk::{Host, PackError, PackResult, Request};

use crate::failure::Failure;
use crate::load::{self, Table, Wanted};

/// Most memory that DuckDB uses for tables and queries together.
pub const MEMORY_LIMIT: &str = "512MB";

/// Settings that close every way out of the database. The last one keeps SQL from opening any of
/// them again, so it has to stay last.
const LOCKS: [&str; 8] = [
    "SET temp_directory = ''",
    "SET enable_external_access = false",
    "SET autoinstall_known_extensions = false",
    "SET autoload_known_extensions = false",
    "SET allow_community_extensions = false",
    "SET max_temp_directory_size = '0B'",
    "SET errors_as_json = true",
    "SET lock_configuration = true",
];

/// A database with the tables of one request.
pub struct Session {
    connection: Connection,
    tables: Vec<Table>,
    offset_minutes: i32,
}

impl Session {
    pub fn open(host: &dyn Host, request: &Request, wanted: Vec<Wanted<'_>>) -> PackResult<Self> {
        let connection = connect(request.utc_offset_minutes)?;
        lock(&connection)?;
        let tables = load::load(host, &connection, wanted)?;
        Ok(Self {
            connection,
            tables,
            offset_minutes: request.utc_offset_minutes,
        })
    }

    /// True when the database already has exactly these tables.
    pub fn holds(&self, wanted: &[Wanted<'_>], offset_minutes: i32) -> bool {
        self.offset_minutes == offset_minutes
            && self.tables.len() == wanted.len()
            && self
                .tables
                .iter()
                .zip(wanted)
                .all(|(table, wanted)| table.is(wanted))
    }

    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    pub fn table(&self, name: &str) -> PackResult<&Table> {
        self.tables
            .iter()
            .find(|table| table.name == name)
            .ok_or_else(|| {
                let names: Vec<&str> = self
                    .tables
                    .iter()
                    .map(|table| table.name.as_str())
                    .collect();
                PackError::invalid(format!(
                    "no table `{name}`; there are: {}",
                    names.join(", ")
                ))
                .at("/table")
            })
    }

    pub fn connection(&mut self) -> &mut Connection {
        &mut self.connection
    }
}

/// Opens an empty database with the clock zone of the owner.
fn connect(offset_minutes: i32) -> PackResult<Connection> {
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(4);
    let open = || -> duckdb::Result<Connection> {
        let config = Config::default()
            .enable_autoload_extension(false)?
            .with("autoinstall_known_extensions", "false")?
            .with("allow_community_extensions", "false")?
            .max_memory(MEMORY_LIMIT)?
            .threads(threads as i64)?;
        let connection = Connection::open_in_memory_with_flags(config)?;
        connection.execute_batch(&format!("SET TimeZone = '{}'", zone(offset_minutes)))?;
        Ok(connection)
    };
    open().map_err(|error| Failure::from(error).into())
}

fn lock(connection: &Connection) -> PackResult<()> {
    LOCKS
        .iter()
        .try_for_each(|setting| connection.execute_batch(setting))
        .map_err(|error| Failure::from(error).into())
}

/// Name of the zone with a fixed distance to UTC. Zones that are off by part of an hour have no
/// such name, so their times are shown in UTC.
fn zone(offset_minutes: i32) -> String {
    let hours = offset_minutes / 60;
    if offset_minutes % 60 != 0 || hours == 0 || !(-12..=14).contains(&hours) {
        "UTC".into()
    } else {
        // WHY: POSIX counts the other way, so nine hours ahead of UTC is `Etc/GMT-9`.
        format!("Etc/GMT{:+}", -hours)
    }
}

/// A name as DuckDB reads it when it is quoted.
pub fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_count_the_posix_way() {
        assert_eq!(zone(540), "Etc/GMT-9");
        assert_eq!(zone(-300), "Etc/GMT+5");
        assert_eq!(zone(330), "UTC");
        assert_eq!(quoted("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn the_locked_settings_are_the_ones_promised() -> Result<(), Box<dyn std::error::Error>> {
        let connection = connect(540)?;
        lock(&connection)?;
        for (name, value) in [
            ("enable_external_access", "false"),
            ("autoinstall_known_extensions", "false"),
            ("autoload_known_extensions", "false"),
            ("allow_community_extensions", "false"),
            ("allow_unsigned_extensions", "false"),
            ("lock_configuration", "true"),
            ("temp_directory", ""),
            ("memory_limit", "488.2 MiB"),
            ("TimeZone", "Etc/GMT-9"),
        ] {
            let sql = format!("SELECT coalesce(current_setting('{name}')::VARCHAR, '')");
            let now: String = connection.query_row(&sql, [], |row| row.get(0))?;
            assert_eq!(now, value, "{name}");
        }
        for open_again in [
            "SET enable_external_access = true",
            "SET lock_configuration = false",
            "SET memory_limit = '8GB'",
            "SET temp_directory = '/tmp'",
            "RESET memory_limit",
            "SET GLOBAL autoload_known_extensions = true",
        ] {
            assert!(
                connection.execute_batch(open_again).is_err(),
                "{open_again}"
            );
        }
        Ok(())
    }
}
