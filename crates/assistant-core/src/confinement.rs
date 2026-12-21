//! Where a persona's file tools may act, over paths the host has already resolved: its working
//! root, the protected folders no file tool may touch, and the skill-discovery folders no file
//! tool may write. Every comparison is by whole path components, never by text prefix, so
//! `/a/bc` is not inside `/a/b`. The host gives these functions comparison keys (on Windows,
//! case folded and without the verbatim prefix), never raw spellings to compare.

use std::path::{Component, Path, PathBuf};

/// Folder names the agent harness reads skills and agent instructions from: a write into one
/// would hand the persona's next session instructions nobody vetted.
pub const DISCOVERY_FOLDERS: [&str; 4] = [".agents", ".claude", ".opencode", ".skills"];

/// Whether `path` is `dir` or lies below it.
pub fn within(path: &Path, dir: &Path) -> bool {
    path.starts_with(dir)
}

/// Whether `target` is the persona's `root` or lies below it.
pub fn confined(target: &Path, root: &Path) -> bool {
    within(target, root)
}

/// The protected folder `path` is, or lies inside of, if any.
pub fn protected_by<'a>(path: &Path, protected: &'a [PathBuf]) -> Option<&'a Path> {
    protected
        .iter()
        .find(|dir| within(path, dir))
        .map(PathBuf::as_path)
}

/// The protected folder a search from `root` would start in or walk into, if any.
pub fn search_reaches<'a>(root: &Path, protected: &'a [PathBuf]) -> Option<&'a Path> {
    protected
        .iter()
        .find(|dir| within(root, dir) || within(dir, root))
        .map(PathBuf::as_path)
}

/// Whether `path` has a component named as one of [`DISCOVERY_FOLDERS`], in any case: a file
/// system that folds case reads `.Agents` as `.agents`.
pub fn names_discovery_folder(path: &Path) -> bool {
    path.components().any(|part| match part {
        Component::Normal(name) => DISCOVERY_FOLDERS
            .iter()
            .any(|folder| name.to_string_lossy().eq_ignore_ascii_case(folder)),
        _ => false,
    })
}

/// `path` with `.` dropped and each `..` removing the component before it, without looking at
/// the file system: the spelling a reader sees, which a link may contradict. A `..` at the root
/// stays at the root.
pub fn normalized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push(part);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Whether a glob pattern could match outside the folder it searches: an absolute pattern or
/// one with a `..` component.
pub fn pattern_escapes(pattern: &str) -> bool {
    let path = Path::new(pattern);
    path.has_root()
        || pattern.starts_with('~')
        || path.components().any(|part| part == Component::ParentDir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containment_is_by_whole_components() {
        let root = Path::new("/home/o/.assistant/budget");
        assert!(confined(Path::new("/home/o/.assistant/budget"), root));
        assert!(confined(Path::new("/home/o/.assistant/budget/n.md"), root));
        assert!(!confined(
            Path::new("/home/o/.assistant/budgets/n.md"),
            root
        ));
        assert!(!confined(Path::new("/home/o/.assistant"), root));
    }

    #[test]
    fn a_protected_folder_is_found_inside_and_around_a_search() {
        let protected = [PathBuf::from("/c/assistant"), PathBuf::from("/d/assistant")];
        assert_eq!(
            protected_by(Path::new("/c/assistant/config.json"), &protected),
            Some(Path::new("/c/assistant"))
        );
        assert_eq!(protected_by(Path::new("/c/assistant2/x"), &protected), None);
        assert_eq!(
            search_reaches(Path::new("/c"), &protected),
            Some(Path::new("/c/assistant"))
        );
        assert_eq!(
            search_reaches(Path::new("/d/assistant/personas"), &protected),
            Some(Path::new("/d/assistant"))
        );
        assert_eq!(search_reaches(Path::new("/e"), &protected), None);
    }

    #[test]
    fn discovery_folders_are_named_components_only() {
        assert!(names_discovery_folder(Path::new(
            "/r/.agents/skills/x/SKILL.md"
        )));
        assert!(names_discovery_folder(Path::new("/r/.claude")));
        assert!(names_discovery_folder(Path::new("/r/.Agents/x.md")));
        assert!(!names_discovery_folder(Path::new("/r/agents/x.md")));
        assert!(!names_discovery_folder(Path::new("/r/.agents.md")));
    }

    #[test]
    fn normalization_is_lexical() {
        assert_eq!(
            normalized(Path::new("/r/a/../../c/./x")),
            PathBuf::from("/c/x")
        );
        assert_eq!(normalized(Path::new("/../x")), PathBuf::from("/x"));
    }

    #[test]
    fn escaping_patterns_are_recognized() {
        for bad in ["../**", "a/../../x", "/etc/*", "~/x"] {
            assert!(pattern_escapes(bad), "{bad}");
        }
        for good in ["**/*.md", "notes/*.txt", "a..b"] {
            assert!(!pattern_escapes(good), "{good}");
        }
    }
}
