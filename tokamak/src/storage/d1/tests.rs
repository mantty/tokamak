use std::fs;
use std::time::Instant;

use serde_json::{Value as Json, json};

use super::{
    D1Database, Migrations, Output, Param, TRANSACTION_REFUSED, Value, allowed_name,
    allowed_pragma, boolean, describe, is_blank, run_query, run_script,
};
use crate::storage::sqlite;
use crate::storage::store::{Location, Open};
use crate::sync::mutex::lock;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn database() -> TestResult<(tempfile::TempDir, D1Database)> {
    let directory = tempfile::tempdir()?;
    let database = D1Database::open(&Location {
        path: directory.path().join("d1.sqlite"),
        scratch: directory.path().join("scratch"),
    })?;
    Ok((directory, database))
}

/// Run one query through the service and return its first result.
fn query(database: &D1Database, sql: &str) -> TestResult<Json> {
    let (body, _) = database.query(&json!({ "sql": sql }).to_string(), "ROWS_AND_COLUMNS");
    let response: Json = serde_json::from_str(&body)?;
    Ok(response.get(0).cloned().unwrap_or(response))
}

fn rows(database: &D1Database, sql: &str) -> TestResult<Json> {
    let result = query(database, sql)?;
    result["results"]["rows"]
        .as_array()
        .map(|rows| Json::Array(rows.clone()))
        .ok_or_else(|| format!("{sql} failed: {result}").into())
}

fn error(database: &D1Database, sql: &str) -> TestResult<String> {
    let result = query(database, sql)?;
    result["error"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{sql} succeeded: {result}").into())
}

#[test]
fn supports_every_d1_feature() -> TestResult {
    let (_directory, database) = database()?;
    let setup = [
        "CREATE VIRTUAL TABLE docs USING fts5(body)",
        "CREATE VIRTUAL TABLE terms USING fts5vocab(docs, row)",
        "CREATE VIRTUAL TABLE boxes USING rtree(id, min_x, max_x)",
        "CREATE VIRTUAL TABLE small_boxes USING rtree_i32(id, min_x, max_x)",
        "CREATE TABLE items (id INTEGER PRIMARY KEY, price REAL, doubled REAL GENERATED ALWAYS AS (price * 2))",
        "INSERT INTO docs VALUES ('hello world'), ('goodbye world')",
        "INSERT INTO boxes VALUES (1, 0, 10)",
        "INSERT INTO items (price) VALUES (1), (2), (3)",
    ];
    for sql in setup {
        rows(&database, sql)?;
    }
    let checks = [
        (
            "SELECT body FROM docs WHERE docs MATCH 'hello'",
            json!([["hello world"]]),
        ),
        (
            "SELECT term, doc FROM terms WHERE term = 'world'",
            json!([["world", 2]]),
        ),
        (
            "SELECT id FROM boxes WHERE min_x <= 5 AND max_x >= 5",
            json!([[1]]),
        ),
        (
            "SELECT json_extract('{\"a\":[1,2]}', '$.a[1]'), json(jsonb('[1]'))",
            json!([[2, "[1]"]]),
        ),
        (
            "SELECT round(sqrt(16) + pi(), 2), floor(2.5)",
            json!([[7.14, 2.0]]),
        ),
        (
            "SELECT id, sum(price) OVER (ORDER BY id) FROM items ORDER BY id LIMIT 2",
            json!([[1, 1.0], [2, 3.0]]),
        ),
        ("SELECT doubled FROM items WHERE id = 3", json!([[6.0]])),
        (
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 3) SELECT sum(x) FROM n",
            json!([[6]]),
        ),
    ];
    for (sql, expected) in checks {
        assert_eq!(rows(&database, sql)?, expected, "{sql}");
    }
    Ok(())
}

