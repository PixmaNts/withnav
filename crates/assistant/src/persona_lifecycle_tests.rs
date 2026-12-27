use super::*;

// Given a persona's own folder, then a working folder the owner chose around it or inside it,
//   another persona working in it, a Git checkout in it, and a bosco.json that moves the folders
// When the folder is looked at
// Then only the plain one may be erased
#[test]
fn only_a_folder_nothing_else_uses_may_be_erased() {
    let root = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(root.path()).unwrap();
    let dirs = AssistantDirs::under(&base.join("home")).unwrap();
    dirs.create().unwrap();
    let notes = Persona::custom("notes").unwrap();
    let own = dirs.persona_roots.join("notes");
    assert_eq!(own_folder(&dirs, &notes, &[]), Ok(None));
    std::fs::create_dir_all(own.join("sub")).unwrap();
    std::fs::write(own.join("sub/a.txt"), "abc").unwrap();
    let kept =
        |working: &[(Persona, PathBuf)]| own_folder(&dirs, &notes, working).map_err(|k| k.code);

    for working in [
        vec![(notes.clone(), own.clone())],
        vec![(notes.clone(), base.join("project"))],
    ] {
        let found = kept(&working).unwrap().unwrap();
        assert_eq!((found.files, found.bytes, found.links), (1, 3, 0));
    }
    for working in [
        (notes.clone(), own.join("sub")),
        (notes.clone(), dirs.persona_roots.clone()),
        (Persona::Ops, own.clone()),
        (Persona::Ops, own.join("sub")),
    ] {
        assert_eq!(
            kept(std::slice::from_ref(&working)),
            Err("overlap"),
            "{working:?}"
        );
    }
    std::fs::write(own.join("sub/.git"), "gitdir: elsewhere").unwrap();
    assert_eq!(kept(&[]), Err("overlap"));
    std::fs::remove_file(own.join("sub/.git")).unwrap();
    let moved = serde_json::json!({"persona_roots": dirs.persona_roots});
    std::fs::write(
        dirs.config_dir.join(crate::dirs::SETTINGS_FILE),
        moved.to_string(),
    )
    .unwrap();
    assert_eq!(kept(&[]), Err("moved"));
}

// Given a folder holding a link out of it, and a skills folder reached through a link
// When the folder is erased and the skills swept
// Then nothing is removed through either link
#[cfg(unix)]
#[test]
fn an_erasure_never_follows_a_link() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let (project, own, linked) = (
        root.path().join("project"),
        root.path().join("own"),
        root.path().join("linked"),
    );
    let skill = project.join(".agents/skills/python/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(&skill, SHELL_SKILLS[0].1).unwrap();
    std::fs::create_dir_all(&own).unwrap();
    symlink(&project, own.join("dir")).unwrap();
    symlink(&project, &linked).unwrap();
    std::fs::remove_dir_all(&own).unwrap();
    assert!(
        sweep_skills(&linked, true).unwrap(),
        "a link is the owner's"
    );
    assert!(!is_there(&own));
    assert!(skill.is_file());
}
