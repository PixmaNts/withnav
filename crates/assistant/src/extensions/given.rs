//! The files the owner gives an extension: dropped on its page, or attached to a conversation. A
//! text reaches the program as it is; anything else as a name, a size, a type and a reference that
//! only a tool can be handed ([`super::handover`]). A program receives one only from a reference Bosco issued when it came: a token for a drop, the
//! path written in the message for an attachment. What a model types is never one, whatever its
//! shape, nor is a file a persona wrote in the same folder: a budget made of invented lines passed
//! for the owner's own statements (review of 2026-12-23).

use std::collections::BTreeMap;
use std::sync::Arc;

use super::handover::{HANDLE, Held};
use super::*;

/// The attachments Bosco received, beside the data they feed: the path in the message and
/// the digest of what came. The folder is not in it: a restored home has another.
const RECEIVED: &str = "received-files.json";
/// One owner's years of attachments; the oldest names go first.
const REMEMBERED: usize = 5_000;

static WRITING: Mutex<()> = Mutex::new(());

/// The bytes of the dropped files kept until a button reads them, all together.
const WAITING_BYTES: usize = 40_000_000;

pub(super) const GONE: &str = "le fichier n’est plus là ; déposez-le de nouveau";

/// A file as it came: what the program receives, and for one that is no text what a tool is
/// handed.
#[derive(Clone)]
pub(super) struct Given {
    pub value: Value,
    pub held: Option<Held>,
    /// Its bytes as received, text or not.
    pub size: usize,
}

fn all(dirs: &AssistantDirs) -> BTreeMap<String, String> {
    fs::read(dirs.data_dir.join(RECEIVED))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// Remembers that the owner attached the file at `root`/`path`, with these bytes. The path of an
/// attachment starts with its day, so the names sort by age.
pub(crate) fn received(
    dirs: &AssistantDirs,
    root: &Path,
    path: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    let _one = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut known = all(dirs);
    known.retain(|path, _| root.join(path).is_file());
    while known.len() >= REMEMBERED {
        known.pop_first();
    }
    known.insert(path.to_owned(), digest(bytes));
    let to = dirs.data_dir.join(RECEIVED);
    let staged = to.with_extension("new");
    fs::write(&staged, serde_json::to_vec(&known)?)?;
    fs::rename(&staged, &to)
}

/// The inputs with their files in, the files that are no text, and the tokens of the drops read.
type Read = (Map<String, Value>, Vec<Held>, Vec<String>);

/// Who gives the inputs of a call, and so what may name a file in them.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Giver {
    /// The page: the token of a file dropped on it.
    Page,
    /// The Coordinator: the path of a file the owner attached to a conversation.
    Conversation,
}

impl Extensions {
    /// Keeps a dropped file until a button reads it; its token.
    pub fn drop_file(&self, name: &str, body: &[u8]) -> Result<String, String> {
        let file = given(name, body)?;
        let token = token();
        let mut all = self.given.lock().unwrap_or_else(PoisonError::into_inner);
        while all.len() >= GIVEN
            || !all.is_empty()
                && all.iter().map(|(_, had)| had.size).sum::<usize>() + file.size > WAITING_BYTES
        {
            all.remove(0);
        }
        all.push((token.clone(), file));
        Ok(token)
    }

    /// `with`, each reference to a file replaced by the file; a drop read stays until
    /// [`Self::take_given`]. `takes` says whether the extension declares a tool that receives
    /// files.
    pub(super) fn given_files(
        &self,
        inputs: &[rules::Input],
        with: &Map<String, Value>,
        from: Giver,
        takes: bool,
    ) -> Result<Read, String> {
        let mut with = with.clone();
        let mut held = Vec::new();
        let mut tokens = Vec::new();
        // The files of one call, texts included: each is held whole while it runs.
        let mut size = 0;
        for input in inputs.iter().filter(|input| input.kind == Kind::File) {
            let Some(value) = with.get_mut(&input.name).filter(|value| !value.is_null()) else {
                continue;
            };
            let file = match from {
                Giver::Page => {
                    let token = value.as_str().unwrap_or_default();
                    let all = self.given.lock().unwrap_or_else(PoisonError::into_inner);
                    let kept = all.iter().find(|(known, _)| known == token);
                    let file = kept.ok_or(GONE)?.1.clone();
                    tokens.push(token.to_owned());
                    file
                }
                Giver::Conversation => {
                    let path = value
                        .as_object()
                        .filter(|object| object.len() == 1)
                        .and_then(|object| object.get("path")?.as_str());
                    let path = path.ok_or_else(|| {
                        format!(
                            "{}: a file is one the owner gave, named by its path: {{\"path\": \"pieces-jointes/…\"}}. Text you type is not a file: ask him for it, or make an input of type \"text\"",
                            input.name
                        )
                    })?;
                    self.given_path(path)?
                }
            };
            if let Some(file) = &file.held
                && !takes
            {
                return Err(format!(
                    "« {} » n’est pas un texte et cette extension n’a aucun outil déclaré pour le lire. Demandez au Coordinateur d’en prévoir un qui lise ce type de fichier.",
                    file.name
                ));
            }
            size += file.size;
            if size > MAX_BINARY {
                return Err("Les fichiers d’un même appel dépassent 10 Mo ensemble.".to_owned());
            }
            *value = file.value;
            held.extend(file.held);
        }
        Ok((with, held, tokens))
    }

