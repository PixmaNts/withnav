use super::*;

const TEXT: &str = "---\ndescription: d\n---\nrole\n";

/// A home whose personas' folders are where the assistant puts them, with `definitions` beside
/// the built-in ones.
struct Home {
    root: tempfile::TempDir,
    dirs: AssistantDirs,
}

impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(root.path()).unwrap();
        let dirs = AssistantDirs::under(&base.join("home")).unwrap();
        dirs.create().unwrap();
        std::fs::create_dir_all(dirs.persona_roots.join("notes/sub")).unwrap();
        std::fs::write(dirs.persona_roots.join("notes/sub/a.txt"), "abc").unwrap();
        std::fs::write(dirs.personas_dir.join("notes.md"), TEXT).unwrap();
        Self { root, dirs }
    }

    fn base(&self) -> PathBuf {
        std::fs::canonicalize(self.root.path()).unwrap()
    }

    fn own(&self) -> PathBuf {
        self.dirs.persona_roots.join("notes")
    }

    /// Whether the folder of `notes` may be erased, `roots` being the folders its definitions
    /// name and `in_use` those of others.
    fn check(&self, roots: &[PathBuf], in_use: &[PathBuf]) -> Result<Option<Folder>, Kept> {
        let roster = Roster::load(&self.dirs.personas_dir).unwrap();
        own_folder(
            &Surroundings {
                dirs: &self.dirs,
                roster: &roster,
                in_use: in_use.to_vec(),
                withnav: &[self.base().join("withnav")],
                boundary: Some(&self.base()),
            },
            &Persona::custom("notes").unwrap(),
            roots,
        )
    }

    fn kept(&self, roots: &[PathBuf], in_use: &[PathBuf]) -> String {
        let kept = self
            .check(roots, in_use)
            .expect_err("the folder must be kept");
        assert_eq!(kept.path, self.own());
        assert!(!kept.detail.is_empty());
        kept.code
    }
}

// Given a persona's own folder, plain
// When it is looked at, also when its definition names exactly that folder, or another one apart
// Then it may be erased, counted without following a link; a missing folder is nothing to erase
#[test]
fn a_personas_own_plain_folder_may_be_erased() {
    let home = Home::new();
    for roots in [vec![], vec![home.own()], vec![home.base().join("project")]] {
        let found = home.check(&roots, &[]).unwrap().unwrap();
        assert_eq!(found.path, home.own());
        assert_eq!((found.files, found.bytes, found.links), (1, 3, 0));
    }
    std::fs::remove_dir_all(home.own()).unwrap();
    assert_eq!(home.check(&[], &[]), Ok(None));
}

// Given the folder, or the folder that holds every persona's, replaced by a symbolic link
// When it is looked at
// Then it is kept
#[cfg(unix)]
#[test]
fn a_linked_folder_is_kept() {
    use std::os::unix::fs::symlink;
    let home = Home::new();
    let project = home.base().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::remove_dir_all(home.own()).unwrap();
    symlink(&project, home.own()).unwrap();
    assert_eq!(home.kept(&[], &[]), "link");

    let home = Home::new();
    let moved = home.base().join("moved");
    std::fs::rename(&home.dirs.persona_roots, &moved).unwrap();
    symlink(&moved, &home.dirs.persona_roots).unwrap();
    assert_eq!(home.kept(&[], &[]), "link");
}

// Given an assistant.json that moves the personas' folders, one that does not, and one unreadable
// When the folder is looked at
// Then it is kept when the owner chose the place, or when that is unknown
#[test]
fn a_folder_in_a_place_the_owner_chose_is_kept() {
    let home = Home::new();
    let settings = home.dirs.config_dir.join(crate::dirs::SETTINGS_FILE);
    let moved = serde_json::json!({"persona_roots": home.dirs.persona_roots});
    std::fs::write(&settings, moved.to_string()).unwrap();
    assert_eq!(home.kept(&[], &[]), "moved");
    std::fs::write(&settings, "{").unwrap();
    assert_eq!(home.kept(&[], &[]), "unreadable");
    std::fs::write(&settings, r#"{"auto_tasks": {"total": 2}}"#).unwrap();
    assert!(home.check(&[], &[]).unwrap().is_some());
}

// Given a working folder the owner chose inside the persona's own or around it, another persona
//   working inside it or in it, a folder another deletion left there, and a Git checkout there
// When the folder is looked at
// Then it is kept each time
#[test]
fn a_folder_something_else_uses_is_kept() {
    let home = Home::new();
    for root in [home.own().join("sub"), home.dirs.persona_roots.clone()] {
        assert_eq!(home.kept(&[root], &[]), "overlap");
    }
    for used in [
        home.own(),
        home.own().join("sub"),
        home.dirs.persona_roots.clone(),
    ] {
        assert_eq!(home.kept(&[], &[used]), "overlap");
    }
    let other = home.dirs.personas_dir.join("other.md");
    std::fs::write(
        &other,
        format!(
            "---\ndescription: d\nroot: {}\n---\nrole\n",
            home.own().join("sub").display()
        ),
    )
    .unwrap();
    assert_eq!(home.kept(&[], &[]), "overlap");
    std::fs::remove_file(other).unwrap();
    for git in [home.own().join(".git"), home.own().join("sub/.git")] {
        std::fs::write(&git, "gitdir: elsewhere").unwrap();
        assert_eq!(home.kept(&[], &[]), "overlap");
        std::fs::remove_file(git).unwrap();
    }
    assert!(home.check(&[], &[]).unwrap().is_some());
}

// Given a folder a part of which cannot be read
// When it is looked at
// Then it is kept: what is in it cannot be shown to the owner
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_read_whole_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    let sub = home.own().join("sub");
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
    let found = home.check(&[], &[]);
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(found.unwrap_err().code, "unreadable");
}

// Given markers for the Coordinator, for ids that cannot name a persona, and for Budget
// When the definitions are loaded and the markers read
// Then only Budget is deleted: no file name reaches outside, and the Coordinator always runs
#[test]
fn only_a_persona_that_may_be_deleted_has_a_marker() {
    let home = Home::new();
    let text = r#"{"stage":"erased","folder":null,"root":null}"#;
    for name in ["coordinator", "budget", "Not A Persona", "...", "build"] {
        std::fs::write(home.dirs.personas_dir.join(format!("{name}.deleted")), text).unwrap();
    }
    let found: Vec<String> = markers(&home.dirs.personas_dir)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(found, ["budget"]);
    let roster = Roster::load(&home.dirs.personas_dir).unwrap();
    let ids: Vec<&str> = roster.personas().map(Persona::id).collect();
    assert_eq!(ids, ["coordinator", "ops", "shopper", "notes"]);
}
