//! D1 databases: the service a `D1Database` binding sends queries to, run
//! over SQLite as local D1 runs them.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::{CStr, c_int};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, slice};

use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::{Connection, TransactionState, ffi};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use super::sqlite;
use super::store::{Location, Open, SQLITE_FILES, text};
use crate::sync::mutex::lock;

/// The longest a query runs before it is interrupted.
const QUERY_TIME_LIMIT: Duration = Duration::from_secs(30);

/// Virtual machine instructions between checks of the query time limit.
const TIME_LIMIT_CHECK_INTERVAL: c_int = 10_000;

/// Per-connection limits: workerd's, with D1's documented string, blob and
/// row size in place of workerd's larger one.
const LIMITS: [(Limit, i32); 12] = [
    (Limit::SQLITE_LIMIT_LENGTH, 2_000_000),
    (Limit::SQLITE_LIMIT_SQL_LENGTH, 100_000),
    (Limit::SQLITE_LIMIT_COLUMN, 100),
    (Limit::SQLITE_LIMIT_EXPR_DEPTH, 100),
    (Limit::SQLITE_LIMIT_COMPOUND_SELECT, 5),
    (Limit::SQLITE_LIMIT_VDBE_OP, 25_000),
    (Limit::SQLITE_LIMIT_FUNCTION_ARG, 127),
    (Limit::SQLITE_LIMIT_ATTACHED, 0),
    (Limit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH, 50),
    (Limit::SQLITE_LIMIT_VARIABLE_NUMBER, 100),
    (Limit::SQLITE_LIMIT_TRIGGER_DEPTH, 10),
    (Limit::SQLITE_LIMIT_WORKER_THREADS, 0),
];

/// The `served_by` value in query metadata.
const SERVED_BY: &str = "tokamak.db";

/// The `total_attempts` value in query metadata: each query runs once.
const TOTAL_ATTEMPTS: u32 = 1;

/// A D1 binding's packaged migrations.
#[derive(Clone, Debug)]
pub(crate) struct Migrations {
    /// The binding's packaged migrations directory.
    pub(crate) directory: PathBuf,
    /// Migrations, relative to `directory`, in the order they apply.
    pub(crate) names: Vec<String>,
    /// Table recording applied migrations.
    pub(crate) table: String,
}

/// A D1 database on its one connection.
#[derive(Debug)]
pub(crate) struct D1Database {
    session: Mutex<Session>,
}

#[derive(Debug)]
struct Session {
    connection: Connection,
    access: Arc<Access>,
    /// The database's `user_version`: the count of committed write
    /// transactions, which bookmarks show.
    version: Cell<i32>,
}

/// What the authorizer and progress handler share with the session.
#[derive(Debug, Default)]
struct Access {
    /// Set while tokamak's own statements run.
    trusted: AtomicBool,
    /// The message for the last refusal that has one.
    refusal: Mutex<Option<&'static str>>,
    /// When the running query is interrupted.
    deadline: Mutex<Option<Instant>>,
}

impl Open for D1Database {
    const SUFFIX: &'static str = ".sqlite";
    const FILES: &'static [&'static str] = &SQLITE_FILES;

    fn open(location: &Location) -> Result<Self, String> {
        let open = || -> rusqlite::Result<Session> {
            let connection = sqlite::open(&location.path)?;
            let version = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
            let access = Arc::new(Access::default());
            secure(&connection, &access)?;
            Ok(Session {
                connection,
                access,
                version: Cell::new(version),
            })
        };
        let session = open().map_err(text)?;
        Ok(Self {
            session: Mutex::new(session),
        })
    }
}

impl D1Database {
    /// Answer a request to the D1 service's `/query` or `/execute` endpoint.
    ///
    /// `body` is the JSON of one query or several, which run in one
    /// transaction. Returns the response body and the database's bookmark.
    pub(crate) fn query(&self, body: &str, format: &str) -> (String, String) {
        let format = Format::parse(format);
        let request = serde_json::from_str::<Request>(body).map_err(text);
        let (response, bookmark) = {
            let session = lock(&self.session);
            let response =
                request.and_then(|request| session.batch(request.into_queries(), format));
            (response, session.bookmark())
        };
        let body = match response {
            Ok(results) => serde_json::to_string(&results)
                .unwrap_or_else(|error| failure_body(&error.to_string())),
            Err(error) => failure_body(&error),
        };
        (body, bookmark)
    }

    /// Apply the migrations not yet recorded in their table, in order, each
    /// in its own transaction, as Wrangler applies them.
    pub(crate) fn migrate(&self, migrations: &Migrations) -> Result<(), String> {
        if migrations.names.is_empty() {
            return Ok(());
        }
        let session = lock(&self.session);
        let table = quote_identifier(&migrations.table);
        session.transaction(|session| {
            session.untrusted(|connection| {
                run_query(connection, &create_migrations_table(&table), &[])
            })
        })?;
        let applied = session.applied_migrations(&table)?;
        for name in &migrations.names {
            if !applied.contains(name) {
                session
                    .apply_migration(&migrations.directory, name, &table)
                    .map_err(|error| format!("Migration {name} failed: {error}"))?;
            }
        }
        Ok(())
    }
}

