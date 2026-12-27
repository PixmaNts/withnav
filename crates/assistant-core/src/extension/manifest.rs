//! `extension.toml`: what an extension is and what it may reach. Reading it tells every fault at
//! once, because an author corrects one file, not one line at a time.

use toml::{Table, Value};

use super::act::Sends;
use super::input::{Input, Kind};
use super::meeting::{self, Form, MAX_MEETINGS, Meeting, ModelStep};
use super::workflow::{Access, reaches_outside};

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub title: String,
    pub reach: Reach,
    pub views: Vec<View>,
    pub tools: Vec<Tool>,
    pub meetings: Vec<Meeting>,
    /// Its `schema.sql` makes tables: it keeps what it is given.
    pub keeps: bool,
    /// How it proposes its pages look in the owner's bar; his own choice wins.
    pub icon: Option<String>,
    pub color: Option<String>,
}

/// Whether the header `name` says where a request goes, how it is made or what its body is: written
/// by an extension, a server could act on another address or method than the owner read.
fn writes(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    WRITTEN.contains(&name.as_str()) || name.starts_with("x-forwarded-")
}

/// The headers of a request that say where it goes and what its body is.
const WRITTEN: [&str; 13] = [
    "host",
    "content-length",
    "content-type",
    "content-encoding",
    "transfer-encoding",
    "connection",
    "forwarded",
    "x-http-method",
    "x-http-method-override",
    "x-method-override",
    "x-original-url",
    "x-original-uri",
    "x-rewrite-url",
];

/// Everything outside its own data that the program may ask Bosco for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reach {
    /// Origins `fetch` may read: `https://host`, `https://*.host`, `machine://name`.
    pub fetch: Vec<String>,
    /// Tools of the declared MCP servers: `server__tool`.
    pub read: Vec<String>,
    /// The tools of `read` that receive the files the owner gives.
    pub files: Vec<String>,
    pub headers: Vec<Header>,
    /// The requests `send` may make, by a button alone.
    pub act: Vec<Sends>,
}

/// A header Bosco adds to the requests of one origin, its secret inside. No program, page or model
/// sees the value.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub origin: String,
    pub name: String,
    pub before: String,
    pub secret: String,
    pub after: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Place {
    /// A page of the bar.
    Bar,
    /// A question on Aujourd'hui.
    Today,
}

/// A function that returns a display. It only reads.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub name: String,
    pub title: Option<String>,
    /// Without one, the view opens only from another.
    pub place: Option<Place>,
    /// The extension's own page for this view, in the bar only; its display stays the fallback.
    pub html: Option<String>,
    /// Read again when what is shown is older than this, in seconds; at every opening without it.
    pub every: Option<i64>,
    pub input: Vec<Input>,
}

/// A function a button calls. It may write in the extension's own tables.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub label: String,
    pub description: String,
    pub input: Vec<Input>,
    /// What a workflow's step may do with it; `None` for one only a button calls.
    pub workflow: Option<Access>,
}

/// `https://host[:port]`, without a path; `None` when the address is not of that form or holds a
/// name before its host.
pub fn origin(url: &str) -> Option<&str> {
    let after = url
        .find("://")
        .filter(|at| matches!(&url[..*at], "http" | "https" | "machine"))?
        + 3;
    let end = url[after..]
        .find(['/', '?', '#', '\\'])
        .map_or(url.len(), |at| after + at);
    let host = &url[after..end];
    (!host.is_empty() && !host.contains(|c: char| c == '@' || c.is_whitespace() || c.is_control()))
        .then(|| &url[..end])
}

/// Whether `url` is under one of these origins; `https://*.example.org` covers the hosts under it.
pub fn within(origins: &[String], url: &str) -> bool {
    let Some(asked) = origin(url) else {
        return false;
    };
    origins.iter().any(|allowed| {
        allowed == asked
            || allowed.split_once("://*.").is_some_and(|(scheme, tail)| {
                asked
                    .split_once("://")
                    .is_some_and(|(s, host)| s == scheme && host.ends_with(&format!(".{tail}")))
            })
    })
}

