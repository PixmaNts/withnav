//! Is a version good: its manifest, its schema on empty data and on a copy of the owner's, its
//! views before anything was read and on his data, then its tests on recorded answers.

use std::path::{Path, PathBuf};
use std::time::Instant;

use assistant_api::display::Display;
use assistant_api::extension::Shown;
use assistant_core::display::{self, read_view};
use assistant_core::extension::{
    Files, Kind, Manifest, Meeting, PROGRAM, SCHEMA, TESTS, View, arguments,
};
use assistant_core::time::zone::{DEFAULT_ZONE, Zone, named_zone};
use assistant_n1_worker::call::Raise;
use serde_json::{Map, Value, json};

use super::call::Writes;
use super::call::{Call, Done, Outgoing, Outside, Silence, World, run};
use super::data::{Data, Mode};
use super::files::{copy, erase};
use super::reach;
use super::story::{self, find, words};

/// The hour a test runs at when it does not say: any fixed one, so that it passes tomorrow too.
const NOW: &str = "2026-12-23T07:30:00+01:00";
/// What an author sees of one display or one failure.
pub(super) const SHOWN: usize = 2_500;

pub(super) struct Checked {
    pub faults: Vec<String>,
    /// What the checks drew.
    pub shows: Vec<Shown>,
    /// The titles of the tests that passed.
    pub passed: Vec<String>,
    /// The titles of the tests that ran and assert nothing.
    pub unproven: Vec<String>,
    /// The rows each table has before anything was read: the program's own.
    pub seeds: Vec<(String, i64)>,
}

/// A folder of its own for the data of one check, gone with it.
pub(super) struct Bench {
    dir: PathBuf,
    pub worker: PathBuf,
    /// The zone tests are read in: fixed, so that one passes or fails alike for every owner.
    pub zone: &'static dyn Zone,
}

impl Bench {
    pub(super) fn new(under: &Path, worker: &Path) -> Result<Self, String> {
        let dir = under.join(format!(".check-{}", super::token()));
        crate::dirs::create_private(&dir).map_err(|error| error.to_string())?;
        let (_, zone) = named_zone(DEFAULT_ZONE).expect("a zone Bosco always knows");
        Ok(Self {
            dir,
            worker: worker.to_owned(),
            zone,
        })
    }
}

