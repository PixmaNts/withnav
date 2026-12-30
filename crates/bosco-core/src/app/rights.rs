//! What an app may do, in the owner's words, written by Bosco from the manifest alone: the
//! author of the program has no say in these sentences.
//!
//! Each right is one value, granted beside its sentence. Two versions are compared on these
//! values, never on sentences: comparing sentences announced one more right when a site had been
//! removed (trial of 2026-12-23).

use crate::api::app::Ability;

use super::act::Sends;
use super::input::Kind;
use super::manifest::{Header, Manifest, Place, Reach, origin};
use super::trigger::{Trigger, When};
use super::workflow::Access;
use super::{Files, ModelNow, PROGRAM, Tools};
use crate::display::exact;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Right {
    /// Its title, as for the two below.
    Page(String),
    Widget(String),
    OwnPage(String),
    /// A trigger's title and hour.
    Runs(String, When),
    Writes(String),
    /// A trigger's title, the persona that reads and the most calls a day.
    Reads(String, String, u32),
    Web(String),
    Machine(String),
    /// `server__tool`, and whether it may act.
    Tool(String, bool),
    Send(Sends),
    HandsFiles(String),
    /// What a workflow may do, and the tool's label.
    Workflow(Access, String),
    /// A secret, the origin it goes to and the header that carries it.
    Secret(String, String, String),
    TakesFiles,
    Keeps,
}

/// The site of `origin` as the owner reads it. The scheme of an address without encryption is part
/// of it: the same site read over http is another right.
fn host(origin: &str) -> &str {
    origin.strip_prefix("https://").unwrap_or(origin)
}

fn tool_words(tool: &str) -> (&str, &str) {
    tool.split_once("__").unwrap_or(("?", tool))
}

/// « l’outil « add » du serveur demo ».
fn named_tool(tool: &str) -> String {
    let (server, tool) = tool_words(tool);
    format!("l’outil « {tool} » du serveur {server}")
}

/// « Bosco », or the persona by its id.
fn thinker(persona: &str) -> String {
    if persona == "bosco" {
        "le modèle de Bosco".to_owned()
    } else {
        format!("le modèle du persona « {persona} »")
    }
}

/// « le modèle de Bosco, aujourd’hui X (chez Y) »: what reads for `persona` now.
pub fn reader(persona: &str, now: Option<&ModelNow>) -> String {
    let mut out = thinker(persona);
    if let Some(now) = now {
        out.push_str(&format!(", aujourd’hui {}", now.model));
        if let Some(provider) = &now.provider {
            out.push_str(&format!(" (chez {provider})"));
        }
        if now.only {
            out.push_str(", le seul qu’il utilise");
        }
    }
    out
}

impl Right {
    /// As the lists of what a version adds and drops say it.
    pub fn words(&self) -> String {
        match self {
            Self::Page(title) => format!("montrer la page « {title} »"),
            Self::Widget(title) => format!("montrer le widget « {title} » sur Aujourd’hui"),
            Self::OwnPage(title) => format!("montrer sa propre page « {title} »"),
            Self::Runs(title, when) => format!("lancer seule « {title} » {}", when.words()),
            Self::Writes(title) => format!("vous écrire quand « {title} » passe"),
            Self::Reads(title, persona, calls) => format!(
                "faire lire ce que « {title} » collecte par {}, au plus {calls} appels par jour",
                thinker(persona)
            ),
            Self::Web(origin) if origin.starts_with("http://") => {
                format!("lire {origin}, sans chiffrement")
            }
            Self::Web(origin) => format!("lire {}", host(origin)),
            Self::Machine(name) => format!("lire l’état de la machine {name}"),
            Self::Tool(tool, true) => format!("agir avec {}", named_tool(tool)),
            Self::Tool(tool, false) => format!("interroger {}", named_tool(tool)),
            Self::Send(sends) => format!(
                "envoyer des données à {} ({})",
                host(&sends.url),
                sends.method
            ),
            Self::HandsFiles(tool) => format!(
                "confier les fichiers que vous lui donnez à {}",
                named_tool(tool)
            ),
            Self::Workflow(access, label) => format!(
                "laisser un workflow {} ses données avec « {label} »",
                match access {
                    Access::Read => "lire",
                    Access::Write => "écrire dans",
                }
            ),
            Self::Secret(secret, origin, header) => format!(
                "présenter le secret « {secret} » à {}, dans l’en-tête {header}",
                host(origin)
            ),
            Self::TakesFiles => "lire les fichiers que vous lui donnez".to_owned(),
            Self::Keeps => "garder des données".to_owned(),
        }
    }
}