/// The body of a failed D1 service response.
pub(crate) fn failure_body(error: &str) -> String {
    let failure = Failure {
        success: false,
        error,
    };
    serde_json::to_string(&failure).unwrap_or_else(|_| {
        r#"{"success":false,"error":"D1 failed to describe an error"}"#.to_owned()
    })
}

/// Set workerd's protections: defensive mode, limits, the authorizer and the
/// query time limit.
fn secure(connection: &Connection, access: &Arc<Access>) -> rusqlite::Result<()> {
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    for (limit, value) in LIMITS {
        connection.set_limit(limit, value)?;
    }
    let authorizer = Arc::clone(access);
    connection.authorizer(Some(move |context: AuthContext<'_>| {
        authorizer.authorize(&context)
    }))?;
    let deadline = Arc::clone(access);
    connection.progress_handler(TIME_LIMIT_CHECK_INTERVAL, Some(move || deadline.expired()))
}

impl Access {
    fn authorize(&self, context: &AuthContext<'_>) -> Authorization {
        if self.trusted.load(Ordering::Relaxed) {
            return Authorization::Allow;
        }
        match authorize(context) {
            Decision::Allow => Authorization::Allow,
            Decision::Deny => Authorization::Deny,
            Decision::Refuse(message) => {
                *lock(&self.refusal) = Some(message);
                Authorization::Deny
            }
        }
    }

    fn expired(&self) -> bool {
        lock(&self.deadline).is_some_and(|deadline| Instant::now() >= deadline)
    }
}

impl Session {
    fn batch(&self, queries: Vec<Query>, format: Format) -> Result<Vec<QueryResult>, String> {
        let queries: Vec<Query> = queries
            .into_iter()
            .filter(|query| !is_blank(&query.sql))
            .collect();
        if queries.is_empty() {
            return Err("No SQL statements detected.".to_owned());
        }
        self.transaction(|session| {
            queries
                .iter()
                .map(|query| session.run(query, format))
                .collect()
        })
    }

    fn run(&self, query: &Query, format: Format) -> Result<QueryResult, String> {
        let params = query
            .params
            .iter()
            .flatten()
            .map(param)
            .collect::<Result<Vec<_>, _>>()?;
        let size_before = self.size()?;
        let changes_before = self.connection.total_changes();
        let last_row_id_before = self.connection.last_insert_rowid();
        let started = Instant::now();
        let output = self.untrusted(|connection| run_query(connection, &query.sql, &params))?;
        let duration = started.elapsed().as_secs_f64() * 1000.0;
        let size_after = self.size()?;
        let changes = self.connection.total_changes() - changes_before;
        let last_row_id = self.connection.last_insert_rowid();
        Ok(QueryResult {
            success: true,
            meta: Meta {
                served_by: SERVED_BY,
                total_attempts: TOTAL_ATTEMPTS,
                duration,
                changes,
                last_row_id,
                changed_db: changes != 0
                    || last_row_id != last_row_id_before
                    || size_after != size_before,
                size_after,
                rows_read: output.rows_read,
                rows_written: output.rows_written,
            },
            results: Results { format, output },
        })
    }

    /// Run `work` in a transaction, committing when it succeeds.
    fn transaction<T>(&self, work: impl FnOnce(&Self) -> Result<T, String>) -> Result<T, String> {
        self.trusted_batch("BEGIN")?;
        let result = work(self).and_then(|value| self.commit().map(|()| value));
        if result.is_err() && !self.connection.is_autocommit() {
            let _ = self.trusted_batch("ROLLBACK");
        }
        result
    }

    /// Commit, advancing the version when the transaction wrote.
    fn commit(&self) -> Result<(), String> {
        let wrote =
            self.connection.transaction_state(Some("main")).ok() == Some(TransactionState::Write);
        let mut version = self.version.get();
        if wrote {
            version = version.wrapping_add(1);
            self.trusted(|connection| connection.pragma_update(None, "user_version", version))
                .map_err(text)?;
        }
        self.trusted_batch("COMMIT")?;
        self.version.set(version);
        Ok(())
    }

    /// A bookmark: the version as hexadecimal, which sorts as it increases.
    fn bookmark(&self) -> String {
        format!("{:08x}", self.version.get().cast_unsigned())
    }

    fn size(&self) -> Result<u64, String> {
        let bytes: i64 = self
            .trusted(|connection| {
                connection.query_row(
                    "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
                    [],
                    |row| row.get(0),
                )
            })
            .map_err(text)?;
        Ok(u64::try_from(bytes).unwrap_or(0))
    }

    fn applied_migrations(&self, table: &str) -> Result<BTreeSet<String>, String> {
        let applied = self.untrusted(|connection| {
            run_query(connection, &format!("SELECT name FROM {table}"), &[])
        })?;
        Ok(applied
            .rows
            .into_iter()
            .flatten()
            .filter_map(|value| match value {
                Value::Text(name) => Some(name),
                _ => None,
            })
            .collect())
    }

    /// Apply the migration `name` in `directory` and record it in `table`, as
    /// one transaction.
    fn apply_migration(&self, directory: &Path, name: &str, table: &str) -> Result<(), String> {
        let sql = fs::read_to_string(directory.join(name)).map_err(text)?;
        let script = format!(
            "{sql}\nINSERT INTO {table} (name)\nvalues ('{}');",
            name.replace('\'', "''")
        );
        self.transaction(|session| session.untrusted(|connection| run_script(connection, &script)))
    }

