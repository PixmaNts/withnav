//! The data of one extension: one SQLite file in its own folder, its schema by numbered steps, one
//! transaction per call, and a register of the calls it kept.
//!
//! Everything fails closed: without a transaction nothing runs, and without a commit nothing is
//! kept. Bosco's own tables are named `_bosco_…`; a program neither sees nor names them.

use std::path::Path;
use std::time::{Duration, Instant};

use assistant_core::extension::steps;
use assistant_engine::ports::tools::declared_result;
use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::{Value as Cell, ValueRef};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params_from_iter};
use serde_json::{Value, json};

use super::call::{Then, Writes};
use super::files::Moment;

const ROWS: usize = 5_000;
const ANSWER: usize = 1 << 20;
/// 64 MiB of 4 KiB pages: years of statements, and still a file a backup copies in a second.
const PAGES: i64 = 64 * 256;
/// One query's time. What one owner keeps is small: a longer one is a missing join.
const QUERY: Duration = Duration::from_secs(2);
/// The calls the register remembers: far more than anything asks twice.
const CALLS: i64 = 2_000;

/// The most one collection of a rendez-vous weighs, and the collections kept waiting: what is
/// older than that is dropped and counted on the page.
pub(super) const COLLECTION: usize = 32 << 10;
pub(super) const WAITING: i64 = 14;
/// The most a workflow's step keeps of an answer, as the engine bounds it.
const STEP_ANSWER: usize = 64 << 10;

/// All the steps of a schema on one file.
const SCHEMA: Duration = Duration::from_secs(20);

/// SQLite's clock and its chance. The clock runs in UTC and knows neither the date of a test nor
/// the owner's zone; a date function given « now » as a value read it too, and a test dated 2001
/// passed with 2026 (review of 2026-12-23). So none of them is there: the date comes from `now()`.
const OF_THE_CLOCK: [&str; 12] = [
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
    "random",
    "randomblob",
];
const NO_CLOCK: &str = "SQL has no clock and no chance here: pass now()[:10] as a value, one ? each; substr(day, 1, 7) is the month of an ISO date, and Python's date does the rest";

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
        AuthAction::Function { function_name } => {
            function_name != "load_extension" && !OF_THE_CLOCK.contains(&function_name)
        }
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

/// One extension's data, open.
pub(super) struct Data {
    db: Connection,
    /// A call's transaction was begun, and SQLite must still be in it.
    begun: bool,
    /// When the call that uses it must be over, whatever its queries.
    until: Option<Instant>,
}