fn ability(about: &str, text: impl Into<String>, warn: bool) -> Ability {
    Ability {
        about: about.to_owned(),
        text: text.into(),
        warn,
    }
}

/// What one manifest allows: each right, and what the owner reads of it before approving.
struct Told<'a> {
    tools: &'a Tools,
    models: &'a dyn Fn(&str) -> Option<ModelNow>,
    rights: Vec<Right>,
    said: Vec<Ability>,
}

impl<'a> Told<'a> {
    fn new(tools: &'a Tools, models: &'a dyn Fn(&str) -> Option<ModelNow>) -> Self {
        Self {
            tools,
            models,
            rights: Vec::new(),
            said: Vec::new(),
        }
    }

    fn of(
        manifest: &Manifest,
        tools: &'a Tools,
        models: &'a dyn Fn(&str) -> Option<ModelNow>,
    ) -> Self {
        let mut told = Self::new(tools, models);
        told.views(manifest);
        for trigger in &manifest.triggers {
            told.trigger(trigger);
        }
        told.sources(&manifest.reach);
        told.actions(&manifest.reach);
        told.handed(manifest);
        told.workflows(manifest);
        told.secrets(manifest);
        told
    }

    fn grant(&mut self, right: Right, about: &str, text: impl Into<String>, warn: bool) {
        self.rights.push(right);
        self.said.push(ability(about, text, warn));
    }

    fn views(&mut self, manifest: &Manifest) {
        for view in &manifest.views {
            let title = view.title.as_ref().unwrap_or(&manifest.title);
            if view.html.is_some() {
                self.grant(
                    Right::OwnPage(title.clone()),
                    "risk",
                    format!(
                        "Elle apporte sa propre page « {title} ». Cette page reçoit les données de la vue, même celles qu’elle n’affiche pas, et ce que vous y tapez ; elle pourrait les envoyer ailleurs, ce qu’aucun navigateur ne permet d’empêcher tout à fait."
                    ),
                    true,
                );
            }
            match view.place {
                Some(Place::Bar) => self.grant(
                    Right::Page(title.clone()),
                    "page",
                    format!("Ajoute la page « {title} »."),
                    false,
                ),
                Some(Place::Today) => self.grant(
                    Right::Widget(title.clone()),
                    "today",
                    format!("Ajoute le widget « {title} » sur Aujourd’hui."),
                    false,
                ),
                None => {}
            }
        }
    }

    fn trigger(&mut self, trigger: &Trigger) {
        let (title, when) = (&trigger.title, trigger.when);
        let at = when.words();
        self.grant(
            Right::Runs(title.clone(), when),
            "trigger",
            format!("Se lance seule {at} (« {title} »), sans que vous la demandiez."),
            false,
        );
        if trigger.writes {
            self.grant(
                Right::Writes(title.clone()),
                "message",
                format!(
                    "Peut vous écrire quand « {title} » passe ({at}), un message par passage au plus, sur Aujourd’hui. Si Telegram est configuré, le texte part aussi vers ses serveurs."
                ),
                false,
            );
        }
        let Some(model) = &trigger.model else {
            return;
        };
        let now = (self.models)(&model.persona);
        let mut lead = reader(&model.persona, now.as_ref());
        lead = lead[..1].to_uppercase() + &lead[1..];
        // The name of the model stands between commas inside the sentence.
        if now.is_some() {
            lead.push(',');
        }
        let to = now
            .and_then(|now| now.provider)
            .unwrap_or_else(|| "le fournisseur de ce modèle".to_owned());
        let calls = trigger.calls_a_day();
        self.grant(
            Right::Reads(title.clone(), model.persona.clone(), calls),
            "model",
            format!(
                "{lead} lit alors ce qu’elle a collecté, sans aucun outil : ce texte part chez {to}. Au plus {calls} appels par jour."
            ),
            false,
        );
    }

