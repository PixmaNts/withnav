//! A file that is no text, handed to a tool: Bosco learns no format, it only carries the file to
//! an MCP tool the owner chose (his decision of 2026-12-23). The program holds a reference that
//! means something in its own call alone; the bytes go from Bosco to the tool, as base64 or, for
//! a server Bosco starts itself, as the path of a private copy that ends with the call.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use assistant_n1_worker::call::Raise;
use base64::Engine as _;
use serde_json::{Map, Value};
use withnav_harness::mcp::DirectOutcome;

use super::MAX_BINARY;
use super::real::{answered, tool_words};

/// How every reference begins.
pub(super) const HANDLE: &str = "bosco-file:";
/// The most files one call of a tool is handed; a file named twice counts twice.
const HANDLES: usize = 4;
/// The folder of the temporary copies, in the data directory. A backup leaves it out.
pub(crate) const COPIES: &str = "extension-handover";

/// One file of one call.
#[derive(Clone)]
pub(super) struct Held {
    pub handle: String,
    pub name: String,
    pub bytes: Arc<[u8]>,
}

/// `{"file": <reference>, "as": <form>}`: where a program puts a file among a tool's arguments.
fn marked(value: &Value) -> Option<(&str, &str)> {
    let object = value.as_object().filter(|object| object.len() == 2)?;
    let file = object.get("file")?.as_str()?;
    let form = object.get("as")?.as_str()?;
    file.starts_with(HANDLE).then_some((file, form))
}

/// The arguments as they leave: a reference stays only where it hands the file over, and is the
/// file's name anywhere else.
pub(super) fn outgoing(
    args: Map<String, Value>,
    issued: &[(String, String)],
) -> Map<String, Value> {
    args.into_iter()
        .map(|(name, value)| match marked(&value) {
            Some(_) => (named(name, issued), value),
            None => (named(name, issued), scrub(value, issued)),
        })
        .collect()
}

/// Whether these arguments hand a file over.
pub(super) fn holds(args: &Map<String, Value>) -> bool {
    args.values().any(|value| marked(value).is_some())
}

/// Whether one of them is the file as the program received it, rather than what hands it over.
pub(super) fn whole(args: &Map<String, Value>) -> bool {
    args.values().any(|value| {
        value["ref"]
            .as_str()
            .is_some_and(|handle| handle.starts_with(HANDLE))
    })
}

/// The question the owner answers before the trials of a draft hand his files to a tool: Bosco's
/// sentence, that the Coordinator copies into its request and cannot reword.
pub(super) fn question(id: &str, name: &str) -> String {
    format!(
        "Les fichiers que vous donnez, et les données que cette extension garde, pourront être confiés à {} pendant les essais de l’extension « {id} ».",
        tool_words(name)
    )
}

fn sentence(name: &str, rest: &str) -> String {
    // « L’outil … » at the start of a sentence.
    format!("{} {rest}", tool_words(name).replacen('l', "L", 1))
}

pub(super) fn silent(name: &str) -> String {
    sentence(name, "n’a pas répondu : le fichier n’a pas été lu.")
}

/// A private copy of a file, erased when this is dropped, whatever ended the call.
pub(super) struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!(%error, "a copy made for a tool was not erased");
        }
    }
}

/// The data directories whose old copies could not be erased: no path is given there meanwhile.
static UNSOUND: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Erases the folder of copies. A link in its place is never followed: what it leads to is not
/// Bosco's to erase or to write in.
fn sweep(data: &Path) -> Result<(), String> {
    let root = data.join(COPIES);
    sound(&root)?;
    match std::fs::remove_dir_all(&root) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!(
            "d’anciennes copies n’ont pas pu être effacées : {error}"
        )),
        _ => Ok(()),
    }
}

fn sound(root: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(root) {
        Ok(found) if found.is_symlink() => {
            Err("le dossier des copies temporaires est un lien".to_owned())
        }
        _ => Ok(()),
    }
}

/// The copies a stop in the middle of a call left. What fails is tried again before the next path
/// is given.
pub(super) fn forget_copies(data: &Path) {
    if let Err(why) = sweep(data) {
        tracing::warn!(
            why,
            "the copies made for tools were not erased at the start"
        );
        let mut unsound = UNSOUND.lock().unwrap_or_else(PoisonError::into_inner);
        unsound.insert(data.to_owned());
    }
}

fn ready(data: &Path) -> Result<(), String> {
    let mut unsound = UNSOUND.lock().unwrap_or_else(PoisonError::into_inner);
    if unsound.contains(data) {
        sweep(data)?;
        unsound.remove(data);
    }
    sound(&data.join(COPIES))
}

