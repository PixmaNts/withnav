//! The data of one extension: one SQLite file in its own folder, its schema by numbered steps, one
//! transaction per call, and a register of the calls it kept.
//!
//! Everything fails closed: without a transaction nothing runs, and without a commit nothing is
//! kept. Bosco's own tables are named `_bosco_…`; a program neither sees nor names them.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use assistant_core::extension::{no_clock, steps};
use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::{Value as Cell, ValueRef};
use rusqlite::{Connection, OptionalExtension, params_from_iter};
use serde_json::Value;

const ROWS: usize = 5_000;
const ANSWER: usize = 1 << 20;
/// 64 MiB of 4 KiB pages: years of statements, and still a file a backup copies in a second.
const PAGES: i64 = 64 * 256;
/// One query's time. What one owner keeps is small: a longer one is a missing join.
const QUERY: Duration = Duration::from_secs(2);
/// The calls the register remembers: far more than anything asks twice.
const CALLS: i64 = 2_000;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Schema,
    Write,
    Read,
}

fn guard(mode: Mode, context: &AuthContext<'_>) -> Authorization {
    let own = |table: &str| table.to_ascii_lowercase().starts_with("_bosco");
    let allowed = match context.action {
        AuthAction::Select | AuthAction::Recursive => true,
        AuthAction::Read { table_name, .. } => !own(table_name),
        AuthAction::Function { function_name } => function_name != "load_extension",
        AuthAction::Insert { table_name }
        | AuthAction::Delete { table_name }
        | AuthAction::Update { table_name, .. } => {
            mode != Mode::Read
                && !own(table_name)
                && (mode == Mode::Schema || !table_name.starts_with("sqlite_"))
        }
        AuthAction::CreateTable { table_name }
        | AuthAction::AlterTable { table_name, .. }
        | AuthAction::DropTable { table_name } => mode == Mode::Schema && !own(table_name),
        AuthAction::CreateIndex { .. }
        | AuthAction::DropIndex { .. }
        | AuthAction::CreateView { .. }
        | AuthAction::DropView { .. }
        | AuthAction::Reindex { .. } => mode == Mode::Schema,
        // ATTACH, PRAGMA, triggers, virtual and temporary tables, transactions.
        _ => false,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// Every extension's data and the engine's record of versions, at one moment: a commit holds it
/// shared for the time of the commit, a backup alone for the time of its copies. It is a lock on
/// a file, so the `bosco backup` of another process waits for it too.
pub(super) struct Moment(#[expect(dead_code, reason = "held for its lock")] File);

const MOMENT: &str = "moment.lock";

impl Moment {
    fn file(root: &Path) -> io::Result<File> {
        // The first draft of a home is tried before any extension was approved.
        crate::dirs::create_private(root).map_err(io::Error::other)?;
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(MOMENT))
    }

    pub(super) fn shared(root: &Path) -> io::Result<Self> {
        let file = Self::file(root)?;
        file.lock_shared()?;
        Ok(Self(file))
    }

    /// Alone, waiting at most `patience`; `None` when an extension was still writing then.
    pub(super) fn alone(root: &Path, patience: Duration) -> io::Result<Option<Self>> {
        let file = Self::file(root)?;
        let until = Instant::now() + patience;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(Self(file))),
                Err(fs::TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(fs::TryLockError::WouldBlock) => return Ok(None),
                Err(fs::TryLockError::Error(error)) => return Err(error),
            }
        }
    }
}

pub(super) struct Data(Connection);

/// `path` with SQLite's two companions, which belong to it.
fn with_companions(path: &Path) -> [PathBuf; 3] {
    ["", "-wal", "-shm"].map(|end| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        PathBuf::from(name)
    })
}

pub(super) fn erase(path: &Path) {
    for file in with_companions(path) {
        let _ = fs::remove_file(file);
    }
}