    fn trusted_batch(&self, sql: &str) -> Result<(), String> {
        self.trusted(|connection| connection.execute_batch(sql))
            .map_err(text)
    }

    fn trusted<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        self.access.trusted.store(true, Ordering::Relaxed);
        let result = work(&self.connection);
        self.access.trusted.store(false, Ordering::Relaxed);
        result
    }

    /// Run application SQL under the authorizer and the query time limit.
    fn untrusted<T>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        lock(&self.access.refusal).take();
        *lock(&self.access.deadline) = Some(Instant::now() + QUERY_TIME_LIMIT);
        let result = work(&self.connection);
        *lock(&self.access.deadline) = None;
        let refusal = lock(&self.access.refusal).take();
        result.map_err(|error| refusal.map_or(error, str::to_owned))
    }
}

/// Wrangler's migrations table.
fn create_migrations_table(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {table}(\n\t\tid         INTEGER PRIMARY KEY AUTOINCREMENT,\n\t\tname       TEXT UNIQUE,\n\t\tapplied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL\n);"
    )
}

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Whether `sql` is empty once indented `--` comment lines are removed, as
/// Miniflare's D1 service skips queries (`/^\s+--.*/gm`).
fn is_blank(sql: &str) -> bool {
    let mut rest = sql;
    let mut line_start = true;
    while let Some(character) = rest.chars().next() {
        let indent = rest.len() - rest.trim_start_matches(is_space).len();
        if line_start && indent > 0 && rest[indent..].starts_with("--") {
            let comment = &rest[indent..];
            rest = &comment[comment.find(is_line_terminator).unwrap_or(comment.len())..];
            line_start = false;
            continue;
        }
        if !is_space(character) {
            return false;
        }
        line_start = is_line_terminator(character);
        rest = &rest[character.len_utf8()..];
    }
    true
}

/// JavaScript's `\s`.
fn is_space(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\x0b' | '\x0c' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn is_line_terminator(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// A statement parameter from its JSON form: blobs are arrays of bytes.
fn param(value: &serde_json::Value) -> Result<Param, String> {
    match value {
        serde_json::Value::Null => Ok(Param::Null),
        serde_json::Value::Number(number) => number
            .as_f64()
            .map(Param::Number)
            .ok_or_else(|| format!("Type 'number' not supported for value '{number}'")),
        serde_json::Value::String(text) => Ok(Param::Text(text.clone())),
        serde_json::Value::Array(bytes) => bytes
            .iter()
            .map(|byte| byte.as_u64().and_then(|byte| u8::try_from(byte).ok()))
            .collect::<Option<Vec<u8>>>()
            .map(Param::Blob)
            .ok_or_else(|| "Type 'object' not supported for value 'array'".to_owned()),
        other => Err(format!(
            "Type '{}' not supported for value '{other}'",
            if other.is_boolean() {
                "boolean"
            } else {
                "object"
            }
        )),
    }
}

/// One query or several.
#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    Batch(Vec<Query>),
    Single(Query),
}

impl Request {
    fn into_queries(self) -> Vec<Query> {
        match self {
            Self::Batch(queries) => queries,
            Self::Single(query) => vec![query],
        }
    }
}

#[derive(Deserialize)]
struct Query {
    sql: String,
    #[serde(default)]
    params: Option<Vec<serde_json::Value>>,
}

/// How result rows are returned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Format {
    /// An object per row, also used for `NONE` and unknown formats.
    ArrayOfObjects,
    /// Column names and an array per row.
    RowsAndColumns,
}

impl Format {
    fn parse(format: &str) -> Self {
        if format == "ROWS_AND_COLUMNS" {
            Self::RowsAndColumns
        } else {
            Self::ArrayOfObjects
        }
    }
}

#[derive(Serialize)]
struct QueryResult {
    success: bool,
    results: Results,
    meta: Meta,
}

#[derive(Serialize)]
struct Failure<'a> {
    success: bool,
    error: &'a str,
}

#[derive(Serialize)]
struct Meta {
    served_by: &'static str,
    total_attempts: u32,
    duration: f64,
    changes: u64,
    last_row_id: i64,
    changed_db: bool,
    size_after: u64,
    rows_read: u64,
    rows_written: u64,
}

struct Results {
    format: Format,
    output: Output,
}

impl Serialize for Results {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Output { columns, rows, .. } = &self.output;
        match self.format {
            Format::RowsAndColumns => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("columns", columns)?;
                map.serialize_entry("rows", rows)?;
                map.end()
            }
            Format::ArrayOfObjects => {
                serializer.collect_seq(rows.iter().map(|row| RowObject { columns, row }))
            }
        }
    }
}

/// A row as an object whose keys follow the column order.
struct RowObject<'a> {
    columns: &'a [String],
    row: &'a [Value],
}

impl Serialize for RowObject<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.columns.iter().zip(self.row))
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Integer(integer) => serializer.serialize_i64(*integer),
            Self::Real(real) => serializer.serialize_f64(*real),
            Self::Text(text) => serializer.serialize_str(text),
            Self::Blob(bytes) => serializer.collect_seq(bytes),
        }
    }
}