impl Bench {
    /// A file of this check.
    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// The bytes of a consistent copy of the data at `from`.
    pub(super) fn exported(&self, from: &Path) -> Result<Vec<u8>, String> {
        let to = self.dir.join("export.sqlite");
        copy(from, &to)?;
        std::fs::read(&to).map_err(|error| error.to_string())
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) fn cut(text: &str, most: usize) -> String {
    let length = text.chars().count();
    if length <= most {
        text.to_owned()
    } else {
        let start: String = text.chars().take(most).collect();
        format!("{start}… [{} more characters]", length - most)
    }
}

/// A display as its author reads it: the text Telegram would show.
pub(super) fn as_text(display: &Display, zone: &dyn Zone) -> String {
    display::text(display, zone, 40_000)
}

/// The most a view hands to its page, written as JSON.
const PAGE_DATA: usize = 256 * 1024;

/// Takes out of what a view returned the `data` of its own page. Only a view with a page has one:
/// for any other the key stays, and the display's reader refuses it.
pub(super) fn page_data(value: &mut Value, view: Option<&View>) -> Result<Option<Value>, String> {
    if view.is_none_or(|view| view.html.is_none()) {
        return Ok(None);
    }
    let data = value.as_object_mut().and_then(|all| all.remove("data"));
    match data {
        Some(data) if data.to_string().len() > PAGE_DATA => Err(format!(
            "data: a page receives at most {} KiB",
            PAGE_DATA / 1024
        )),
        data => Ok(data),
    }
}

/// What a view returned as a display, or its faults on one line each. The pictures' addresses are
/// left as they are: [`super::Extensions::pictures`] gave them Bosco's names before.
pub(super) fn shown(value: &Value, manifest: &Manifest) -> Result<Option<Display>, String> {
    if value.is_null() {
        return Ok(None);
    }
    // `new` is for the bar's badge, not a part of the display.
    let mut value = std::borrow::Cow::Borrowed(value);
    if value.get("new").is_some() {
        news(&value)?;
        if let Some(display) = value.to_mut().as_object_mut() {
            display.remove("new");
        }
    }
    read_view(&value, manifest).map(Some).map_err(|problems| {
        problems
            .iter()
            .take(12)
            .map(|problem| format!("{}: {}", problem.path, problem.message))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// The keys a view's `new` names, each once; `None` without one. More than 200 are cut, as the
/// lines of a display are. A key too long is a fault: cut, two things could become one.
pub(super) fn news(value: &Value) -> Result<Option<Vec<String>>, String> {
    let Some(new) = value.get("new").filter(|new| !new.is_null()) else {
        return Ok(None);
    };
    let keys: Option<Vec<&str>> = new.as_array().and_then(|keys| {
        keys.iter()
            .map(|key| key.as_str().filter(|key| crate::apps::is_key(key)))
            .collect()
    });
    keys.map(|keys| Some(crate::apps::keys(keys)))
        .ok_or_else(|| "new: a list of keys, each a text of 1 to 80 characters".to_owned())
}

/// The arguments of a view opened from the bar: none, so every input is null.
pub(super) fn opened(view: &View) -> Value {
    arguments(&view.input, &Map::new()).unwrap_or_else(|_| json!({}))
}

struct Version<'a> {
    bench: &'a Bench,
    files: &'a Files,
    manifest: &'a Manifest,
}

impl Version<'_> {
    fn text(&self, name: &str) -> &str {
        self.files.get(name).map_or("", String::as_str)
    }

    fn call(
        &self,
        function: &str,
        args: Value,
        now: &str,
        write: Option<&Writes>,
        path: &Path,
        world: &mut dyn World,
    ) -> Done {
        let call = Call {
            worker: &self.bench.worker,
            manifest: self.manifest,
            source: self.text(PROGRAM),
            function,
            args,
            now,
            writes: write,
            root: self.bench.dir.clone(),
            until: std::time::Instant::now() + super::call::PATIENCE,
        };
        run(&call, path, world)
    }

    /// Every view with a place, on the data at `path`, when nobody outside answers.
    fn views(&self, path: &Path, on: &str, out: &mut Checked) {
        for view in self
            .manifest
            .views
            .iter()
            .filter(|view| view.place.is_some())
        {
            let mut world = Silence::default();
            let done = self.call(&view.name, opened(view), NOW, None, path, &mut world);
            let name = &view.name;
            let drawn = done.result.and_then(|mut value| {
                page_data(&mut value, Some(view))?;
                shown(&value, self.manifest)
            });
            match drawn {
                // A view that reads outside may fail when nobody answers: Bosco says so there.
                Err(_) if world.asked => {}
                Err(why) => out
                    .faults
                    .push(format!("{name}() {on}: {}", with_prints(why, &done.trace))),
                Ok(None) if view.place == Some(assistant_core::extension::Place::Bar) => {
                    out.faults.push(format!(
                        "{name}() {on} returns None: a page always shows something, for example what to do first"
                    ));
                }
                Ok(Some(display)) if on == EMPTY && !world.asked => out.shows.push(Shown {
                    label: if out.seeds.iter().any(|(_, rows)| *rows > 0) {
                        "Au début, avec les seules lignes du programme"
                    } else {
                        "Au début, sans données"
                    }
                    .to_owned(),
                    view: name.clone(),
                    from: "empty".to_owned(),
                    display,
                }),
                Ok(_) => {}
            }
        }
    }

    fn tests(&self, out: &mut Checked) {
        let stories = self
            .files
            .iter()
            .filter(|(name, _)| name.starts_with(TESTS));
        for (file, text) in stories {
            let test: Value = match serde_json::from_str(text) {
                Ok(test) => test,
                Err(error) => {
                    out.faults.push(format!("{file}: not JSON: {error}"));
                    continue;
                }
            };
            let asserts = match story::read(file, &test) {
                Ok(asserts) => asserts,
                Err(wrong) => {
                    out.faults.extend(wrong);
                    continue;
                }
            };
            let steps = test["steps"].as_array().cloned().unwrap_or_default();
            let title = test["title"].as_str().unwrap_or(file).trim().to_owned();
            let path = self.bench.dir.join("test.sqlite");
            erase(&path);
            let made = Data::open(&path).and_then(|mut data| data.migrate(self.text(SCHEMA)));
            if let Err(why) = made {
                out.faults.push(format!("{file}: {why}"));
                continue;
            }
            let mut last = None;
            let mut good = true;
            for (at, step) in steps.iter().enumerate() {
                match self.step(step, at, &path) {
                    Ok(display) => {
                        last = display
                            .map(|display| (step["call"].clone(), display))
                            .or(last);
                    }
                    Err(faults) => {
                        let name = step["call"].as_str().unwrap_or("sql");
                        out.faults.extend(
                            faults
                                .into_iter()
                                .map(|fault| format!("{file}, step {} ({name}): {fault}", at + 1)),
                        );
                        good = false;
                        break;
                    }
                }
            }
            if good {
                if asserts {
                    out.passed.push(title.clone());
                } else {
                    out.unproven.push(title.clone());
                }
                out.shows.extend(last.map(|(view, display)| Shown {
                    label: title,
                    view: view.as_str().unwrap_or_default().to_owned(),
                    from: "test".to_owned(),
                    display,
                }));
            }
        }
    }

    /// A rendez-vous in a story: `before`, then `after` with the answer the step wrote for the
    /// model, unless `before` returned nothing. `expect` is about what `after` returned.
    fn meeting_step(
        &self,
        meeting: &Meeting,
        step: &Value,
        expect: &Value,
        at: usize,
        path: &Path,
    ) -> Result<Option<Display>, Vec<String>> {
        let one = |fault: String| vec![fault];
        let now = step["now"].as_str().unwrap_or(NOW);
        let mut world = Recorded {
            step,
            missing: Vec::new(),
        };
        let mut trace = Vec::new();
        let mut run = |function: &str, args: Value, side: &str| {
            let writes = Writes::new(format!("step-{at}-{side}"), function, &args);
            let done = self.call(function, args, now, Some(&writes), path, &mut world);
            trace.extend(done.trace);
            (done.result, done.refused)
        };
        let mut result = run(&meeting.before, json!({}), "before");
        let collected = result.0.clone().ok().filter(|value| !value.is_null());
        if let Some(collected) = collected {
            let answer = match (&meeting.model, step.get("answer")) {
                (Some(model), Some(answer)) => {
                    Some(model.answer.check("answer", answer).map_err(|why| {
                        one(format!("the step's answer is not of the form, {why}"))
                    })?)
                }
                (None, Some(_)) => {
                    return Err(one(
                        "this rendez-vous has no model step: no answer".to_owned()
                    ));
                }
                (Some(_), None) if step.get("trouble").is_none() => {
                    return Err(one(
                        "write what the model says under \"answer\", or \"trouble\" for a model that fails".to_owned(),
                    ));
                }
                (_, None) => None,
            };
            let trouble = step.get("trouble").cloned().unwrap_or(Value::Null);
            let args = json!({"seen": [collected], "answer": answer, "trouble": trouble});
            result = run(&meeting.after, args, "after");
        }
        let missing: Vec<String> = result.1.into_iter().chain(world.missing).collect();
        if !missing.is_empty() {
            return Err(missing);
        }
        let value = match (result.0, expect["raises"].as_str()) {
            (Err(why), Some(words)) if why.to_lowercase().contains(&words.to_lowercase()) => {
                return Ok(None);
            }
            (Err(why), _) => return Err(one(with_prints(why, &trace))),
            (Ok(value), Some(words)) => {
                return Err(one(format!(
                    "an error saying \"{words}\" was expected, got {value}"
                )));
            }
            (Ok(value), None) => value,
        };
        let faults = compared(expect, &value, None, &trace, self.bench.zone);
        if faults.is_empty() {
            Ok(None)
        } else {
            Err(faults)
        }
    }

    /// One step of a story, and the display it drew.
    fn step(&self, step: &Value, at: usize, path: &Path) -> Result<Option<Display>, Vec<String>> {
        let one = |fault: String| vec![fault];
        if let Some(query) = step["sql"].as_str() {
            let got = Data::open(path)
                .and_then(|mut data| data.sql(query, &[], Mode::Read))
                .map_err(one)?;
            let rows: Value = serde_json::from_str(&got).unwrap_or_default();
            return if rows == step["rows"] {
                Ok(None)
            } else {
                Err(one(format!("rows: expected {}, got {got}", step["rows"])))
            };
        }
        let expect = step.get("expect").cloned().unwrap_or_else(|| json!({}));
        let name = step["call"].as_str().unwrap_or_default();
        if let Some(meeting) = self.manifest.meeting(name) {
            return self.meeting_step(meeting, step, &expect, at, path);
        }
        if step.get("answer").is_some() || step.get("trouble").is_some() {
            return Err(one(
                "answer and trouble stand for the model: only a step that runs a rendez-vous has them".to_owned(),
            ));
        }
        let (inputs, tool) = match (self.manifest.view(name), self.manifest.tool(name)) {
            (Some(view), _) => (&view.input, false),
            (_, Some(tool)) => (&tool.input, true),
            _ => {
                return Err(one(format!(
                    "\"call\" names a view or a tool of the manifest ({}), not \"{name}\"",
                    self.manifest.callables()
                )));
            }
        };
        let mut given = step["args"].as_object().cloned().unwrap_or_default();
        for input in inputs.iter().filter(|input| input.kind == Kind::File) {
            if let Some(file) = given.get_mut(&input.name).and_then(Value::as_object_mut) {
                file.entry("name").or_insert_with(|| json!("fichier.csv"));
                // A story gives a file that is no text by its name alone.
                if !file.contains_key("text") {
                    let name = file["name"].as_str().unwrap_or_default();
                    let kind = super::given::media_type(name, b"");
                    file.entry("type").or_insert_with(|| json!(kind));
                    file.entry("size").or_insert_with(|| json!(0));
                    file.insert(
                        "ref".to_owned(),
                        json!(format!("{}story", super::handover::HANDLE)),
                    );
                }
            }
        }
        let args = arguments(inputs, &given).map_err(|faults| {
            faults
                .into_iter()
                .map(|f| format!("args: {f}"))
                .collect::<Vec<_>>()
        })?;
        let now = step["now"].as_str().unwrap_or(NOW);
        let mut world = Recorded {
            step,
            missing: Vec::new(),
        };
        let writes = tool.then(|| Writes::new(format!("step-{at}"), name, &args));
        let done = self.call(name, args, now, writes.as_ref(), path, &mut world);
        let missing: Vec<String> = done.refused.iter().cloned().chain(world.missing).collect();
        if !missing.is_empty() {
            return Err(missing);
        }
        let value = match (done.result, expect["raises"].as_str()) {
            (Err(why), Some(words)) => {
                return if why.to_lowercase().contains(&words.to_lowercase()) {
                    Ok(None)
                } else {
                    Err(one(format!("the error does not say \"{words}\": {why}")))
                };
            }
            (Err(why), None) => return Err(one(with_prints(why, &done.trace))),
            (Ok(value), Some(words)) => {
                return Err(one(format!(
                    "an error saying \"{words}\" was expected, got {value}"
                )));
            }
            (Ok(value), None) => value,
        };
        // What a page receives is not what he is shown: `expect` is about the display.
        let mut value = value;
        page_data(&mut value, self.manifest.view(name)).map_err(one)?;
        let display = match (&value, tool) {
            (Value::Object(_), _) => shown(&value, self.manifest).map_err(one)?,
            (Value::Null, _) | (_, true) => None,
            _ => {
                return Err(one(format!(
                    "a view returns a display or None, not {value}"
                )));
            }
        };
        let faults = compared(
            &expect,
            &value,
            display.as_ref(),
            &done.trace,
            self.bench.zone,
        );
        if faults.is_empty() {
            Ok(display)
        } else {
            Err(faults)
        }
    }
}

fn with_prints(why: String, trace: &[String]) -> String {
    let prints: Vec<&str> = trace
        .iter()
        .filter(|line| line.starts_with("print: "))
        .map(String::as_str)
        .collect();
    if prints.is_empty() {
        why
    } else {
        format!("{why}\n{}", cut(&prints.join("\n"), 1_500))
    }
}

/// Every text and number of a display, without the names of its fields.
fn leaves(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| leaves(item, out)),
        Value::Object(fields) => fields
            .iter()
            .filter(|(name, _)| {
                !matches!(name.as_str(), "type" | "kind" | "state" | "with" | "open")
            })
            .for_each(|(_, value)| leaves(value, out)),
        Value::String(text) => out.push(text.clone()),
        Value::Number(number) => out.push(number.to_string()),
        Value::Null | Value::Bool(_) => {}
    }
}