/// A consistent copy of the file at `from`, or a new empty one when there is none.
pub(super) fn copy(from: &Path, to: &Path) -> Result<(), String> {
    erase(to);
    if !from.exists() {
        return Ok(());
    }
    let words = |error: rusqlite::Error| format!("the copy of the data: {error}");
    let source = Connection::open(from).map_err(words)?;
    source.busy_timeout(Duration::from_secs(5)).map_err(words)?;
    source
        .execute("VACUUM INTO ?1", [to.to_string_lossy()])
        .map_err(words)?;
    Ok(())
}

/// Puts the file at `next` in the place of `at`, whose old content goes to `kept` when it is
/// given. The caller holds every call of the extension: no connection is open on either.
pub(super) fn replace(next: &Path, at: &Path, kept: Option<&Path>) -> io::Result<()> {
    // Its companions are folded into it first: a journal left behind would be read as the new
    // file's own.
    for file in [next, at] {
        if file.exists() {
            let folded = Connection::open(file).and_then(|c| {
                c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
                c.pragma_update(None, "journal_mode", "delete")
            });
            folded.map_err(io::Error::other)?;
        }
    }
    if at.exists() {
        match kept {
            Some(kept) => fs::rename(at, kept)?,
            None => erase(at),
        }
    }
    fs::rename(next, at)
}

