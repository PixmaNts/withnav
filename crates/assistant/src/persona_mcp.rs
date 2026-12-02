//! Owner-configured MCP for isolated persona services. Only Shopper search is supported.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use withnav_harness::agent::host::{HostComposition, ToolCeiling};
use withnav_harness::mcp::config::ToolScope;
use withnav_harness::provider::openai::ClientCache;
use withnav_harness::session::{NoHooks, Service, SessionConfig};

use crate::{HostError, personas::Persona, profile};

const FILE: &str = "persona-mcp.json";
const SEARCH: &str = "searxng_web_search";
const SEARCH_WIRE: &str = "mcp__searxng__searxng_web_search";

#[derive(Debug, thiserror::Error)]
#[error("invalid persona MCP configuration at {path}: {reason}")]
pub struct ConfigError {
    path: PathBuf,
    reason: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Raw {
    shopper: Shopper,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Shopper {
    searxng: Option<Value>,
}

fn shopper_scope(config_dir: &Path) -> Result<(ToolScope, bool), ConfigError> {
    let path = config_dir.join(FILE);
    let invalid = |reason| ConfigError {
        path: path.clone(),
        reason,
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok((ToolScope::default(), false));
        }
        Err(error) => return Err(invalid(error.to_string())),
    };
    let raw: Raw = serde_json::from_str(&text).map_err(|error| {
        invalid(format!(
            "expected a shopper.searxng declaration at line {}, column {}",
            error.line(),
            error.column()
        ))
    })?;
    let Some(server) = raw.shopper.searxng else {
        return Ok((ToolScope::default(), false));
    };
    let scope = ToolScope::parse(
        &serde_json::json!({"searxng": server}),
        &[("searxng", &[SEARCH])],
    )
    .map_err(invalid)?;
    Ok((scope, true))
}

/// Starts the service with a fixed persona roster and the tools that persona may use.
/// The caller supplies the persona's own history database in `config`. `None` is the
/// tool-less legacy Assistant service (mail extraction and CLI).
///
/// # Errors
/// Refuses malformed Shopper MCP configuration or a service that cannot open its history.
pub fn start_service(
    config: SessionConfig,
    persona: Option<Persona>,
    cache: Arc<ClientCache>,
) -> Result<Service, HostError> {
    // A persona's roster also names the default agent of the shared config.json, which every
    // service checks before starting a session; see `persona_host::service_composition`.
    let mut host = persona.map_or_else(
        profile::composition,
        crate::persona_host::service_composition,
    );
    let scope = if persona == Some(Persona::Shopper) {
        let (scope, configured) = shopper_scope(&config.config_dir)?;
        if configured {
            let HostComposition { tools, .. } = Arc::make_mut(&mut host);
            // Never widen any other host tool. Discovery also checks the original MCP name:
            // an unrelated name that normalizes to the same wire spelling is not search.
            if let ToolCeiling::Only(names) = tools {
                names.insert(SEARCH_WIRE.into());
            }
        }
        scope
    } else {
        ToolScope::default()
    };
    Ok(Service::with_composition_and_mcp(
        config,
        Arc::new(NoHooks),
        host,
        cache,
        scope,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_fixed_declaration_is_accepted_without_echoing_config_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(!shopper_scope(dir.path()).unwrap().1);
        for bad in [
            r#"{"budget":{"searxng":{"command":["secret"]}}}"#,
            r#"{"shopper":{"elsewhere":{"command":["secret"]}}}"#,
            r#"{"shopper":{"searxng":{"type":"secret"}}}"#,
            r#"{"shopper":{"searxng":{"type":"http","url":"https://secret@host/"}}}"#,
        ] {
            std::fs::write(&path, bad).unwrap();
            let Err(error) = shopper_scope(dir.path()) else {
                panic!("invalid declaration was accepted");
            };
            assert!(!error.to_string().contains("secret"));
        }
        std::fs::write(&path, r#"{"shopper":{"searxng":{"command":["fixture"]}}}"#).unwrap();
        assert!(shopper_scope(dir.path()).unwrap().1);
    }
}