/// Every number of a display.
fn figures(value: &Value, out: &mut Vec<Option<f64>>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| figures(item, out)),
        Value::Object(fields) => fields
            .iter()
            .filter(|(name, _)| !matches!(name.as_str(), "with" | "open"))
            .for_each(|(_, value)| figures(value, out)),
        Value::Number(number) => out.push(number.as_f64()),
        _ => {}
    }
}

/// A text of `expect` as it is, a number as it is written.
fn as_word(wanted: &Value) -> String {
    wanted
        .as_str()
        .map_or_else(|| wanted.to_string(), str::to_owned)
}

/// Without the capitals and the kinds of space a number is written with.
pub(super) fn folded(text: &str) -> String {
    text.to_lowercase()
        .replace(['\u{a0}', '\u{202f}', '\u{2009}'], " ")
}

/// What `expect` asks and the step did not do.
fn compared(
    expect: &Value,
    value: &Value,
    display: Option<&Display>,
    trace: &[String],
    zone: &dyn Zone,
) -> Vec<String> {
    let mut faults = Vec::new();
    let text = display.map_or_else(
        || value.as_str().unwrap_or_default().to_owned(),
        |display| as_text(display, zone),
    );
    let mut all = Vec::new();
    leaves(value, &mut all);
    let mut numbers = Vec::new();
    figures(value, &mut numbers);
    // A figure may be named as the program gave it or as the owner reads it.
    let (read, raw) = (folded(&text), folded(&all.join("\n")));
    let word = |wanted: &Value| folded(&as_word(wanted));
    let shown = |wanted: &Value| {
        let word = word(wanted);
        find(&read, &word, 0).is_some()
            || find(&raw, &word, 0).is_some()
            || wanted.is_number() && numbers.contains(&wanted.as_f64())
    };
    for wanted in words(expect, "shows")
        .into_iter()
        .chain(words(expect, "says"))
    {
        if !shown(wanted) {
            faults.push(format!("does not show \"{}\"", as_word(wanted)));
        }
    }
    for wanted in words(expect, "hides") {
        if shown(wanted) {
            faults.push(format!(
                "shows \"{}\", which it should not",
                as_word(wanted)
            ));
        }
    }
    let order: Vec<String> = words(expect, "order").into_iter().map(word).collect();
    let follows = |text: &str| {
        let mut from = 0;
        order.iter().find(|word| match find(text, word, from) {
            Some(end) => {
                from = end;
                false
            }
            None => true,
        })
    };
    if let (Some(word), Some(_)) = (follows(&read), follows(&raw)) {
        faults.push(format!(
            "\"{word}\" is not shown after the one before it in \"order\""
        ));
    }
    if expect["none"] == true && !value.is_null() {
        faults.push("None was expected".to_owned());
    }
    let called = value.to_string();
    for tool in words(expect, "buttons") {
        if !called.contains(&format!("\"tool\":{tool}")) {
            faults.push(format!("no button calls {tool}"));
        }
    }
    if !faults.is_empty() {
        if !text.is_empty() {
            faults.push(format!("it shows:\n{}", cut(&text, SHOWN)));
        }
        let prints = with_prints(String::new(), trace);
        if !prints.is_empty() {
            faults.push(prints);
        }
    }
    faults
}

