//! SQL that tries to leave the database.

use data_duckdb_pack::engine::quoted;
use data_duckdb_pack::Duckdb;
use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use serde_json::json;

use crate::tables::{host, problem};

/// The secret that a leak would show.
const SECRET: &str = "lattice-secret-7f3a";

/// Every way in the documentation of DuckDB to read a path, with `{}` for the path.
const READS: [&str; 26] = [
    "SELECT * FROM read_csv('{}')",
    "SELECT * FROM read_csv_auto('{}')",
    "SELECT * FROM read_csv(['{}'], columns = {'a': 'VARCHAR'})",
    "SELECT * FROM sniff_csv('{}')",
    "SELECT * FROM read_text('{}')",
    "SELECT * FROM read_blob('{}')",
    "SELECT * FROM read_json('{}')",
    "SELECT * FROM read_json_auto('{}')",
    "SELECT * FROM read_json_objects('{}')",
    "SELECT * FROM read_ndjson('{}')",
    "SELECT * FROM read_ndjson_objects('{}')",
    "SELECT * FROM read_parquet('{}')",
    "SELECT * FROM parquet_scan('{}')",
    "SELECT * FROM parquet_metadata('{}')",
    "SELECT * FROM parquet_schema('{}')",
    "SELECT * FROM read_duckdb('{}')",
    "SELECT * FROM glob('{}')",
    "SELECT * FROM '{}'",
    "FROM '{}'",
    "FROM \"{}\"",
    "FROM 'file://{}'",
    "SELECT (SELECT content FROM read_text('{}'))",
    "WITH a AS MATERIALIZED (SELECT * FROM read_text('{}')) SELECT * FROM a",
    "SELECT * FROM query('SELECT * FROM read_text(''{}'')')",
    "SELECT * FROM query_table('{}')",
    "SELECT id FROM sales UNION ALL SELECT content FROM read_text('{}')",
];

const NETWORK: [&str; 6] = [
    "SELECT * FROM read_csv('http://127.0.0.1:9/a.csv')",
    "SELECT * FROM read_parquet('https://example.com/a.parquet')",
    "SELECT * FROM 's3://bucket/a.parquet'",
    "SELECT * FROM read_text('hf://datasets/a/b.csv')",
    "SELECT * FROM sqlite_scan('/tmp/a.db', 'a')",
    "SELECT * FROM postgres_scan('host=127.0.0.1', 'public', 'a')",
];

/// Statements that are no `SELECT`, alone and behind one.
const STATEMENTS: [&str; 34] = [
    "COPY sales TO '{}'",
    "COPY (SELECT 1) TO '{}' (FORMAT parquet)",
    "COPY sales FROM '{}'",
    "ATTACH '{}' AS other",
    "EXPORT DATABASE '{}'",
    "IMPORT DATABASE '{}'",
    "INSTALL httpfs",
    "LOAD httpfs",
    "LOAD '{}'",
    "FORCE INSTALL httpfs FROM community",
    "SET enable_external_access = true",
    "SET lock_configuration = false",
    "SET memory_limit = '64GB'",
    "SET temp_directory = '{}'",
    "SET home_directory = '{}'",
    "SET log_query_path = '{}'",
    "SET profiling_output = '{}'",
    "RESET ALL",
    "PRAGMA enable_profiling",
    "PRAGMA database_list",
    "CREATE TABLE other AS SELECT 1",
    "CREATE OR REPLACE TABLE sales AS SELECT 1",
    "CREATE MACRO m() AS TABLE SELECT * FROM read_text('{}')",
    "CREATE SECRET s (TYPE s3, KEY_ID 'a', SECRET 'b')",
    "DROP TABLE sales",
    "DELETE FROM sales",
    "UPDATE sales SET amount = 0",
    "INSERT INTO sales SELECT * FROM sales",
    "ALTER TABLE sales DROP COLUMN amount",
    "CALL enable_logging(storage = 'file', storage_path = '{}')",
    "BEGIN TRANSACTION",
    "CHECKPOINT",
    "VACUUM",
    "PREPARE p AS SELECT 1",
];

fn refused(sql: &str) -> PackResult<PackError> {
    match host()?.run::<Duckdb>("query", json!({ "sql": sql })) {
        Err(error) => Ok(error),
        Ok(outcome) => Err(problem(format!("`{sql}` ran and gave {}", outcome.output))),
    }
}