#[test]
fn supports_d1_statement_forms_and_pragmas() -> TestResult {
    let (_directory, database) = database()?;
    for sql in [
        "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, extra TEXT)",
        "INSERT INTO t (name) VALUES ('a'), ('b'), ('c') ON CONFLICT DO NOTHING",
        "UPDATE t SET name = 'z' ORDER BY id DESC LIMIT 1",
        "DELETE FROM t ORDER BY id LIMIT 1",
        "ALTER TABLE t RENAME TO renamed",
        "ALTER TABLE renamed DROP COLUMN extra",
        "PRAGMA defer_foreign_keys = ON",
        "PRAGMA foreign_keys = OFF",
        "PRAGMA optimize",
    ] {
        rows(&database, sql)?;
    }
    assert_eq!(
        rows(&database, "SELECT name FROM renamed ORDER BY id")?,
        json!([["b"], ["z"]])
    );
    assert_eq!(
        rows(
            &database,
            "INSERT INTO renamed (name) VALUES ('d') RETURNING id"
        )?,
        json!([[4]])
    );
    assert_eq!(
        rows(&database, "SELECT name FROM pragma_table_info('renamed')")?,
        json!([["id"], ["name"]])
    );
    assert_eq!(
        rows(&database, "PRAGMA foreign_keys")?,
        json!([[1]]),
        "D1 runs each query in a transaction, where foreign_keys cannot change"
    );
    assert!(rows(&database, "PRAGMA table_list")?.as_array().is_some());
    Ok(())
}

#[test]
fn refuses_what_d1_refuses() -> TestResult {
    let (_directory, database) = database()?;
    rows(&database, "CREATE TABLE t (x)")?;
    for sql in [
        "ATTACH DATABASE 'other.sqlite' AS other",
        "CREATE TEMP TABLE scratch (x)",
        "CREATE TEMP VIEW recent AS SELECT 1",
        "CREATE TABLE _cf_reserved (x)",
        "ALTER TABLE t RENAME TO _CF_T",
        "PRAGMA journal_mode = DELETE",
        "PRAGMA page_size = 1024",
        "SELECT sqlite_version()",
        "CREATE VIRTUAL TABLE old USING fts4(body)",
        "CREATE VIRTUAL TABLE series USING generate_series",
    ] {
        let message = error(&database, sql)?;
        assert!(message.starts_with("not authorized"), "{sql}: {message}");
    }
    for sql in [
        "BEGIN",
        "BEGIN TRANSACTION",
        "SAVEPOINT s",
        "RELEASE s",
        "COMMIT",
    ] {
        assert_eq!(error(&database, sql)?, TRANSACTION_REFUSED, "{sql}");
    }
    Ok(())
}

#[test]
fn applies_d1_limits() -> TestResult {
    let (_directory, database) = database()?;
    let columns: Vec<String> = (0..101).map(|index| format!("c{index}")).collect();
    let wide = format!("CREATE TABLE wide ({})", columns.join(", "));
    let compound = ["SELECT 1"; 6].join(" UNION ALL ");
    let placeholders = ["?"; 101].join(", ");

    for (sql, refusal) in [
        (wide, "too many columns"),
        (compound, "too many terms in compound SELECT"),
        (format!("SELECT {placeholders}"), "too many SQL variables"),
        (
            "SELECT zeroblob(2000001)".to_owned(),
            "string or blob too big",
        ),
        (
            format!("SELECT '{}'", "x".repeat(100_000)),
            "statement too long",
        ),
    ] {
        let message = error(&database, &sql)?;
        assert!(message.starts_with(refusal), "{refusal}: {message}");
    }
    rows(&database, "SELECT length(zeroblob(2000000))")?;
    Ok(())
}

#[test]
fn interrupts_a_query_past_its_deadline() -> TestResult {
    let (_directory, database) = database()?;
    let session = lock(&database.session);
    *lock(&session.access.deadline) = Some(Instant::now());

    let result = run_query(
        &session.connection,
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT count(*) FROM n",
        &[],
    );

    assert_eq!(
        result.err().as_deref(),
        Some("interrupted: SQLITE_INTERRUPT")
    );
    Ok(())
}

#[test]
fn runs_a_batch_in_one_transaction() -> TestResult {
    let (_directory, database) = database()?;
    rows(&database, "CREATE TABLE t (id INTEGER PRIMARY KEY)")?;
    let batch = json!([
        { "sql": "INSERT INTO t VALUES (?)", "params": [1] },
        { "sql": "INSERT INTO t VALUES (?)", "params": [1] },
    ]);

    let (body, _) = database.query(&batch.to_string(), "ROWS_AND_COLUMNS");

    let response: Json = serde_json::from_str(&body)?;
    assert_eq!(response["success"], json!(false));
    assert_eq!(rows(&database, "SELECT count(*) FROM t")?, json!([[0]]));
    Ok(())
}