impl Data {
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let open = || -> rusqlite::Result<Self> {
            let db = Connection::open(path)?;
            db.busy_timeout(Duration::from_secs(5))?;
            db.pragma_update(None, "journal_mode", "wal")?;
            db.pragma_update(None, "synchronous", "FULL")?;
            db.pragma_update(None, "foreign_keys", true)?;
            db.pragma_update(None, "max_page_count", PAGES)?;
            db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
            db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
            db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 4 << 20)?;
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS _bosco_step(n INTEGER PRIMARY KEY, text TEXT NOT NULL);
                 CREATE TABLE IF NOT EXISTS _bosco_call(
                   n INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, what TEXT NOT NULL,
                   result TEXT NOT NULL, at TEXT NOT NULL);",
            )?;
            Ok(Self(db))
        };
        open().map_err(|error| format!("the extension's data cannot be opened: {error}"))
    }

    fn guarded(&mut self, mode: Option<Mode>) -> rusqlite::Result<()> {
        self.0
            .authorizer(mode.map(|mode| move |context: AuthContext<'_>| guard(mode, &context)))
    }

    /// The steps this file has had.
    pub(super) fn applied(&self) -> Result<Vec<String>, String> {
        self.0
            .prepare("SELECT text FROM _bosco_step ORDER BY n")
            .and_then(|mut rows| rows.query_map([], |row| row.get(0))?.collect())
            .map_err(|error| format!("schema.sql: {error}"))
    }

    /// Applies the steps of `schema` this file has not had yet, all or none, and counts them.
    pub(super) fn migrate(&mut self, schema: &str) -> Result<usize, String> {
        let steps = steps(schema)?;
        let had = self.applied()?;
        if had.len() > steps.len() {
            return Err(format!(
                "schema.sql: the data already had {} steps and this file has {}; keep every old step and add new ones after them",
                had.len(),
                steps.len()
            ));
        }
        if let Some(at) = (0..had.len()).find(|at| had[*at] != steps[*at]) {
            return Err(format!(
                "schema.sql: step {} was already applied to the owner's data and may not change. Put it back exactly as below, and write your change as \"-- step {}\" (ALTER TABLE …, CREATE TABLE …).\n{}",
                at + 1,
                had.len() + 1,
                had[at]
            ));
        }
        if had.len() == steps.len() {
            return Ok(0);
        }
        let words = |error: rusqlite::Error| format!("schema.sql: {error}");
        self.0.execute_batch("BEGIN IMMEDIATE").map_err(words)?;
        for (at, step) in steps.iter().enumerate().skip(had.len()) {
            self.guarded(Some(Mode::Schema)).map_err(words)?;
            let done = self.0.execute_batch(step);
            self.guarded(None).map_err(words)?;
            let kept = done.and_then(|()| {
                self.0.execute(
                    "INSERT INTO _bosco_step VALUES (?1, ?2)",
                    (i64::try_from(at + 1).unwrap_or(i64::MAX), step),
                )
            });
            if let Err(error) = kept {
                self.rollback();
                return Err(format!("schema.sql, step {}: {error}", at + 1));
            }
        }
        self.0.execute_batch("COMMIT").map_err(words)?;
        Ok(steps.len() - had.len())
    }

    pub(super) fn begin(&mut self, write: bool) -> Result<(), String> {
        self.0
            .execute_batch(if write { "BEGIN IMMEDIATE" } else { "BEGIN" })
            .map_err(|error| format!("the extension's data is busy: {error}"))
    }

    /// What an earlier try of the call `id` returned, once it was kept. The same name for other
    /// work is refused.
    pub(super) fn earlier(&self, id: &str, what: &str) -> Result<Option<Value>, String> {
        let row: Option<(String, String)> = self
            .0
            .query_row(
                "SELECT what, result FROM _bosco_call WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| format!("the register of calls cannot be read: {error}"))?;
        match row {
            None => Ok(None),
            Some((had, _)) if had != what => Err(format!(
                "the call {id} was already made with something else"
            )),
            Some((_, result)) => serde_json::from_str(&result)
                .map(Some)
                .map_err(|error| error.to_string()),
        }
    }

    /// Keeps what the call `id` wrote and what it returned in one commit: a stop before it leaves
    /// nothing, after it nothing is done twice.
    pub(super) fn commit(
        &mut self,
        id: &str,
        what: &str,
        result: &Value,
        now: &str,
        root: &Path,
    ) -> Result<(), String> {
        let kept = |error: &dyn std::fmt::Display| format!("nothing was kept: {error}");
        let _moment = Moment::shared(root).map_err(|error| kept(&error))?;
        self.guarded(None)
            .and_then(|()| {
                self.0.execute(
                    "INSERT INTO _bosco_call(id, what, result, at) VALUES (?1, ?2, ?3, ?4)",
                    (id, what, result.to_string(), now),
                )?;
                self.0.execute(
                    "DELETE FROM _bosco_call WHERE n <= (SELECT max(n) FROM _bosco_call) - ?1",
                    [CALLS],
                )?;
                self.0.execute_batch("COMMIT")
            })
            .map_err(|error| kept(&error))
    }

    pub(super) fn rollback(&mut self) {
        let _ = self.guarded(None);
        let _ = self.0.execute_batch("ROLLBACK");
    }

    /// How many calls ever wrote here: what is shown is out of date once it moves.
    pub(super) fn calls(&self) -> i64 {
        let last = "SELECT coalesce(max(n), 0) FROM _bosco_call";
        self.0.query_row(last, [], |row| row.get(0)).unwrap_or(0)
    }

    /// One table as CSV: semicolons and decimal commas, as a French spreadsheet opens it.
    pub(super) fn csv(&mut self, table: &str) -> Result<String, String> {
        if !self.tables().iter().any(|(name, _)| name == table) {
            return Err(format!("il n’y a pas de table « {table} »"));
        }
        let words = |error: rusqlite::Error| error.to_string();
        let query = format!("SELECT * FROM \"{}\"", table.replace('"', "\"\""));
        let mut statement = self.0.prepare(&query).map_err(words)?;
        let quoted = |text: &str| {
            // A cell that starts like a formula would be one for the spreadsheet.
            let text = if text.starts_with(['=', '+', '-', '@']) {
                format!("'{text}")
            } else {
                text.to_owned()
            };
            format!("\"{}\"", text.replace('"', "\"\""))
        };
        let names: Vec<String> = statement.column_names().map(quoted).collect();
        let mut out = format!("\u{feff}{}\r\n", names.join(";"));
        let mut rows = statement.query([]).map_err(words)?;
        while let Some(row) = rows.next().map_err(words)? {
            for at in 0..names.len() {
                if at > 0 {
                    out.push(';');
                }
                match row.get_ref(at).map_err(words)? {
                    ValueRef::Null | ValueRef::Blob(_) => {}
                    ValueRef::Integer(number) => out.push_str(&number.to_string()),
                    ValueRef::Real(number) => out.push_str(&number.to_string().replace('.', ",")),
                    ValueRef::Text(text) => out.push_str(&quoted(&String::from_utf8_lossy(text))),
                }
            }
            out.push_str("\r\n");
        }
        Ok(out)
    }

    /// Its tables and how many rows each holds.
    pub(super) fn tables(&mut self) -> Vec<(String, i64)> {
        let _ = self.guarded(None);
        let names: Vec<String> = self
            .0
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                   AND lower(substr(name, 1, 6)) <> '_bosco' ORDER BY name",
            )
            .and_then(|mut rows| rows.query_map([], |row| row.get(0))?.collect())
            .unwrap_or_default();
        names
            .into_iter()
            .map(|name| {
                let quoted = name.replace('"', "\"\"");
                let count = self
                    .0
                    .query_row(&format!("SELECT count(*) FROM \"{quoted}\""), [], |row| {
                        row.get(0)
                    })
                    .unwrap_or(0);
                (name, count)
            })
            .collect()
    }

    /// Runs one query of a program and gives the JSON text of its answer: a list of rows whose
    /// keys follow the query's columns, or the number of rows changed.
    pub(super) fn sql(
        &mut self,
        query: &str,
        args: &[Value],
        mode: Mode,
    ) -> Result<String, String> {
        const CLOCK: &str =
            "sql: a query has no clock and no chance: pass now()[:10] as a value, one ? each";
        no_clock(query).map_err(|_| CLOCK.to_owned())?;
        // One list of lists: many rows. One flat list, a habit of the sqlite3 module: the values.
        let many: Vec<&[Value]> = match args {
            [Value::Array(all)] if !all.is_empty() && all.iter().all(Value::is_array) => all
                .iter()
                .map(|row| row.as_array().map_or(&[][..], Vec::as_slice))
                .collect(),
            [Value::Array(all)] if all.is_empty() && query.contains('?') => return Ok("0".into()),
            [Value::Array(all)] => vec![all.as_slice()],
            _ => vec![args],
        };
        let dated = ["date(", "time(", "julianday(", "unixepoch("]
            .iter()
            .any(|call| query.to_lowercase().contains(call));
        if dated
            && many
                .iter()
                .any(|row| row.iter().any(|value| value == "now"))
        {
            return Err(CLOCK.to_owned());
        }
        let words = |error: rusqlite::Error| refusal(error, mode);
        self.guarded(Some(mode)).map_err(words)?;
        let end = Instant::now() + QUERY;
        self.0
            .progress_handler(10_000, Some(move || Instant::now() > end))
            .map_err(words)?;
        let mut statement = self.0.prepare(query).map_err(words)?;
        if statement.column_count() == 0 {
            let mut changed = 0;
            for row in many {
                changed += statement
                    .execute(params_from_iter(row.iter().map(cell)))
                    .map_err(words)?;
            }
            return Ok(changed.to_string());
        }
        let names: Vec<String> = statement
            .column_names()
            .map(|name| Value::from(name).to_string())
            .collect();
        let mut out = String::from("[");
        let mut count = 0;
        for values in many {
            let mut rows = statement
                .query(params_from_iter(values.iter().map(cell)))
                .map_err(words)?;
            while let Some(row) = rows.next().map_err(words)? {
                out.push_str(if count == 0 { "{" } else { ",{" });
                for (at, name) in names.iter().enumerate() {
                    let value = match row.get_ref(at).map_err(words)? {
                        ValueRef::Null => Value::Null,
                        ValueRef::Integer(number) => number.into(),
                        ValueRef::Real(number) => number.into(),
                        ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
                        ValueRef::Blob(_) => return Err("sql: a blob cannot be read".into()),
                    };
                    if at > 0 {
                        out.push(',');
                    }
                    out.push_str(&format!("{name}:{value}"));
                }
                out.push('}');
                count += 1;
                if count > ROWS || out.len() > ANSWER {
                    return Err(format!(
                        "sql: more than {ROWS} rows or 1 MiB; add a WHERE, a SUM or a LIMIT"
                    ));
                }
            }
        }
        out.push(']');
        Ok(out)
    }
}

fn refusal(error: rusqlite::Error, mode: Mode) -> String {
    use rusqlite::ErrorCode::{AuthorizationForStatementDenied, OperationInterrupted};
    match error {
        rusqlite::Error::SqliteFailure(code, why)
            if code.code == AuthorizationForStatementDenied =>
        {
            let why = why.unwrap_or_default();
            if mode == Mode::Read {
                format!("sql: {why}: a view only reads; write in a tool")
            } else {
                format!(
                    "sql: {why}: tables are made in schema.sql, and ATTACH, PRAGMA and transactions are Bosco's"
                )
            }
        }
        rusqlite::Error::SqliteFailure(code, _) if code.code == OperationInterrupted => {
            "sql: more than 2 s".to_owned()
        }
        error => format!("sql: {error}"),
    }
}

fn cell(value: &Value) -> Cell {
    match value {
        Value::Null => Cell::Null,
        Value::Bool(flag) => Cell::Integer(i64::from(*flag)),
        Value::Number(number) => number.as_i64().map_or_else(
            || Cell::Real(number.as_f64().unwrap_or_default()),
            Cell::Integer,
        ),
        Value::String(text) => Cell::Text(text.clone()),
        other => Cell::Text(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SCHEMA: &str = "-- step 1\nCREATE TABLE line(id INTEGER PRIMARY KEY, label TEXT NOT NULL, cents INTEGER NOT NULL);\n";

    fn fresh() -> (tempfile::TempDir, Data) {
        let dir = tempfile::tempdir().unwrap();
        let mut data = Data::open(&dir.path().join("data.sqlite")).unwrap();
        assert_eq!(data.migrate(SCHEMA).unwrap(), 1);
        (dir, data)
    }

    // Given a table with two rows written in one call
    // When they are read back
    // Then each row keeps the order of the columns the query asked for
    #[test]
    fn rows_keep_the_order_of_their_columns() {
        let (_dir, mut data) = fresh();
        let rows = json!([["Loyer", -80000], ["Paie", 210000]]);
        let insert = "INSERT INTO line(label, cents) VALUES (?, ?)";
        assert_eq!(data.sql(insert, &[rows], Mode::Write).unwrap(), "2");
        let read = data.sql(
            "SELECT label, cents, id FROM line WHERE cents < ?",
            &[json!(0)],
            Mode::Read,
        );
        assert_eq!(
            read.unwrap(),
            r#"[{"label":"Loyer","cents":-80000,"id":1}]"#
        );
    }

    // Given a program that reaches past what it may do with its data
    // When it runs each query
    // Then each is refused with what to do instead, and Bosco's own tables stay out of sight
    #[test]
    fn a_program_stays_within_its_own_tables() {
        let (_dir, mut data) = fresh();
        for (query, mode, part) in [
            ("DELETE FROM line", Mode::Read, "a view only reads"),
            ("DROP TABLE line", Mode::Write, "schema.sql"),
            ("ATTACH 'x' AS y", Mode::Write, "sql:"),
            ("PRAGMA user_version = 3", Mode::Write, "Bosco's"),
            ("SELECT * FROM _bosco_call", Mode::Read, "sql:"),
            ("DELETE FROM _BOSCO_step", Mode::Write, "sql:"),
            ("SELECT date('now')", Mode::Read, "no clock"),
            ("SELECT date(?)", Mode::Read, "no clock"),
            ("COMMIT", Mode::Write, "Bosco's"),
        ] {
            let args = if query.contains('?') {
                vec![json!("now")]
            } else {
                vec![]
            };
            let said = data.sql(query, &args, mode).unwrap_err();
            assert!(said.contains(part), "{query}: {said}");
        }
        assert_eq!(data.tables(), [("line".to_owned(), 0)]);
    }

    // Given a call that wrote and was kept, then Bosco stopped before it said so
    // When the same call is made again, then the same name for something else
    // Then the first answer is given back without running, and the second is refused
    #[test]
    fn a_call_kept_once_is_never_made_twice() {
        let (dir, mut data) = fresh();
        data.begin(true).unwrap();
        data.sql(
            "INSERT INTO line(label, cents) VALUES ('a', 1)",
            &[],
            Mode::Write,
        )
        .unwrap();
        data.commit("call-1", "add {}", &json!("noté"), "2026-12-23", dir.path())
            .unwrap();
        drop(data);
        let data = Data::open(&dir.path().join("data.sqlite")).unwrap();
        assert_eq!(
            data.earlier("call-1", "add {}").unwrap(),
            Some(json!("noté"))
        );
        assert!(
            data.earlier("call-1", "add {2}")
                .unwrap_err()
                .contains("something else")
        );
        assert_eq!(data.earlier("call-2", "add {}").unwrap(), None);
    }

    // Given data that had one step
    // When the step is changed, dropped, or followed by one that fails halfway
    // Then each is refused, and the data and its steps are as before
    #[test]
    fn an_applied_step_never_changes_and_a_failed_one_leaves_nothing() {
        let (_dir, mut data) = fresh();
        let changed = SCHEMA.replace("label TEXT", "name TEXT");
        assert!(
            data.migrate(&changed)
                .unwrap_err()
                .contains("may not change")
        );
        assert!(
            data.migrate("")
                .unwrap_err()
                .contains("keep every old step")
        );
        let broken =
            format!("{SCHEMA}-- step 2\nCREATE TABLE more(x);\nINSERT INTO nowhere VALUES (1);\n");
        assert!(data.migrate(&broken).unwrap_err().contains("step 2"));
        assert_eq!(data.tables(), [("line".to_owned(), 0)]);
        assert_eq!(data.applied().unwrap().len(), 1);
    }

    // Given data still in SQLite's journal and a prepared copy one step further
    // When the copy takes its place
    // Then the new file is read, the old content is whole in the kept one, and no journal is left
    #[test]
    fn the_prepared_copy_takes_the_place_of_the_data_which_is_kept() {
        let (dir, mut data) = fresh();
        data.sql(
            "INSERT INTO line(label, cents) VALUES ('a', 1)",
            &[],
            Mode::Write,
        )
        .unwrap();
        drop(data);
        let at = dir.path().join("data.sqlite");
        let (next, kept) = (
            dir.path().join("next.sqlite"),
            dir.path().join("kept.sqlite"),
        );
        copy(&at, &next).unwrap();
        let schema = format!("{SCHEMA}-- step 2\nALTER TABLE line ADD COLUMN day TEXT;\n");
        assert_eq!(Data::open(&next).unwrap().migrate(&schema).unwrap(), 1);
        replace(&next, &at, Some(&kept)).unwrap();
        assert_eq!(Data::open(&at).unwrap().applied().unwrap().len(), 2);
        let mut kept = Data::open(&kept).unwrap();
        assert_eq!(kept.applied().unwrap().len(), 1);
        assert_eq!(kept.tables(), [("line".to_owned(), 1)]);
        assert!(!next.exists());
    }

    // Given a commit under way
    // When a backup asks for the same moment
    // Then it says it could not have it, and has it once the commit is over
    #[test]
    fn a_backup_and_a_commit_never_share_a_moment() {
        let dir = tempfile::tempdir().unwrap();
        let commit = Moment::shared(dir.path()).unwrap();
        let patience = Duration::from_millis(60);
        assert!(Moment::alone(dir.path(), patience).unwrap().is_none());
        drop(commit);
        assert!(Moment::alone(dir.path(), patience).unwrap().is_some());
    }
}
