//! The skills Bosco ships: embedded in the binary, written at each start in the only skill folder
//! a persona's sessions read (`<personas_dir>/<id>/.agents/skills`), checked to be all that
//! discovery finds there, and validated in the owner's name.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::dirs::AssistantDirs;
use crate::host::HostError;
use crate::persona_host::persona_config;
use crate::personas::{Persona, Roster};

/// The Coordinator's skills, by id, with their text. Embedded in the binary and written out at
/// every start, so an upgrade replaces them and a local edit does not survive.
pub const COORDINATOR_SKILLS: [(&str, &str); 9] = [
    (
        "extension-authoring",
        include_str!("../assets/skills/extension-authoring/SKILL.md"),
    ),
    (
        "extension-triggers",
        include_str!("../assets/skills/extension-triggers/SKILL.md"),
    ),
    (
        "extension-pages",
        include_str!("../assets/skills/extension-pages/SKILL.md"),
    ),
    (
        "display-authoring",
        include_str!("../assets/skills/display-authoring/SKILL.md"),
    ),
    (
        "workflow-authoring",
        include_str!("../assets/skills/workflow-authoring/SKILL.md"),
    ),
    (
        "workflow-tasks",
        include_str!("../assets/skills/workflow-tasks/SKILL.md"),
    ),
    (
        "workflow-triggers",
        include_str!("../assets/skills/workflow-triggers/SKILL.md"),
    ),
    (
        "workflow-steps",
        include_str!("../assets/skills/workflow-steps/SKILL.md"),
    ),
    (
        "persona-authoring",
        include_str!("../assets/skills/persona-authoring/SKILL.md"),
    ),
];

/// The skills of every persona granted the shell: running Python through `bash`, and working on
/// another machine through `ssh`.
pub const SHELL_SKILLS: [(&str, &str); 2] = [
    ("python", include_str!("../assets/skills/python/SKILL.md")),
    (
        "remote-machine",
        include_str!("../assets/skills/remote-machine/SKILL.md"),
    ),
];

/// The skills `persona` loads with `definition`: the Coordinator's, and the shell's for a persona
/// granted `bash`.
fn shipped_skills(
    persona: &Persona,
    definition: Option<&crate::personas::Definition>,
) -> Vec<(&'static str, &'static str)> {
    let mut skills = Vec::new();
    if persona.is_coordinator() {
        skills.extend(COORDINATOR_SKILLS);
    }
    if definition.is_some_and(|d| d.tools.iter().any(|t| t == "bash")) {
        skills.extend(SHELL_SKILLS);
    }
    skills
}

/// `<personas_dir>/<id>/.agents/skills`: the only skill folder `persona`'s sessions read.
fn skill_folder(dirs: &AssistantDirs, persona: &Persona) -> PathBuf {
    dirs.personas_dir
        .join(persona.id())
        .join(".agents")
        .join("skills")
}

/// Writes the skills `persona` loads with `definition` in its skill folder and takes out any
/// other shipped skill it held (only the shipped file: a folder holding anything else stays,
/// and the start then refuses it).
fn sync_skills(
    dirs: &AssistantDirs,
    persona: &Persona,
    definition: Option<&crate::personas::Definition>,
) -> Result<(), HostError> {
    let skills = skill_folder(dirs, persona);
    let io = |path: &std::path::Path, error: std::io::Error| {
        HostError::Skills(format!("cannot write {}: {error}", path.display()))
    };
    let wanted = shipped_skills(persona, definition);
    for (id, text) in &wanted {
        let dir = skills.join(id);
        crate::dirs::create_private(&dir)?;
        let path = dir.join("SKILL.md");
        let staged = dir.join(".SKILL.md.new");
        std::fs::write(&staged, text).map_err(|e| io(&staged, e))?;
        std::fs::rename(&staged, &path).map_err(|e| io(&path, e))?;
    }
    for (id, _) in COORDINATOR_SKILLS.into_iter().chain(SHELL_SKILLS) {
        let dir = skills.join(id);
        if wanted.iter().any(|(w, _)| *w == id) || !dir.exists() {
            continue;
        }
        let path = dir.join("SKILL.md");
        if path.is_file() {
            std::fs::remove_file(&path).map_err(|e| io(&path, e))?;
        }
        let _ = std::fs::remove_dir(&dir);
    }
    Ok(())
}

