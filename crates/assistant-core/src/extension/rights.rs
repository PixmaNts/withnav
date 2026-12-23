//! What an extension may do, in the owner's words, written by Bosco from the manifest alone: the
//! author of the program has no say in these sentences.

use assistant_api::extension::Ability;

use super::input::Kind;
use super::manifest::{Manifest, Place};

fn host(origin: &str) -> &str {
    origin.split_once("://").map_or(origin, |(_, host)| host)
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

/// Each thing the manifest allows, alone and in a few words: two versions are compared on these.
/// Comparing whole sentences announced one more right when a site had been removed (trial of
/// 2026-12-23).
pub fn rights(manifest: &Manifest) -> Vec<String> {
    let mut out: Vec<String> = manifest
        .reach
        .web()
        .map(|origin| format!("lire {}", host(origin)))
        .collect();
    out.extend(
        manifest
            .reach
            .machines()
            .map(|name| format!("lire l’état de la machine {name}")),
    );
    out.extend(manifest.reach.read.iter().map(|tool| {
        let (server, tool) = tool_words(tool);
        format!("se servir de l’outil « {tool} » du serveur {server}")
    }));
    out.extend(manifest.reach.headers.iter().map(|header| {
        format!(
            "présenter le secret « {} » à {}",
            header.secret,
            host(&header.origin)
        )
    }));
    if takes_files(manifest) {
        out.push("lire les fichiers que vous lui donnez".to_owned());
    }
    out
}

/// What the owner reads before approving. `reachable` holds the MCP tools that answer now.
pub fn abilities(manifest: &Manifest, reachable: Option<&[String]>) -> Vec<Ability> {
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
    let outside = !web.is_empty() || !reach.read.is_empty();
    let files = takes_files(manifest);
    if outside && files {
        say(
            "risk",
            "Elle reçoit vos fichiers et peut aussi joindre l’extérieur : ce qu’elle lit chez vous pourrait partir vers les adresses ci-dessous.".to_owned(),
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
    if !web.is_empty() {
        say("web", format!("Lit {}.", web.join(", ")), false);
    }
    for name in reach.machines() {
        say(
            "machine",
            format!("Lit l’état de la machine {name}, sans rien pouvoir y commander."),
            false,
        );
    }
    for tool in &reach.read {
        let missing = reachable.is_some_and(|known| !known.contains(tool));
        let (server, tool) = tool_words(tool);
        say(
            "tool",
            format!(
                "Se sert sans vous demander de l’outil « {tool} » du serveur {server} ; ce que cet outil peut joindre ou changer dépend de ce serveur.{}",
                if missing {
                    " Il ne répond pas en ce moment."
                } else {
                    ""
                }
            ),
            true,
        );
    }
    for header in &reach.headers {
        say(
            "key",
            format!(
                "Se présente à {} avec votre secret « {} », que ni elle ni le modèle ne voient.",
                host(&header.origin),
                header.secret
            ),
            false,
        );
    }
    say(
        "none",
        if outside {
            "N’envoie, ne modifie et ne commande rien elle-même à l’extérieur."
        } else {
            "N’a aucun accès à Internet."
        }
        .to_owned(),
        false,
    );
    if files {
        say(
            "file",
            "Lit les fichiers que vous lui donnez, un par un. Bosco ne garde pas le fichier, seulement ce qu’elle en retient.".to_owned(),
            false,
        );
    }
    say(
        "data",
        "Garde ses données dans son propre fichier. Elle ne voit ni vos conversations, ni vos tâches, ni les autres extensions.".to_owned(),
        false,
    );
    out
}
