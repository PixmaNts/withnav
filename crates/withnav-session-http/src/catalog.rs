//! The model catalogue a session can choose from.

use std::path::Path;

use withnav_client_api::protocol::{ApiKind, Discrepancy, ModelEntry, ModelsBody};
use withnav_harness::error::ServerError;
use withnav_harness::session::Service;

/// The canonical model catalog for `workspace` and the configured default agent, sorted by
/// name. A chat model whose metadata cannot be resolved is listed disabled with a reason that
/// never echoes configuration, credentials or provider answers.
pub async fn list_models(service: &Service, workspace: &Path) -> Result<ModelsBody, ServerError> {
    let catalog = withnav_harness::provider::config::load_models(
        service.config().models_path.as_deref(),
        workspace,
        &service.config().config_dir,
    );
    match catalog {
        Ok((catalog, _)) => {
            let default_agent = match withnav_harness::settings::load(&service.config().config_dir)
                .map_err(|_| "settings unavailable")
                .and_then(|s| {
                    let id = s.default_agent().map_err(|_| "invalid default_agent")?;
                    withnav_harness::agent::definitions::AgentId::parse(id)
                        .map(|_| id.to_string())
                        .map_err(|_| "invalid default_agent")
                }) {
                Ok(agent) => agent,
                Err(reason) => return Err(ServerError::MalformedBody(reason.into())),
            };
            for model in catalog.models.values() {
                let name = format!("{}/{}", model.provider, model.model);
                let resolved =
                    withnav_harness::provider::model_name::ModelName::parse(&name, &catalog)
                        .map_err(|_| "invalid catalog identity")
                        .and_then(|name| {
                            catalog.resolve_name(&name).map_err(|error| match error {
                                withnav_harness::error::ProviderError::AmbiguousModel {
                                    ..
                                } => "ambiguous catalog identity",
                                _ => "unavailable catalog identity",
                            })
                        });
                if let Err(reason) = resolved {
                    return Err(ServerError::MalformedBody(reason.into()));
                }
            }
            let mut models = catalog
                .models
                .into_iter()
                .map(|(key, m)| {
                    (
                        key,
                        ModelEntry {
                            name: format!("{}/{}", m.provider, m.model),
                            provider_group: m
                                .model
                                .split_once('/')
                                .map_or_else(|| m.provider.clone(), |(group, _)| group.to_string()),
                            gateway: m.provider,
                            upstream_id: m.model,
                            api: wire_api(m.api),
                            supports_tools: m.supports_tools,
                            supports_parallel_tool_calls: m.supports_parallel_tool_calls,
                            context_window: m.context_window,
                            enabled: None,
                            disabled_reason: None,
                            window_source: None,
                            stale: None,
                            stale_age_secs: None,
                            refresh_error: None,
                            reported_output: None,
                            max_input_tokens: m.max_input_tokens,
                            discrepancy: None,
                            variants: m.variants.unwrap_or_default().into_keys().collect(),
                            default_variant: m.default_variant,
                            default_variant_unavailable: None,
                            images: m.images,
                            images_source: m.images.map(|_| "models.json".to_string()),
                        },
                    )
                })
                .collect::<Vec<_>>();
            for (key, entry) in &mut models {
                if entry.api != ApiKind::Chat {
                    entry.enabled = Some(true);
                    continue;
                }
                match service.resolve_model_metadata(workspace, key).await {
                    Ok(resolution) => {
                        match resolution.default_override(key) {
                            Ok(chosen) => entry.default_variant = chosen.map(|(name, _)| name),
                            Err(unknown) => {
                                entry.default_variant = None;
                                entry.default_variant_unavailable = Some(unknown.variant)
                            }
                        }
                        entry.context_window = Some(resolution.window);
                        entry.enabled = Some(true);
                        entry.window_source = Some(resolution.window_source);
                        entry.stale = Some(resolution.stale);
                        entry.stale_age_secs = resolution.stale_age_secs;
                        entry.refresh_error = resolution.refresh_error;
                        entry.reported_output = resolution.reported_output;
                        entry.max_input_tokens = resolution.max_input_tokens;
                        entry.discrepancy = resolution.discrepancy.map(|d| Discrepancy {
                            configured: d.configured,
                            discovered: d.discovered,
                        });
                        entry.variants = resolution.variants.into_keys().collect();
                        entry.images = resolution.images;
                        entry.images_source = Some(resolution.images_source);
                    }
                    Err(error) => {
                        entry.enabled = Some(false);
                        entry.disabled_reason = Some(model_catalog_error(&error).into());
                    }
                }
            }
            let mut models: Vec<_> = models.into_iter().map(|(_, entry)| entry).collect();
            models.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(ModelsBody {
                models,
                default_agent: Some(default_agent),
            })
        }
        Err(_) => Err(ServerError::MalformedBody(
            "model catalog configuration unavailable".into(),
        )),
    }
}

/// The catalog's API kind as clients read it; every kind the server knows has a wire name, so a
/// served model never decodes as `Unknown` (which clients refuse to offer).
fn wire_api(api: withnav_harness::provider::config::ApiKind) -> ApiKind {
    use withnav_harness::provider::config::ApiKind as Catalog;
    match api {
        Catalog::Chat => ApiKind::Chat,
        Catalog::Fim => ApiKind::Fim,
        Catalog::SystemOne => ApiKind::SystemOne,
    }
}

/// Catalog diagnostics never echo supplied configuration, authentication or response bodies.
fn model_catalog_error(error: &ServerError) -> &'static str {
    match error {
        ServerError::Config(_) => "model catalog configuration unavailable",
        ServerError::Model(
            withnav_harness::error::ProviderError::Auth(_)
            | withnav_harness::error::ProviderError::MissingApiKey,
        ) => "model authentication unavailable",
        ServerError::NoContextWindow { .. } => "model context window unavailable",
        _ => "model metadata unavailable",
    }
}