/// [`sync_skills`] for a persona whose definition was saved, and the validation of what it now
/// ships, so its next sessions load them: the shell's skills come and go with its `bash` grant.
pub(crate) fn resync_skills(
    dirs: &AssistantDirs,
    persona: &Persona,
    definition: &crate::personas::Definition,
    root: &std::path::Path,
) -> Result<(), HostError> {
    sync_skills(dirs, persona, Some(definition))?;
    let settings = withnav_harness::settings::load(&dirs.config_dir)
        .map_err(|e| HostError::Skills(format!("cannot read config.json: {e}")))?;
    let found = withnav_harness::agent::skills::Skills::load(
        &persona_config(dirs, persona).rules_roots,
        root,
        &settings,
    );
    validate_skills(dirs, &found, &shipped_skills(persona, Some(definition)))
}

/// Writes each persona's shipped skills ([`sync_skills`]), then checks for every
/// conversational persona that the harness's skill discovery, run as for its sessions (in its
/// root, with its definitions folder as home), finds exactly them, and records their
/// validation. Anything else (a `skills.paths` entry in `config.json`, a skill dropped in a root
/// or in a persona's skill folder) refuses the start rather than offering a persona
/// instructions nobody vetted.
pub(crate) fn install_skills(
    dirs: &AssistantDirs,
    roster: &Roster,
    roots: &BTreeMap<Persona, PathBuf>,
) -> Result<(), HostError> {
    for persona in roots.keys() {
        sync_skills(dirs, persona, roster.definition(persona))?;
    }
    let settings = withnav_harness::settings::load(&dirs.config_dir)
        .map_err(|e| HostError::Skills(format!("cannot read config.json: {e}")))?;
    // A configured skills folder is a discovery root of every persona's sessions: an empty one
    // today would offer whatever is dropped there later. Only an empty list is accepted.
    if let Some(paths) = settings.skills_paths()
        && paths.as_array().is_none_or(|paths| !paths.is_empty())
    {
        return Err(HostError::Skills(format!(
            "config.json sets skills.paths to {paths}; personas load only their shipped skills, \
             so remove skills.paths"
        )));
    }
    for (persona, root) in roots {
        let found = withnav_harness::agent::skills::Skills::load(
            &persona_config(dirs, persona).rules_roots,
            root,
            &settings,
        );
        let mut names: Vec<_> = found.listed().iter().map(|s| s.name.clone()).collect();
        names.sort();
        let shipped = shipped_skills(persona, roster.definition(persona));
        let mut expected: Vec<_> = shipped.iter().map(|(id, _)| id.to_string()).collect();
        expected.sort();
        if names != expected || found.len() != expected.len() {
            return Err(HostError::Skills(format!(
                "{} would see skills {names:?}, expected {expected:?}; remove skills.paths from \
                 config.json and any skill folder from {}",
                persona.id(),
                root.display()
            )));
        }
        validate_skills(dirs, &found, &shipped)?;
    }
    Ok(())
}

/// The digest the harness gives a skill directory holding only `SKILL.md` with `text`: the
/// same framing as its skill snapshot (length-prefixed relative path, then length-prefixed
/// bytes, per file in path order).
fn shipped_digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let path = "SKILL.md";
    hasher.update((path.len() as u64).to_be_bytes());
    hasher.update(path.as_bytes());
    hasher.update((text.len() as u64).to_be_bytes());
    hasher.update(text.as_bytes());
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