    /// What it reads outside.
    fn sources(&mut self, reach: &Reach) {
        for origin in reach.web() {
            let plain = origin.starts_with("http://");
            let text = if plain {
                format!(
                    "Lit {origin} sans chiffrement : qui est sur le chemin peut lire ou changer ce qui passe."
                )
            } else {
                format!("Lit {}.", host(origin))
            };
            self.grant(Right::Web(origin.to_owned()), "web", text, plain);
        }
        for name in reach.machines() {
            self.grant(
                Right::Machine(name.to_owned()),
                "machine",
                format!("Lit l’état de la machine {name}, sans rien pouvoir y commander."),
                false,
            );
        }
    }

    /// What it asks of a tool or sends outside.
    fn actions(&mut self, reach: &Reach) {
        for name in &reach.read {
            // A tool nobody looked at is one that may act.
            let acts = self.tools.get(name).is_none_or(|pin| pin.acts);
            let (server, tool) = tool_words(name);
            let text = if acts {
                format!(
                    "Peut agir à l’extérieur avec l’outil « {tool} » du serveur {server}, quand un de ses boutons est pressé ; jamais pour afficher une page."
                )
            } else {
                format!(
                    "Interroge l’outil « {tool} » du serveur {server}, que ce serveur déclare en lecture seule."
                )
            };
            self.grant(Right::Tool(name.clone(), acts), "tool", text, acts);
        }
        for sends in &reach.act {
            let star = if sends.url.contains('*') {
                " Chaque * désigne n’importe quel élément à cette place."
            } else {
                ""
            };
            let text = format!(
                "Peut envoyer des données à {} ({}), quand un de ses boutons est pressé, et en vous montrant le contenu, sauf si vous cochez « Ne plus demander ».{star} Les paramètres après « ? » sont libres.",
                host(&sends.url),
                sends.method
            );
            self.grant(Right::Send(sends.clone()), "send", text, true);
            if sends.url.starts_with("http://") {
                let text = format!(
                    "Envoie à {} sans chiffrement : qui est sur le chemin peut lire ou changer ce qui passe.",
                    sends.url
                );
                self.said.push(ability("send", text, true));
            }
        }
    }

    fn handed(&mut self, manifest: &Manifest) {
        for name in &manifest.reach.files {
            self.grant(
                Right::HandsFiles(name.clone()),
                "file",
                format!(
                    "Confie les fichiers que vous lui donnez à {}.",
                    named_tool(name)
                ),
                true,
            );
        }
    }

    fn workflows(&mut self, manifest: &Manifest) {
        for tool in &manifest.tools {
            let Some(access) = tool.workflow else {
                continue;
            };
            let does = match access {
                Access::Read => "lire ses données",
                Access::Write => "écrire dans ses données",
            };
            let text = format!(
                "Un workflow que vous approuvez peut {does} avec l’action « {} », sans rien envoyer à l’extérieur.",
                tool.label
            );
            let right = Right::Workflow(access, tool.label.clone());
            self.grant(right, "workflow", text, false);
        }
    }

    /// Its secrets, the owner's files and its own data.
    fn secrets(&mut self, manifest: &Manifest) {
        for header in &manifest.reach.headers {
            let with = match carried(header) {
                Some(carried) => format!("un en-tête fait de votre secret (en-tête {carried})"),
                None => format!(
                    "votre secret « {} » (en-tête {})",
                    header.secret, header.name
                ),
            };
            let right = Right::Secret(
                header.secret.clone(),
                header.origin.clone(),
                header.name.clone(),
            );
            let text = format!(
                "Se présente à {} avec {with}, que ni elle ni le modèle ne voient.",
                host(&header.origin)
            );
            self.grant(right, "key", text, false);
        }
        if takes_files(manifest) {
            self.grant(
                Right::TakesFiles,
                "file",
                "Lit les fichiers que vous lui donnez, un par un. Elle en retient ce qu’elle range dans ses données, et Bosco garde les réponses de ses boutons : les unes et les autres peuvent reprendre du texte du fichier.",
                false,
            );
        }
        if manifest.keeps {
            self.rights.push(Right::Keeps);
        }
    }
}