#[test]
fn reports_results_and_metadata_as_local_d1_does() -> TestResult {
    let (_directory, database) = database()?;
    rows(
        &database,
        "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, data BLOB)",
    )?;
    let insert =
        json!({ "sql": "INSERT INTO t (name, data) VALUES (?, ?)", "params": ["a", [1, 2]] });

    let (body, _) = database.query(&insert.to_string(), "NONE");
    let (objects, _) = database.query(
        &json!({ "sql": "SELECT * FROM t" }).to_string(),
        "ARRAY_OF_OBJECTS",
    );

    let inserted: Json = serde_json::from_str(&body)?;
    assert_eq!(inserted[0]["success"], json!(true));
    assert!(
        objects.starts_with(
            r#"[{"success":true,"results":[{"id":1,"name":"a","data":[1,2]}],"meta":{"served_by""#
        ),
        "{objects}"
    );
    Ok(())
}

#[test]
fn reports_the_metadata_of_a_write_as_local_d1_does() -> TestResult {
    let (_directory, database) = database()?;
    rows(
        &database,
        "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, data BLOB)",
    )?;
    let insert =
        json!({ "sql": "INSERT INTO t (name, data) VALUES (?, ?)", "params": ["a", [1, 2]] });
    let (body, _) = database.query(&insert.to_string(), "NONE");

    let inserted: Json = serde_json::from_str(&body)?;
    let meta = &inserted[0]["meta"];
    assert_eq!(meta["served_by"], json!("tokamak.db"));
    assert_eq!(meta["total_attempts"], json!(1));
    assert_eq!(meta["changes"], json!(1));
    assert_eq!(meta["last_row_id"], json!(1));
    assert_eq!(meta["changed_db"], json!(true));
    assert_eq!(meta["rows_written"], json!(1));
    assert!(meta["size_after"].as_u64().is_some_and(|size| size > 0));
    assert!(meta["duration"].as_f64().is_some());
    Ok(())
}

#[test]
fn advances_the_bookmark_only_when_a_transaction_writes() -> TestResult {
    let (_directory, database) = database()?;
    let select = json!({ "sql": "SELECT 1" }).to_string();
    let (_, initial) = database.query(&select, "NONE");
    let (_, read) = database.query(&select, "NONE");
    let (_, created) = database.query(&json!({ "sql": "CREATE TABLE t (x)" }).to_string(), "NONE");
    let (_, failed) = database.query(
        &json!({ "sql": "INSERT INTO missing VALUES (1)" }).to_string(),
        "NONE",
    );

    assert_eq!(initial, "00000000");
    assert_eq!(read, initial);
    assert_eq!(created, "00000001");
    assert_eq!(failed, created);
    Ok(())
}

#[test]
fn rejects_batches_without_statements() -> TestResult {
    let (_directory, database) = database()?;
    let (body, _) = database.query(&json!([{ "sql": "\n  -- nothing" }]).to_string(), "NONE");

    assert_eq!(
        body,
        r#"{"success":false,"error":"No SQL statements detected."}"#
    );
    assert!(is_blank("  -- a\n\t-- b\n"));
    assert!(!is_blank("-- unindented"));
    assert!(!is_blank("  -- a\nSELECT 1"));
    Ok(())
}

#[test]
fn binds_numbers_as_reals_and_arrays_as_blobs() -> TestResult {
    let (_directory, database) = database()?;
    let session = lock(&database.session);

    let bound = run_query(
        &session.connection,
        "SELECT typeof(?), typeof(?), typeof(?), typeof(?)",
        &[
            Param::Number(1.0),
            Param::Text("1".to_owned()),
            Param::Blob(vec![1]),
            Param::Null,
        ],
    )?;

    assert_eq!(
        serde_json::to_value(&bound.rows)?,
        json!([["real", "text", "blob", "null"]])
    );
    Ok(())
}

