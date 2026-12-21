//! Pins the configured instinct assignment and exposes only canonical identity.
use instinct_flow::{protocol::DecisionRequest, *};
use std::{path::Path, sync::Arc, time::Instant};
use tokio_util::sync::CancellationToken;

/// Initialization failure must not uninstall deterministic rules or their tool hook.
pub struct UnavailableClient;
impl DecisionClient for UnavailableClient {
    fn capabilities(&self) -> Capabilities {
        Capabilities { images: false }
    }
    fn identity(&self) -> ClientIdentity {
        ClientIdentity {
            model: "unavailable".into(),
            variant: None,
        }
    }
    fn decide<'a>(
        &'a self,
        _: DecisionRequest<'a>,
        _: &'a CancellationToken,
        _: Instant,
    ) -> BoxFuture<'a, Result<instinct_flow::protocol::DecisionResponse, DecisionError>> {
        Box::pin(async { Err(DecisionError::ProviderError) })
    }
}

pub struct WithNavDecisionClient {
    client: instinct_flow::SystemOneClient,
    identity: ClientIdentity,
}
impl WithNavDecisionClient {
    /// Build a client for one explicitly selected System One catalogue model.
    pub fn for_model(
        models: &crate::provider::config::ModelsConfig,
        config: &Path,
        name: &str,
    ) -> anyhow::Result<Self> {
        let resolved = models.resolve(name)?;
        if resolved.model.api != crate::provider::config::ApiKind::SystemOne {
            anyhow::bail!("model is not a System One model");
        }
        let key = crate::provider::auth::resolve_key(
            config,
            &resolved.provider_name,
            resolved.provider.api_key_env.as_deref(),
        )?;
        let client = instinct_flow::SystemOneClient::new(
            format!(
                "{}/systemone",
                resolved.provider.base_url.trim_end_matches('/')
            )
            .parse()?,
            resolved.model.model,
            key,
            crate::provider::systemone::SYSTEMONE_DEADLINE,
            resolved.provider.headers.into_iter().collect(),
        )?;
        Ok(Self {
            client,
            identity: ClientIdentity {
                model: name.into(),
                variant: None,
            },
        })
    }
    /// Pins an already resolved Instinct assignment to a numeric-loopback, no-proxy transport.
    /// The caller must resolve the assignment from its own settings snapshot.
    pub fn local(
        assignment: crate::provider::assignments::AssignedModel,
        config: &Path,
    ) -> anyhow::Result<Self> {
        let identity = ClientIdentity {
            model: assignment.name.to_string(),
            variant: assignment.variant.clone(),
        };
        let resolved = assignment.resolved;
        if assignment.variant.is_some()
            || !resolved.provider.headers.is_empty()
            || resolved.model.api != crate::provider::config::ApiKind::SystemOne
        {
            anyhow::bail!("local instinct does not support variants or custom headers");
        }
        let endpoint = format!(
            "{}/systemone",
            resolved.provider.base_url.trim_end_matches('/')
        )
        .parse()?;
        let key = crate::provider::auth::resolve_key(
            config,
            &resolved.provider_name,
            resolved.provider.api_key_env.as_deref(),
        )?;
        let client = instinct_flow::SystemOneClient::local(
            endpoint,
            resolved.model.model,
            key,
            crate::provider::systemone::SYSTEMONE_DEADLINE,
        )?;
        Ok(Self { client, identity })
    }
    /// Builds a flow decision client.
    ///
    /// The `_cache` parameter preserves the caller-supplied cache injection seam,
    /// but the decision transport (`SystemOneClient`) intentionally builds its
    /// own isolated HTTP client with redirect policy `none` and retry `never` so
    /// instinct decisions do not inherit generic provider pooling policies.
    pub fn new(
        models: &crate::provider::config::ModelsConfig,
        config: &Path,
        _cache: Arc<crate::provider::openai::ClientCache>,
    ) -> anyhow::Result<Self> {
        let assignment = crate::provider::layers::assigned(
            models,
            config,
            crate::provider::assignments::Layer::Instinct,
        )?;
        let identity = ClientIdentity {
            model: assignment.name.to_string(),
            variant: assignment.variant.clone(),
        };
        let resolved = assignment.resolved;
        let key = crate::provider::auth::resolve_key(
            config,
            &resolved.provider_name,
            resolved.provider.api_key_env.as_deref(),
        )?;
        let client = instinct_flow::SystemOneClient::new(
            format!(
                "{}/systemone",
                resolved.provider.base_url.trim_end_matches('/')
            )
            .parse()?,
            resolved.model.model.clone(),
            key,
            crate::provider::systemone::SYSTEMONE_DEADLINE,
            resolved.provider.headers.clone().into_iter().collect(),
        )?;
        Ok(Self { client, identity })
    }
}
impl DecisionClient for WithNavDecisionClient {
    fn capabilities(&self) -> Capabilities {
        Capabilities { images: false }
    }
    fn identity(&self) -> ClientIdentity {
        self.identity.clone()
    }
    fn decide<'a>(
        &'a self,
        request: DecisionRequest<'a>,
        cancel: &'a CancellationToken,
        deadline: Instant,
    ) -> BoxFuture<'a, Result<instinct_flow::protocol::DecisionResponse, DecisionError>> {
        Box::pin(async move {
            // Admission is shared by every host instance, and consumes the run budget.
            static CALLS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
            let _permit = tokio::select! { biased;
                _=cancel.cancelled()=>return Err(DecisionError::Cancelled),
                _=tokio::time::sleep_until(deadline.into())=>return Err(DecisionError::Timeout),
                permit=CALLS.acquire()=>permit.map_err(|_|DecisionError::ProviderError)?,
            };
            self.client.decide(request, cancel, deadline).await
        })
    }
}