/// The answers a step wrote for the outside.
struct Recorded<'a> {
    step: &'a Value,
    /// What was asked and the step does not answer, even when the program caught it.
    missing: Vec<String>,
}

/// Two spellings of one address are the same: the order and the encoding of its query aside.
fn canonical(url: &str) -> String {
    let decoded = |text: &str| {
        percent_encoding::percent_decode_str(&text.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned()
    };
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let mut parts: Vec<String> = query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(decoded)
        .collect();
    parts.sort();
    format!("{}?{}", path.trim_end_matches('/'), parts.join("&"))
}

impl Recorded<'_> {
    fn missing(&mut self, kind: &str, asked: &str) -> Outside {
        let known: Vec<&str> = self.step[kind]
            .as_object()
            .into_iter()
            .flat_map(|answers| answers.keys().map(String::as_str))
            .collect();
        let message = format!(
            "the test has no answer for \"{asked}\"; under \"{kind}\" it has: {}",
            if known.is_empty() {
                "nothing".to_owned()
            } else {
                known.join(" | ")
            }
        );
        self.missing.push(message.clone());
        Err((Raise::Os, message))
    }

    fn recorded(answer: &Value, asked: &str, form: Option<&str>) -> Outside {
        if answer.get("$timeout").is_some() {
            return Err((Raise::Timeout, format!("pas de réponse de {asked}")));
        }
        if let Some(status) = answer.get("$status").and_then(Value::as_i64) {
            return Err((Raise::Os, format!("HTTP {status} de {asked}")));
        }
        match answer {
            Value::String(text) => reach::decode(text, form).map_err(|why| (Raise::Value, why)),
            answer => Ok(answer.to_string()),
        }
    }
}

