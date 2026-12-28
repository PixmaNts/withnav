use std::{
    collections::BTreeMap,
    num::{NonZeroU32, NonZeroUsize},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use bosco_core::api::admin::DecisionTestReason;
use bosco_engine::ports::models::{
    CompleteRequest, DecideRequest, Decision, ModelCall, ModelError, ModelFuture, Models,
    OutputBounds, Usage,
};
use instinct_flow::{
    DecisionClient, DecisionError,
    protocol::{Answer, DecisionRequest, Question},
};
use tokio_util::sync::CancellationToken;
use withnav_harness::{
    flows::client::WithNavDecisionClient,
    provider::config::{ApiKind, ModelsConfig},
};

pub(crate) struct HostModels {
    config: PathBuf,
}

impl HostModels {
    pub(crate) fn new(config: PathBuf) -> Arc<Self> {
        Arc::new(Self { config })
    }
    fn catalog(&self) -> Option<ModelsConfig> {
        ModelsConfig::load(&self.config.join("models.json")).ok()
    }
}

/// Ask `model` one fixed synthetic question through [`HostModels::decide`], the call a real decision
/// makes. Returns why it failed (`None` when the known answer came back) and how long it took.
pub(crate) async fn test_saved_model(
    config: PathBuf,
    model: &str,
    timeout: Duration,
) -> (Option<DecisionTestReason>, Duration) {
    let models = HostModels::new(config);
    // `decide` reports a missing key as an unavailable provider; the owner fixes them differently.
    let resolved = models.catalog().and_then(|c| c.resolve(model).ok());
    if let Some(resolved) = resolved
        && let Err(withnav_harness::provider::error::ProviderError::MissingApiKey) =
            withnav_harness::provider::auth::resolve_key(
                &models.config,
                &resolved.provider_name,
                resolved.provider.api_key_env.as_deref(),
            )
    {
        return (Some(DecisionTestReason::NoKey), Duration::ZERO);
    }
    let call = models
        .decide(DecideRequest {
            model: model.to_owned(),
            question: "Is two plus two equal to four?".into(),
            state: "{}".into(),
            answers: vec!["yes".into(), "no".into()],
            bounds: OutputBounds {
                max_tokens: NonZeroU32::new(64).expect("not zero"),
                max_bytes: NonZeroUsize::new(16_384).expect("not zero"),
            },
            timeout,
        })
        .await;
    let reason = match call.result {
        Ok(Decision::Answer(0)) => None,
        Ok(_) => Some(DecisionTestReason::WrongAnswer),
        Err(ModelError::Timeout) => Some(DecisionTestReason::Timeout),
        Err(ModelError::InvalidResponse | ModelError::OutputTooLarge) => {
            Some(DecisionTestReason::InvalidAnswer)
        }
        Err(ModelError::Unavailable) => Some(DecisionTestReason::ProviderUnavailable),
    };
    (reason, call.elapsed)
}

impl Models for HostModels {
    fn supports(&self, model: &str) -> bool {
        self.catalog()
            .and_then(|c| c.resolve(model).ok())
            .is_some_and(|m| m.model.api == ApiKind::SystemOne)
    }

    fn decision_model(&self) -> Option<String> {
        crate::admin::workflow_decision(&self.config)
    }

    fn decide(&self, request: DecideRequest) -> ModelFuture<'_, Decision> {
        Box::pin(async move {
            let start = Instant::now();
            let mut usage = Usage::default();
            let result = async {
                if !self.supports(&request.model) {
                    return Err(ModelError::Unavailable);
                }
                let catalog = self.catalog().ok_or(ModelError::Unavailable)?;
                let client =
                    WithNavDecisionClient::for_model(&catalog, &self.config, &request.model)
                        .map_err(|_| ModelError::Unavailable)?;
                let mut criteria: BTreeMap<String, String> = request
                    .answers
                    .iter()
                    .map(|name| (name.clone(), name.clone()))
                    .collect();
                criteria.insert(
                    "unsure".into(),
                    "Choose when none of the other answers is certain".into(),
                );
                let questions = BTreeMap::from([(
                    "decision".into(),
                    Question::Choice {
                        instructions: request.question.clone(),
                        criteria,
                    },
                )]);
                let cancel = CancellationToken::new();
                let response = client
                    .decide(
                        DecisionRequest {
                            state: &request.state,
                            questions: &questions,
                        },
                        &cancel,
                        Instant::now() + request.timeout,
                    )
                    .await
                    .map_err(|e| match e {
                        DecisionError::Timeout => ModelError::Timeout,
                        DecisionError::InvalidAnswer(_) => ModelError::InvalidResponse,
                        DecisionError::Limit => ModelError::OutputTooLarge,
                        _ => ModelError::Unavailable,
                    })?;
                if let Some(reported) = response.usage {
                    // The shared System One decoder defaults missing fields to zero. A zero
                    // therefore cannot be distinguished from an unreported count.
                    usage = Usage {
                        input_tokens: (reported.input_tokens != 0).then_some(reported.input_tokens),
                        output_tokens: (reported.output_tokens != 0)
                            .then_some(reported.output_tokens),
                    };
                }
                if serde_json::to_vec(&response)
                    .map_or(true, |bytes| bytes.len() > request.bounds.max_bytes.get())
                    || usage
                        .output_tokens
                        .is_some_and(|tokens| tokens > u64::from(request.bounds.max_tokens.get()))
                {
                    return Err(ModelError::OutputTooLarge);
                }
                let Some(Answer::Choice { choice, .. }) = response.answers.get("decision") else {
                    return Err(ModelError::InvalidResponse);
                };
                if choice.len() > request.bounds.max_bytes.get() {
                    return Err(ModelError::OutputTooLarge);
                }
                if choice == "unsure" {
                    return Ok(Decision::Unsure);
                }
                request
                    .answers
                    .iter()
                    .position(|name| name == choice)
                    .map(Decision::Answer)
                    .ok_or(ModelError::InvalidResponse)
            }
            .await;
            ModelCall {
                result,
                usage,
                elapsed: start.elapsed(),
            }
        })
    }

    fn complete(&self, _: CompleteRequest) -> ModelFuture<'_, serde_json::Value> {
        Box::pin(async {
            ModelCall {
                result: Err(ModelError::Unavailable),
                usage: Usage::default(),
                elapsed: std::time::Duration::ZERO,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    #[tokio::test]
    async fn decision_model_uses_the_selected_systemone_endpoint_and_preserves_usage() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let catalog = json!({"providers":{"omniroute":{"base_url":server.uri(),"api_key_env":"BOSCO_DECIDE_TEST_KEY"}},"models":{"omniroute/openrouter/typesafe/jev-1.14":{"provider":"omniroute","model":"openrouter/typesafe/jev-1.14","api":"systemone"},"omniroute/another-decision":{"provider":"omniroute","model":"another-decision","api":"systemone"},"omniroute/chat":{"provider":"omniroute","model":"chat","api":"chat"}}});
        std::fs::write(dir.path().join("models.json"), catalog.to_string()).unwrap();
        // Use the provider auth store rather than changing this process's environment.
        withnav_harness::provider::auth::set_key(dir.path(), "omniroute", "test-key").unwrap();
        Mock::given(method("POST")).and(path("/systemone")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"answers":{"decision":{"type":"choice","choice":"first","probabilities":{"first":0.8,"unsure":0.2},"confidence":0.8}},"usage":{"input_tokens":7,"output_tokens":2}}))).mount(&server).await;
        let models = HostModels::new(dir.path().to_owned());
        assert!(models.supports(bosco_core::definitions::DEFAULT_DECISION_MODEL));
        assert!(!models.supports("omniroute/unknown"));
        assert!(models.supports("omniroute/another-decision"));
        assert!(!models.supports("omniroute/chat"));
        let answer = models
            .decide(DecideRequest {
                model: bosco_core::definitions::DEFAULT_DECISION_MODEL.into(),
                question: "Choose".into(),
                state: "{\"text\":\"outside data\"}".into(),
                answers: vec!["first".into()],
                bounds: OutputBounds {
                    max_tokens: NonZeroU32::new(64).unwrap(),
                    max_bytes: NonZeroUsize::new(16_384).unwrap(),
                },
                timeout: std::time::Duration::from_secs(2),
            })
            .await;
        assert_eq!(answer.result, Ok(Decision::Answer(0)));
        assert_eq!(answer.usage.input_tokens, Some(7));
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["model"], "openrouter/typesafe/jev-1.14");
        assert_eq!(body["state"], "{\"text\":\"outside data\"}");
        assert_eq!(body["questions"]["decision"]["instructions"], "Choose");
        assert_eq!(body["questions"]["decision"]["criteria"]["first"], "first");
    }

    #[tokio::test]
    async fn missing_or_zero_systemone_counts_are_unknown_not_zero() {
        for usage in [
            json!(null),
            json!({}),
            json!({"input_tokens": 7}),
            json!({"input_tokens": 0, "output_tokens": 0}),
        ] {
            let server = MockServer::start().await;
            let dir = tempfile::tempdir().unwrap();
            let catalog = json!({"providers":{"omniroute":{"base_url":server.uri()}},"models":{"omniroute/openrouter/typesafe/jev-1.14":{"provider":"omniroute","model":"openrouter/typesafe/jev-1.14","api":"systemone"}}});
            std::fs::write(dir.path().join("models.json"), catalog.to_string()).unwrap();
            withnav_harness::provider::auth::set_key(dir.path(), "omniroute", "test-key").unwrap();
            Mock::given(method("POST")).and(path("/systemone")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"answers":{"decision":{"type":"choice","choice":"unsure","probabilities":{"first":0.2,"unsure":0.8},"confidence":0.8}},"usage":usage}))).mount(&server).await;
            let result = HostModels::new(dir.path().to_owned())
                .decide(DecideRequest {
                    model: bosco_core::definitions::DEFAULT_DECISION_MODEL.into(),
                    question: "Choose".into(),
                    state: "{}".into(),
                    answers: vec!["first".into()],
                    bounds: OutputBounds {
                        max_tokens: NonZeroU32::new(64).unwrap(),
                        max_bytes: NonZeroUsize::new(16_384).unwrap(),
                    },
                    timeout: std::time::Duration::from_secs(2),
                })
                .await;
            assert_eq!(result.result, Ok(Decision::Unsure));
            assert_eq!(
                result.usage.input_tokens,
                usage["input_tokens"].as_u64().filter(|n| *n != 0)
            );
            assert_eq!(result.usage.output_tokens, None);
        }
    }

    #[tokio::test]
    async fn a_decision_test_that_outlives_its_timeout_says_so() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let catalog = json!({"providers":{"slow":{"base_url":server.uri()}},"models":{"slow/judge":{"provider":"slow","model":"judge","api":"systemone"}}});
        std::fs::write(dir.path().join("models.json"), catalog.to_string()).unwrap();
        withnav_harness::provider::auth::set_key(dir.path(), "slow", "test-key").unwrap();
        Mock::given(method("POST"))
            .and(path("/systemone"))
            .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(5)))
            .mount(&server)
            .await;
        let (reason, elapsed) = test_saved_model(
            dir.path().to_owned(),
            "slow/judge",
            std::time::Duration::from_millis(100),
        )
        .await;
        assert_eq!(reason, Some(DecisionTestReason::Timeout));
        assert!(elapsed < std::time::Duration::from_secs(4));
    }
}