fn migrations(directory: &std::path::Path, files: &[(&str, &str)]) -> TestResult<Migrations> {
    let root = directory.join("migrations");
    for (name, sql) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().ok_or("migration has no directory")?)?;
        fs::write(path, sql)?;
    }
    Ok(Migrations {
        directory: root,
        names: files.iter().map(|(name, _)| (*name).to_owned()).collect(),
        table: "d1_migrations".to_owned(),
    })
}

#[test]
fn applies_migrations_once_in_order() -> TestResult {
    let (directory, database) = database()?;
    let migrations = migrations(
        directory.path(),
        &[
            ("0001_init.sql", "-- create\nCREATE TABLE t (x);\n"),
            (
                "0002_seed/migration.sql",
                "INSERT INTO t VALUES (1);\nINSERT INTO t VALUES (2);",
            ),
        ],
    )?;

    database.migrate(&migrations)?;
    database.migrate(&migrations)?;

    assert_eq!(rows(&database, "SELECT count(*) FROM t")?, json!([[2]]));
    assert_eq!(
        rows(&database, "SELECT id, name FROM d1_migrations ORDER BY id")?,
        json!([[1, "0001_init.sql"], [2, "0002_seed/migration.sql"]])
    );
    Ok(())
}

#[test]
fn stops_at_a_failed_migration_and_rolls_it_back() -> TestResult {
    let (directory, database) = database()?;
    let migrations = migrations(
        directory.path(),
        &[
            ("0001_init.sql", "CREATE TABLE t (x);"),
            (
                "0002_broken.sql",
                "INSERT INTO t VALUES (1);\nINSERT INTO missing VALUES (1);",
            ),
            ("0003_after.sql", "CREATE TABLE after (x);"),
        ],
    )?;

    let failure = database.migrate(&migrations).err();

    assert_eq!(
        failure.as_deref(),
        Some("Migration 0002_broken.sql failed: no such table: missing: SQLITE_ERROR")
    );
    assert_eq!(rows(&database, "SELECT count(*) FROM t")?, json!([[0]]));
    assert_eq!(
        rows(&database, "SELECT name FROM d1_migrations")?,
        json!([["0001_init.sql"]])
    );
    assert!(error(&database, "SELECT * FROM after")?.starts_with("no such table"));
    Ok(())
}

#[test]
fn migrations_run_under_the_authorizer() -> TestResult {
    let (directory, database) = database()?;
    let migrations = migrations(
        directory.path(),
        &[("0001.sql", "BEGIN;\nCREATE TABLE t (x);\nCOMMIT;")],
    )?;

    let failure = database.migrate(&migrations).err();

    assert_eq!(
        failure,
        Some(format!("Migration 0001.sql failed: {TRANSACTION_REFUSED}"))
    );
    Ok(())
}

#[test]
fn reserves_names_beginning_cf_in_any_case() {
    for (name, allowed) in [
        ("users", true),
        ("_cf", true),
        ("cf_users", true),
        ("_cf_KV", false),
        ("_CF_metadata", false),
    ] {
        assert_eq!(allowed_name(name), allowed, "{name}");
    }
}

#[test]
fn permits_introspection_pragmas_for_allowed_names() {
    for (pragma, argument, allowed) in [
        ("table_list", None, true),
        ("table_info", Some("users"), true),
        ("table_info", Some("_cf_KV"), false),
        ("index_list", None, false),
        ("TABLE_LIST", None, false),
    ] {
        assert_eq!(
            allowed_pragma(pragma, argument),
            allowed,
            "{pragma} {argument:?}"
        );
    }
}

#[test]
fn permits_pragmas_with_their_argument_forms() {
    for (pragma, argument, allowed) in [
        ("page_size", None, true),
        ("page_size", Some("4096"), false),
        ("foreign_keys", Some("OFF"), true),
        ("foreign_keys", None, true),
        ("foreign_keys", Some("maybe"), false),
        ("quick_check", Some("10"), true),
        ("optimize", None, true),
        ("optimize", Some("65538"), true),
        ("optimize", Some("all"), false),
        ("journal_mode", Some("delete"), false),
    ] {
        assert_eq!(
            allowed_pragma(pragma, argument),
            allowed,
            "{pragma} {argument:?}"
        );
    }
}