    /// Takes the dropped files a call is about to run with: a token serves once, all or none.
    pub(super) fn take_given(&self, tokens: &[String]) -> Result<(), String> {
        let mut all = self.given.lock().unwrap_or_else(PoisonError::into_inner);
        if !tokens
            .iter()
            .all(|token| all.iter().any(|(known, _)| known == token))
        {
            return Err(GONE.to_owned());
        }
        all.retain(|(known, _)| !tokens.contains(known));
        Ok(())
    }

    /// A file he attached to a conversation, by the path its message names: the bytes Bosco
    /// received, or a refusal.
    pub(super) fn given_path(&self, path: &str) -> Result<Given, String> {
        let known = all(&self.dirs);
        let sha256 = known.get(path).ok_or_else(|| {
            format!(
                "Bosco received no file {path} from the owner; those he gave are in extension_sources. Ask him to attach it again"
            )
        })?;
        let body =
            fs::read(self.folder()?.join(path)).map_err(|error| format!("{path}: {error}"))?;
        if digest(&body) != *sha256 {
            return Err(format!(
                "{path} is no longer the file the owner gave: something wrote to it since. Ask him to attach it again"
            ));
        }
        given(path.rsplit('/').next().unwrap_or("fichier"), &body)
    }

    /// The files he attached to his conversations and that are still there, newest last.
    pub(super) fn attached(&self) -> Vec<String> {
        let Ok(folder) = self.folder() else {
            return Vec::new();
        };
        all(&self.dirs)
            .into_keys()
            .filter(|path| folder.join(path).is_file())
            .collect()
    }

    /// The Coordinator's folder, where the attachments of his conversations are.
    fn folder(&self) -> Result<&Path, String> {
        let folder = self.folder.get().map(PathBuf::as_path);
        folder.ok_or_else(|| "the Coordinator has no folder".to_owned())
    }
}

/// A file as a program receives it: its name and its text, or for one that is no text its name,
/// size, type and a new reference.
pub(super) fn given(name: &str, body: &[u8]) -> Result<Given, String> {
    if let Some(text) = text(body) {
        if body.len() > MAX_GIVEN {
            return Err(format!("« {name} » dépasse 3 Mio."));
        }
        return Ok(Given {
            value: json!({"name": name, "text": text}),
            held: None,
            size: body.len(),
        });
    }
    if body.len() > MAX_BINARY {
        return Err(format!("« {name} » dépasse 10 Mo."));
    }
    let handle = format!("{HANDLE}{}", token());
    Ok(Given {
        value: json!({"name": name, "size": body.len(), "type": media_type(name, body), "ref": handle}),
        held: Some(Held {
            handle,
            name: name.to_owned(),
            bytes: Arc::from(body),
        }),
        size: body.len(),
    })
}

/// The file read as text, when the whole of it is one: UTF-8, or the Windows-1252 of a French
/// bank's CSV, with no control character but tabs and line ends. Its first kilobytes alone let a
/// binary pass for a statement (review of 2026-12-23).
fn text(body: &[u8]) -> Option<String> {
    if body.starts_with(b"%PDF") || body.len() > MAX_BINARY {
        return None;
    }
    let text = reach::letters(body);
    // The last five stand for bytes Windows-1252 leaves undefined.
    let binary = |c: char| {
        c.is_ascii_control() && !matches!(c, '\t' | '\r' | '\n')
            || matches!(c, '\u{81}' | '\u{8d}' | '\u{8f}' | '\u{90}' | '\u{9d}')
    };
    (!text.contains(binary)).then_some(text)
}

/// The type of a file that is no text: from its first bytes when they tell, else from the end of
/// its name. A hint for the program; no format is read here.
pub(super) fn media_type(name: &str, body: &[u8]) -> &'static str {
    let starts = [
        (&b"%PDF"[..], "application/pdf"),
        (b"\x89PNG", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
    ];
    if let Some((_, known)) = starts.iter().find(|(start, _)| body.starts_with(start)) {
        return known;
    }
    let end = name
        .rsplit_once('.')
        .map(|(_, end)| end.to_ascii_lowercase());
    match end.as_deref() {
        Some("pdf") => "application/pdf",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("xls") => "application/vnd.ms-excel",
        Some("ods") => "application/vnd.oasis.opendocument.spreadsheet",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}
