use super::*;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn base() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(root.path()).unwrap();
    (root, base)
}

// Given a plain folder, with the mounts unknown, a mount table that is not one, a mount inside it,
//   a mount on it, and mounts elsewhere
// When it is measured
// Then only the last lets it be erased
#[test]
fn a_folder_is_kept_unless_the_mounts_are_known_and_elsewhere() {
    let (_root, base) = base();
    write(&base.join("own/a.txt"), "abc");
    let own = base.join("own");
    assert_eq!(mounts_in(""), None);
    assert_eq!(mounts_in("not a mount table"), None);
    let table = format!(
        "1 0 8:1 / / rw - ext4 a rw\n2 1 8:2 / {}/own/my\\040disk rw - ext4 b rw\n",
        base.display()
    );
    assert_eq!(
        mounts_in(&table).unwrap(),
        [PathBuf::from("/"), own.join("my disk")]
    );
    for mounts in [None, mounts_in(&table), Some(vec![own.clone()])] {
        assert_eq!(measure_among(&own, mounts).unwrap_err().code, "mount");
    }
    let elsewhere = vec![PathBuf::from("/"), base.join("own-other")];
    assert!(measure_among(&own, Some(elsewhere)).is_ok());
}

// Given a folder a file system is mounted in: /proc, itself one
// When it is measured
// Then it is kept
#[cfg(target_os = "linux")]
#[test]
fn a_mounted_folder_is_kept() {
    assert_eq!(measure(Path::new("/proc")).unwrap_err().code, "mount");
}

// Given a measured folder holding links to a folder and a file outside, and a dangling one
// When it is erased
// Then it is gone whole, and what the links point to is not
#[cfg(target_os = "linux")]
#[test]
fn erasing_a_folder_never_follows_a_link() {
    use std::os::unix::fs::symlink;
    let (_root, base) = base();
    let (own, project) = (base.join("own"), base.join("project"));
    write(&project.join("precious.txt"), "precious");
    write(&own.join("sub/deep/a.txt"), "a");
    symlink(&project, own.join("dir")).unwrap();
    symlink(project.join("precious.txt"), own.join("sub/file")).unwrap();
    symlink("nowhere", own.join("sub/dangling")).unwrap();
    let folder = measure(&own).unwrap();
    assert_eq!((folder.files, folder.links), (1, 3));
    erase_tree(&folder).unwrap();
    assert!(!is_there(&own));
    assert_eq!(
        std::fs::read_to_string(project.join("precious.txt")).unwrap(),
        "precious"
    );
}

// Given a folder measured, then replaced by a link to the owner's project, or by another folder
// When it is erased
// Then nothing is
#[cfg(target_os = "linux")]
#[test]
fn a_folder_replaced_after_it_was_measured_is_not_erased() {
    let (_root, base) = base();
    let (own, project) = (base.join("own"), base.join("project"));
    write(&project.join("precious.txt"), "precious");
    write(&own.join("a.txt"), "a");
    let folder = measure(&own).unwrap();
    std::fs::rename(&own, base.join("aside")).unwrap();
    std::os::unix::fs::symlink(&project, &own).unwrap();
    assert!(erase_tree(&folder).unwrap_err().contains("replaced"));
    std::fs::remove_file(&own).unwrap();
    write(&own.join("mine.txt"), "mine");
    assert!(erase_tree(&folder).unwrap_err().contains("replaced"));
    assert!(own.join("mine.txt").is_file() && project.join("precious.txt").is_file());
}

#[cfg(unix)]
fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

// Given a missing path, a file, a folder and a link where a file is expected
// When each is removed
// Then the file alone goes; the folder and the link are reported and left
#[cfg(unix)]
#[test]
fn only_a_regular_file_is_removed() {
    let (_root, base) = base();
    write(&base.join("file"), "a");
    write(&base.join("folder/deep"), "a");
    std::os::unix::fs::symlink(base.join("folder/deep"), base.join("link")).unwrap();
    for (name, kept) in [
        ("missing", false),
        ("file", false),
        ("folder", true),
        ("link", true),
    ] {
        let path = base.join(name);
        assert_eq!(erase_file(&path).unwrap().is_some(), kept, "{name}");
        assert_eq!(is_there(&path), kept, "{name}");
    }
    assert!(base.join("folder/deep").is_file());
}

// Given a skills folder reached through a link
// When it is settled
// Then nothing goes through the link, and it is reported
#[cfg(unix)]
#[test]
fn linked_skills_are_left() {
    let (_root, base) = base();
    let file = base.join("target/.agents/skills/python/SKILL.md");
    write(&file, "s");
    std::os::unix::fs::symlink(base.join("target"), base.join("own")).unwrap();
    let shipped = std::collections::BTreeMap::from([(
        "python".to_owned(),
        crate::persona_editor::digest(b"s"),
    )]);
    let kept = settle_skills(&base.join("own"), &shipped, true).unwrap();
    assert_eq!(kept.unwrap().code, "foreign");
    assert!(file.is_file());
}