/// Why SQLite ended the transaction of a call by itself: a conflict resolved by ROLLBACK, a full
/// disk. The rest of the program would write outside of any transaction, and stay (review of
/// 2026-12-23).
const ENDED: &str = "a query made SQLite end the transaction of this call: nothing of it is kept; write INSERT OR IGNORE, or look before you insert";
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
                   result TEXT NOT NULL, at TEXT NOT NULL);
                 CREATE TABLE IF NOT EXISTS _bosco_meeting(
                   name TEXT PRIMARY KEY, run INTEGER NOT NULL DEFAULT 0, version INTEGER,
                   stage TEXT NOT NULL DEFAULT 'idle', upto INTEGER, answer TEXT, consume INTEGER,
                   trouble TEXT, last TEXT, published TEXT, dropped INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE IF NOT EXISTS _bosco_model_call(
                   name TEXT NOT NULL, day TEXT NOT NULL, calls INTEGER NOT NULL,
                   PRIMARY KEY(name, day));
                 CREATE TABLE IF NOT EXISTS _bosco_install(id TEXT NOT NULL);
                 CREATE TABLE IF NOT EXISTS _bosco_message(
                   key TEXT PRIMARY KEY, name TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL,
                   at INTEGER NOT NULL, version INTEGER NOT NULL, send INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS _bosco_said(
                   name TEXT NOT NULL, digest TEXT NOT NULL, PRIMARY KEY(name, digest));
                 CREATE TABLE IF NOT EXISTS _bosco_collected(
                   n INTEGER PRIMARY KEY, name TEXT NOT NULL, seen TEXT NOT NULL, at TEXT NOT NULL);",
            )?;
            // Asked first: an insert that adds nothing still waits for the writer's lock.
            if db.query_row("SELECT count(*) FROM _bosco_install", [], |row| {
                row.get::<_, i64>(0)
            })? == 0
            {
                db.execute(
                    "INSERT INTO _bosco_install SELECT lower(hex(randomblob(16)))
                     WHERE NOT EXISTS(SELECT 1 FROM _bosco_install)",
                    [],
                )?;
            }
            Ok(Self {
                db,
                begun: false,
                until: None,
            })
        };
        open().map_err(|error| format!("the extension's data cannot be opened: {error}"))
    }

    /// The data at `path` to be read only: nothing of the file changes, not even its journal.
    pub(super) fn read(path: &Path) -> Result<Self, String> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| format!("the extension's data cannot be opened: {error}"))?;
        Ok(Self {
            db,
            begun: false,
            until: None,
        })
    }

    /// The data at `path`, which must be there: SQLite would make an empty one in its place, and
    /// the owner would read zeros where his figures were lost.
    pub(super) fn existing(path: &Path) -> Result<Self, String> {
        if path.is_file() {
            Self::open(path)
        } else {
            Err("le fichier de ses données n’est pas là".to_owned())
        }
    }

    /// No query goes on after `until`.
    pub(super) fn end_at(&mut self, until: Instant) {
        self.until = Some(until);
    }

    /// Interrupts what runs once `patience`, or the time of the whole call, is over.
    fn bounded(&mut self, patience: Duration) -> rusqlite::Result<Instant> {
        let end = Instant::now() + patience;
        let end = self.until.map_or(end, |until| until.min(end));
        self.db
            .progress_handler(1_000, Some(move || Instant::now() > end))?;
        Ok(end)
    }

    /// SQLite ended by itself the transaction this call began.
    pub(super) fn ended(&self) -> Option<&'static str> {
        (self.begun && self.db.is_autocommit()).then_some(ENDED)
    }

    fn guarded(&mut self, mode: Option<Mode>) -> rusqlite::Result<()> {
        self.db
            .authorizer(mode.map(|mode| move |context: AuthContext<'_>| guard(mode, &context)))
    }

    /// The steps this file has had.
    pub(super) fn applied(&self) -> Result<Vec<String>, String> {
        self.db
            .prepare("SELECT text FROM _bosco_step ORDER BY n")
            .and_then(|mut rows| rows.query_map([], |row| row.get(0))?.collect())
            .map_err(|error| format!("schema.sql: {error}"))
    }

    /// Applies the steps of `schema` this file has not had yet, all or none, and counts them.
    pub(super) fn migrate(&mut self, schema: &str) -> Result<usize, String> {
        let steps = steps(schema)?;
        // A query before this one may have left its own guard, which hides Bosco's tables.
        self.guarded(None)
            .map_err(|error| format!("schema.sql: {error}"))?;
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
        let words = |error: rusqlite::Error| format!("schema.sql: {}", schema_refusal(&error));
        self.bounded(SCHEMA).map_err(words)?;
        self.db.execute_batch("BEGIN IMMEDIATE").map_err(words)?;
        for (at, step) in steps.iter().enumerate().skip(had.len()) {
            self.guarded(Some(Mode::Schema)).map_err(words)?;
            let done = self.db.execute_batch(step);
            self.guarded(None).map_err(words)?;
            let kept = done.and_then(|()| {
                self.db.execute(
                    "INSERT INTO _bosco_step VALUES (?1, ?2)",
                    (i64::try_from(at + 1).unwrap_or(i64::MAX), step),
                )
            });
            if let Err(error) = kept {
                self.rollback();
                return Err(format!(
                    "schema.sql, step {}: {}",
                    at + 1,
                    schema_refusal(&error)
                ));
            }
        }
        if let Err(error) = self.defaults() {
            self.rollback();
            return Err(words(error));
        }
        self.db.execute_batch("COMMIT").map_err(words)?;
        Ok(steps.len() - had.len())
    }

    /// Asks the authorizer about the default of every column and about every view: SQLite does not
    /// when it makes them, and `DEFAULT CURRENT_DATE` would give its own date to each new row.
    fn defaults(&mut self) -> rusqlite::Result<()> {
        let all: Vec<String> = self
            .db
            .prepare(
                "SELECT 'SELECT (' || c.dflt_value || ')'
                 FROM sqlite_master t, pragma_table_xinfo(t.name) c
                 WHERE t.type = 'table' AND c.dflt_value IS NOT NULL
                 UNION ALL
                 SELECT 'SELECT * FROM \"' || replace(name, '\"', '\"\"') || '\"'
                 FROM sqlite_master WHERE type = 'view'",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        self.guarded(Some(Mode::Schema))?;
        let looked = all.iter().try_for_each(|query| {
            // Another error is no date: a default of one word is a text, and no column here.
            match self.db.prepare(query) {
                Err(error) if of_the_clock(&error) => Err(error),
                _ => Ok(()),
            }
        });
        self.guarded(None)?;
        looked
    }

    pub(super) fn begin(&mut self, write: bool) -> Result<(), String> {
        self.db
            .execute_batch(if write { "BEGIN IMMEDIATE" } else { "BEGIN" })
            .map_err(|error| format!("the extension's data is busy: {error}"))?;
        self.begun = true;
        Ok(())
    }

    /// What an earlier try of the call `id` returned, once it was kept. The same name for other
    /// work is refused.
    pub(super) fn earlier(&self, writes: &Writes) -> Result<Option<Value>, String> {
        let Writes { id, what, .. } = writes;
        let row: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT what, result FROM _bosco_call WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| format!("the register of calls cannot be read: {error}"))?;
        match row {
            None => Ok(None),
            Some((had, _)) if had != *what => Err(format!(
                "the call {id} was already made with something else"
            )),
            Some((_, result)) => serde_json::from_str(&result)
                .map(Some)
                .map_err(|error| error.to_string()),
        }
    }

    /// Keeps what the call `id` wrote and what it returned in one commit: a stop before it leaves
    /// nothing, after it nothing is done twice. The arguments are kept as a digest, the result as
    /// it is: it may hold text of a file the call read (2026-12-23).
    pub(super) fn commit(
        &mut self,
        writes: &Writes,
        result: &Value,
        now: &str,
        root: &Path,
    ) -> Result<(), String> {
        let kept = |error: &dyn std::fmt::Display| format!("nothing was kept: {error}");
        if let Some(why) = self.ended() {
            return Err(why.to_owned());
        }
        // A backup holds the files still for as long as it copies them: the call waits no longer
        // than it has left.
        let until = self.until.unwrap_or_else(Instant::now);
        let _moment = Moment::shared_until(root, until)
            .map_err(|error| kept(&error))?
            .ok_or(
                "Rien n’a été enregistré : une sauvegarde était en cours et l’action n’avait plus le temps de l’attendre. Recommencez.",
            )?;
        if let Some(Then::Collect { .. }) = &writes.then
            && result.to_string().len() > COLLECTION
        {
            return Err(format!(
                "nothing was kept: what before() returns is at most {} KiB; keep the rest in your own tables and return less",
                COLLECTION >> 10
            ));
        }
        if let Some(Then::Publish {
            message: Some(_), ..
        }) = &writes.then
        {
            assistant_core::extension::message(result)
                .map_err(|why| format!("nothing was kept: {why}"))?;
        }
        if let Some(Then::Step { declared, .. }) = &writes.then
            && declared_result(result, declared, STEP_ANSWER).is_none()
        {
            return Err(format!(
                "nothing was kept: the answer does not hold what the step declares, in {} KiB at most",
                STEP_ANSWER >> 10
            ));
        }
        self.guarded(None)
            .and_then(|()| {
                if let Some(then) = &writes.then {
                    self.settle(then, result, now)?;
                }
                self.db.execute(
                    "INSERT INTO _bosco_call(id, what, result, at) VALUES (?1, ?2, ?3, ?4)",
                    (&writes.id, &writes.what, result.to_string(), now),
                )?;
                // A workflow's receipt is what keeps its step from writing twice: it leaves only
                // once the engine has settled the call, however many writes came after it.
                self.db.execute(
                    "DELETE FROM _bosco_call WHERE n <= (SELECT max(n) FROM _bosco_call) - ?1
                       AND id NOT LIKE 'workflow:%'",
                    [CALLS],
                )?;
                if let Some(Then::Step { unsettled, .. }) = &writes.then {
                    self.db.execute(
                        "DELETE FROM _bosco_call WHERE n <= (SELECT max(n) FROM _bosco_call) - ?1
                           AND id LIKE 'workflow:%' AND substr(id, 10) NOT IN
                             (SELECT value FROM json_each(?2))",
                        (CALLS, serde_json::json!(unsettled).to_string()),
                    )?;
                }
                self.db.execute_batch("COMMIT")
            })
            .map_err(|error| kept(&error))?;
        self.begun = false;
        Ok(())
    }

    /// The bookkeeping of a step of a rendez-vous, inside its transaction.
    fn settle(&self, then: &Then, result: &Value, now: &str) -> rusqlite::Result<()> {
        match then {
            Then::Step { .. } => {}
            #[cfg(test)]
            Then::Die => return Err(rusqlite::Error::InvalidQuery),
            Then::Collect {
                name,
                run,
                version,
                trouble,
            } => {
                if !result.is_null() {
                    self.db.execute(
                        "INSERT INTO _bosco_collected(name, seen, at) VALUES (?1, ?2, ?3)",
                        (name, result.to_string(), now),
                    )?;
                }
                let dropped = self.db.execute(
                    "DELETE FROM _bosco_collected WHERE name = ?1 AND n NOT IN
                       (SELECT n FROM _bosco_collected WHERE name = ?1 ORDER BY n DESC LIMIT ?2)",
                    (name, WAITING),
                )?;
                self.db.execute(
                    "INSERT INTO _bosco_meeting(name, run, version, stage, dropped, trouble)
                     VALUES (?1, ?2, ?3, CASE WHEN EXISTS(SELECT 1 FROM _bosco_collected WHERE name = ?1) THEN 'collected' ELSE 'idle' END, ?4, ?5)
                     ON CONFLICT(name) DO UPDATE SET version = excluded.version,
                       stage = excluded.stage, dropped = dropped + excluded.dropped,
                       trouble = excluded.trouble, upto = NULL, answer = NULL, consume = NULL",
                    (name, run, version, i64::try_from(dropped).unwrap_or_default(), trouble),
                )?;
            }
            Then::Publish {
                name,
                upto,
                consume,
                message,
            } => {
                // Written with the publication: a stop leaves both or neither.
                if let Some(for_him) = message
                    && for_him.keep
                    && let Ok(Some((title, text))) = assistant_core::extension::message(result)
                {
                    let said = self.identity(name, *upto, &title, &text)?;
                    let new = self.db.execute(
                        "INSERT OR IGNORE INTO _bosco_said(name, digest) VALUES (?1, ?2)",
                        (name, said),
                    )?;
                    self.db.execute(
                        "DELETE FROM _bosco_said WHERE name = ?1 AND rowid NOT IN
                           (SELECT rowid FROM _bosco_said WHERE name = ?1
                            ORDER BY rowid DESC LIMIT ?2)",
                        (name, SAID),
                    )?;
                    if new > 0 {
                        self.db
                            .execute("DELETE FROM _bosco_message WHERE name = ?1", [name])?;
                        self.db.execute(
                            "INSERT INTO _bosco_message(key, name, title, body, at, version, send)
                             VALUES (lower(hex(randomblob(16))), ?1, ?2, ?3, ?4, ?5, ?6)",
                            (name, title, text, for_him.at, for_him.version, for_him.send),
                        )?;
                    }
                }
                if *consume {
                    self.db.execute(
                        "DELETE FROM _bosco_collected WHERE name = ?1 AND n <= ?2",
                        (name, upto),
                    )?;
                }
                self.db.execute(
                    "UPDATE _bosco_meeting SET stage = 'idle', upto = NULL, answer = NULL,
                       consume = NULL, published = ?2 WHERE name = ?1",
                    (name, now),
                )?;
            }
        }
        Ok(())
    }

    /// What makes a message the same one: its words and the collections it was published from,
    /// each by its number, its instant and its content. A retry or a late model publishes the same
    /// collections again; the same words at another run have another collection, so a daily
    /// reminder is sent every day.
    fn identity(&self, name: &str, upto: i64, title: &str, text: &str) -> rusqlite::Result<String> {
        use sha2::Digest;
        let collected = self
            .db
            .prepare(
                "SELECT n, at, seen FROM _bosco_collected
                 WHERE name = ?1 AND n <= ?2 ORDER BY n",
            )?
            .query_map((name, upto), |row| {
                Ok(json!([
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?
                ]))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let said = json!([collected, title, text]).to_string();
        Ok(hex::encode(sha2::Sha256::digest(said.as_bytes())))
    }

    /// The messages published and not handed to Bosco yet.
    pub(super) fn messages(&mut self) -> Result<Vec<Unsent>, String> {
        let words = |error: rusqlite::Error| format!("the messages cannot be read: {error}");
        self.guarded(None).map_err(words)?;
        let mut statement = self
            .db
            .prepare(
                "SELECT key, name, title, body, at, version, send FROM _bosco_message
                 ORDER BY rowid",
            )
            .map_err(words)?;
        statement
            .query_map([], |row| {
                Ok(Unsent {
                    key: row.get(0)?,
                    meeting: row.get(1)?,
                    title: row.get(2)?,
                    text: row.get(3)?,
                    at: row.get(4)?,
                    version: row.get(5)?,
                    send: row.get(6)?,
                })
            })
            .and_then(Iterator::collect)
            .map_err(words)
    }

    /// What was published and not handed over reaches the page alone.
    pub(super) fn keep_from_telegram(&mut self) -> Result<(), String> {
        let words = |error: rusqlite::Error| format!("the message cannot be kept: {error}");
        self.guarded(None).map_err(words)?;
        self.db
            .execute("UPDATE _bosco_message SET send = 0", [])
            .map(|_| ())
            .map_err(words)
    }

    pub(super) fn handed_over(&mut self, key: &str) -> Result<(), String> {
        let words = |error: rusqlite::Error| format!("the message cannot be kept: {error}");
        self.guarded(None).map_err(words)?;
        self.db
            .execute("DELETE FROM _bosco_message WHERE key = ?1", [key])
            .map(|_| ())
            .map_err(words)
    }

    /// Where the rendez-vous `name` stands; a new one stands at the start.
    pub(super) fn meeting(&mut self, name: &str) -> Result<MeetingState, String> {
        let words = |error: rusqlite::Error| format!("the rendez-vous cannot be read: {error}");
        self.guarded(None).map_err(words)?;
        let row = self
            .db
            .query_row(
                "SELECT run, version, stage, upto, answer, consume, trouble, last, published,
                        dropped FROM _bosco_meeting WHERE name = ?1",
                [name],
                |row| {
                    Ok(MeetingState {
                        run: row.get(0)?,
                        version: row.get(1)?,
                        stage: row.get(2)?,
                        upto: row.get(3)?,
                        answer: row.get(4)?,
                        consume: row.get(5)?,
                        trouble: row.get(6)?,
                        last: row.get(7)?,
                        published: row.get(8)?,
                        dropped: row.get(9)?,
                        waiting: 0,
                    })
                },
            )
            .optional()
            .map_err(words)?;
        let mut state = row.unwrap_or_default();
        state.waiting = self
            .db
            .query_row(
                "SELECT count(*) FROM _bosco_collected WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .map_err(words)?;
        Ok(state)
    }

    /// What waits for the rendez-vous `name`, oldest first.
    pub(super) fn collected(&mut self, name: &str) -> Result<Vec<(i64, Value)>, String> {
        let words = |error: rusqlite::Error| format!("the rendez-vous cannot be read: {error}");
        self.guarded(None).map_err(words)?;
        let rows: Vec<(i64, String)> = self
            .db
            .prepare("SELECT n, seen FROM _bosco_collected WHERE name = ?1 ORDER BY n")
            .and_then(|mut rows| {
                rows.query_map([name], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect()
            })
            .map_err(words)?;
        rows.into_iter()
            .map(|(n, seen)| {
                serde_json::from_str(&seen)
                    .map(|seen| (n, seen))
                    .map_err(|error| error.to_string())
            })
            .collect()
    }

    /// Which installation of the extension this file belongs to: a removal and a new install make
    /// another, a change of version keeps it.
    pub(super) fn install(&mut self) -> Result<String, String> {
        let words =
            |error: rusqlite::Error| format!("the extension's data cannot be read: {error}");
        self.guarded(None).map_err(words)?;
        self.db
            .query_row("SELECT id FROM _bosco_install", [], |row| row.get(0))
            .map_err(words)
    }

    /// The number of the run to come, taken before anything of it runs: a collection that fails
    /// keeps its number, so that no two runs ever write under one (two runs shared one and the
    /// second was refused, 2026-12-23).
    pub(super) fn reserve(&mut self, name: &str) -> Result<i64, String> {
        let words = |error: rusqlite::Error| format!("the rendez-vous cannot be kept: {error}");
        self.guarded(None).map_err(words)?;
        self.db
            .query_row(
                "INSERT INTO _bosco_meeting(name, run) VALUES (?1, 1)
                 ON CONFLICT(name) DO UPDATE SET run = run + 1 RETURNING run",
                [name],
                |row| row.get(0),
            )
            .map_err(words)
    }

    /// Counts one request to a model before it leaves, on the day `day`; `false` once `most` were
    /// made that day. A day keeps its count: a clock set back finds it again.
    pub(super) fn count_call(&mut self, name: &str, day: &str, most: u32) -> Result<bool, String> {
        let words = |error: rusqlite::Error| format!("the rendez-vous cannot be kept: {error}");
        self.guarded(None).map_err(words)?;
        self.db
            .execute(
                "INSERT INTO _bosco_model_call(name, day, calls) VALUES (?1, ?2, 1)
                 ON CONFLICT(name, day) DO UPDATE SET calls = calls + 1 WHERE calls < ?3",
                (name, day, most),
            )
            .map(|changed| changed == 1)
            .map_err(words)
    }

    /// Keeps what the model said, or why it said nothing, before `after` runs on it.
    pub(super) fn answered(
        &mut self,
        name: &str,
        upto: i64,
        answer: Option<&Value>,
        consume: bool,
        trouble: Option<&str>,
    ) -> Result<(), String> {
        let words = |error: rusqlite::Error| format!("the rendez-vous cannot be kept: {error}");
        self.guarded(None).map_err(words)?;
        self.db
            .execute(
                "UPDATE _bosco_meeting SET stage = 'answered', upto = ?2, answer = ?3, consume = ?4,
                   trouble = ?5 WHERE name = ?1",
                (name, upto, answer.map(Value::to_string), consume, trouble),
            )
            .map(|_| ())
            .map_err(words)
    }

    /// The end of a run, whatever came of it. A run that failed to publish starts over from what
    /// waits, so `over` forgets the answer it had.
    pub(super) fn ran(
        &mut self,
        name: &str,
        now: &str,
        trouble: Option<&str>,
        over: bool,
    ) -> Result<(), String> {
        let words = |error: rusqlite::Error| format!("the rendez-vous cannot be kept: {error}");
        self.guarded(None).map_err(words)?;
        self.db
            .execute(
                "INSERT INTO _bosco_meeting(name, last, trouble) VALUES (?1, ?2, ?3)
                 ON CONFLICT(name) DO UPDATE SET last = excluded.last, trouble = excluded.trouble,
                   stage = CASE WHEN ?4 THEN 'idle' ELSE stage END",
                (name, now, trouble, over),
            )
            .map(|_| ())
            .map_err(words)
    }

    pub(super) fn rollback(&mut self) {
        let _ = self.guarded(None);
        let _ = self.db.execute_batch("ROLLBACK");
        self.begun = false;
    }

    /// Feeds `hash` with every step, every row and what waits for a rendez-vous, typed and in
    /// one order whatever wrote them, a row at a time: the file may hold 64 MiB of small rows.
    pub(super) fn fingerprint(&mut self, hash: &mut sha2::Sha256) -> Result<(), String> {
        let words = |error: rusqlite::Error| format!("the data cannot be read: {error}");
        for step in self.applied()? {
            fed(hash, b's', step.as_bytes());
        }
        let mut queries = Vec::new();
        for (name, _) in self.counted()? {
            let columns: Vec<String> = self
                .db
                .prepare("SELECT name FROM pragma_table_xinfo(?1) WHERE hidden <> 1")
                .and_then(|mut rows| rows.query_map([&name], |row| row.get(0))?.collect())
                .map_err(words)?;
            // Two values equal to SQLite, 5 and 5.0 or « a » and « A », still have one order.
            let order: Vec<String> = columns
                .iter()
                .map(|column| {
                    let column = quoted(column);
                    format!("{column} COLLATE BINARY, typeof({column})")
                })
                .collect();
            queries.push(format!(
                "SELECT * FROM {} ORDER BY {}",
                quoted(&name),
                order.join(", ")
            ));
            fed(hash, b't', name.as_bytes());
            for column in columns {
                fed(hash, b'c', column.as_bytes());
            }
        }
        queries.push("SELECT n, name, seen FROM _bosco_collected ORDER BY n".to_owned());
        queries.push(
            "SELECT name, upto, answer FROM _bosco_meeting WHERE answer IS NOT NULL ORDER BY name"
                .to_owned(),
        );
        for query in queries {
            fed(hash, b'q', query.as_bytes());
            let mut statement = self.db.prepare(&query).map_err(words)?;
            let width = statement.column_count();
            let mut rows = statement.query([]).map_err(words)?;
            while let Some(row) = rows.next().map_err(words)? {
                for at in 0..width {
                    match row.get_ref(at).map_err(words)? {
                        ValueRef::Null => fed(hash, b'n', &[]),
                        ValueRef::Integer(v) => fed(hash, b'i', &v.to_le_bytes()),
                        ValueRef::Real(v) => fed(hash, b'r', &v.to_le_bytes()),
                        ValueRef::Text(v) => fed(hash, b'x', v),
                        ValueRef::Blob(v) => fed(hash, b'b', v),
                    }
                }
            }
        }
        Ok(())
    }

    /// The collections waiting for a rendez-vous.
    pub(super) fn waiting(&self) -> Result<i64, String> {
        self.db
            .query_row("SELECT count(*) FROM _bosco_collected", [], |row| {
                row.get(0)
            })
            .map_err(|error| format!("the rendez-vous cannot be read: {error}"))
    }

    /// For data brought back: Bosco's own records are those of the data at `present`, and nothing
    /// collected waits. Older run numbers would be taken for calls already made, older counts
    /// would give the day's model calls again, and an old answer would be published at once.
    pub(super) fn keep_bookkeeping(self, present: &Path) -> Result<(), String> {
        let words = |error: rusqlite::Error| format!("the data cannot be brought back: {error}");
        let path = self.db.path().unwrap_or_default().to_owned();
        drop(self);
        // Another connection: the one a program uses may attach nothing.
        let db = Connection::open(path).map_err(words)?;
        db.execute("ATTACH ?1 AS present", [present.to_string_lossy()])
            .map_err(words)?;
        let mut all = String::from("BEGIN;");
        for table in [
            "_bosco_call",
            "_bosco_meeting",
            "_bosco_model_call",
            "_bosco_install",
            "_bosco_said",
            "_bosco_message",
        ] {
            all.push_str(&format!(
                "DELETE FROM main.{table}; INSERT INTO main.{table} SELECT * FROM present.{table};"
            ));
        }
        all.push_str(
            "DELETE FROM main._bosco_collected;
             UPDATE main._bosco_meeting SET stage = 'idle', version = NULL, upto = NULL,
               answer = NULL, consume = NULL, trouble = NULL;
             COMMIT;",
        );
        db.execute_batch(&all).map_err(words)
    }

    /// Moves each time a workflow wrote here; 0 when none did.
    pub(super) fn written_by_workflows(&self) -> i64 {
        let last = "SELECT coalesce(max(n), 0) FROM _bosco_call WHERE id LIKE 'workflow:%'";
        self.db
            .query_row(last, [], |row| row.get(0))
            .unwrap_or_default()
    }

    /// How many calls ever wrote here: what is shown is out of date once it moves.
    pub(super) fn calls(&self) -> i64 {
        let last = "SELECT coalesce(max(n), 0) FROM _bosco_call";
        self.db.query_row(last, [], |row| row.get(0)).unwrap_or(0)
    }

    /// One table as CSV: semicolons and decimal commas, as a French spreadsheet opens it.
    pub(super) fn csv(&mut self, table: &str) -> Result<String, String> {
        if !self.tables().iter().any(|(name, _)| name == table) {
            return Err(format!("il n’y a pas de table « {table} »"));
        }
        let words = |error: rusqlite::Error| error.to_string();
        let query = format!("SELECT * FROM \"{}\"", table.replace('"', "\"\""));
        let mut statement = self.db.prepare(&query).map_err(words)?;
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

    /// Its tables and how many rows each holds; none when they cannot be read.
    pub(super) fn tables(&mut self) -> Vec<(String, i64)> {
        self.counted().unwrap_or_default()
    }

    /// Its tables and how many rows each holds.
    pub(super) fn counted(&mut self) -> Result<Vec<(String, i64)>, String> {
        let words = |error: rusqlite::Error| format!("the tables cannot be read: {error}");
        self.guarded(None).map_err(words)?;
        let names: Vec<String> = self
            .db
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                   AND lower(substr(name, 1, 6)) <> '_bosco' ORDER BY name",
            )
            .and_then(|mut rows| rows.query_map([], |row| row.get(0))?.collect())
            .map_err(words)?;
        names
            .into_iter()
            .map(|name| {
                let query = format!("SELECT count(*) FROM {}", quoted(&name));
                let count = self.db.query_row(&query, [], |row| row.get(0));
                Ok((name, count.map_err(words)?))
            })
            .collect()
    }

    /// All of one table.
    pub(super) fn table(&mut self, name: &str) -> Result<Table, String> {
        let words = |error: rusqlite::Error| format!("the table {name} cannot be read: {error}");
        self.guarded(None).map_err(words)?;
        let key = self
            .db
            .prepare("SELECT name FROM pragma_table_info(?1) WHERE pk > 0 ORDER BY pk")
            .and_then(|mut rows| rows.query_map([name], |row| row.get(0))?.collect())
            .map_err(words)?;
        let query = format!("SELECT * FROM {}", quoted(name));
        let mut statement = self.db.prepare(&query).map_err(words)?;
        let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
        let rows = statement
            .query_map([], |row| {
                (0..columns.len())
                    .map(|at| row.get(at))
                    .collect::<rusqlite::Result<Vec<Cell>>>()
            })
            .and_then(Iterator::collect)
            .map_err(words)?;
        Ok(Table { columns, key, rows })
    }

    /// Runs one query of a program and gives the JSON text of its answer: a list of rows whose
    /// keys follow the query's columns, or the number of rows changed.
    pub(super) fn sql(
        &mut self,
        query: &str,
        args: &[Value],
        mode: Mode,
    ) -> Result<String, String> {
        if let Some(why) = self.ended() {
            return Err(why.to_owned());
        }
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
        let words = |error: rusqlite::Error| refusal(error, mode);
        self.guarded(Some(mode)).map_err(words)?;
        let end = self.bounded(QUERY).map_err(words)?;
        let mut statement = self.db.prepare(query).map_err(words)?;
        if statement.column_count() == 0 {
            let mut changed = 0;
            for row in many {
                // One row each is too short for SQLite to look at the time by itself.
                if Instant::now() > end {
                    return Err(TOO_LONG.to_owned());
                }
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
            if Instant::now() > end {
                return Err(TOO_LONG.to_owned());
            }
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

/// How many identities of messages a rendez-vous keeps.
const SAID: i64 = 50;

/// A message published and not handed to Bosco yet.
pub(super) struct Unsent {
    pub key: String,
    pub meeting: String,
    pub title: String,
    pub text: String,
    pub at: i64,
    pub version: i64,
    pub send: bool,
}

/// Where one rendez-vous stands, as the extension's own file keeps it.
#[derive(Debug, Default)]
pub(super) struct MeetingState {
    pub run: i64,
    /// The version that collected; a run follows it to its end.
    pub version: Option<i64>,
    /// `idle`, `collected` (nothing asked yet) or `answered` (`after` has not ended).
    pub stage: String,
    pub upto: Option<i64>,
    pub answer: Option<String>,
    pub consume: Option<bool>,
    pub trouble: Option<String>,
    pub last: Option<String>,
    pub published: Option<String>,
    pub dropped: i64,
    pub waiting: u32,
}

/// The rows of one table, and the columns of its key.
#[derive(Default)]
pub(super) struct Table {
    pub columns: Vec<String>,
    pub key: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// One value in a fingerprint: its kind and length first, so that none reads as another.
fn fed(hash: &mut sha2::Sha256, kind: u8, bytes: &[u8]) {
    use sha2::Digest;
    hash.update([kind]);
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

/// `name` as a query names a table.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

const TOO_LONG: &str = "sql: more than 2 s, or the time of the whole call is over";

fn of_the_clock(error: &rusqlite::Error) -> bool {
    error.to_string().contains("not authorized to use function")
}

fn schema_refusal(error: &rusqlite::Error) -> String {
    if of_the_clock(error) {
        return format!("{error}: {NO_CLOCK}");
    }
    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) {
        return format!("its steps take more than {} s", SCHEMA.as_secs());
    }
    error.to_string()
}

fn refusal(error: rusqlite::Error, mode: Mode) -> String {
    use rusqlite::ErrorCode::{AuthorizationForStatementDenied, OperationInterrupted};
    if of_the_clock(&error) {
        return format!("sql: {error}: {NO_CLOCK}");
    }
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
            TOO_LONG.to_owned()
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

    use super::super::files::{copy, replace};
    use super::*;

    const STEPS: &str = "-- step 1\nCREATE TABLE line(id INTEGER PRIMARY KEY, label TEXT NOT NULL, cents INTEGER NOT NULL);\n";

    fn fresh() -> (tempfile::TempDir, Data) {
        let dir = tempfile::tempdir().unwrap();
        let mut data = Data::open(&dir.path().join("data.sqlite")).unwrap();
        assert_eq!(data.migrate(STEPS).unwrap(), 1);
        (dir, data)
    }

    // Given a call whose time is almost over
    // When a query, a list of many rows or a step of a schema would last without end
    // Then each stops there with words, and nothing of it is kept
    #[test]
    fn nothing_outlasts_the_time_of_a_call() {
        let endless = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n)";
        let (_dir, mut data) = fresh();
        let started = Instant::now();
        let soon = || Instant::now() + Duration::from_millis(80);
        data.end_at(soon());
        let query = format!("{endless} SELECT count(*) AS n FROM n");
        assert!(
            data.sql(&query, &[], Mode::Read)
                .unwrap_err()
                .contains("time")
        );
        data.end_at(Instant::now());
        let rows = json!([["a", 1], ["b", 2]]);
        let insert = "INSERT INTO line(label, cents) VALUES (?, ?)";
        std::thread::sleep(Duration::from_millis(2));
        assert!(
            data.sql(insert, &[rows], Mode::Write)
                .unwrap_err()
                .contains("time")
        );
        data.end_at(soon());
        let step = format!("{STEPS}-- step 2\nCREATE TABLE more AS {endless} SELECT x FROM n;\n");
        let why = data.migrate(&step).unwrap_err();
        assert!(why.contains("take more than"), "{why}");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(data.tables(), [("line".to_owned(), 0)]);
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
            ("SELECT Strftime ('%Y', ?)", Mode::Read, "no clock"),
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
        let call = |id: &str, with: Value| Writes::new(id.to_owned(), "add", &with);
        let secret = json!({"file": {"name": "releve.csv", "text": "IBAN FR76"}});
        let first = call("call-1", secret);
        data.commit(&first, &json!("noté"), "2026-12-23", dir.path())
            .unwrap();
        // The register holds no word of what was asked, here the file he gave: only its digest
        // (2026-12-23). What the program returns is stored as it is.
        let kept: String = data
            .db
            .query_row(
                "SELECT id || what || result || at FROM _bosco_call",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!kept.contains("IBAN") && !kept.contains("releve"), "{kept}");
        drop(data);
        let data = Data::open(&dir.path().join("data.sqlite")).unwrap();
        assert_eq!(data.earlier(&first).unwrap(), Some(json!("noté")));
        assert!(
            data.earlier(&call("call-1", json!({})))
                .unwrap_err()
                .contains("something else")
        );
        assert_eq!(data.earlier(&call("call-2", json!({}))).unwrap(), None);
    }

    // Given data that had one step
    // When the step is changed, dropped, or followed by one that fails halfway
    // Then each is refused, and the data and its steps are as before
    #[test]
    fn an_applied_step_never_changes_and_a_failed_one_leaves_nothing() {
        let (_dir, mut data) = fresh();
        let changed = STEPS.replace("label TEXT", "name TEXT");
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
            format!("{STEPS}-- step 2\nCREATE TABLE more(x);\nINSERT INTO nowhere VALUES (1);\n");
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
        let schema = format!("{STEPS}-- step 2\nALTER TABLE line ADD COLUMN day TEXT;\n");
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

    // Given a backup that holds the data still longer than a call has left
    // When the call commits what it wrote
    // Then it waits no longer than its own time, says in French that nothing was kept, and nothing
    //   was
    #[test]
    fn a_commit_waits_for_a_backup_no_longer_than_its_call_has() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.sqlite");
        let mut data = Data::open(&path).unwrap();
        data.migrate("-- step 1\nCREATE TABLE note(text TEXT);")
            .unwrap();
        let held = Moment::alone(dir.path(), std::time::Duration::ZERO)
            .unwrap()
            .unwrap();
        // A backup that ends long after the call had to.
        let backup = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            drop(held);
        });
        let writes = Writes::new("press:1".into(), "add", &json!({}));
        data.end_at(Instant::now() + std::time::Duration::from_millis(200));
        data.begin(true).unwrap();
        data.sql("INSERT INTO note VALUES ('a')", &[], Mode::Write)
            .unwrap();
        let why = data
            .commit(&writes, &json!("noté"), "2026-12-23", dir.path())
            .unwrap_err();
        assert!(why.starts_with("Rien n’a été enregistré"), "{why}");
        data.rollback();
        backup.join().unwrap();
        assert_eq!(data.earlier(&writes).unwrap(), None);
        assert_eq!(data.counted().unwrap(), [("note".to_owned(), 0)]);
    }
}