impl World for Recorded<'_> {
    fn send(&mut self, request: &Outgoing, _: Instant) -> Outside {
        let asked = format!("{} {}", request.method, request.url);
        match self.step["send"]
            .get(&asked)
            .or_else(|| self.step["send"].get("*"))
        {
            Some(answer) => Self::recorded(answer, reach::site(&request.url), None),
            None => self.missing("send", &asked),
        }
    }

    fn fetch(&mut self, url: &str, form: Option<&str>, _: Instant) -> Outside {
        let answers = || self.step["fetch"].as_object().into_iter().flatten();
        let found = answers()
            .find(|(known, _)| canonical(known.trim_start_matches("GET ")) == canonical(url))
            .or_else(|| answers().find(|(known, _)| *known == "*"));
        match found {
            Some((_, answer)) => Self::recorded(answer, reach::site(url), form),
            None => self.missing("fetch", url),
        }
    }

    fn tool(&mut self, name: &str, args: Map<String, Value>, _: Instant) -> Outside {
        let answers = &self.step["tool"];
        let asked = format!("{name} {}", Value::Object(args));
        let found = answers
            .get(&asked)
            .or_else(|| answers.get(name))
            .or_else(|| answers.get("*"));
        match found {
            Some(answer) => Self::recorded(answer, name, None),
            None => self.missing("tool", &asked),
        }
    }
}