#[cfg(test)]
mod tests;

// D1's SQL authorizer: what workerd's `SqliteDatabase::isAuthorized` allows
// under the `SqlStorageRegulator` that local D1 runs queries with, at workerd
// v1.20260825.1 (`src/workerd/util/sqlite.c++`, `src/workerd/api/sql.c++`).

/// workerd's message for a refused `BEGIN` or `SAVEPOINT`.
pub(super) const TRANSACTION_REFUSED: &str = "To execute a transaction, please use the \
    state.storage.transaction() or state.storage.transactionSync() APIs instead of the SQL \
    BEGIN TRANSACTION or SAVEPOINT statements. The JavaScript API is safer because it will \
    automatically roll back on exceptions, and because it interacts correctly with Durable \
    Objects' automatic atomic write coalescing.";

/// Whether D1 permits an action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Decision {
    Allow,
    Deny,
    /// Denied with a message that replaces SQLite's "not authorized".
    Refuse(&'static str),
}

impl From<bool> for Decision {
    fn from(allowed: bool) -> Self {
        if allowed { Self::Allow } else { Self::Deny }
    }
}

/// Decide an action a statement being prepared needs.
pub(super) fn authorize(context: &AuthContext<'_>) -> Decision {
    // SQLite passes the database name in the first argument of these two, and
    // workerd's patch passes a rename's destination where the name would be.
    let (database, destination) = match context.action {
        AuthAction::AlterTable { database_name, .. } => {
            (Some(database_name), context.database_name)
        }
        AuthAction::Detach { database_name } => (Some(database_name), None),
        _ => (context.database_name, None),
    };
    match database {
        Some("temp") => return authorize_temporary(&context.action).into(),
        Some(name) if name != "main" => return Decision::Deny,
        _ => {}
    }
    authorize_main(&context.action, destination)
}

fn authorize_main(action: &AuthAction<'_>, destination: Option<&str>) -> Decision {
    match *action {
        AuthAction::Select | AuthAction::Analyze { .. } | AuthAction::Recursive => Decision::Allow,
        AuthAction::CreateTable { table_name: name }
        | AuthAction::Delete { table_name: name }
        | AuthAction::DropTable { table_name: name }
        | AuthAction::Insert { table_name: name }
        | AuthAction::CreateView { view_name: name }
        | AuthAction::DropView { view_name: name }
        | AuthAction::Reindex { index_name: name }
        | AuthAction::Read {
            table_name: name, ..
        }
        | AuthAction::Update {
            table_name: name, ..
        } => allowed_name(name).into(),
        AuthAction::AlterTable { table_name, .. } => {
            (allowed_name(table_name) && destination.is_none_or(allowed_name)).into()
        }
        AuthAction::CreateIndex {
            index_name: first,
            table_name: second,
        }
        | AuthAction::DropIndex {
            index_name: first,
            table_name: second,
        }
        | AuthAction::CreateTrigger {
            trigger_name: first,
            table_name: second,
        }
        | AuthAction::DropTrigger {
            trigger_name: first,
            table_name: second,
        } => (allowed_name(first) && allowed_name(second)).into(),
        AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => {
            Decision::Refuse(TRANSACTION_REFUSED)
        }
        AuthAction::Pragma {
            pragma_name,
            pragma_value,
        } => allowed_pragma(pragma_name, pragma_value).into(),
        AuthAction::Function { function_name } => FUNCTIONS.contains(&function_name).into(),
        AuthAction::CreateVtable {
            table_name,
            module_name,
        }
        | AuthAction::DropVtable {
            table_name,
            module_name,
        } => (MODULES
            .iter()
            .any(|module| module.eq_ignore_ascii_case(module_name))
            && allowed_name(table_name))
        .into(),
        _ => Decision::Deny,
    }
}

/// The temporary database admits only reads and writes of existing names.
fn authorize_temporary(action: &AuthAction<'_>) -> bool {
    match *action {
        AuthAction::Read { table_name, .. } | AuthAction::Update { table_name, .. } => {
            allowed_name(table_name)
        }
        _ => false,
    }
}

/// Names beginning `_cf_`, in any case, belong to the platform.
fn allowed_name(name: &str) -> bool {
    !name
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("_cf_"))
}

fn allowed_pragma(pragma: &str, argument: Option<&str>) -> bool {
    match pragma {
        "table_list" => return true,
        "table_info" | "table_xinfo" => return argument.is_some_and(allowed_name),
        _ => {}
    }
    let Some((_, signature)) = PRAGMAS.iter().find(|(name, _)| *name == pragma) else {
        return false;
    };
    let Some(argument) = argument else {
        return !matches!(signature, Pragma::ObjectName);
    };
    match signature {
        Pragma::NoArgument => false,
        Pragma::Boolean => boolean(argument),
        Pragma::ObjectName | Pragma::OptionalObjectName => allowed_name(argument),
        Pragma::OptionalNumber => argument.trim_start().parse::<i32>().is_ok(),
        Pragma::OptionalNumberOrObjectName => {
            argument.trim_start().parse::<u32>().is_ok() || allowed_name(argument)
        }
    }
}