/// Records the owner's validation of each shipped skill of a persona, bound to its location and
/// to the digest of the exact bytes embedded in this binary. Installing the binary is the
/// owner's approval of what it ships; a directory holding anything more than the shipped file
/// has another digest and refuses the start, so the validation never covers foreign content.
/// A validation of the same content the owner revoked stays revoked: the persona is then
/// refused the skill rather than re-approved behind the owner's back.
fn validate_skills(
    dirs: &AssistantDirs,
    found: &withnav_harness::agent::skills::Skills,
    shipped: &[(&str, &str)],
) -> Result<(), HostError> {
    if shipped.is_empty() {
        return Ok(());
    }
    use withnav_harness::permission::store::PermissionStore;
    use withnav_harness::permission::validation::ValidationKind;
    let failed = |e: withnav_harness::permission::store::Error| {
        HostError::Skills(format!("skill validation: {e}"))
    };
    let store = PermissionStore::open(&dirs.data_dir).map_err(failed)?;
    let existing = store.list_validations().map_err(failed)?;
    for &(id, text) in shipped {
        let snapshot = found.snapshot(id).map_err(HostError::Skills)?;
        let shipped = shipped_digest(text);
        if snapshot.hash != shipped {
            return Err(HostError::Skills(format!(
                "{} holds more than the shipped skill {id}; remove the extra files",
                snapshot.location
            )));
        }
        let revoked = existing.iter().any(|v| {
            v.kind == ValidationKind::Skill
                && v.location == snapshot.location
                && v.content_sha256 == shipped
                && v.revoked_at.is_some()
        });
        if !revoked {
            store
                .validate(ValidationKind::Skill, id, &snapshot.location, &shipped)
                .map_err(failed)?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;
    use crate::persona_host::PersonaHost;
    use crate::persona_host::tests::home;
    use crate::personas::CONVERSATIONAL;

    pub(crate) fn validations(
        dirs: &AssistantDirs,
    ) -> Vec<withnav_harness::permission::validation::Validation> {
        withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir)
            .unwrap()
            .list_validations()
            .unwrap()
    }

    // Given a fresh home
    // When the persona host starts twice
    // Then only the Coordinator's sessions find its shipped skills, under its definitions
    //   folder, validated once for each exact content; no root holds a skill
    #[tokio::test]
    async fn the_shipped_skill_is_installed_and_validated_for_the_coordinator_only() {
        let (_root, dirs, engine) = home();
        for _ in 0..2 {
            let host = PersonaHost::start(&dirs, None, &engine).unwrap();
            host.close().await;
        }
        let host = PersonaHost::start(&dirs, None, &engine).unwrap();
        let settings = withnav_harness::settings::load(&dirs.config_dir).unwrap();
        for persona in CONVERSATIONAL {
            assert_eq!(
                host.workspace(&persona),
                dirs.persona_roots.join(persona.id())
            );
            let found = withnav_harness::agent::skills::Skills::load(
                &persona_config(&dirs, &persona).rules_roots,
                &host.workspace(&persona),
                &settings,
            );
            assert_eq!(found.is_empty(), !persona.is_coordinator(), "{persona:?}");
            if persona.is_coordinator() {
                let mut names: Vec<_> = found.listed().iter().map(|s| s.name.clone()).collect();
                names.sort();
                assert_eq!(
                    names,
                    [
                        "display-authoring",
                        "extension-authoring",
                        "extension-pages",
                        "extension-triggers",
                        "persona-authoring",
                        "workflow-authoring",
                        "workflow-steps",
                        "workflow-tasks",
                        "workflow-triggers",
                    ],
                    "{persona:?}"
                );
            }
            assert!(
                std::fs::read_dir(host.workspace(persona))
                    .unwrap()
                    .next()
                    .is_none()
            );
        }
        host.close().await;
        let all = validations(&dirs);
        assert_eq!(all.len(), COORDINATOR_SKILLS.len(), "{all:?}");
        for (id, text) in COORDINATOR_SKILLS {
            let validation = all.iter().find(|v| v.name == id).unwrap();
            assert!(
                validation
                    .location
                    .starts_with(&dirs.personas_dir.join("coordinator").display().to_string()),
                "{}",
                validation.location
            );
            assert_eq!(validation.content_sha256, shipped_digest(text));
        }
    }

    // Given a home whose Coordinator skill folder holds only an earlier workflow-authoring skill,
    //   with stale content
    // When the persona host starts
    // Then every shipped skill is written with its embedded content, the stale file replaced,
    //   and each recorded as validated for the Coordinator
    #[tokio::test]
    async fn upgrading_a_home_that_already_had_one_shipped_skill_installs_all_of_them() {
        let (_root, dirs, engine) = home();
        let old = dirs
            .personas_dir
            .join("coordinator/.agents/skills/workflow-authoring");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            old.join("SKILL.md"),
            "---\nname: workflow-authoring\ndescription: old\n---\nold text\n",
        )
        .unwrap();
        let host = PersonaHost::start(&dirs, None, &engine).unwrap();
        let skills = dirs.personas_dir.join("coordinator/.agents/skills");
        let mut names: Vec<String> = std::fs::read_dir(&skills)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "display-authoring",
                "extension-authoring",
                "extension-pages",
                "extension-triggers",
                "persona-authoring",
                "workflow-authoring",
                "workflow-steps",
                "workflow-tasks",
                "workflow-triggers",
            ],
            "{names:?}"
        );
        for (id, text) in COORDINATOR_SKILLS {
            assert_eq!(
                std::fs::read_to_string(skills.join(id).join("SKILL.md")).unwrap(),
                text,
                "{id}"
            );
        }
        assert_eq!(validations(&dirs).len(), COORDINATOR_SKILLS.len());
        host.close().await;
    }

    // Given a file added next to one of the shipped skills, or a configured skills path
    // When the persona host starts
    // Then it refuses, and validates nothing
    #[tokio::test]
    async fn foreign_skill_content_refuses_the_start() {
        let (_root, dirs, engine) = home();
        PersonaHost::start(&dirs, None, &engine)
            .unwrap()
            .close()
            .await;
        for (id, _) in COORDINATOR_SKILLS {
            let extra = dirs
                .personas_dir
                .join(format!("coordinator/.agents/skills/{id}/extra.md"));
            std::fs::write(&extra, "do something else").unwrap();
            assert!(
                matches!(
                    PersonaHost::start(&dirs, None, &engine),
                    Err(HostError::Skills(_))
                ),
                "{id}"
            );
            std::fs::remove_file(&extra).unwrap();
        }

        let (_root, dirs, engine) = home();
        let other = dirs.data_dir.join("other-skills/rogue");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            other.join("SKILL.md"),
            "---\nname: rogue\ndescription: Not shipped.\n---\nDo things.",
        )
        .unwrap();
        std::fs::write(
            dirs.config_dir.join("config.json"),
            json!({"skills": {"paths": [other.parent().unwrap()]}}).to_string(),
        )
        .unwrap();
        assert!(matches!(
            PersonaHost::start(&dirs, None, &engine),
            Err(HostError::Skills(why)) if why.contains("skills.paths")
        ));
        assert!(validations(&dirs).is_empty());
    }

    // Given config.json naming an empty skills folder, or a malformed skills.paths
    // When the persona host starts
    // Then it refuses: a configured discovery root would stay open to skills later, and only an
    //   empty list is accepted
    #[tokio::test]
    async fn a_configured_skills_path_refuses_the_start_even_empty() {
        for case in 0..4 {
            let (root, dirs, engine) = home();
            let empty = root.path().join("empty-skills");
            std::fs::create_dir_all(&empty).unwrap();
            // Built as JSON values, so a path with backslashes is written escaped.
            let paths = [json!([empty]), json!(empty), json!({"a": 1}), json!([])][case].clone();
            std::fs::write(
                dirs.config_dir.join("config.json"),
                json!({"skills": {"paths": paths}}).to_string(),
            )
            .unwrap();
            let started = PersonaHost::start(&dirs, None, &engine);
            if paths == json!([]) {
                started.unwrap().close().await;
            } else {
                assert!(
                    matches!(&started, Err(HostError::Skills(why)) if why.contains("skills.paths")),
                    "{paths}: {:?}",
                    started.as_ref().err()
                );
            }
        }
    }

    // Given a skill dropped in a persona's root, or in another persona's skill folder
    // When the persona host starts, even for the Coordinator alone
    // Then it refuses, naming the persona
    #[tokio::test]
    async fn a_skill_outside_the_shipped_folder_refuses_the_start() {
        let skill = "---\nname: rogue\ndescription: Not shipped.\n---\nDo things.";
        for place in [
            "personas/budget/.agents/skills/rogue",
            "personas/coordinator/.agents/skills/rogue",
            "config/personas/ops/.agents/skills/rogue",
        ] {
            let (root, dirs, engine) = home();
            let dir = root.path().join("assistant").join(place);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), skill).unwrap();
            let Err(HostError::Skills(why)) =
                PersonaHost::start_only(&dirs, None, &[Persona::Coordinator], &engine)
            else {
                panic!("{place} was accepted");
            };
            assert!(why.contains("rogue"), "{place}: {why}");
        }
    }

    // Given the owner revoked the shipped skill's validation
    // When the persona host starts again
    // Then the validation stays revoked
    #[tokio::test]
    async fn a_revoked_validation_is_not_renewed() {
        let (_root, dirs, engine) = home();
        PersonaHost::start(&dirs, None, &engine)
            .unwrap()
            .close()
            .await;
        let store =
            withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir).unwrap();
        let id = validations(&dirs)[0].id;
        assert!(store.revoke_validation(id).unwrap());
        PersonaHost::start(&dirs, None, &engine)
            .unwrap()
            .close()
            .await;
        let all = validations(&dirs);
        assert_eq!(all.len(), COORDINATOR_SKILLS.len());
        assert!(
            all.iter()
                .find(|v| v.id == id)
                .unwrap()
                .revoked_at
                .is_some()
        );
    }
}