fn copied(data: &Path, held: &Held) -> std::io::Result<(Temp, PathBuf)> {
    ready(data).map_err(std::io::Error::other)?;
    let folder = data.join(COPIES).join(super::token());
    crate::dirs::create_private(&folder).map_err(std::io::Error::other)?;
    let temp = Temp(folder.clone());
    // Tools tell a format by the end of the name; nothing else of it may shape the path.
    let name: String = held
        .name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || ".-_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let name = name.trim_start_matches('.');
    let tail = name.floor_char_boundary(name.len().saturating_sub(100));
    let tail = name.ceil_char_boundary(tail);
    let path = folder.join(if name.is_empty() {
        "fichier"
    } else {
        &name[tail..]
    });
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&path)?.write_all(&held.bytes)?;
    Ok((temp, path))
}

/// Puts in `args`, where each was asked, the content or a path of the files of this call. The
/// copies last as long as what is returned.
pub(super) fn substitute(
    data: &Path,
    local: bool,
    name: &str,
    args: &mut Map<String, Value>,
    files: &[Held],
) -> Result<Vec<Temp>, (Raise, String)> {
    // Counted before anything is written out: one reference repeated in a hundred arguments made
    // 1.3 GB of one 10 MB file (review of 2026-12-23).
    let (count, bytes) =
        args.values()
            .filter_map(marked)
            .fold((0, 0), |(count, bytes), (handle, _)| {
                let held = files.iter().find(|held| held.handle == handle);
                (count + 1, bytes + held.map_or(0, |held| held.bytes.len()))
            });
    if count > HANDLES || bytes > MAX_BINARY {
        return Err((
            Raise::Value,
            sentence(
                name,
                "ne reçoit pas plus de quatre fichiers ni plus de 10 Mo par appel : rien ne lui a été envoyé.",
            ),
        ));
    }
    let mut copies = Vec::new();
    for value in args.values_mut() {
        let Some((handle, form)) = marked(value) else {
            continue;
        };
        let held = files.iter().find(|held| held.handle == handle).ok_or((
            Raise::Permission,
            "nothing was sent: this reference is not a file of this call; it cannot be kept for another"
                .to_owned(),
        ))?;
        *value = match form {
            "base64" => base64::engine::general_purpose::STANDARD
                .encode(&held.bytes)
                .into(),
            "path" if local => {
                let (temp, path) = copied(data, held).map_err(|error| {
                    (
                        Raise::Os,
                        format!("la copie du fichier n’a pas pu être écrite ({error})"),
                    )
                })?;
                copies.push(temp);
                path.to_string_lossy().into_owned().into()
            }
            "path" => {
                return Err((
                    Raise::Permission,
                    sentence(
                        name,
                        "est joint par le réseau : Bosco ne lui donne que le contenu du fichier, jamais un chemin.",
                    ),
                ));
            }
            _ => {
                return Err((Raise::Type, "\"as\" is \"base64\" or \"path\"".to_owned()));
            }
        };
    }
    Ok(copies)
}

/// What a tool that was handed a file answered. A text Bosco had to cut, or a structured answer it
/// had to leave out, is refused: a statement read only in part would pass for the whole one.
pub(super) fn read(name: &str, answer: DirectOutcome) -> Result<String, (Raise, String)> {
    match answer {
        DirectOutcome::Answered { is_error: true, .. } => Err((
            Raise::Os,
            sentence(
                name,
                "a répondu par une erreur : il n’a pas su lire ce fichier.",
            ),
        )),
        DirectOutcome::Answered {
            structured: None,
            ref text,
            ref omitted,
            ..
        } if omitted.is_some() || text.as_ref().is_some_and(|text| text.cut) => Err((
            Raise::Value,
            sentence(
                name,
                "a rendu plus de texte que Bosco n’en reçoit : donnez un fichier plus court.",
            ),
        )),
        DirectOutcome::Rejected(code) => Err((
            Raise::Os,
            sentence(
                name,
                &format!("a refusé la demande ({code}) : le fichier n’a pas été lu."),
            ),
        )),
        DirectOutcome::NotSent | DirectOutcome::Unknown(_) => Err((Raise::Timeout, silent(name))),
        answer => answered(name, answer),
    }
}

/// The references Bosco issued for the files of a call whose arguments are `args`, each with the
/// file's name. Text that only looks like one is the program's own and stays.
pub(super) fn issued(args: &Value) -> Vec<(String, String)> {
    let files = args.as_object().into_iter().flat_map(Map::values);
    files
        .filter_map(|file| {
            let handle = file["ref"].as_str().filter(|it| it.starts_with(HANDLE))?;
            Some((handle.to_owned(), file["name"].as_str()?.to_owned()))
        })
        .collect()
}

