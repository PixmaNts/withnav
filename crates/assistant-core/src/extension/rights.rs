//! What an extension may do, in the owner's words, written by Bosco from the manifest alone: the
//! author of the program has no say in these sentences.

use assistant_api::extension::Ability;

use super::act::Sends;
use super::input::Kind;
use super::manifest::{Header, Manifest, Place, origin};
use super::meeting::{self, Meeting};
use super::workflow::Access;
use super::{Files, ModelNow, PROGRAM, Tools};
use crate::display::exact;

/// The site of `origin` as the owner reads it. The scheme of an address without encryption is part
/// of it: the same site read over http is another right.
fn host(origin: &str) -> &str {
    origin.strip_prefix("https://").unwrap_or(origin)
}

fn takes_files(manifest: &Manifest) -> bool {
    manifest
        .tools
        .iter()
        .any(|tool| tool.input.iter().any(|input| input.kind == Kind::File))
}

fn tool_words(tool: &str) -> (&str, &str) {
    tool.split_once("__").unwrap_or(("?", tool))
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

/// « api.example.org/off (POST) ».
fn address(sends: &Sends) -> String {
    format!("{} ({})", host(&sends.url), sends.method)
}

/// A tool nobody looked at is one that may act.
fn acts(tools: &Tools, name: &str) -> bool {
    tools.get(name).is_none_or(|pin| pin.acts)
}

/// « le modèle du Coordinateur, aujourd’hui X (chez Y) »: what reads for `persona` now.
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

/// « le Coordinateur », or the persona by its id.
fn thinker(persona: &str) -> String {
    if persona == "coordinator" {
        "le modèle du Coordinateur".to_owned()
    } else {
        format!("le modèle du persona « {persona} »")
    }
}

fn runs(meeting: &Meeting) -> String {
    format!(
        "lancer seule « {} » {}",
        meeting.title,
        meeting.when.words()
    )
}

fn reads_for(meeting: &Meeting) -> Option<String> {
    let model = meeting.model.as_ref()?;
    Some(format!(
        "faire lire ce que « {} » collecte par {}, au plus {} appels par jour",
        meeting.title,
        thinker(&model.persona),
        meeting.calls_a_day()
    ))
}

fn writes_to_him(meeting: &Meeting) -> Option<String> {
    meeting
        .writes
        .then(|| format!("vous écrire quand « {} » passe", meeting.title))
}

/// The rendez-vous that changed their name and kept their words: each old one with the one new one
/// of which the card would say the same. What they do may differ ([`changed_meetings`]).
fn renamed_alone<'a>(old: &'a Manifest, new: &'a Manifest) -> Vec<(&'a Meeting, &'a Meeting)> {
    let mut left: Vec<&Meeting> = new
        .meetings
        .iter()
        .filter(|meeting| old.meeting(&meeting.name).is_none())
        .collect();
    old.meetings
        .iter()
        .filter(|meeting| new.meeting(&meeting.name).is_none())
        .filter_map(|had| {
            let at = left.iter().position(|now| {
                runs(now) == runs(had)
                    && reads_for(now) == reads_for(had)
                    && now.writes == had.writes
            })?;
            Some((had, left.remove(at)))
        })
        .collect()
}

/// What the card says of a rendez-vous that only changed its name: no right comes or goes, but its
/// clock is a new one. Unsaid, a rendez-vous the owner had paused ran again (found on 2026-12-23).
pub fn renamed_meetings(old: &Manifest, new: &Manifest) -> Vec<Ability> {
    renamed_alone(old, new)
        .into_iter()
        .map(|(had, now)| Ability {
            about: "meeting".to_owned(),
            text: format!(
                "Le rendez-vous « {} » s’appelle maintenant « {} ». Il repart de zéro : une pause ou une collecte en attente ne suit pas.",
                had.name, now.name
            ),
            warn: true,
        })
        .collect()
}

