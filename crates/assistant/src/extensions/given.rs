//! The files the owner gives an extension, dropped on its page or in a conversation.

use super::*;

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

    /// `with`, each file named by its token or by its path in the conversation replaced by it.
    pub(super) fn given_files(
        &self,
        inputs: &[rules::Input],
        with: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let mut with = with.clone();
        for input in inputs.iter().filter(|input| input.kind == Kind::File) {
            let Some(value) = with.get_mut(&input.name) else {
                continue;
            };
            if let Some(token) = value.as_str() {
                let all = self.given.lock().unwrap_or_else(PoisonError::into_inner);
                let file = all.iter().find(|(known, _)| known == token);
                *value = file
                    .map(|(_, file)| file.clone())
                    .ok_or("le fichier n’est plus là ; déposez-le de nouveau")?;
            } else if let Some(path) = value.get("path").and_then(Value::as_str) {
                *value = self.given_path(path)?;
            }
        }
        Ok(with)
    }

    /// A file he gave in a conversation, by the path its message names, inside the Coordinator's
    /// folder.
    pub(super) fn given_path(&self, path: &str) -> Result<Value, String> {
        let core = self.core()?;
        let root = core
            .roots
            .get(&crate::personas::Persona::Coordinator)
            .ok_or("the Coordinator has no folder")?;
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        let full = root
            .join(path)
            .canonicalize()
            .map_err(|_| format!("no file {path} in the conversation's folder"))?;
        if !full.starts_with(&root) {
            return Err(format!("{path} is outside the conversation's folder"));
        }
        let name = full
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("fichier")
            .to_owned();
        given(&name, &fs::read(&full).map_err(|error| error.to_string())?)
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
