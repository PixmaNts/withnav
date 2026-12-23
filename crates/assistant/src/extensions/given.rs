//! The files the owner gives an extension: dropped on its page, or attached to a conversation. A
//! program receives one only from a reference Bosco issued when it came: a token for a drop, the
//! path written in the message for an attachment. What a model types is never one, whatever its
//! shape, nor is a file a persona wrote in the same folder: a budget made of invented lines passed
//! for the owner's own statements (review of 2026-12-23).

use std::collections::BTreeMap;

use super::*;

/// The attachments Bosco received, beside the data they feed: the path in the message and
/// the digest of what came. The folder is not in it: a restored home has another.
const RECEIVED: &str = "received-files.json";
/// One owner's years of attachments; the oldest names go first.
const REMEMBERED: usize = 5_000;

static WRITING: Mutex<()> = Mutex::new(());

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

/// Who gives the inputs of a call, and so what may name a file in them.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum From {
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
        if all.len() >= GIVEN {
            all.remove(0);
        }
        all.push((token.clone(), file));
        Ok(token)
    }

    /// `with`, each reference to a file replaced by the file; a token serves once.
    pub(super) fn given_files(
        &self,
        inputs: &[rules::Input],
        with: &Map<String, Value>,
        from: From,
    ) -> Result<Map<String, Value>, String> {
        let mut with = with.clone();
        for input in inputs.iter().filter(|input| input.kind == Kind::File) {
            let Some(value) = with.get_mut(&input.name).filter(|value| !value.is_null()) else {
                continue;
            };
            *value = match from {
                From::Page => {
                    let token = value.as_str().unwrap_or_default();
                    let mut all = self.given.lock().unwrap_or_else(PoisonError::into_inner);
                    let at = all.iter().position(|(known, _)| known == token);
                    let at = at.ok_or("le fichier n’est plus là ; déposez-le de nouveau")?;
                    all.remove(at).1
                }
                From::Conversation => {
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
        }
        Ok(with)
    }

    /// A file he attached to a conversation, by the path its message names: the bytes Bosco
    /// received, or a refusal.
    pub(super) fn given_path(&self, path: &str) -> Result<Value, String> {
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

/// A file as a program receives it: its name and its text.
fn given(name: &str, body: &[u8]) -> Result<Value, String> {
    if body.starts_with(b"%PDF") {
        return Err(format!(
            "« {name} » est un PDF : Bosco ne sait pas encore en lire le texte. Donnez plutôt le CSV du même relevé, que la banque propose à côté."
        ));
    }
    if body.len() > MAX_GIVEN {
        return Err(format!("« {name} » dépasse 3 Mio."));
    }
    if body.iter().take(4_096).any(|byte| *byte == 0) {
        return Err(format!("« {name} » n’est ni du texte ni un CSV."));
    }
    Ok(json!({"name": name, "text": reach::letters(body)}))
}