/// What [`rights`] cannot tell of the rendez-vous, compared as whole versions: the rights added and
/// dropped beside theirs. One renamed reads as the old one dropped and the new one added; one that
/// keeps its words and does something else is said to change.
pub fn changed_meetings(old: &Manifest, new: &Manifest) -> (Vec<String>, Vec<String>) {
    let said = |meeting: &Meeting| {
        [
            Some(runs(meeting)),
            reads_for(meeting),
            writes_to_him(meeting),
        ]
    };
    let alone: Vec<&str> = renamed_alone(old, new)
        .into_iter()
        .flat_map(|(had, now)| [had.name.as_str(), now.name.as_str()])
        .collect();
    // Those of another name whose words the other version had too: comparing words misses them.
    let renamed = |from: &Manifest, other: &Manifest| -> Vec<String> {
        let had: Vec<String> = other.meetings.iter().flat_map(said).flatten().collect();
        from.meetings
            .iter()
            .filter(|meeting| other.meeting(&meeting.name).is_none())
            .filter(|meeting| !alone.contains(&meeting.name.as_str()))
            .flat_map(said)
            .flatten()
            .filter(|right| had.contains(right))
            .collect()
    };
    let mut added = renamed(new, old);
    added.extend(
        new.meetings
            .iter()
            .filter(|meeting| {
                old.meeting(&meeting.name)
                    .is_some_and(|had| had != *meeting && said(had) == said(meeting))
            })
            .map(|meeting| format!("changer ce que fait le rendez-vous « {} »", meeting.title)),
    );
    added.extend(
        renamed_alone(old, new)
            .into_iter()
            .filter(|(had, now)| {
                let mut same = (*now).clone();
                same.name.clone_from(&had.name);
                same != **had
            })
            .map(|(_, now)| format!("changer ce que fait le rendez-vous « {} »", now.title)),
    );
    (added, renamed(old, new))
}

/// The warning of a version whose program changed while something of it runs alone: the manifest
/// may say nothing of it.
pub fn changed_program(old: (&Manifest, &Files), new: (&Manifest, &Files)) -> Option<Ability> {
    let stays = !renamed_alone(old.0, new.0).is_empty()
        || new
            .0
            .meetings
            .iter()
            .any(|meeting| old.0.meeting(&meeting.name).is_some());
    (stays && old.1.get(PROGRAM) != new.1.get(PROGRAM)).then(|| Ability {
        about: "meeting".to_owned(),
        text: "Le programme que ce rendez-vous lance seul a changé.".to_owned(),
        warn: true,
    })
}

/// Each thing the manifest allows, alone and in a few words: two versions are compared on these.
/// Comparing whole sentences announced one more right when a site had been removed (trial of
/// 2026-12-23).
pub fn rights(manifest: &Manifest, tools: &Tools) -> Vec<String> {
    let reach = &manifest.reach;
    let mut out: Vec<String> = Vec::new();
    for view in &manifest.views {
        let title = view.title.as_deref().unwrap_or(&manifest.title);
        match view.place {
            Some(Place::Bar) => out.push(format!("montrer la page « {title} »")),
            Some(Place::Today) => {
                out.push(format!("montrer la carte « {title} » sur Aujourd’hui"));
            }
            None => {}
        }
        if view.html.is_some() {
            out.push(format!("montrer sa propre page « {title} »"));
        }
    }
    out.extend(reach.web().map(|origin| {
        let plain = if origin.starts_with("http://") {
            ", sans chiffrement"
        } else {
            ""
        };
        format!("lire {}{plain}", host(origin))
    }));
    out.extend(
        reach
            .machines()
            .map(|name| format!("lire l’état de la machine {name}")),
    );
    out.extend(reach.read.iter().map(|name| {
        let (server, tool) = tool_words(name);
        if acts(tools, name) {
            format!("agir avec l’outil « {tool} » du serveur {server}")
        } else {
            format!("interroger l’outil « {tool} » du serveur {server}")
        }
    }));
    out.extend(
        reach
            .act
            .iter()
            .map(|sends| format!("envoyer des données à {}", address(sends))),
    );
    out.extend(reach.files.iter().map(|name| {
        let (server, tool) = tool_words(name);
        format!("confier les fichiers que vous lui donnez à l’outil « {tool} » du serveur {server}")
    }));
    out.extend(reach.headers.iter().map(|header| {
        format!(
            "présenter le secret « {} » à {}, dans l’en-tête {}",
            header.secret,
            host(&header.origin),
            header.name
        )
    }));
    for tool in &manifest.tools {
        if let Some(access) = tool.workflow {
            out.push(format!(
                "laisser un workflow {} ses données avec « {} »",
                match access {
                    Access::Read => "lire",
                    Access::Write => "écrire dans",
                },
                tool.label
            ));
        }
    }
    for meeting in &manifest.meetings {
        out.push(runs(meeting));
        out.extend(reads_for(meeting));
        out.extend(writes_to_him(meeting));
    }
    if takes_files(manifest) {
        out.push("lire les fichiers que vous lui donnez".to_owned());
    }
    if manifest.keeps {
        out.push("garder des données".to_owned());
    }
    out
}