fn takes_files(manifest: &Manifest) -> bool {
    manifest
        .tools
        .iter()
        .any(|tool| tool.input.iter().any(|input| input.kind == Kind::File))
}

/// « Authorization : Bearer + votre secret « x » », the fixed text around it as written.
fn carried(header: &Header) -> Option<String> {
    let fixed = |text: &str| Some(exact(text.trim())).filter(|text| !text.is_empty());
    let (before, after) = (fixed(&header.before), fixed(&header.after));
    if before.is_none() && after.is_none() {
        return None;
    }
    let secret = format!("votre secret « {} »", header.secret);
    let parts: Vec<String> = [before, Some(secret), after]
        .into_iter()
        .flatten()
        .collect();
    Some(format!("{} : {}", header.name, parts.join(" + ")))
}

/// The servers and sites it can reach, each once.
fn reached(manifest: &Manifest) -> Vec<String> {
    let reach = &manifest.reach;
    let web = reach.web().map(|origin| host(origin).to_owned());
    let servers = reach
        .read
        .iter()
        .map(|tool| format!("le serveur {}", tool_words(tool).0));
    let sent = reach
        .act
        .iter()
        .map(|sends| origin(&sends.url).map(host).unwrap_or_default().to_owned());
    let mut out: Vec<String> = Vec::new();
    for way in web.chain(servers).chain(sent) {
        if !out.contains(&way) {
            out.push(way);
        }
    }
    out
}

/// What comes first: it holds something of his and can reach outside.
fn risk(manifest: &Manifest, mut ways: Vec<String>) -> Option<Ability> {
    let private: Vec<&str> = [
        (takes_files(manifest), "reçoit vos fichiers"),
        (manifest.keeps, "garde vos données"),
        (
            manifest.reach.machines().next().is_some(),
            "lit l’état de votre machine",
        ),
    ]
    .into_iter()
    .filter_map(|(is, words)| is.then_some(words))
    .collect();
    // A message leaves for Telegram's servers, though the program itself reaches nothing.
    if manifest.triggers.iter().any(|trigger| trigger.writes) {
        ways.push("Telegram".to_owned());
    }
    (!ways.is_empty() && !private.is_empty()).then(|| {
        let text = format!(
            "Elle {} et peut aussi joindre l’extérieur : ce qu’elle sait de vous pourrait partir vers {}.",
            private.join(", "),
            ways.join(", ")
        );
        ability("risk", text, true)
    })
}

/// What it cannot do outside; `acts` when one of its tools or requests can change something there.
fn limit(manifest: &Manifest, alone: bool, acts: bool) -> Option<Ability> {
    // A page of its own can send what it receives: what follows is then true of the program alone.
    let page = manifest.views.iter().any(|view| view.html.is_some());
    let text = match (alone, page, manifest.reach.files.is_empty()) {
        (true, true, _) => "Son programme n’a pas accès à Internet.",
        (true, false, _) => "N’a aucun accès à Internet.",
        _ if acts => return None,
        // « Elle y lit » alone would be untrue of one that hands his files over.
        (false, false, true) => {
            "Ne commande et ne modifie rien à l’extérieur : elle y lit, à des adresses qu’elle écrit elle-même."
        }
        (false, false, false) => "Ne commande et ne modifie rien à l’extérieur.",
        (false, true, true) => {
            "Son programme ne commande et ne modifie rien à l’extérieur : il y lit, à des adresses qu’il écrit lui-même."
        }
        (false, true, false) => "Son programme ne commande et ne modifie rien à l’extérieur.",
    };
    Some(ability("none", text, false))
}

/// Each thing the manifest allows.
pub fn rights(manifest: &Manifest, tools: &Tools) -> Vec<Right> {
    Told::of(manifest, tools, &|_| None).rights
}

