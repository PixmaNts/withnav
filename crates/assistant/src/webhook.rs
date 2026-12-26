//! `bosco webhook provision`: the offline provisioning of the home's webhook source.
//!
//! The command opens engine.db, so it is refused while `serve` holds the home (the engine's
//! writer lock). It mints a 256-bit token, writes it to a new private file the administrator
//! names, outside the assistant's folders, every persona's root and any Git checkout, and
//! stores only its SHA-256 in the source's row with the generation and target. The token never
//! appears in an argument, the standard output, a log or engine.db; nothing in the assistant can
//! show it again. A token lost is replaced with `--replace`, which also needs a new approval.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use assistant_engine::{Engine, WebhookProvisioned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::AssistantDirs;

/// A new source token, 256 random bits in lowercase hex, and its [`verifier`].
pub(crate) fn mint() -> Result<(String, String), getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)?;
    let token = hex::encode(bytes);
    let verifier = verifier(&token);
    Ok((token, verifier))
}

/// What the engine stores of a source token, and compares a presented one by.
pub(crate) fn verifier(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// The folders a token file may not lie in: the assistant's own, WithNav's, every persona's
/// root as its definition names it, the default roots' parent.
fn protected(dirs: &AssistantDirs) -> anyhow::Result<Vec<PathBuf>> {
    let withnav = crate::dirs::withnav_dirs();
    let mut protected = vec![
        dirs.config_dir.clone(),
        dirs.data_dir.clone(),
        dirs.workspace.clone(),
        dirs.personas_dir.clone(),
        dirs.persona_roots.clone(),
    ];
    protected.extend(withnav.iter().cloned());
    let roster = crate::personas::Roster::load(&dirs.personas_dir)
        .map_err(|error| anyhow!("the persona definitions could not be read: {error}"))?;
    let roots = roster
        .check_roots_below(dirs, &withnav, None)
        .map_err(|error| anyhow!("the personas' roots could not be checked: {error}"))?;
    protected.extend(roots.into_values());
    Ok(protected)
}

/// `path` resolved through its existing parent: an absolute file path that does not exist yet,
/// in an existing folder, outside every protected folder and any Git checkout.
fn token_path(path: &Path, dirs: &AssistantDirs) -> anyhow::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let name = path
        .file_name()
        .ok_or_else(|| anyhow!("--token-file names a file"))?;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("--token-file names a file in a folder"))?;
    let parent = std::fs::canonicalize(parent)
        .with_context(|| format!("the folder of --token-file, {}", parent.display()))?;
    if !parent.is_dir() {
        bail!("the folder of --token-file is not a folder");
    }
    let file = parent.join(name);
    if std::fs::symlink_metadata(&file).is_ok() {
        bail!(
            "{} exists: the token goes only to a new file",
            file.display()
        );
    }
    for folder in protected(dirs)? {
        let resolved = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
        if file.starts_with(&folder) || file.starts_with(&resolved) {
            bail!(
                "{} lies in {}: keep the token outside Bosco's folders and the personas' roots",
                file.display(),
                folder.display()
            );
        }
    }
    if let Some(checkout) = parent
        .ancestors()
        .find(|dir| std::fs::symlink_metadata(dir.join(".git")).is_ok())
    {
        bail!(
            "{} is in the Git checkout {}: keep the token outside any project",
            file.display(),
            checkout.display()
        );
    }
    Ok(file)
}

/// A hidden file name beside `file`, unique to this token.
fn pending_path(file: &Path, token: &str) -> PathBuf {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    file.with_file_name(format!(".{name}.{}.pending", &token[..8]))
}

/// What the command says when provisioning is refused.
fn refusal(refused: WebhookProvisioned, workflow: &str) -> anyhow::Error {
    match refused {
        WebhookProvisioned::Exists => anyhow!(
            "a webhook source is provisioned already; --replace moves it to a new generation (its token and approval then admit nothing more)"
        ),
        WebhookProvisioned::WorkflowExists => anyhow!(
            "workflow {workflow:?} already exists and is never modified, so it could not be approved for a new generation: use a fresh workflow id; nothing was changed"
        ),
        WebhookProvisioned::Provisioned { .. } => anyhow!("provisioning was not refused"),
    }
}

/// Writes `token` to `file`, which must not exist, readable by the user alone, and syncs it.
fn write_new_token(file: &Path, token: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = options.open(file)?;
    handle.write_all(token.as_bytes())?;
    handle.sync_all()?;
    if let Some(parent) = file.parent()
        && let Ok(folder) = std::fs::File::open(parent)
    {
        // The new entry survives a crash once its folder is synced too.
        let _ = folder.sync_all();
    }
    Ok(())
}

/// Provisions the home's webhook source for new workflow `workflow`, writing its token to the
/// new file `token_file`. With `replace`, a provisioned source moves to its next generation.
/// Returns the report the command prints: never the token.
pub async fn provision(
    dirs: AssistantDirs,
    workflow: &str,
    token_file: &Path,
    replace: bool,
) -> anyhow::Result<Value> {
    dirs.check_apart_from_withnav()?;
    dirs.create()?;
    let file = token_path(token_file, &dirs)?;
    // The engine opened below makes a home pass for one already used.
    crate::persona_lifecycle::begin_new_home(&dirs).map_err(|why| anyhow!(why))?;
    // Held until the end: a server cannot start on the home meanwhile, nor this run while one
    // serves.
    let engine = Engine::open(dirs.engine_db())?;
    // Refused before any token exists: the source, its verifier and its binding stay as they
    // are, and no file is written.
    match engine.webhook_provision_refusal(workflow, replace) {
        Ok(None) => {}
        Ok(Some(refused)) => {
            engine.close();
            return Err(refusal(refused, workflow));
        }
        Err(error) => {
            engine.close();
            return Err(anyhow!("{error}"));
        }
    }
    let (token, verifier) = mint().map_err(|error| anyhow!("no randomness: {error}"))?;
    // The token goes to a private file beside the final one, which appears only once the source
    // is stored: a refusal or a failure never leaves a token behind.
    let pending = pending_path(&file, &token);
    write_new_token(&pending, &token)
        .with_context(|| format!("writing the token beside {}", file.display()))?;
    drop(token);
    let outcome = engine.provision_webhook(workflow, &verifier, replace).await;
    let generation = match outcome {
        Ok(WebhookProvisioned::Provisioned { generation }) => generation,
        refused => {
            let _ = std::fs::remove_file(&pending);
            engine.close();
            return Err(match refused {
                Ok(refused) => refusal(refused, workflow),
                Err(error) => anyhow!("{error}"),
            });
        }
    };
    // A hard link never replaces an existing file.
    let placed = std::fs::hard_link(&pending, &file);
    let _ = std::fs::remove_file(&pending);
    if let Err(error) = placed {
        engine.close();
        bail!(
            "the source is provisioned at generation {generation}, but its token could not be placed at {} ({error}): run again with --replace and a new file",
            file.display()
        );
    }
    if let Some(parent) = file.parent()
        && let Ok(folder) = std::fs::File::open(parent)
    {
        let _ = folder.sync_all();
    }
    let source = engine.webhook_source()?;
    engine.close();
    let source = source.ok_or_else(|| anyhow!("the provisioned source could not be read back"))?;
    Ok(json!({
        "source": source.source,
        "kind": source.kind,
        "generation": generation,
        "workflow": source.workflow,
        "state": source.state,
        "approved": source.approved,
        "token_file": file,
    }))
}