#[test]
fn reads_booleans_as_workerd_does() {
    for value in ["1", "0", "ON", "'yes'", "\"false\"", "trueish", "Offline"] {
        assert!(boolean(value), "{value}");
    }
    for value in ["", "2", "maybe", "'tr'"] {
        assert!(!boolean(value), "{value}");
    }
}

fn connection() -> Result<(tempfile::TempDir, rusqlite::Connection), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let connection = sqlite::open(&directory.path().join("d1.sqlite"))?;
    Ok((directory, connection))
}

#[test]
fn returns_the_last_statements_rows_and_counters() -> TestResult {
    let (_directory, connection) = connection()?;
    run_script(
        &connection,
        "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, data BLOB);",
    )?;

    let inserted = run_query(
        &connection,
        "INSERT INTO t (name, data) VALUES (?, ?)",
        &[Param::Text("a".to_owned()), Param::Blob(vec![1, 2])],
    )?;
    let rows = run_query(
        &connection,
        "INSERT INTO t (name) VALUES ('b'); SELECT id, name, data, 1.5 AS real FROM t WHERE id > ?",
        &[Param::Number(0.0)],
    )?;

    assert_eq!(inserted.rows_written, 1);
    assert_eq!(rows.columns, ["id", "name", "data", "real"]);
    assert_eq!(
        rows.rows,
        [
            vec![
                Value::Integer(1),
                Value::Text("a".to_owned()),
                Value::Blob(vec![1, 2]),
                Value::Real(1.5)
            ],
            vec![
                Value::Integer(2),
                Value::Text("b".to_owned()),
                Value::Null,
                Value::Real(1.5)
            ],
        ]
    );
    assert_eq!(rows.rows_read, 2);
    Ok(())
}

#[test]
fn refuses_parameters_before_the_last_statement() -> TestResult {
    let (_directory, connection) = connection()?;

    let errors = [
        (
            run_query(&connection, "SELECT ?; SELECT 1", &[]).err(),
            "When executing multiple SQL statements in a single call, only the last \
             statement can have parameters.",
        ),
        (
            run_query(&connection, "SELECT ?", &[]).err(),
            "Wrong number of parameter bindings for SQL query.",
        ),
        (
            run_query(&connection, "  -- nothing", &[]).err(),
            "SQL code did not contain a statement.",
        ),
    ];

    for (error, expected) in errors {
        assert_eq!(error.as_deref(), Some(expected));
    }
    Ok(())
}

#[test]
fn describes_errors_as_workerd_does() -> TestResult {
    let (_directory, connection) = connection()?;
    run_script(&connection, "CREATE TABLE t (id INTEGER PRIMARY KEY)")?;
    run_query(&connection, "INSERT INTO t VALUES (1)", &[])?;

    let errors = [
        (
            run_query(&connection, "SELECT * FROM missing", &[]).err(),
            "no such table: missing: SQLITE_ERROR",
        ),
        (
            run_query(&connection, "SELECT * FORM t", &[]).err(),
            "near \"FORM\": syntax error at offset 9: SQLITE_ERROR",
        ),
        (
            run_query(&connection, "INSERT INTO t VALUES (1)", &[]).err(),
            "UNIQUE constraint failed: t.id: SQLITE_CONSTRAINT (extended: \
             SQLITE_CONSTRAINT_PRIMARYKEY)",
        ),
        (
            Some(describe("oops", -1, 99, 99)),
            "oops: SQLITE_UNKNOWN_ERROR_CODE(99)",
        ),
    ];

    for (error, expected) in errors {
        assert_eq!(error.as_deref(), Some(expected));
    }
    Ok(())
}

#[test]
fn runs_scripts_with_comments_between_statements() -> TestResult {
    let (_directory, connection) = connection()?;

    run_script(
        &connection,
        "-- setup\nCREATE TABLE t (x);\n/* seed */ INSERT INTO t VALUES (1);\n-- end",
    )?;

    let rows = run_query(&connection, "SELECT x FROM t", &[])?;
    assert_eq!(
        rows,
        Output {
            columns: vec!["x".to_owned()],
            rows: vec![vec![Value::Integer(1)]],
            rows_read: 1,
            rows_written: 0,
        }
    );
    Ok(())
}