/// `text` with the file's name where one of these references stood.
pub(super) fn named(mut text: String, issued: &[(String, String)]) -> String {
    for (handle, name) in issued {
        if text.contains(handle) {
            text = text.replace(handle, name);
        }
    }
    text
}

/// [`named`] through a whole value, keys included: what a button returned is kept with its call,
/// which holds neither content nor reference.
pub(super) fn scrub(value: Value, issued: &[(String, String)]) -> Value {
    if issued.is_empty() {
        return value;
    }
    match value {
        Value::String(text) => named(text, issued).into(),
        Value::Array(items) => items.into_iter().map(|item| scrub(item, issued)).collect(),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (named(key, issued), scrub(value, issued)))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn held(handle: &str) -> Held {
        Held {
            handle: handle.to_owned(),
            name: "releve.pdf".to_owned(),
            bytes: Arc::from(&b"%PDF"[..]),
        }
    }

    #[cfg(unix)]
    fn by_path(data: &Path) -> Result<Vec<Temp>, (Raise, String)> {
        let mut args = Map::new();
        args.insert(
            "p".to_owned(),
            serde_json::json!({"file": "bosco-file:a", "as": "path"}),
        );
        substitute(data, true, "docs__read", &mut args, &[held("bosco-file:a")])
    }

    // Given a folder of copies that is a link, then old copies that cannot be erased
    // When Bosco starts and a path is asked for, and again once they can be
    // Then nothing is written through the link nor handed over meanwhile, and then it is
    #[cfg(unix)]
    #[test]
    fn no_path_is_given_while_the_folder_of_copies_is_not_sound() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("mine"), "x").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), data.path().join(COPIES)).unwrap();
        forget_copies(data.path());
        let why = by_path(data.path()).err().unwrap().1;
        assert!(why.contains("est un lien"), "{why}");
        assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 1);

        std::fs::remove_file(data.path().join(COPIES)).unwrap();
        let stuck = data.path().join(COPIES).join("stuck");
        std::fs::create_dir_all(&stuck).unwrap();
        std::fs::write(stuck.join("old.pdf"), "x").unwrap();
        let mode = |mode| {
            std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o500);
        forget_copies(data.path());
        let why = by_path(data.path()).err().unwrap().1;
        assert!(why.contains("n’ont pas pu être effacées"), "{why}");
        mode(0o700);
        assert!(by_path(data.path()).is_ok());
        assert!(!stuck.exists());
    }

    // Given answers whose structured content Bosco left out, with and without a text beside it
    // When each is read
    // Then each is refused as too long, never taken for the whole answer
    #[test]
    fn an_answer_left_out_in_part_is_refused() {
        for text in [
            None,
            Some(withnav_harness::mcp::DirectText {
                text: "début".to_owned(),
                cut: false,
            }),
        ] {
            let answer = DirectOutcome::Answered {
                structured: None,
                text,
                is_error: false,
                omitted: Some("[structured content omitted]".to_owned()),
            };
            let why = read("docs__read", answer).unwrap_err().1;
            assert!(why.contains("plus de texte que Bosco n’en reçoit"), "{why}");
        }
    }

    // Given arguments that hold the reference in a name, in a value and where the file goes
    // When they leave
    // Then it stays only where the file is handed over
    #[test]
    fn a_reference_leaves_only_where_the_file_goes() {
        let issued = [("bosco-file:01ab".to_owned(), "a.pdf".to_owned())];
        let file = serde_json::json!({"file": "bosco-file:01ab", "as": "base64"});
        let args =
            serde_json::json!({"bosco-file:01ab": "x", "note": "de bosco-file:01ab", "data": file});
        let left = outgoing(args.as_object().unwrap().clone(), &issued);
        assert_eq!(
            Value::Object(left),
            serde_json::json!({"a.pdf": "x", "note": "de a.pdf", "data": file})
        );
    }

    // Given a result holding the reference of this call, in a value and a key, and a text that only
    //   looks like a reference
    // When it is cleaned
    // Then the issued one becomes the file's name and the other stays
    #[test]
    fn only_the_references_of_the_call_are_replaced() {
        let args =
            serde_json::json!({"file": {"name": "a.pdf", "size": 4, "ref": "bosco-file:01ab"}});
        let issued = issued(&args);
        let value = serde_json::json!({"bosco-file:01ab": ["x bosco-file:01ab"], "n": "bosco-file:invoice42"});
        assert_eq!(
            scrub(value.clone(), &issued),
            serde_json::json!({"a.pdf": ["x a.pdf"], "n": "bosco-file:invoice42"})
        );
        assert_eq!(
            scrub(value.clone(), &super::issued(&serde_json::json!({}))),
            value
        );
    }
}
