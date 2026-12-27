//! One call of one function: a process that computes ([`assistant_n1_worker::call`]), its data in
//! one transaction, and Bosco between it and the outside.

use std::path::Path;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use assistant_core::extension::Kind;
use assistant_n1_worker::call::{Answer, Ask, Call as Program, Raise, converse};
use serde_json::{Map, Value, json};

use super::acting::Record;
use super::data::{Data, Mode};
use super::{PROGRAM, Running, handover};

/// The requests one call may make outside, and the queries on its own data: a file of ten thousand
/// lines read one by one, and not a loop without end.
const REQUESTS: usize = 40;
const QUERIES: usize = 20_000;
/// The time of a whole call, its waits, its queries and its computing together.
pub(super) const PATIENCE: Duration = Duration::from_secs(180);
/// The processes of extensions at once, each with up to 256 MiB: a page of many cards waits for
/// its turn instead of filling the memory of a small server.
const AT_ONCE: usize = 6;
static BUSY: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// One of the [`AT_ONCE`] places, given back when it is dropped.
struct Place;

impl Place {
    fn wait(until: Instant) -> Option<Self> {
        let (busy, freed) = &BUSY;
        let mut busy = busy.lock().unwrap_or_else(PoisonError::into_inner);
        while *busy >= AT_ONCE {
            let left = until.checked_duration_since(Instant::now())?;
            let waited = freed.wait_timeout(busy, left);
            busy = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        *busy += 1;
        Some(Self)
    }
}

/// How many there are now.
#[cfg(test)]
pub(super) fn busy() -> usize {
    *BUSY.0.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Place {
    fn drop(&mut self) {
        let (busy, freed) = &BUSY;
        *busy.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        freed.notify_one();
    }
}

/// An answer from outside: the JSON text of a value, or what the program sees raised.
pub(super) type Outside = Result<String, (Raise, String)>;

/// Who answers for the outside: the real one, or what a test recorded. What it is asked is already
/// inside the reach of the manifest; it answers before `until`.
pub(super) trait World {
    fn fetch(&mut self, url: &str, form: Option<&str>, until: Instant) -> Outside;
    fn tool(&mut self, name: &str, args: Map<String, Value>, until: Instant) -> Outside;
    /// A request of the extension's own, already one its manifest declares.
    fn send(&mut self, request: &Outgoing, until: Instant) -> Outside;
    /// The call must end here, nothing of it kept: the owner is asked before something leaves.
    fn halted(&self) -> bool {
        false
    }
    /// What the call wrote is kept, `value` being what it returned.
    fn kept(&mut self, _value: &Value) {}
    /// The program ran to its end without sending what the owner agreed to: nothing is kept.
    fn missed(&self) -> bool {
        false
    }
    /// The call is over: what this outside has to say of it.
    fn ended(&mut self, _done: &mut Done) {}
}

/// One request as a program asked it, written as it would travel.
pub(super) struct Outgoing {
    pub method: String,
    pub url: String,
    /// The declaration it falls under, as `METHOD address`.
    pub covers: String,
    /// The content type and the bytes, when there is a body.
    pub body: Option<(&'static str, String)>,
    /// The body as the owner reads it: a name, a value, and whether that is data.
    pub shown: Vec<(String, Value, bool)>,
}

/// The most a program sends at once: far more than anyone reads through.
const SENT: usize = 1 << 20;

/// Nobody answers: what a view says before anything was ever read.
#[derive(Default)]
pub(super) struct Silence {
    pub asked: bool,
}

impl World for Silence {
    fn fetch(&mut self, url: &str, _: Option<&str>, _: Instant) -> Outside {
        self.asked = true;
        Err((
            Raise::Timeout,
            format!("pas de réponse de {}", super::reach::site(url)),
        ))
    }

    fn tool(&mut self, name: &str, _: Map<String, Value>, _: Instant) -> Outside {
        self.asked = true;
        Err((Raise::Timeout, format!("pas de réponse de {name}")))
    }

    fn send(&mut self, _: &Outgoing, _: Instant) -> Outside {
        Err((Raise::Permission, "nothing was sent: no press".to_owned()))
    }
}

/// The name of a call that writes, for the register, and the digest of what was asked: the same
/// name for something else is refused. A digest, because what is asked may be a whole file. What
/// the call returned is kept beside it as it is, so it may hold text of that file (2026-12-23).
#[derive(Clone, Debug)]
pub(super) struct Writes {
    pub id: String,
    pub what: String,
    /// What a step of a rendez-vous records in the same transaction as the program's own rows.
    pub then: Option<Then>,
}

#[derive(Clone, Debug)]
pub(super) enum Then {
    /// What `before` returned is kept, unless it is nothing.
    Collect {
        name: String,
        run: i64,
        /// The sources Bosco saw fail, whatever the program made of it.
        trouble: Option<String>,
    },
    /// `after` published: what was given to it is done with, unless the model had failed.
    Publish {
        name: String,
        upto: i64,
        consume: bool,
        /// The rendez-vous may write to him: a message out of bounds keeps nothing.
        message: bool,
    },
    /// The call of a workflow's step: an answer the step could not keep is refused before the
    /// write is, or the run would fail with its rows already there.
    Step {
        /// The fields the step keeps of the answer.
        declared: Value,
        /// The calls the engine has not settled: their receipts stay, however old.
        unsettled: Vec<String>,
    },
}

impl Writes {
    pub(super) fn new(id: String, function: &str, asked: &Value) -> Self {
        use sha2::Digest;
        let asked = format!("{function} {asked}");
        Self {
            id,
            what: hex::encode(sha2::Sha256::digest(asked.as_bytes())),
            then: None,
        }
    }
}

/// One function of one version, as it is asked.
pub(super) struct Call {
    pub app: Running,
    pub function: String,
    pub args: Value,
    /// What `now()` gives the program.
    pub now: String,
    /// `None` for a call that only reads.
    pub writes: Option<Writes>,
    /// When it is over, whatever it still does: [`PATIENCE`] from the moment it was asked for, the
    /// wait for its tools included. Two waits of three minutes one after the other outlived the turn
    /// a rendez-vous holds (found by reading on 2026-12-23).
    pub until: Instant,
}

#[derive(Debug)]
pub(super) struct Done {
    pub result: Result<Value, String>,
    /// What was asked outside and what was printed, for the author.
    pub trace: Vec<String>,
    /// Requests refused for the reach, even those the program caught: the manifest is wrong.
    pub refused: Vec<String>,
    /// The sites and tools a trial could not reach because it holds the owner's data and he has
    /// not approved them yet.
    pub withheld: Vec<String>,
    /// The sites and tools that did not answer, by name, even those the program caught.
    pub silent: Vec<String>,
    /// What the press wants to send and the owner has not agreed to yet.
    pub asked: Option<Record>,
}

/// What the owner reads when a source did not answer.
pub(super) fn silence(silent: &[String]) -> Option<String> {
    (!silent.is_empty()).then(|| format!("Pas de réponse de {}.", silent.join(", ")))
}

impl Done {
    pub(super) fn failed(why: String) -> Self {
        Self {
            result: Err(why),
            trace: Vec::new(),
            refused: Vec::new(),
            withheld: Vec::new(),
            silent: Vec::new(),
            asked: None,
        }
    }
}

struct Host<'a> {
    call: &'a Call,
    data: Data,
    world: &'a mut dyn World,
    requests: usize,
    queries: usize,
    until: Instant,
    trace: Vec<String>,
    refused: Vec<String>,
    /// What was asked and failed, with the name the owner knows it by; a later success takes it off.
    failed: Vec<(String, String)>,
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() > 200 {
        text.chars().take(200).chain(['…']).collect()
    } else {
        text
    }
}

impl Host<'_> {
    /// `None` ends the call: SQLite left its transaction, so the program must not go on.
    fn answer(&mut self, ask: &Ask) -> Option<Answer> {
        let answer = match ask.name.as_str() {
            "sql" => self.sql(ask),
            "fetch" => self.fetch(ask),
            "tool" => self.tool(ask),
            "send" => self.send(ask),
            other => Err((Raise::Type, format!("{other} is not a function of Bosco"))),
        };
        if self.data.ended().is_some() || self.world.halted() {
            return None;
        }
        Some(match answer {
            Ok(text) => Answer::Json(text),
            Err((raise, message)) => Answer::Raise(raise, message),
        })
    }

    fn sql(&mut self, ask: &Ask) -> Outside {
        let Some((Value::String(query), values)) = ask.args.split_first() else {
            return Err((
                Raise::Type,
                "sql(query, value, …) takes the query first".to_owned(),
            ));
        };
        if !ask.named.is_empty() {
            return Err((
                Raise::Type,
                "sql(query, value, …) takes its values in order, one per ?".to_owned(),
            ));
        }
        self.queries += 1;
        if self.queries > QUERIES {
            return Err((
                Raise::Value,
                format!(
                    "sql: more than {QUERIES} queries in one call; insert many rows at once with [[…], […]]"
                ),
            ));
        }
        let mode = if self.call.writes.is_some() {
            Mode::Write
        } else {
            Mode::Read
        };
        self.data
            .sql(query, values, mode)
            .map_err(|message| (Raise::Value, message))
    }

    fn outside_reach<T>(&mut self, message: String) -> Result<T, (Raise, String)> {
        self.refused.push(message.clone());
        Err((Raise::Permission, message))
    }

    fn may_ask(&mut self) -> Result<(), (Raise, String)> {
        self.requests += 1;
        if self.requests > REQUESTS {
            return self.outside_reach(format!("more than {REQUESTS} requests in one call"));
        }
        if Instant::now() > self.until {
            return Err((
                Raise::Timeout,
                "the call has waited more than 3 minutes for its answers; ask for less at once"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// `key` is the whole request, `asked` what the author reads of it.
    fn noted(
        &mut self,
        key: String,
        asked: String,
        name: String,
        answer: impl FnOnce(&mut dyn World, Instant) -> Outside,
    ) -> Outside {
        self.trace.push(asked);
        let sent = Instant::now();
        let answer = answer(self.world, self.until);
        self.trace.push(match &answer {
            Ok(text) => format!(
                "  → {} bytes, {} ms",
                text.len(),
                sent.elapsed().as_millis()
            ),
            Err((_, why)) => format!("  → {why}"),
        });
        self.failed.retain(|(had, _)| *had != key);
        // A refusal of Bosco's own is not a source that is silent.
        if answer
            .as_ref()
            .is_err_and(|(raise, _)| !matches!(raise, Raise::Permission))
        {
            self.failed.push((key, name));
        }
        answer
    }

    fn fetch(&mut self, ask: &Ask) -> Outside {
        const SHAPE: &str = "fetch(url, form=None) reads one address; headers are in the manifest, a query is written in the address, and nothing is sent";
        let known = ask.named.keys().all(|name| name == "form" || name == "url");
        let url = ask.args.first().or_else(|| ask.named.get("url"));
        let form = ask.args.get(1).or_else(|| ask.named.get("form"));
        let (Some(Value::String(url)), true, true) = (url, known, ask.args.len() <= 2) else {
            return Err((Raise::Type, SHAPE.to_owned()));
        };
        let form = match form {
            None | Some(Value::Null) => None,
            Some(Value::String(form)) => Some(form.clone()),
            Some(_) => return Err((Raise::Type, SHAPE.to_owned())),
        };
        self.may_ask()?;
        // The trace alone was cleaned: the address itself left with the reference in it.
        let issued = handover::issued(&self.call.args);
        let written = format!("{url}{}", form.as_deref().unwrap_or_default());
        if issued.iter().any(|(handle, _)| written.contains(handle)) {
            self.trace.push(format!("fetch {url}\n  → refused"));
            return Err((
                Raise::Permission,
                "nothing was asked: a file's reference goes to a tool, never in an address"
                    .to_owned(),
            ));
        }
        if !self.call.app.manifest.reach.covers(url) {
            let message = format!(
                "{url} is outside the reach; fetch, under [reach], holds {:?}",
                self.call.app.manifest.reach.fetch
            );
            self.trace.push(format!("fetch {url}\n  → refused"));
            return self.outside_reach(message);
        }
        let site = super::reach::site(url).to_owned();
        let key = json!(["fetch", url, form]).to_string();
        self.noted(key, format!("fetch {url}"), site, |world, until| {
            world.fetch(url, form.as_deref(), until)
        })
    }

    fn send(&mut self, ask: &Ask) -> Outside {
        const SHAPE: &str =
            "send(url, method=\"POST\", json=None, form=None): one of json and form, or neither";
        let known = ["url", "method", "json", "form"];
        if ask.args.len() > 2 || ask.named.keys().any(|k| !known.contains(&k.as_str())) {
            return Err((Raise::Type, SHAPE.to_owned()));
        }
        let given = |at: usize, name: &str| ask.args.get(at).or_else(|| ask.named.get(name));
        let Some(Value::String(url)) = given(0, "url") else {
            return Err((Raise::Type, SHAPE.to_owned()));
        };
        let method = match given(1, "method") {
            None => "POST",
            Some(Value::String(method)) => method,
            Some(_) => return Err((Raise::Type, SHAPE.to_owned())),
        };
        let part = |name: &str| ask.named.get(name).filter(|value| !value.is_null());
        let (body, shown) = match (part("json"), part("form")) {
            (None, None) => (None, Vec::new()),
            (Some(json), None) => (
                Some(("application/json", json.to_string())),
                vec![("Corps (JSON)".to_owned(), json.clone(), true)],
            ),
            (None, Some(Value::Object(fields))) => {
                // Written by the query of an address, which encodes pairs as a form does.
                let mut wire = reqwest::Url::parse("http://form/")
                    .map_err(|error| (Raise::Value, error.to_string()))?;
                let mut shown = Vec::new();
                for (name, value) in fields {
                    let text = match value {
                        Value::String(text) => text.clone(),
                        Value::Number(number) => number.to_string(),
                        _ => return Err((Raise::Type, "form holds texts and numbers".to_owned())),
                    };
                    wire.query_pairs_mut().append_pair(name, &text);
                    shown.push((name.clone(), Value::String(text), false));
                }
                (
                    Some((
                        "application/x-www-form-urlencoded",
                        wire.query().unwrap_or_default().to_owned(),
                    )),
                    shown,
                )
            }
            _ => return Err((Raise::Type, SHAPE.to_owned())),
        };
        self.may_ask()?;
        let Some(sends) = self.call.app.manifest.reach.sends(method, url) else {
            let message = format!(
                "nothing was sent: {method} {url} is not declared in act, under [reach]; write the address exactly as it travels (a query percent-encoded, no \"..\", no fragment)"
            );
            return self.outside_reach(message);
        };
        // A file the owner gave never leaves by a request, however the program read it.
        let tool = self.call.app.manifest.tool(&self.call.function);
        if tool.is_some_and(|tool| {
            tool.input
                .iter()
                .any(|input| input.kind == Kind::File && !self.call.args[&input.name].is_null())
        }) {
            return Err((
                Raise::Permission,
                "nothing was sent: this button was given a file, and a file never leaves by send"
                    .to_owned(),
            ));
        }
        if body.as_ref().is_some_and(|(_, body)| body.len() > SENT) {
            return Err((
                Raise::Value,
                "nothing was sent: the body is over 1 MiB".to_owned(),
            ));
        }
        let request = Outgoing {
            method: method.to_owned(),
            url: url.clone(),
            covers: format!("{} {}", sends.method, sends.url),
            body,
            shown,
        };
        let key = json!(["send", method, url, request.body]).to_string();
        let site = super::reach::site(url).to_owned();
        self.noted(key, format!("send {method} {url}"), site, |world, until| {
            world.send(&request, until)
        })
    }

    fn tool(&mut self, ask: &Ask) -> Outside {
        let [Value::String(name)] = ask.args.as_slice() else {
            return Err((
                Raise::Type,
                "tool(\"server__tool\", key=value) takes the name, then named arguments".to_owned(),
            ));
        };
        self.may_ask()?;
        if !self.call.app.manifest.reach.read.contains(name) {
            return self.outside_reach(format!("tool {name} is not in read, under [reach]"));
        }
        if handover::whole(&ask.named) {
            return Err((
                Raise::Type,
                "a tool takes a file as {\"file\": file[\"ref\"], \"as\": \"base64\"}, or \"path\" for a server Bosco starts itself, not the file itself".to_owned(),
            ));
        }
        if handover::holds(&ask.named) && !self.call.app.manifest.reach.files.contains(name) {
            return self.outside_reach(format!(
                "tool {name} receives no file: add it to files, under [reach]"
            ));
        }
        let issued = handover::issued(&self.call.args);
        let args = handover::outgoing(ask.named.clone(), &issued);
        // Before it is cut short: half a reference would not be found again.
        let shown = handover::scrub(Value::Object(args.clone()), &issued);
        let asked = format!("tool {name} {}", short(&shown));
        let words = super::real::tool_words(name);
        let key = json!(["tool", name, args]).to_string();
        self.noted(key, asked, words, |world, until| {
            world.tool(name, args, until)
        })
    }
}

impl Call {
    pub(super) fn new(
        app: &Running,
        function: &str,
        args: Value,
        now: String,
        writes: Option<Writes>,
    ) -> Self {
        Self {
            app: app.clone(),
            function: function.to_owned(),
            args,
            now,
            writes,
            until: Instant::now() + PATIENCE,
        }
    }

    /// Runs it on the data at `path`, in one transaction kept only when the function ends well.
    /// Blocking: it waits for the process and for the outside.
    pub(super) fn run(&self, worker: &Path, path: &Path, world: &mut dyn World) -> Done {
        let call = self;
        let failed = Done::failed;
        let until = call.until;
        let mut data = match Data::existing(path) {
            Ok(data) => data,
            Err(why) => return failed(why),
        };
        if let Some(writes) = &call.writes {
            match data.earlier(writes) {
                Ok(None) => {}
                Ok(Some(value)) => {
                    return Done {
                        result: Ok(value),
                        trace: vec!["already made: its answer is given back".to_owned()],
                        ..failed(String::new())
                    };
                }
                Err(why) => return failed(why),
            }
        }
        let Some(_place) = Place::wait(until) else {
            return failed("trop d’extensions travaillent en même temps ; recommencez".to_owned());
        };
        data.end_at(until);
        if let Err(why) = data.begin(call.writes.is_some()) {
            return failed(why);
        }
        let mut host = Host {
            call,
            data,
            world,
            requests: 0,
            queries: 0,
            until,
            trace: Vec::new(),
            refused: Vec::new(),
            failed: Vec::new(),
        };
        let source = call.app.files.get(PROGRAM);
        let program = Program {
            source: source.cloned().unwrap_or_default(),
            function: call.function.clone(),
            args: call.args.clone(),
            now: call.now.clone(),
            limits: Program::LIMITS,
        };
        let spoken = converse(worker, &program, until, |ask| host.answer(ask));
        let Host {
            mut data,
            mut trace,
            refused,
            failed,
            ..
        } = host;
        let mut silent: Vec<String> = Vec::new();
        for (_, name) in failed {
            if !silent.contains(&name) {
                silent.push(name);
            }
        }
        let result = match (data.ended(), spoken) {
            (Some(why), _) => Err(why.to_owned()),
            (None, Err(error)) => Err(format!("the program could not be started: {error}")),
            (None, Ok(spoken)) => {
                trace.extend(spoken.prints.lines().map(|line| format!("print: {line}")));
                spoken.result
            }
        };
        // A reference is shown nowhere and kept nowhere: the file's name stands for it.
        let issued = handover::issued(&call.args);
        let named = |text: String| handover::named(text, &issued);
        let trace: Vec<String> = trace.into_iter().map(named).collect();
        let refused: Vec<String> = refused.into_iter().map(named).collect();
        let result = result
            .map(|value| handover::scrub(value, &issued))
            .map_err(named);
        let mut writes = call.writes.clone();
        if let Some(Then::Collect { trouble, .. }) =
            writes.as_mut().and_then(|writes| writes.then.as_mut())
        {
            *trouble = silence(&silent);
        }
        let result = match result {
            Ok(_) if world.missed() => Err("Rien n’a été envoyé ni enregistré : le bouton n’a pas pu envoyer ce que vous aviez lu. Regardez la page, puis recommencez.".to_owned()),
            result => result,
        };
        let result = match (result, writes.as_ref()) {
            (Ok(value), Some(writes)) => data.commit(writes, &value, &call.now).map(|()| {
                world.kept(&value);
                value
            }),
            (result, _) => result,
        };
        // After a commit there is nothing left to undo.
        data.rollback();
        let mut done = Done {
            result,
            trace,
            refused,
            withheld: Vec::new(),
            silent,
            asked: None,
        };
        world.ended(&mut done);
        done
    }
}
