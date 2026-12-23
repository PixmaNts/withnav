//! One call of one function: a process that computes ([`assistant_n1_worker::call`]), its data in
//! one transaction, and Bosco between it and the outside.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use assistant_core::extension::Manifest;
use assistant_n1_worker::call::{Answer, Ask, Call as Program, Raise, converse};
use serde_json::{Map, Value};

use super::data::{Data, Mode};

/// The requests one call may make, and how long it may wait for them all.
const REQUESTS: usize = 40;
const PATIENCE: Duration = Duration::from_secs(180);

/// An answer from outside: the JSON text of a value, or what the program sees raised.
pub(super) type Outside = Result<String, (Raise, String)>;

/// Who answers for the outside: the real one, or what a test recorded. What it is asked is already
/// inside the approved reach.
pub(super) trait World {
    fn fetch(&mut self, url: &str, form: Option<&str>) -> Outside;
    fn tool(&mut self, name: &str, args: Map<String, Value>) -> Outside;
}

/// Nobody answers: what a view says before anything was ever read.
#[derive(Default)]
pub(super) struct Silence {
    pub asked: bool,
}

impl World for Silence {
    fn fetch(&mut self, url: &str, _: Option<&str>) -> Outside {
        self.asked = true;
        Err((
            Raise::Timeout,
            format!("pas de réponse de {}", super::reach::site(url)),
        ))
    }

    fn tool(&mut self, name: &str, _: Map<String, Value>) -> Outside {
        self.asked = true;
        Err((Raise::Timeout, format!("pas de réponse de {name}")))
    }
}

pub(super) struct Call<'a> {
    pub worker: &'a Path,
    pub manifest: &'a Manifest,
    pub source: &'a str,
    pub function: &'a str,
    pub args: Value,
    pub now: &'a str,
    /// The name of a call that writes, for the register; `None` for one that only reads.
    pub writes: Option<&'a str>,
    /// Where the extensions' folders are, whose moment a commit takes part in.
    pub root: PathBuf,
}

#[derive(Debug)]
pub(super) struct Done {
    pub result: Result<Value, String>,
    /// What was asked outside and what was printed, for the author.
    pub trace: Vec<String>,
    /// Requests refused for the reach, even those the program caught: the manifest is wrong.
    pub refused: Vec<String>,
}

struct Host<'a> {
    call: &'a Call<'a>,
    data: Data,
    world: &'a mut dyn World,
    requests: usize,
    until: Instant,
    trace: Vec<String>,
    refused: Vec<String>,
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
    fn answer(&mut self, ask: &Ask) -> Answer {
        let answer = match ask.name.as_str() {
            "sql" => self.sql(ask),
            "fetch" => self.fetch(ask),
            "tool" => self.tool(ask),
            other => Err((Raise::Type, format!("{other} is not a function of Bosco"))),
        };
        match answer {
            Ok(text) => Answer::Json(text),
            Err((raise, message)) => Answer::Raise(raise, message),
        }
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

    fn noted(&mut self, asked: String, answer: impl FnOnce(&mut dyn World) -> Outside) -> Outside {
        self.trace.push(asked);
        let sent = Instant::now();
        let answer = answer(self.world);
        self.trace.push(match &answer {
            Ok(text) => format!(
                "  → {} bytes, {} ms",
                text.len(),
                sent.elapsed().as_millis()
            ),
            Err((_, why)) => format!("  → {why}"),
        });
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
        if !self.call.manifest.reach.covers(url) {
            let message = format!(
                "{url} is outside the reach; fetch, under [reach], holds {:?}",
                self.call.manifest.reach.fetch
            );
            self.trace.push(format!("fetch {url}\n  → refused"));
            return self.outside_reach(message);
        }
        self.noted(format!("fetch {url}"), |world| {
            world.fetch(url, form.as_deref())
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
        if !self.call.manifest.reach.read.contains(name) {
            return self.outside_reach(format!("tool {name} is not in read, under [reach]"));
        }
        let args = ask.named.clone();
        let asked = format!("tool {name} {}", short(&Value::Object(args.clone())));
        self.noted(asked, |world| world.tool(name, args))
    }
}

/// Runs `call` on the data at `path`, in one transaction kept only when the function ends well.
/// Blocking: it waits for the process and for the outside.
pub(super) fn run(call: &Call, path: &Path, world: &mut dyn World) -> Done {
    let failed = |why: String| Done {
        result: Err(why),
        trace: Vec::new(),
        refused: Vec::new(),
    };
    let mut data = match Data::open(path) {
        Ok(data) => data,
        Err(why) => return failed(why),
    };
    let what = format!("{} {}", call.function, call.args);
    if let Some(id) = call.writes {
        match data.earlier(id, &what) {
            Ok(None) => {}
            Ok(Some(value)) => {
                return Done {
                    result: Ok(value),
                    trace: vec!["already made: its answer is given back".to_owned()],
                    refused: Vec::new(),
                };
            }
            Err(why) => return failed(why),
        }
    }
    if let Err(why) = data.begin(call.writes.is_some()) {
        return failed(why);
    }
    let mut host = Host {
        call,
        data,
        world,
        requests: 0,
        until: Instant::now() + PATIENCE,
        trace: Vec::new(),
        refused: Vec::new(),
    };
    let program = Program {
        source: call.source.to_owned(),
        function: call.function.to_owned(),
        args: call.args.clone(),
        now: call.now.to_owned(),
        limits: Program::LIMITS,
    };
    let spoken = converse(call.worker, &program, |ask| Some(host.answer(ask)));
    let Host {
        mut data,
        mut trace,
        refused,
        ..
    } = host;
    let result = match spoken {
        Err(error) => Err(format!("the program could not be started: {error}")),
        Ok(spoken) => {
            trace.extend(spoken.prints.lines().map(|line| format!("print: {line}")));
            spoken.result
        }
    };
    let result = match (result, call.writes) {
        (Ok(value), Some(id)) => data
            .commit(id, &what, &value, call.now, &call.root)
            .map(|()| value),
        (result, _) => result,
    };
    // After a commit there is nothing left to undo.
    data.rollback();
    Done {
        result,
        trace,
        refused,
    }
}