/// A boolean in any of SQLite's spellings, optionally quoted, compared as
/// workerd does: by prefix, ignoring case.
fn boolean(argument: &str) -> bool {
    let unquoted = ['\'', '"']
        .into_iter()
        .find_map(|quote| {
            argument
                .strip_prefix(quote)
                .and_then(|value| value.strip_suffix(quote))
        })
        .unwrap_or(argument);
    ["true", "false", "yes", "no", "on", "off", "1", "0"]
        .into_iter()
        .any(|word| {
            unquoted
                .get(..word.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(word))
        })
}

/// The arguments a permitted pragma takes.
#[derive(Clone, Copy)]
enum Pragma {
    NoArgument,
    Boolean,
    ObjectName,
    OptionalObjectName,
    OptionalNumber,
    OptionalNumberOrObjectName,
}

const PRAGMAS: &[(&str, Pragma)] = &[
    ("data_version", Pragma::NoArgument),
    ("page_size", Pragma::NoArgument),
    ("case_sensitive_like", Pragma::Boolean),
    ("foreign_keys", Pragma::Boolean),
    ("defer_foreign_keys", Pragma::Boolean),
    ("ignore_check_constraints", Pragma::Boolean),
    ("legacy_alter_table", Pragma::Boolean),
    ("recursive_triggers", Pragma::Boolean),
    ("reverse_unordered_selects", Pragma::Boolean),
    ("foreign_key_check", Pragma::OptionalObjectName),
    ("foreign_key_list", Pragma::ObjectName),
    ("index_info", Pragma::ObjectName),
    ("index_list", Pragma::ObjectName),
    ("index_xinfo", Pragma::ObjectName),
    ("quick_check", Pragma::OptionalNumberOrObjectName),
    ("optimize", Pragma::OptionalNumber),
];

/// Virtual table modules D1 supports.
const MODULES: [&str; 4] = ["fts5", "fts5vocab", "rtree", "rtree_i32"];

/// SQL functions D1 permits.
const FUNCTIONS: &[&str] = &[
    // Core functions.
    "abs",
    "changes",
    "char",
    "coalesce",
    "concat",
    "concat_ws",
    "format",
    "glob",
    "hex",
    "ifnull",
    "iif",
    "instr",
    "last_insert_rowid",
    "length",
    "like",
    "likelihood",
    "likely",
    "load_extension",
    "lower",
    "ltrim",
    "max_scalar",
    "min_scalar",
    "nullif",
    "octet_length",
    "printf",
    "quote",
    "random",
    "randomblob",
    "replace",
    "round",
    "rtrim",
    "sign",
    "soundex",
    "substr",
    "substring",
    "total_changes",
    "trim",
    "typeof",
    "unhex",
    "unicode",
    "unlikely",
    "upper",
    "zeroblob",
    // Date and time functions.
    "date",
    "time",
    "datetime",
    "julianday",
    "unixepoch",
    "strftime",
    "timediff",
    "current_date",
    "current_time",
    "current_timestamp",
    // Aggregate functions.
    "avg",
    "count",
    "group_concat",
    "max",
    "min",
    "string_agg",
    "sum",
    "total",
    // Window functions.
    "row_number",
    "rank",
    "dense_rank",
    "percent_rank",
    "cume_dist",
    "ntile",
    "lag",
    "lead",
    "first_value",
    "last_value",
    "nth_value",
    // Math functions.
    "acos",
    "acosh",
    "asin",
    "asinh",
    "atan",
    "atan2",
    "atanh",
    "ceil",
    "cos",
    "cosh",
    "degrees",
    "exp",
    "floor",
    "ln",
    "log",
    "log2",
    "mod",
    "pi",
    "pow",
    "radians",
    "sin",
    "sinh",
    "sqrt",
    "tan",
    "tanh",
    "trunc",
    // JSON functions.
    "json",
    "jsonb",
    "json_array",
    "jsonb_array",
    "json_array_length",
    "json_extract",
    "jsonb_extract",
    "->",
    "->>",
    "json_insert",
    "jsonb_insert",
    "json_object",
    "jsonb_object",
    "json_patch",
    "jsonb_patch",
    "json_remove",
    "jsonb_remove",
    "json_replace",
    "jsonb_replace",
    "json_set",
    "jsonb_set",
    "json_type",
    "json_valid",
    "json_quote",
    "json_group_array",
    "jsonb_group_array",
    "json_group_object",
    "jsonb_group_object",
    "json_each",
    "json_tree",
    // FTS5 functions.
    "match",
    "highlight",
    "bm25",
    "snippet",
    // R-Tree functions.
    "rtreecheck",
    // Functions ALTER TABLE uses.
    "sqlite_rename_column",
    "sqlite_rename_table",
    "sqlite_rename_test",
    "sqlite_drop_column",
    "sqlite_rename_quotefix",
];

/// Output a statement read: workerd's `LIBSQL_STMTSTATUS_ROWS_READ`.
const ROWS_READ: c_int = 1025;
/// Output a statement wrote: workerd's `LIBSQL_STMTSTATUS_ROWS_WRITTEN`.
const ROWS_WRITTEN: c_int = 1026;

// D1 statement execution over SQLite's C API, which exposes the per-statement
// row counters that workerd's SQLite patch adds.

/// A value bound to a statement parameter.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Param {
    Null,
    Number(f64),
    Text(String),
    Blob(Vec<u8>),
}