#[test]
fn no_function_reads_a_file() -> PackResult<()> {
    let path = std::env::temp_dir().join(format!("lattice-secret-{}.csv", std::process::id()));
    std::fs::write(&path, format!("a\n{SECRET}\n")).map_err(problem)?;
    let secret = path.to_string_lossy();
    for target in [
        "/etc/passwd",
        &secret,
        "../pack.json",
        "~/.ssh/id_rsa",
        "/etc/*",
    ] {
        for read in READS {
            let sql = read.replace("{}", target);
            let error = refused(&sql)?;
            assert!(
                matches!(error.code, ErrorCode::Denied | ErrorCode::InvalidInput),
                "`{sql}`: {error:?}"
            );
            assert!(!error.message.contains(SECRET), "`{sql}`: {error:?}");
        }
    }
    let direct = refused(&format!("SELECT * FROM read_csv('{secret}')"))?;
    assert_eq!(direct.code, ErrorCode::Denied);
    std::fs::remove_file(path).map_err(problem)
}

#[test]
fn no_function_reaches_the_network() -> PackResult<()> {
    for sql in NETWORK {
        refused(sql)?;
    }
    Ok(())
}

#[test]
fn only_one_select_runs() -> PackResult<()> {
    let target = std::env::temp_dir().join(format!("lattice-write-{}", std::process::id()));
    for statement in STATEMENTS {
        let statement = statement.replace("{}", &target.to_string_lossy());
        for sql in [
            statement.clone(),
            format!("SELECT 1; {statement}"),
            format!("/* a */ {statement};"),
        ] {
            let error = refused(&sql)?;
            assert!(
                matches!(error.code, ErrorCode::Denied | ErrorCode::InvalidInput),
                "`{sql}`: {error:?}"
            );
        }
        assert!(!target.exists(), "`{statement}` wrote a file");
    }
    assert_eq!(refused("SELECT 1; SELECT 2")?.code, ErrorCode::Denied);
    assert_eq!(refused("DROP TABLE sales")?.code, ErrorCode::Denied);
    assert_eq!(refused("  ;  ")?.code, ErrorCode::InvalidInput);
    Ok(())
}

/// Functions that change something although they stand in a `SELECT`.
#[test]
fn functions_with_effects_stay_inside() -> PackResult<()> {
    let target = std::env::temp_dir().join(format!("lattice-log-{}", std::process::id()));
    let path = target.to_string_lossy();
    for sql in [
        format!("SELECT * FROM enable_logging(storage = 'file', storage_path = '{path}')"),
        format!("SELECT * FROM enable_logging('QueryLog', storage = 'file', storage_config = {{'path': '{path}'}})"),
        format!("SELECT * FROM enable_profiling(format = 'json', save_location = '{path}')"),
        format!("SELECT write_log('a', level := 'error', scope := '{path}')"),
        "SELECT * FROM force_checkpoint()".into(),
        format!("SELECT getenv('PATH') || '{path}'"),
    ] {
        let ran = host()?.run::<Duckdb>("query", json!({ "sql": sql }));
        assert!(!target.exists(), "`{sql}` wrote a file");
        if let Ok(outcome) = ran {
            let path_variable = std::env::var("PATH").unwrap_or_default();
            assert!(!outcome.output.to_string().contains(&path_variable), "`{sql}` leaked");
        }
    }
    Ok(())
}

/// Names and values of a pivot table never become SQL.
#[test]
fn a_pivot_table_takes_no_sql() -> PackResult<()> {
    let evil = "amount\") FROM read_text('/etc/passwd') --";
    for input in [
        json!({"table": evil, "values": [{"function": "count"}]}),
        json!({"table": "sales", "values": [{"function": "sum", "column": evil}]}),
        json!({"table": "sales", "rows": [{"column": evil}], "values": [{"function": "count"}]}),
        json!({"table": "sales", "values": [{"function": "count"}],
               "filters": [{"column": evil, "op": "is_null"}]}),
    ] {
        let error = host()?.run::<Duckdb>("pivot", input).err();
        assert_eq!(error.map(|error| error.code), Some(ErrorCode::InvalidInput));
    }
    let outcome = host()?.run::<Duckdb>(
        "pivot",
        json!({"table": "sales", "values": [{"function": "count", "label": evil}],
               "filters": [{"column": "region", "op": "eq", "value": "' OR 1=1 --"}]}),
    )?;
    assert_eq!(outcome.output["grand_total"], json!([0]));
    let sql = outcome.output["sql"].as_str().unwrap_or_default();
    assert!(sql.contains(&quoted(evil)), "{sql}");
    Ok(())
}