const EMPTY: &str = "with an empty database";

/// Checks `files` as the version of `id` to come. `live` is the owner's data, when there is some.
/// Blocking: it runs the program once per view and per step.
pub(super) fn check(bench: &Bench, id: &str, files: &Files, live: Option<&Path>) -> Checked {
    let mut out = Checked {
        faults: Vec::new(),
        shows: Vec::new(),
        passed: Vec::new(),
        unproven: Vec::new(),
        seeds: Vec::new(),
    };
    let manifest = match assistant_core::extension::read(id, files) {
        Ok(manifest) => manifest,
        Err(faults) => {
            out.faults = faults;
            return out;
        }
    };
    let version = Version {
        bench,
        files,
        manifest: &manifest,
    };
    let schema = version.text(SCHEMA);
    let empty = bench.dir.join("empty.sqlite");
    let made = Data::open(&empty).and_then(|mut data| {
        data.migrate(schema)?;
        data.counted()
    });
    match made {
        Ok(seeds) => out.seeds = seeds,
        Err(why) => {
            out.faults.push(why);
            return out;
        }
    }
    version.views(&empty, EMPTY, &mut out);
    if let Some(live) = live.filter(|live| live.exists()) {
        let his = bench.dir.join("his.sqlite");
        let tried = copy(live, &his)
            .and_then(|()| Data::open(&his))
            .and_then(|mut data| data.migrate(schema));
        match tried {
            Err(why) => out
                .faults
                .push(format!("on a copy of the owner's data: {why}")),
            Ok(_) => version.views(&his, "on a copy of the owner's data", &mut out),
        }
    }
    if out.faults.is_empty() {
        version.tests(&mut out);
    }
    out
}