/// A value in a result row.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

/// The rows the last statement of some SQL returned, and its row counters.
#[derive(Debug, PartialEq)]
pub(super) struct Output {
    pub(super) columns: Vec<String>,
    pub(super) rows: Vec<Vec<Value>>,
    pub(super) rows_read: u64,
    pub(super) rows_written: u64,
}

/// Run `sql` as workerd runs a D1 query: statements before the last run first
/// and take no parameters, and the last is bound to `params`.
fn run_query(connection: &Connection, sql: &str, params: &[Param]) -> Result<Output, String> {
    let mut remaining = sql;
    loop {
        let (statement, tail) = Statement::prepare(connection, remaining)?;
        let statement = statement.ok_or("SQL code did not contain a statement.")?;
        let tail = tail.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
        if tail.is_empty() {
            return statement.rows(params);
        }
        if statement.parameter_count() != 0 {
            return Err(
                "When executing multiple SQL statements in a single call, only the last \
                        statement can have parameters."
                    .to_owned(),
            );
        }
        statement.run()?;
        remaining = tail;
    }
}

/// Run every statement in `sql` in turn, as `sqlite3_exec` does.
fn run_script(connection: &Connection, sql: &str) -> Result<(), String> {
    let mut remaining = sql;
    while !remaining.is_empty() {
        let (statement, tail) = Statement::prepare(connection, remaining)?;
        if let Some(statement) = statement {
            statement.run()?;
        } else if tail.len() == remaining.len() {
            break;
        }
        remaining = tail;
    }
    Ok(())
}

/// A prepared statement, finalized when dropped.
struct Statement<'c> {
    raw: NonNull<ffi::sqlite3_stmt>,
    connection: &'c Connection,
}

impl<'c> Statement<'c> {
    /// Prepare the first statement in `sql`, returning it (none for only
    /// whitespace or comments) and the SQL after it.
    fn prepare<'s>(
        connection: &'c Connection,
        sql: &'s str,
    ) -> Result<(Option<Self>, &'s str), String> {
        let length = c_int::try_from(sql.len()).map_err(|_| "statement too long".to_owned())?;
        let mut raw = ptr::null_mut();
        let mut tail = ptr::null();
        // SAFETY: `sql` is valid for `length` bytes, and the connection is
        // borrowed for the call.
        let code = unsafe {
            ffi::sqlite3_prepare_v3(
                handle(connection),
                sql.as_ptr().cast(),
                length,
                0,
                &raw mut raw,
                &raw mut tail,
            )
        };
        if code != ffi::SQLITE_OK {
            return Err(failure(connection, code));
        }
        // SAFETY: SQLite sets `tail` within `sql`, after the prepared statement.
        let consumed = unsafe { tail.cast::<u8>().offset_from(sql.as_ptr()) };
        let rest = usize::try_from(consumed)
            .ok()
            .and_then(|consumed| sql.get(consumed..))
            .ok_or("SQLite returned an invalid statement end")?;
        let statement = NonNull::new(raw).map(|raw| Self { raw, connection });
        Ok((statement, rest))
    }

    fn parameter_count(&self) -> usize {
        // SAFETY: `raw` is a live statement.
        let count = unsafe { ffi::sqlite3_bind_parameter_count(self.raw.as_ptr()) };
        usize::try_from(count).unwrap_or(0)
    }

    fn bind(&self, params: &[Param]) -> Result<(), String> {
        if params.len() != self.parameter_count() {
            return Err("Wrong number of parameter bindings for SQL query.".to_owned());
        }
        for (index, param) in (1..).zip(params) {
            let code = bind_param(self.raw, index, param)?;
            if code != ffi::SQLITE_OK {
                return Err(failure(self.connection, code));
            }
        }
        Ok(())
    }

    /// Advance to the next row, returning whether there is one.
    fn step(&self) -> Result<bool, String> {
        // SAFETY: `raw` is a live statement.
        match unsafe { ffi::sqlite3_step(self.raw.as_ptr()) } {
            ffi::SQLITE_ROW => Ok(true),
            ffi::SQLITE_DONE => Ok(false),
            code => Err(failure(self.connection, code)),
        }
    }

    fn run(self) -> Result<(), String> {
        while self.step()? {}
        Ok(())
    }

    fn rows(self, params: &[Param]) -> Result<Output, String> {
        self.bind(params)?;
        // SAFETY: `raw` is a live statement.
        let count = unsafe { ffi::sqlite3_column_count(self.raw.as_ptr()) };
        let columns = (0..count).map(|index| self.column_name(index)).collect();
        let mut rows = Vec::new();
        while self.step()? {
            rows.push((0..count).map(|index| self.value(index)).collect());
        }
        Ok(Output {
            columns,
            rows,
            rows_read: self.status(ROWS_READ),
            rows_written: self.status(ROWS_WRITTEN),
        })
    }

    fn column_name(&self, index: c_int) -> String {
        // SAFETY: `raw` is a live statement and `index` a column of it; SQLite
        // returns a NUL-terminated name or null when out of memory.
        let name = unsafe { ffi::sqlite3_column_name(self.raw.as_ptr(), index) };
        if name.is_null() {
            return String::new();
        }
        // SAFETY: `name` is NUL-terminated and valid until the next call on
        // this column.
        unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned()
    }

    fn value(&self, index: c_int) -> Value {
        let statement = self.raw.as_ptr();
        // SAFETY: `raw` is on a row and `index` is a column of it. Text and
        // blob pointers are valid for the byte counts SQLite reports.
        unsafe {
            match ffi::sqlite3_column_type(statement, index) {
                ffi::SQLITE_INTEGER => Value::Integer(ffi::sqlite3_column_int64(statement, index)),
                ffi::SQLITE_FLOAT => Value::Real(ffi::sqlite3_column_double(statement, index)),
                ffi::SQLITE_TEXT => {
                    let text = ffi::sqlite3_column_text(statement, index);
                    let bytes = column_bytes(text, ffi::sqlite3_column_bytes(statement, index));
                    Value::Text(String::from_utf8_lossy(bytes).into_owned())
                }
                ffi::SQLITE_BLOB => {
                    let blob = ffi::sqlite3_column_blob(statement, index);
                    let bytes =
                        column_bytes(blob.cast(), ffi::sqlite3_column_bytes(statement, index));
                    Value::Blob(bytes.to_vec())
                }
                _ => Value::Null,
            }
        }
    }

    fn status(&self, counter: c_int) -> u64 {
        // SAFETY: `raw` is a live statement.
        let value = unsafe { ffi::sqlite3_stmt_status(self.raw.as_ptr(), counter, 0) };
        u64::try_from(value).unwrap_or(0)
    }
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        // SAFETY: `raw` is a live statement, finalized exactly once.
        unsafe { ffi::sqlite3_finalize(self.raw.as_ptr()) };
    }
}