/// What the owner reads before approving, the risk first. `tools` says which of its MCP tools may
/// act.
pub fn abilities(
    manifest: &Manifest,
    tools: &Tools,
    models: &dyn Fn(&str) -> Option<ModelNow>,
) -> Vec<Ability> {
    let told = Told::of(manifest, tools, models);
    let ways = reached(manifest);
    let acts = !manifest.reach.act.is_empty()
        || told
            .rights
            .iter()
            .any(|right| matches!(right, Right::Tool(_, true)));
    let limit = limit(manifest, ways.is_empty(), acts);
    let data = if manifest.keeps {
        "Garde ses données dans son propre fichier. Elle ne voit ni vos conversations, ni vos tâches, ni les autres apps."
    } else {
        "Ne garde aucune donnée. Elle ne voit ni vos conversations, ni vos tâches, ni les autres apps."
    };
    risk(manifest, ways)
        .into_iter()
        .chain(told.said)
        .chain(limit)
        .chain([ability("data", data, false)])
        .collect()
}

/// A version as two are compared.
#[derive(Clone, Copy)]
pub struct Version<'a> {
    pub manifest: &'a Manifest,
    pub tools: &'a Tools,
    pub files: &'a Files,
}

/// What a version changes beside the one in service.
#[derive(Debug, Default)]
pub struct Change {
    pub added: Vec<String>,
    pub dropped: Vec<String>,
    /// What the two lists cannot say: a clock that starts again, a program that changed.
    pub warnings: Vec<Ability>,
}

/// Each of `all` not matched by one of `from`: two pages of one title are two rights.
fn beyond(all: &[Right], from: &[Right]) -> Vec<String> {
    let mut left: Vec<&Right> = from.iter().collect();
    all.iter()
        .filter(|right| match left.iter().position(|had| had == right) {
            Some(at) => {
                left.swap_remove(at);
                false
            }
            None => true,
        })
        .map(Right::words)
        .collect()
}

fn of_trigger(trigger: &Trigger) -> Vec<Right> {
    let tools = Tools::new();
    let mut told = Told::new(&tools, &|_| None);
    told.trigger(trigger);
    told.rights
}

/// Each trigger of `old` that goes on in `new`: under its name, or renamed with the same rights.
fn going_on<'a>(old: &'a Manifest, new: &'a Manifest) -> Vec<(&'a Trigger, &'a Trigger)> {
    let mut renamed: Vec<&Trigger> = new
        .triggers
        .iter()
        .filter(|now| old.trigger(&now.name).is_none())
        .collect();
    old.triggers
        .iter()
        .filter_map(|had| {
            let now = new.trigger(&had.name).or_else(|| {
                let rights = of_trigger(had);
                let at = renamed.iter().position(|now| of_trigger(now) == rights)?;
                Some(renamed.remove(at))
            })?;
            Some((had, now))
        })
        .collect()
}

pub fn change(old: Version<'_>, new: Version<'_>) -> Change {
    let had = rights(old.manifest, old.tools);
    let has = rights(new.manifest, new.tools);
    let mut added = beyond(&has, &had);
    let going_on = going_on(old.manifest, new.manifest);
    let mut warnings = Vec::new();
    let warning = |text: String| ability("trigger", text, true);
    // The manifest may say nothing of what its program does alone.
    if !going_on.is_empty() && old.files.get(PROGRAM) != new.files.get(PROGRAM) {
        let text = "Le programme que ce déclencheur lance seul a changé.";
        warnings.push(warning(text.to_owned()));
    }
    for (had, now) in going_on {
        // Unsaid, a trigger the owner had paused ran again under its new name (2026-12-23).
        if had.name != now.name {
            warnings.push(warning(format!(
                "Le déclencheur « {} » s’appelle maintenant « {} ». Il repart de zéro : une pause ou une collecte en attente ne suit pas.",
                had.name, now.name
            )));
        }
        let mut same = now.clone();
        same.name.clone_from(&had.name);
        if same != *had && of_trigger(had) == of_trigger(now) {
            added.push(format!(
                "changer ce que fait le déclencheur « {} »",
                now.title
            ));
        }
    }
    Change {
        added,
        dropped: beyond(&had, &has),
        warnings,
    }
}
