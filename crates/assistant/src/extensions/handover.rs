//! A file that is no text, handed to a tool: Bosco learns no format, it only carries the file to
//! an MCP tool the owner chose (his decision of 2026-12-23). The program holds a reference that
//! means something in its own call alone; the bytes go from Bosco to the tool, as base64 or, for
//! a server Bosco starts itself, as the path of a private copy that ends with the call.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use assistant_n1_worker::call::Raise;
use base64::Engine as _;
use serde_json::{Map, Value};
use withnav_harness::mcp::DirectOutcome;

use super::real::{answered, tool_words};

/// How every reference begins.
pub(super) const HANDLE: &str = "bosco-file:";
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
        "Les fichiers que vous donnez seront confiés à {} pendant les essais de l’extension « {id} ».",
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

/// The copies a stop in the middle of a call left.
pub(super) fn forget_copies(data: &Path) {
    let _ = std::fs::remove_dir_all(data.join(COPIES));
}

fn copied(data: &Path, held: &Held) -> std::io::Result<(Temp, PathBuf)> {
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

/// What a tool that was handed a file answered. A text Bosco had to cut is refused: a statement
/// read only in part would pass for the whole one.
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
            text: Some(ref text),
            ..
        } if text.cut => Err((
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

/// `value` without any reference in it: what a button returned is kept with its call, which holds
/// neither content nor reference.
pub(super) fn scrub(value: Value) -> Value {
    let mut text = value.to_string();
    if !text.contains(HANDLE) {
        return value;
    }
    while let Some(at) = text.find(HANDLE) {
        let after = &text[at + HANDLE.len()..];
        let end = after
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(after.len());
        text.replace_range(at..at + HANDLE.len() + end, "");
    }
    serde_json::from_str(&text).unwrap_or_default()
}