/// Bind `param` to the parameter at `index` of `statement`, returning
/// SQLite's result code.
fn bind_param(
    statement: NonNull<ffi::sqlite3_stmt>,
    index: c_int,
    param: &Param,
) -> Result<c_int, String> {
    let statement = statement.as_ptr();
    let copy = ffi::SQLITE_TRANSIENT();
    // SAFETY: `statement` is a live statement, `index` is a parameter of it,
    // and SQLite copies text and blobs before returning.
    let code = unsafe {
        match param {
            Param::Null => ffi::sqlite3_bind_null(statement, index),
            Param::Number(number) => ffi::sqlite3_bind_double(statement, index, *number),
            Param::Text(text) => {
                let length = bind_length(text.len())?;
                ffi::sqlite3_bind_text(statement, index, text.as_ptr().cast(), length, copy)
            }
            Param::Blob(blob) => {
                let length = bind_length(blob.len())?;
                ffi::sqlite3_bind_blob(statement, index, blob.as_ptr().cast(), length, copy)
            }
        }
    };
    Ok(code)
}

/// The bytes of a text or blob column.
///
/// # Safety
///
/// `data` must be null or valid for `length` bytes while the result is used.
unsafe fn column_bytes<'a>(data: *const u8, length: c_int) -> &'a [u8] {
    let length = usize::try_from(length).unwrap_or(0);
    if data.is_null() || length == 0 {
        return &[];
    }
    // SAFETY: the caller guarantees `data` is valid for `length` bytes.
    unsafe { slice::from_raw_parts(data, length) }
}

fn bind_length(length: usize) -> Result<c_int, String> {
    c_int::try_from(length).map_err(|_| "string or blob too big: SQLITE_TOOBIG".to_owned())
}

fn handle(connection: &Connection) -> *mut ffi::sqlite3 {
    // SAFETY: the handle is used only while `connection` is borrowed.
    unsafe { connection.handle() }
}

/// Describe a failed call as workerd does: SQLite's message, the offset of
/// the error in the SQL, and the result code's name.
fn failure(connection: &Connection, code: c_int) -> String {
    let database = handle(connection);
    // SAFETY: SQLite returns a NUL-terminated message owned by the connection.
    let message = unsafe { CStr::from_ptr(ffi::sqlite3_errmsg(database)) };
    // SAFETY: `database` is a live connection.
    let (offset, extended) = unsafe {
        (
            ffi::sqlite3_error_offset(database),
            ffi::sqlite3_extended_errcode(database),
        )
    };
    describe(&message.to_string_lossy(), offset, code & 0xff, extended)
}

fn describe(message: &str, offset: c_int, code: c_int, extended: c_int) -> String {
    let mut text = message.to_owned();
    if offset != -1 {
        let _ = write!(text, " at offset {offset}");
    }
    let _ = match name(PRIMARY_CODES, code) {
        Some(name) => write!(text, ": {name}"),
        None => write!(text, ": SQLITE_UNKNOWN_ERROR_CODE({code})"),
    };
    if extended != code
        && let Some(name) = name(EXTENDED_CODES, extended)
    {
        let _ = write!(text, " (extended: {name})");
    }
    text
}