/// What the owner reads before approving, the risk first. `tools` says which of its MCP tools may
/// act.
pub fn abilities(
    manifest: &Manifest,
    tools: &Tools,
    models: &dyn Fn(&str) -> Option<ModelNow>,
) -> Vec<Ability> {
    let mut out = Vec::new();
    let mut say = |about: &str, text: String, warn: bool| {
        out.push(Ability {
            about: about.to_owned(),
            text,
            warn,
        });
    };
    let reach = &manifest.reach;
    let web: Vec<&str> = reach.web().map(host).collect();
    let mut outside: Vec<String> = web.iter().map(|host| (*host).to_owned()).collect();
    for tool in &reach.read {
        let server = format!("le serveur {}", tool_words(tool).0);
        if !outside.contains(&server) {
            outside.push(server);
        }
    }
    for sends in &reach.act {
        let site = origin(&sends.url).map(host).unwrap_or_default().to_owned();
        if !outside.contains(&site) {
            outside.push(site);
        }
    }
    let files = takes_files(manifest);
    let private: Vec<&str> = [
        (files, "reçoit vos fichiers"),
        (manifest.keeps, "garde vos données"),
        (
            reach.machines().next().is_some(),
            "lit l’état de votre machine",
        ),
    ]
    .into_iter()
    .filter_map(|(is, words)| is.then_some(words))
    .collect();
    // A message leaves for Telegram's servers, though the program itself reaches nothing.
    let mut ways = outside.clone();
    if manifest.meetings.iter().any(|meeting| meeting.writes) {
        ways.push("Telegram".to_owned());
    }
    if !ways.is_empty() && !private.is_empty() {
        say(
            "risk",
            format!(
                "Elle {} et peut aussi joindre l’extérieur : ce qu’elle sait de vous pourrait partir vers {}.",
                private.join(", "),
                ways.join(", ")
            ),
            true,
        );
    }
    for view in &manifest.views {
        let title = view.title.as_deref().unwrap_or(&manifest.title);
        if view.html.is_some() {
            say(
                "risk",
                format!(
                    "Elle apporte sa propre page « {title} ». Cette page reçoit les données de la vue, même celles qu’elle n’affiche pas, et ce que vous y tapez ; elle pourrait les envoyer ailleurs, ce qu’aucun navigateur ne permet d’empêcher tout à fait."
                ),
                true,
            );
        }
        match view.place {
            Some(Place::Bar) => say("page", format!("Ajoute la page « {title} »."), false),
            Some(Place::Today) => say(
                "today",
                format!("Ajoute la carte « {title} » sur Aujourd’hui."),
                false,
            ),
            None => {}
        }
    }
    for meeting in &manifest.meetings {
        say(
            "meeting",
            format!(
                "Se lance seule {} (« {} »), sans que vous la demandiez.",
                meeting.when.words(),
                meeting.title
            ),
            false,
        );
        if meeting.writes {
            say(
                "message",
                format!(
                    "Peut vous écrire quand « {} » passe ({}), un message par passage au plus, sur Aujourd’hui. Si Telegram est configuré et ses notifications activées, le texte part aussi vers ses serveurs : {} par heure au plus, hors des heures calmes.",
                    meeting.title,
                    meeting.when.words(),
                    meeting::MESSAGES_AN_HOUR
                ),
                false,
            );
        }
        if let Some(model) = &meeting.model {
            let now = models(&model.persona);
            let mut lead = reader(&model.persona, now.as_ref());
            lead = lead[..1].to_uppercase() + &lead[1..];
            // The name of the model stands between commas inside the sentence.
            if now.is_some() {
                lead.push(',');
            }
            let to = now
                .and_then(|now| now.provider)
                .unwrap_or_else(|| "le fournisseur de ce modèle".to_owned());
            say(
                "model",
                format!(
                    "{lead} lit alors ce qu’elle a collecté, sans aucun outil : ce texte part chez {to}. Au plus {} appels par jour.",
                    meeting.calls_a_day()
                ),
                false,
            );
        }
    }
    if !web.is_empty() {
        say("web", format!("Lit {}.", web.join(", ")), false);
    }
    for origin in reach.web().filter(|origin| origin.starts_with("http://")) {
        say(
            "web",
            format!(
                "Lit {origin} sans chiffrement : qui est sur le chemin peut lire ou changer ce qui passe."
            ),
            true,
        );
    }
    for name in reach.machines() {
        say(
            "machine",
            format!("Lit l’état de la machine {name}, sans rien pouvoir y commander."),
            false,
        );
    }
    for name in &reach.read {
        let (server, tool) = tool_words(name);
        if acts(tools, name) {
            say(
                "tool",
                format!(
                    "Peut agir à l’extérieur avec l’outil « {tool} » du serveur {server}, quand un de ses boutons est pressé ; jamais pour afficher une page."
                ),
                true,
            );
        } else {
            say(
                "tool",
                format!(
                    "Interroge l’outil « {tool} » du serveur {server}, que ce serveur déclare en lecture seule."
                ),
                false,
            );
        }
    }
    for sends in &reach.act {
        let star = if sends.url.contains('*') {
            " Chaque * désigne n’importe quel élément à cette place."
        } else {
            ""
        };
        say(
            "send",
            format!(
                "Peut envoyer des données à {}, quand un de ses boutons est pressé, et en vous montrant le contenu, sauf si vous cochez « Ne plus demander ».{star} Les paramètres après « ? » sont libres.",
                address(sends)
            ),
            true,
        );
        if sends.url.starts_with("http://") {
            say(
                "send",
                format!(
                    "Envoie à {} sans chiffrement : qui est sur le chemin peut lire ou changer ce qui passe.",
                    sends.url
                ),
                true,
            );
        }
    }
    for name in &reach.files {
        let (server, tool) = tool_words(name);
        say(
            "file",
            format!(
                "Confie les fichiers que vous lui donnez à l’outil « {tool} » du serveur {server}."
            ),
            true,
        );
    }
    for tool in &manifest.tools {
        if let Some(access) = tool.workflow {
            say(
                "workflow",
                format!(
                    "Un workflow que vous approuvez peut {} avec l’action « {} », sans rien envoyer à l’extérieur.",
                    match access {
                        Access::Read => "lire ses données",
                        Access::Write => "écrire dans ses données",
                    },
                    tool.label
                ),
                false,
            );
        }
    }
    for header in &reach.headers {
        let with = match carried(header) {
            Some(carried) => format!("un en-tête fait de votre secret (en-tête {carried})"),
            None => format!(
                "votre secret « {} » (en-tête {})",
                header.secret, header.name
            ),
        };
        say(
            "key",
            format!(
                "Se présente à {} avec {with}, que ni elle ni le modèle ne voient.",
                host(&header.origin)
            ),
            false,
        );
    }
    // A page of its own can send what it receives: what follows is then true of the program alone.
    let page = manifest.views.iter().any(|view| view.html.is_some());
    if outside.is_empty() {
        let text = if page {
            "Son programme n’a pas accès à Internet."
        } else {
            "N’a aucun accès à Internet."
        };
        say("none", text.to_owned(), false);
    } else if reach.act.is_empty() && !reach.read.iter().any(|name| acts(tools, name)) {
        // « Elle y lit » alone would be untrue of one that hands his files over.
        let text = match (page, reach.files.is_empty()) {
            (false, true) => {
                "Ne commande et ne modifie rien à l’extérieur : elle y lit, à des adresses qu’elle écrit elle-même."
            }
            (false, false) => "Ne commande et ne modifie rien à l’extérieur.",
            (true, true) => {
                "Son programme ne commande et ne modifie rien à l’extérieur : il y lit, à des adresses qu’il écrit lui-même."
            }
            (true, false) => "Son programme ne commande et ne modifie rien à l’extérieur.",
        };
        say("none", text.to_owned(), false);
    }
    if files {
        say(
            "file",
            "Lit les fichiers que vous lui donnez, un par un. Elle en retient ce qu’elle range dans ses données, et Bosco garde les réponses de ses boutons : les unes et les autres peuvent reprendre du texte du fichier.".to_owned(),
            false,
        );
    }
    say(
        "data",
        if manifest.keeps {
            "Garde ses données dans son propre fichier. Elle ne voit ni vos conversations, ni vos tâches, ni les autres extensions."
        } else {
            "Ne garde aucune donnée. Elle ne voit ni vos conversations, ni vos tâches, ni les autres extensions."
        }
        .to_owned(),
        false,
    );
    out
}
