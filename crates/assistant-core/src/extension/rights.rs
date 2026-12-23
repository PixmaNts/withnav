//! What an extension may do, in the owner's words, written by Bosco from the manifest alone: the
//! author of the program has no say in these sentences.

use assistant_api::extension::Ability;

use super::Tools;
use super::input::Kind;
use super::manifest::{Manifest, Place};
use super::meeting::Meeting;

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

/// A tool nobody looked at is one that may act.
fn acts(tools: &Tools, name: &str) -> bool {
    tools.get(name).is_none_or(|pin| pin.acts)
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

/// The rendez-vous that stay under the same words and do something else than in `old`: their
/// instruction, their form or one of their steps changed.
pub fn changed_meetings(old: &Manifest, new: &Manifest) -> Vec<String> {
    new.meetings
        .iter()
        .filter(|meeting| {
            old.meeting(&meeting.name).is_some_and(|had| {
                had != *meeting
                    && runs(had) == runs(meeting)
                    && reads_for(had) == reads_for(meeting)
            })
        })
        .map(|meeting| format!("changer ce que fait le rendez-vous « {} »", meeting.title))
        .collect()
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
    out.extend(reach.headers.iter().map(|header| {
        format!(
            "présenter le secret « {} » à {}, dans l’en-tête {}",
            header.secret,
            host(&header.origin),
            header.name
        )
    }));
    for meeting in &manifest.meetings {
        out.push(runs(meeting));
        out.extend(reads_for(meeting));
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
pub fn abilities(manifest: &Manifest, tools: &Tools) -> Vec<Ability> {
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
    if !outside.is_empty() && !private.is_empty() {
        say(
            "risk",
            format!(
                "Elle {} et peut aussi joindre l’extérieur : ce qu’elle sait de vous pourrait partir vers {}.",
                private.join(", "),
                outside.join(", ")
            ),
            true,
        );
    }
    for view in &manifest.views {
        let title = view.title.as_deref().unwrap_or(&manifest.title);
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
        if let Some(model) = &meeting.model {
            let lead = thinker(&model.persona);
            let lead = lead[..1].to_uppercase() + &lead[1..];
            say(
                "model",
                format!(
                    "{lead} lit alors ce qu’elle a collecté, sans aucun outil : ce texte part chez le fournisseur de ce modèle. Au plus {} appels par jour.",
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
    for header in &reach.headers {
        say(
            "key",
            format!(
                "Se présente à {} avec votre secret « {} » (en-tête {}), que ni elle ni le modèle ne voient.",
                host(&header.origin),
                header.secret,
                header.name
            ),
            false,
        );
    }
    if outside.is_empty() {
        say("none", "N’a aucun accès à Internet.".to_owned(), false);
    } else if !reach.read.iter().any(|name| acts(tools, name)) {
        say(
            "none",
            "Ne commande et ne modifie rien à l’extérieur : elle y lit, à des adresses qu’elle écrit elle-même.".to_owned(),
            false,
        );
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