impl Reach {
    pub fn covers(&self, url: &str) -> bool {
        within(&self.fetch, url)
    }

    /// The declaration this request falls under.
    pub fn sends(&self, method: &str, url: &str) -> Option<&Sends> {
        self.act.iter().find(|sends| sends.covers(method, url))
    }

    pub fn web(&self) -> impl Iterator<Item = &str> {
        self.fetch
            .iter()
            .filter(|origin| !origin.starts_with("machine://"))
            .map(String::as_str)
    }

    pub fn machines(&self) -> impl Iterator<Item = &str> {
        self.fetch
            .iter()
            .filter_map(|origin| origin.strip_prefix("machine://"))
    }
}

impl Manifest {
    pub fn view(&self, name: &str) -> Option<&View> {
        self.views.iter().find(|view| view.name == name)
    }

    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    pub fn meeting(&self, name: &str) -> Option<&Meeting> {
        self.meetings.iter().find(|meeting| meeting.name == name)
    }

    /// The names a call may give, for the message that refuses another.
    pub fn callables(&self) -> String {
        self.views
            .iter()
            .map(|view| view.name.as_str())
            .chain(self.tools.iter().map(|tool| tool.name.as_str()))
            .chain(self.meetings.iter().map(|meeting| meeting.name.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Reads `text` as the manifest of `id`, whose program is `program`.
    pub(super) fn read(id: &str, text: &str, program: &str) -> Result<Self, Vec<String>> {
        let table: Table = text
            .parse()
            .map_err(|error: toml::de::Error| vec![format!("extension.toml: {error}")])?;
        let mut faults = Faults(Vec::new());
        let manifest = faults.manifest(id, &table, program);
        if faults.0.is_empty() {
            Ok(manifest)
        } else {
            Err(faults.0)
        }
    }
}

/// What does not exist yet, said as it is: a refusal that only names an unknown key sends the
/// author looking for the right spelling.
const NOT_YET: [(&str, &str); 2] = [
    (
        "polls",
        "an extension cannot watch a source and start workflows yet; propose a data source with source_propose for that",
    ),
    (
        "persona",
        "an extension cannot bring a persona yet; propose the persona itself",
    ),
];

struct Faults(Vec<String>);

/// `5m`, `2h`, `1d`, in seconds.
fn seconds(text: &str) -> Option<i64> {
    let unit = match text.chars().last()? {
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return None,
    };
    let count: i64 = text[..text.len() - 1].parse().ok()?;
    (1..=1_000).contains(&count).then_some(count * unit)
}

impl Faults {
    fn say(&mut self, fault: impl Into<String>) {
        self.0.push(fault.into());
    }

    fn keys(&mut self, at: &str, table: &Table, need: &[&str], may: &[&str]) {
        for key in need.iter().filter(|key| !table.contains_key(**key)) {
            self.say(format!("{at}: \"{key}\" is missing"));
        }
        for key in table.keys() {
            if !need.contains(&key.as_str()) && !may.contains(&key.as_str()) {
                self.say(format!(
                    "{at}: \"{key}\" is not known; the keys are {}",
                    [need, may].concat().join(", ")
                ));
            }
        }
    }

    /// One line of words for the owner; a missing one was already told by [`Self::keys`].
    fn words(&mut self, at: &str, table: &Table, key: &str, most: usize) -> Option<String> {
        let value = table.get(key)?;
        let text = value.as_str().map(str::trim).filter(|text| {
            (1..=most).contains(&text.chars().count()) && !text.chars().any(char::is_control)
        });
        if text.is_none() {
            self.say(format!("{at}: {key} is one line of 1 to {most} characters"));
        }
        text.map(str::to_owned)
    }

    fn strings(&mut self, at: &str, table: &Table, key: &str) -> Vec<String> {
        let Some(value) = table.get(key) else {
            return Vec::new();
        };
        let read: Option<Vec<String>> = value
            .as_array()
            .map(|list| list.iter().map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        read.unwrap_or_else(|| {
            self.say(format!("{at}: {key} is a list of texts, [\"…\"]"));
            Vec::new()
        })
    }

    fn manifest(&mut self, id: &str, table: &Table, program: &str) -> Manifest {
        let top = "extension.toml";
        for (key, why) in NOT_YET {
            if table.contains_key(key) {
                self.say(format!("[{key}]: {why}"));
            }
        }
        let known: Table = table
            .iter()
            .filter(|(key, _)| !NOT_YET.iter().any(|(later, _)| later == key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.keys(
            top,
            &known,
            &["id", "title", "api"],
            &["reach", "views", "tools", "meetings", "icon", "color"],
        );
        let icon = self.one_of(table, "icon", "icons", &super::look::ICONS);
        let color = self.one_of(table, "color", "colours", &super::look::COLORS);
        if table
            .get("api")
            .is_some_and(|api| api.as_integer() != Some(1))
        {
            self.say("api must be 1");
        }
        if table
            .get("id")
            .is_some_and(|value| value.as_str() != Some(id))
        {
            self.say(format!("id must be \"{id}\", the id it is written under"));
        }
        let title = self.words(top, table, "title", 60).unwrap_or_default();
        let reach = match table.get("reach") {
            None => Reach::default(),
            Some(Value::Table(reach)) => self.reach(reach),
            Some(_) => {
                self.say("[reach] must be a table");
                Reach::default()
            }
        };
        let mut names: Vec<String> = Vec::new();
        let views: Vec<View> = self
            .section(table, "views")
            .into_iter()
            .map(|(name, view)| {
                names.push(name.clone());
                self.view(&name, &view)
            })
            .collect();
        let tools: Vec<Tool> = self
            .section(table, "tools")
            .into_iter()
            .map(|(name, tool)| {
                names.push(name.clone());
                self.tool(&name, &tool)
            })
            .collect();
        let meetings: Vec<Meeting> = self
            .section(table, "meetings")
            .into_iter()
            .filter_map(|(name, meeting)| {
                names.push(name.clone());
                self.meeting(&name, &meeting)
            })
            .collect();
        if meetings.len() > MAX_MEETINGS {
            self.say(format!(
                "an extension has at most {MAX_MEETINGS} rendez-vous"
            ));
        }
        if !views.iter().any(|view| view.place.is_some()) {
            self.say("an extension needs a view with a place, [views.<name>]: without it the owner sees nothing");
        }
        for (at, name) in names.iter().enumerate() {
            if names[..at].contains(name) {
                self.say(format!(
                    "\"{name}\" is used twice: views, tools and rendez-vous share one set of names"
                ));
            }
        }
        // A rendez-vous is not a function itself: its two steps are.
        let functions = views
            .iter()
            .map(|view| &view.name)
            .chain(tools.iter().map(|tool| &tool.name))
            .chain(meetings.iter().flat_map(|m| [&m.before, &m.after]));
        for name in functions {
            let defined = program.lines().any(|line| {
                line.strip_prefix("def ")
                    .and_then(|rest| rest.split('(').next())
                    .is_some_and(|defined| defined.trim() == name)
            });
            if !defined {
                self.say(format!("main.py has no function \"{name}\""));
            }
        }
        for name in meetings.iter().flat_map(|m| [&m.before, &m.after]) {
            if names.contains(name) {
                self.say(format!(
                    "\"{name}\" is a step of a rendez-vous: it cannot also be a view or a tool"
                ));
            }
        }
        for tool in tools.iter().filter(|tool| tool.workflow.is_some()) {
            if let Some(outside) = reaches_outside(program, &tool.name) {
                self.say(format!(
                    "[tools.{}]: a tool open to a workflow only reads and writes its own data, but its code can call {outside}(); move what reaches outside to another function, or leave workflow out",
                    tool.name
                ));
            }
        }
        Manifest {
            id: id.to_owned(),
            title,
            reach,
            views,
            tools,
            meetings,
            keeps: false,
            icon,
            color,
        }
    }

    fn one_of(&mut self, table: &Table, key: &str, many: &str, set: &[&str]) -> Option<String> {
        let value = table.get(key)?;
        let known = value.as_str().filter(|name| set.contains(name));
        if known.is_none() {
            self.say(format!(
                "{key} = {value} is not one of Bosco's {many}; they are {}",
                set.join(", ")
            ));
        }
        known.map(str::to_owned)
    }

    fn section(&mut self, table: &Table, name: &str) -> Vec<(String, Table)> {
        let entries = match table.get(name) {
            None => return Vec::new(),
            Some(Value::Table(entries)) => entries,
            Some(_) => {
                self.say(format!(
                    "[{name}] must be a table of tables, [{name}.<name>]"
                ));
                return Vec::new();
            }
        };
        let mut out = Vec::new();
        for (key, value) in entries {
            let good = key.len() <= 40
                && key.starts_with(|c: char| c.is_ascii_lowercase())
                && key
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !good {
                self.say(format!(
                    "[{name}.{key}]: a name is lowercase letters, digits and _, a letter first"
                ));
            }
            match value {
                Value::Table(entry) => out.push((key.clone(), entry.clone())),
                _ => self.say(format!("[{name}.{key}] must be a table")),
            }
        }
        out
    }

    /// `input` and `labels`. A label is needed where Bosco may have to ask the owner.
    fn inputs(&mut self, at: &str, table: &Table, asks: bool) -> Vec<Input> {
        let labels = table.get("labels").and_then(Value::as_table);
        let declared = match table.get("input") {
            None => return Vec::new(),
            Some(Value::Table(declared)) => declared,
            Some(_) => {
                self.say(format!("{at}: input is a table, {{ name = \"string\" }}"));
                return Vec::new();
            }
        };
        let mut out = Vec::new();
        for (name, value) in declared {
            let label = labels
                .and_then(|labels| labels.get(name))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|label| !label.is_empty());
            if asks && label.is_none() {
                self.say(format!(
                    "{at}: labels = {{ {name} = \"…\" }} is missing: the French words of the field when Bosco asks for it"
                ));
            }
            match Input::read(name, value, label) {
                Some(input) => out.push(input),
                None => self.say(format!(
                    "{at}: the type of \"{name}\" is one of {} (\"?\" at its end: optional), or a list of choices",
                    Input::types()
                )),
            }
        }
        for name in labels.into_iter().flat_map(Table::keys) {
            if !declared.contains_key(name) {
                self.say(format!(
                    "{at}: labels names \"{name}\", which is not an input"
                ));
            }
        }
        out
    }

    fn view(&mut self, name: &str, table: &Table) -> View {
        let at = format!("[views.{name}]");
        self.keys(
            &at,
            table,
            &[],
            &["place", "title", "every", "input", "labels", "html"],
        );
        let place = match table.get("place").map(|place| place.as_str()) {
            None => None,
            Some(Some("bar")) => Some(Place::Bar),
            Some(Some("today")) => Some(Place::Today),
            Some(_) => {
                self.say(format!(
                    "{at}: place is \"bar\" (a page) or \"today\" (a question on Aujourd'hui)"
                ));
                None
            }
        };
        let every = table.get("every").and_then(|every| {
            let read = every.as_str().and_then(seconds);
            if read.is_none() {
                self.say(format!(
                    "{at}: every = {every} is not a delay such as \"5m\", \"2h\" or \"1d\""
                ));
            }
            read
        });
        let input = self.inputs(&at, table, false);
        for input in &input {
            if input.kind == Kind::File {
                self.say(format!(
                    "{at}: \"{}\" cannot be a file: a view only reads; the owner gives a file to a tool",
                    input.name
                ));
            }
            if place.is_some() && !input.optional {
                self.say(format!(
                    "{at}: \"{}\" must be optional (\"string?\"): the page first opens without it",
                    input.name
                ));
            }
        }
        let html = table.get("html").and_then(|html| {
            if place != Some(Place::Bar) {
                self.say(format!(
                    "{at}: html is for a view with place = \"bar\": a page of its own is never on Aujourd'hui nor in the chat"
                ));
            }
            let read = html.as_str().filter(|name| *name == super::PAGE);
            if read.is_none() {
                self.say(format!(
                    "{at}: html is the name of a file of the extension: \"{}\"",
                    super::PAGE
                ));
            }
            read.map(str::to_owned)
        });
        View {
            html,
            name: name.to_owned(),
            title: self.words(&at, table, "title", 60),
            place,
            every,
            input,
        }
    }

    fn tool(&mut self, name: &str, table: &Table) -> Tool {
        let at = format!("[tools.{name}]");
        self.keys(
            &at,
            table,
            &["label", "description"],
            &["input", "labels", "workflow"],
        );
        let workflow = table.get("workflow").and_then(|value| {
            let access = value.as_str().and_then(Access::read);
            if access.is_none() {
                self.say(format!(
                    "{at}: workflow is \"read\" or \"write\": what a workflow's step may do with this tool"
                ));
            }
            access
        });
        let input = self.inputs(&at, table, true);
        if workflow.is_some() && input.iter().any(|input| input.kind == Kind::File) {
            self.say(format!("{at}: a tool open to workflows takes no file"));
        }
        Tool {
            name: name.to_owned(),
            workflow,
            label: self.words(&at, table, "label", 40).unwrap_or_default(),
            description: self
                .words(&at, table, "description", 300)
                .unwrap_or_default(),
            input,
        }
    }

    fn meeting(&mut self, name: &str, table: &Table) -> Option<Meeting> {
        let at = format!("[meetings.{name}]");
        self.keys(
            &at,
            table,
            &["title", "before", "after"],
            &["at", "on", "every", "model", "message"],
        );
        let title = self.words(&at, table, "title", 60).unwrap_or_default();
        let mut function = |key: &str| {
            let value = table.get(key)?;
            let text = value.as_str().filter(|text| !text.is_empty());
            if text.is_none() {
                self.say(format!("{at}: {key} names a function of main.py"));
            }
            text.map(str::to_owned)
        };
        let (before, after) = (function("before"), function("after"));
        let when = meeting::when(table)
            .map_err(|why| self.say(format!("{at}: {why}")))
            .ok();
        let model = match table.get("model") {
            None => None,
            Some(Value::Table(model)) => Some(self.model(&at, model)?),
            Some(_) => {
                self.say(format!("{at}.model must be a table"));
                None
            }
        };
        let writes = match table.get("message") {
            None => false,
            Some(Value::Boolean(writes)) => *writes,
            Some(_) => {
                self.say(format!("{at}: message is true or false"));
                false
            }
        };
        Some(Meeting {
            writes,
            name: name.to_owned(),
            title,
            when: when?,
            before: before?,
            after: after?,
            model,
        })
    }

    fn model(&mut self, at: &str, table: &Table) -> Option<ModelStep> {
        let at = format!("{at}.model");
        self.keys(&at, table, &["instruction", "answer"], &["persona"]);
        let instruction = table
            .get("instruction")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| (1..=4_000).contains(&text.chars().count()));
        if table.contains_key("instruction") && instruction.is_none() {
            self.say(format!("{at}: instruction is 1 to 4000 characters"));
        }
        let answer = table.get("answer").and_then(Form::object);
        if table.contains_key("answer") && answer.is_none() {
            self.say(format!(
                "{at}: answer is a table of names, each \"string\", \"integer\", \"number\", \"boolean\" (\"?\" at its end: optional), a list of choices, a list [ … ] of one of these, or a table"
            ));
        }
        let persona = match table.get("persona") {
            None => "coordinator",
            Some(value) => value
                .as_str()
                .filter(|id| super::valid_id(id))
                .unwrap_or_else(|| {
                    self.say(format!("{at}: persona is the id of a persona"));
                    "coordinator"
                }),
        };
        Some(ModelStep {
            instruction: instruction?.to_owned(),
            answer: answer?,
            persona: persona.to_owned(),
        })
    }

    fn reach(&mut self, table: &Table) -> Reach {
        self.keys(
            "[reach]",
            table,
            &[],
            &["fetch", "read", "headers", "files", "act"],
        );
        let fetch = self.strings("[reach]", table, "fetch");
        for asked in &fetch {
            let host = asked.split_once("://").map_or("", |(_, host)| host);
            let star = host.contains('*')
                && !(host.starts_with("*.")
                    && host.matches('*').count() == 1
                    && host[2..].contains('.'));
            if origin(asked) != Some(asked.as_str()) || star || asked.to_lowercase() != *asked {
                self.say(format!(
                    "[reach]: fetch holds origins such as \"https://api.example.org\", in lowercase, without a path or a final slash, not \"{asked}\""
                ));
            }
        }
        let read = self.strings("[reach]", table, "read");
        for tool in &read {
            if tool
                .split_once("__")
                .is_none_or(|(server, tool)| server.is_empty() || tool.is_empty())
            {
                self.say(format!(
                    "[reach]: read holds tools written \"server__tool\", not \"{tool}\""
                ));
            }
        }
        let files = self.strings("[reach]", table, "files");
        for tool in files.iter().filter(|tool| !read.contains(tool)) {
            self.say(format!(
                "[reach]: files names the tools of read that receive his files; \"{tool}\" is not in read"
            ));
        }
        let mut act = Vec::new();
        for asked in self.strings("[reach]", table, "act") {
            match Sends::read(&asked) {
                Some(sends) => act.push(sends),
                None => self.say(format!(
                    "[reach]: act holds requests such as \"POST https://api.example.org/items/*/close\": POST, PUT, PATCH or DELETE, then the address up to its path, in lowercase, without a query; * stands for one whole segment, never in the host. Not \"{asked}\""
                )),
            }
        }
        let mut headers = Vec::new();
        let written = table.get("headers").and_then(Value::as_table);
        for (asked, names) in written.into_iter().flatten() {
            if !fetch.contains(asked) && !act.iter().any(|a| origin(&a.url) == Some(asked)) {
                self.say(format!(
                    "[reach.headers.\"{asked}\"]: this origin is not in fetch nor in act"
                ));
            }
            if asked.contains('*') {
                self.say(format!(
                    "[reach.headers.\"{asked}\"]: a secret goes to one named host, not to every host under a name"
                ));
            }
            let sent_to = act.iter().any(|a| origin(&a.url) == Some(asked));
            for (name, value) in names.as_table().into_iter().flatten() {
                // One of these would name another host, or another body, than the owner reads.
                if sent_to && writes(name) {
                    self.say(format!(
                        "[reach.headers.\"{asked}\"]: Bosco writes itself {name} on what it sends; leave it out"
                    ));
                }
                let read = value.as_str().and_then(|text| {
                    let (before, rest) = text.split_once("{secret:")?;
                    let (secret, after) = rest.split_once('}')?;
                    (!secret.is_empty()).then(|| Header {
                        origin: asked.clone(),
                        name: name.clone(),
                        before: before.to_owned(),
                        secret: secret.to_owned(),
                        after: after.to_owned(),
                    })
                });
                match read {
                    Some(header) => headers.push(header),
                    None => self.say(format!(
                        "[reach.headers.\"{asked}\"]: {name} must name a secret, as \"{{secret:name}}\""
                    )),
                }
            }
        }
        Reach {
            fetch,
            read,
            files,
            headers,
            act,
        }
    }
}