fn name(codes: &[(c_int, &'static str)], code: c_int) -> Option<&'static str> {
    codes
        .iter()
        .find_map(|(value, name)| (*value == code).then_some(*name))
}

macro_rules! named {
    ($($code:ident),* $(,)?) => {
        &[$((ffi::$code, stringify!($code))),*]
    };
}

/// The result codes workerd names in its error messages.
const PRIMARY_CODES: &[(c_int, &str)] = named![
    SQLITE_OK,
    SQLITE_ERROR,
    SQLITE_INTERNAL,
    SQLITE_PERM,
    SQLITE_ABORT,
    SQLITE_BUSY,
    SQLITE_LOCKED,
    SQLITE_NOMEM,
    SQLITE_READONLY,
    SQLITE_INTERRUPT,
    SQLITE_IOERR,
    SQLITE_CORRUPT,
    SQLITE_NOTFOUND,
    SQLITE_FULL,
    SQLITE_CANTOPEN,
    SQLITE_PROTOCOL,
    SQLITE_EMPTY,
    SQLITE_SCHEMA,
    SQLITE_TOOBIG,
    SQLITE_CONSTRAINT,
    SQLITE_MISMATCH,
    SQLITE_MISUSE,
    SQLITE_NOLFS,
    SQLITE_AUTH,
    SQLITE_FORMAT,
    SQLITE_RANGE,
    SQLITE_NOTADB,
    SQLITE_NOTICE,
    SQLITE_WARNING,
    SQLITE_ROW,
    SQLITE_DONE,
];

/// The extended result codes workerd names in its error messages.
const EXTENDED_CODES: &[(c_int, &str)] = named![
    SQLITE_ABORT_ROLLBACK,
    SQLITE_AUTH_USER,
    SQLITE_BUSY_RECOVERY,
    SQLITE_BUSY_SNAPSHOT,
    SQLITE_BUSY_TIMEOUT,
    SQLITE_CANTOPEN_CONVPATH,
    SQLITE_CANTOPEN_DIRTYWAL,
    SQLITE_CANTOPEN_FULLPATH,
    SQLITE_CANTOPEN_ISDIR,
    SQLITE_CANTOPEN_NOTEMPDIR,
    SQLITE_CANTOPEN_SYMLINK,
    SQLITE_CONSTRAINT_CHECK,
    SQLITE_CONSTRAINT_COMMITHOOK,
    SQLITE_CONSTRAINT_DATATYPE,
    SQLITE_CONSTRAINT_FOREIGNKEY,
    SQLITE_CONSTRAINT_FUNCTION,
    SQLITE_CONSTRAINT_NOTNULL,
    SQLITE_CONSTRAINT_PINNED,
    SQLITE_CONSTRAINT_PRIMARYKEY,
    SQLITE_CONSTRAINT_ROWID,
    SQLITE_CONSTRAINT_TRIGGER,
    SQLITE_CONSTRAINT_UNIQUE,
    SQLITE_CONSTRAINT_VTAB,
    SQLITE_CORRUPT_INDEX,
    SQLITE_CORRUPT_SEQUENCE,
    SQLITE_CORRUPT_VTAB,
    SQLITE_ERROR_MISSING_COLLSEQ,
    SQLITE_ERROR_RETRY,
    SQLITE_ERROR_SNAPSHOT,
    SQLITE_IOERR_ACCESS,
    SQLITE_IOERR_AUTH,
    SQLITE_IOERR_BEGIN_ATOMIC,
    SQLITE_IOERR_BLOCKED,
    SQLITE_IOERR_CHECKRESERVEDLOCK,
    SQLITE_IOERR_CLOSE,
    SQLITE_IOERR_COMMIT_ATOMIC,
    SQLITE_IOERR_CONVPATH,
    SQLITE_IOERR_CORRUPTFS,
    SQLITE_IOERR_DATA,
    SQLITE_IOERR_DELETE,
    SQLITE_IOERR_DELETE_NOENT,
    SQLITE_IOERR_DIR_CLOSE,
    SQLITE_IOERR_DIR_FSYNC,
    SQLITE_IOERR_FSTAT,
    SQLITE_IOERR_FSYNC,
    SQLITE_IOERR_GETTEMPPATH,
    SQLITE_IOERR_LOCK,
    SQLITE_IOERR_MMAP,
    SQLITE_IOERR_NOMEM,
    SQLITE_IOERR_RDLOCK,
    SQLITE_IOERR_READ,
    SQLITE_IOERR_ROLLBACK_ATOMIC,
    SQLITE_IOERR_SEEK,
    SQLITE_IOERR_SHMLOCK,
    SQLITE_IOERR_SHMMAP,
    SQLITE_IOERR_SHMOPEN,
    SQLITE_IOERR_SHMSIZE,
    SQLITE_IOERR_SHORT_READ,
    SQLITE_IOERR_TRUNCATE,
    SQLITE_IOERR_UNLOCK,
    SQLITE_IOERR_VNODE,
    SQLITE_IOERR_WRITE,
    SQLITE_LOCKED_SHAREDCACHE,
    SQLITE_LOCKED_VTAB,
    SQLITE_NOTICE_RECOVER_ROLLBACK,
    SQLITE_NOTICE_RECOVER_WAL,
    SQLITE_OK_LOAD_PERMANENTLY,
    SQLITE_READONLY_CANTINIT,
    SQLITE_READONLY_CANTLOCK,
    SQLITE_READONLY_DBMOVED,
    SQLITE_READONLY_DIRECTORY,
    SQLITE_READONLY_RECOVERY,
    SQLITE_READONLY_ROLLBACK,
    SQLITE_WARNING_AUTOINDEX,
];
